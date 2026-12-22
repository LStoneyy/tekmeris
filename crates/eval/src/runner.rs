//! Drives the eval questions through the real chat pipeline: builds a
//! fresh `AppState`, wires up a provider/model/project exactly like the
//! app's settings UI would (through the `db` layer), ingests the three
//! sample PDFs, then sends each question through the same
//! `/chats/{id}/messages` endpoint the frontend uses, by calling the
//! axum router in-process with `tower::ServiceExt::oneshot`. That way a
//! turn goes through the full production path - retrieval, the agent
//! loop, citation normalization, verification, persistence - with
//! nothing reimplemented here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use tekmeris_core::db::{chats, models, projects, providers};
use tekmeris_core::harness::citations::CitationEntry;
use tekmeris_core::llm::probe::probe_model;
use tekmeris_core::llm::LlmProvider;
use tekmeris_core::sources::service::create_upload_source;
use tekmeris_core::{db, Config};

use crate::scoring::{self, CitedPage, Question, QuestionResult, Report};

const SOURCE_READY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MODEL_READY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(500);

pub struct EvalConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub fast_model: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub mode: String,
    pub min_pass: usize,
    pub json_report: Option<PathBuf>,
    /// Name of the external embedding model to configure before upload,
    /// e.g. `bge-m3`. `None` means the run proceeds on full-text search
    /// only, without waiting for any embedder.
    pub embedding_model: Option<String>,
    /// Base URL of the embedding service. `None` falls back to whatever
    /// `embedding.base_url` setting (or the first provider's base URL)
    /// is already configured, same as the server does.
    pub embedding_url: Option<String>,
    pub corpus_pdfs_dir: PathBuf,
    pub questions_path: PathBuf,
}

/// Runs the eval against a real, configured provider.
pub async fn run(config: EvalConfig) -> anyhow::Result<Report> {
    run_inner(config, None).await
}

/// Like [`run`], but every model call goes to `provider` instead of a
/// real `openai_compat` endpoint, and the capability probe is skipped
/// (a mock has no capabilities worth probing). Used by the offline
/// pipeline test; not meant for the CLI.
pub async fn run_with_provider_override(
    config: EvalConfig,
    provider: Arc<dyn LlmProvider>,
) -> anyhow::Result<Report> {
    run_inner(config, Some(provider)).await
}

async fn run_inner(
    config: EvalConfig,
    provider_override: Option<Arc<dyn LlmProvider>>,
) -> anyhow::Result<Report> {
    let _temp_guard;
    let data_dir = match &config.data_dir {
        Some(dir) => dir.clone(),
        None => {
            let tmp = tempfile::TempDir::new()?;
            let path = tmp.path().to_path_buf();
            _temp_guard = Some(tmp);
            path
        }
    };

    let core_config = Config {
        data_dir,
        bind: "127.0.0.1:0".parse().unwrap(),
        token: None,
        cors_origins: Vec::new(),
        // The eval tool always drives the external embedding endpoint
        // (if any) through `embedding.model`/`embedding.base_url`
        // settings below; the bundled ONNX models are never used here.
        local_models: false,
        // LaTeX/Office asset rendering is irrelevant to the eval tool.
        tectonic_program: None,
        officecli_program: None,
        law_base_url: None,
    };

    let mut state = tekmeris_core::build_state(&core_config).await?;
    if let Some(provider) = provider_override.clone() {
        state.provider_factory = Arc::new(move |_record| provider.clone());
    }
    let router = tekmeris_core::api::router(state.clone());

    let provider_record = providers::create(
        &state.pool,
        "Eval-Provider",
        "openai_compat",
        &config.base_url,
        config.api_key.as_deref(),
    )
    .await?;
    let provider_instance = (state.provider_factory)(&provider_record);

    let main_model = models::create(
        &state.pool,
        &provider_record.id,
        &config.model,
        "main",
        None,
    )
    .await?;

    if provider_override.is_none() {
        println!("Prüfe Fähigkeiten von {}...", config.model);
        let capabilities = probe_model(provider_instance.as_ref(), &config.model, None).await;
        models::set_capabilities(
            &state.pool,
            &main_model.id,
            &serde_json::to_value(&capabilities)?,
        )
        .await?;
    }

    let fast_model_id = match &config.fast_model {
        Some(name) => {
            let record =
                models::create(&state.pool, &provider_record.id, name, "fast", None).await?;
            Some(record.id)
        }
        None => None,
    };

    let project = projects::create(
        &state.pool,
        "Eval",
        &config.mode,
        None,
        Some(&main_model.id),
        fast_model_id.as_deref(),
    )
    .await?;

    if let Some(embedding_model) = &config.embedding_model {
        db::settings::set(
            &state.pool,
            "embedding.model",
            &serde_json::json!(embedding_model),
        )
        .await?;
        if let Some(embedding_url) = &config.embedding_url {
            db::settings::set(
                &state.pool,
                "embedding.base_url",
                &serde_json::json!(embedding_url),
            )
            .await?;
        }
    }

    let pdf_paths = [
        config.corpus_pdfs_dir.join("stadtklima.pdf"),
        config.corpus_pdfs_dir.join("aufbewahrung.pdf"),
        config.corpus_pdfs_dir.join("gedaechtnis.pdf"),
    ];
    // Ingested one at a time and waited for before the next upload: the
    // background ingest tasks `create_upload_source` spawns contend for
    // the same sqlite connections and FTS/vector tables, and running
    // three of them at once has been observed to leave some of them
    // stuck in `processing` indefinitely rather than erroring out.
    for path in &pdf_paths {
        let bytes = std::fs::read(path)
            .map_err(|e| anyhow::anyhow!("could not read {}: {e}", path.display()))?;
        let filename = path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("source.pdf");
        println!("Lade {filename} hoch...");
        let record = create_upload_source(&state, &project.id, filename, &bytes).await?;
        wait_for_source_ready(&state.pool, &record.id).await?;
    }

    if config.embedding_model.is_some() {
        wait_for_embedding_ready(&state).await?;
        wait_for_chunks_indexed(&state.pool).await?;
    } else {
        println!(
            "Kein --embedding-model angegeben: Suche läuft ohne Einbettungen, nur per Volltextsuche."
        );
    }

    let questions = scoring::load_questions(&config.questions_path)?;
    let mut results: Vec<QuestionResult> = Vec::with_capacity(questions.len());
    for question in &questions {
        println!("Frage {}: {}", question.id, question.question);
        let result = run_one_question(&router, &state.pool, &project.id, question).await;
        results.push(result);
    }

    Ok(scoring::summarize(results))
}

async fn wait_for_source_ready(pool: &sqlx::SqlitePool, source_id: &str) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        let record = db::sources::get(pool, source_id).await?;
        match record.status.as_str() {
            "ready" => return Ok(()),
            "failed" => anyhow::bail!("source {source_id} failed to ingest: {:?}", record.error),
            _ => {}
        }
        if started.elapsed() > SOURCE_READY_TIMEOUT {
            anyhow::bail!(
                "source {source_id} did not become ready within {SOURCE_READY_TIMEOUT:?}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Waits for the configured embedder to answer a trivial query, so the
/// eval measures real hybrid search instead of racing the background
/// warm-up `build_state` kicks off, or the probe the first indexing
/// attempt triggers, for the external embedding endpoint.
async fn wait_for_embedding_ready(state: &tekmeris_core::AppState) -> anyhow::Result<()> {
    let started = Instant::now();
    println!("Warte auf den Einbettungsdienst...");
    loop {
        let embedder_ready = match &state.embedder {
            Some(embedder) => embedder.embed_query("ping").await.is_ok(),
            None => true,
        };
        if embedder_ready {
            return Ok(());
        }
        if started.elapsed() > MODEL_READY_TIMEOUT {
            anyhow::bail!(
                "Der Einbettungsdienst hat innerhalb von {MODEL_READY_TIMEOUT:?} nicht geantwortet."
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Waits until every chunk of the uploaded sources has a vector, i.e.
/// `vector::vector_count` has caught up with the `chunks` table - the
/// same check `GET /api/retrieval/status` reports as
/// `indexed_chunks`/`total_chunks`. Indexing is attempted inline during
/// ingestion but silently skipped if the embedder wasn't reachable yet,
/// so this can lag behind a source's `ready` status.
async fn wait_for_chunks_indexed(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        let total_chunks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks")
            .fetch_one(pool)
            .await?;
        let indexed_chunks = tekmeris_core::retrieval::vector::vector_count(pool).await?;
        if indexed_chunks >= total_chunks {
            return Ok(());
        }
        if started.elapsed() > MODEL_READY_TIMEOUT {
            anyhow::bail!(
                "Nach {MODEL_READY_TIMEOUT:?} sind erst {indexed_chunks} von {total_chunks} Chunks indexiert."
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn run_one_question(
    router: &axum::Router,
    pool: &sqlx::SqlitePool,
    project_id: &str,
    question: &Question,
) -> QuestionResult {
    let started = Instant::now();
    match try_run_one_question(router, pool, project_id, question).await {
        Ok(result) => result,
        Err(err) => scoring::score(
            question,
            "",
            Vec::new(),
            Vec::new(),
            0,
            0,
            started.elapsed().as_millis() as u64,
            Some(err.to_string()),
        ),
    }
}

async fn try_run_one_question(
    router: &axum::Router,
    pool: &sqlx::SqlitePool,
    project_id: &str,
    question: &Question,
) -> anyhow::Result<QuestionResult> {
    let started = Instant::now();
    let chat = chats::create(pool, project_id, None).await?;

    let body = serde_json::json!({ "content": question.question }).to_string();
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/chats/{}/messages", chat.id))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;

    let response = router.clone().oneshot(request).await?;
    if response.status() != StatusCode::OK {
        anyhow::bail!(
            "unexpected status {} for chat {}",
            response.status(),
            chat.id
        );
    }
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
    let sse_text = String::from_utf8_lossy(&bytes);
    let duration_ms = started.elapsed().as_millis() as u64;

    let (message, error) = parse_sse_outcome(&sse_text);
    if let Some(error) = error {
        return Ok(scoring::score(
            question,
            "",
            Vec::new(),
            Vec::new(),
            0,
            0,
            duration_ms,
            Some(error),
        ));
    }
    let Some(message) = message else {
        return Ok(scoring::score(
            question,
            "",
            Vec::new(),
            Vec::new(),
            0,
            0,
            duration_ms,
            Some("keine Antwort im Ereignisstrom gefunden".to_string()),
        ));
    };

    let answer = message["content"].as_str().unwrap_or("").to_string();
    let tool_run_count = message["tool_calls"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);

    let citations = &message["citations"];
    let entries: Vec<CitationEntry> = citations
        .get("entries")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let used_labels: Vec<String> = citations
        .get("used")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let by_label: HashMap<&str, &CitationEntry> =
        entries.iter().map(|e| (e.label.as_str(), e)).collect();
    let cited_pages: Vec<CitedPage> = used_labels
        .iter()
        .filter_map(|label| by_label.get(label.as_str()).map(|e| CitedPage::from(*e)))
        .collect();

    let verified_count = citations
        .get("verification")
        .and_then(|v| v.get("counts"))
        .and_then(|v| v.get("supported"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;

    Ok(scoring::score(
        question,
        &answer,
        cited_pages,
        used_labels,
        verified_count,
        tool_run_count,
        duration_ms,
        None,
    ))
}

/// Picks the `done` event's `message` out of an SSE response body, or
/// the `error` event's message text if the turn failed instead.
fn parse_sse_outcome(sse_text: &str) -> (Option<Value>, Option<String>) {
    let mut done_message = None;
    let mut error_message = None;
    for block in sse_text.split("\n\n") {
        let mut event_name = None;
        let mut data = None;
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("event: ") {
                event_name = Some(rest.trim());
            } else if let Some(rest) = line.strip_prefix("data: ") {
                data = Some(rest);
            }
        }
        match (event_name, data) {
            (Some("done"), Some(data)) => {
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    done_message = value.get("message").cloned().filter(|v| !v.is_null());
                }
            }
            (Some("error"), Some(data)) => {
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    error_message = value
                        .get("message")
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                        .or(Some("unbekannter Fehler".to_string()));
                }
            }
            _ => {}
        }
    }
    (done_message, error_message)
}
