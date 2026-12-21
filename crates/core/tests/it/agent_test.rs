use crate::common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build, build_without_embedder, TestApp};
use tekmeris_core::db::settings;
use tekmeris_core::harness::agent::{self, AgentEvent, TurnDeps, TurnStatus};
use tekmeris_core::harness::citations::CitationEntry;
use tekmeris_core::harness::modes::Mode;
use tekmeris_core::harness::verify::Verdict;
use tekmeris_core::llm::probe::ModelCapabilities;
use tekmeris_core::llm::{ChatMessage, ChatResponse, LlmError, LlmProvider, StreamEvent, Usage};

fn get_request(uri: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn json_request(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn multipart_request(uri: &str, filename: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "tekmeris-agent-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap()
}

async fn create_project(app: &TestApp, mode: &str) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Agent Test Project", "mode": mode }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

async fn wait_for_ready(app: &TestApp, source_id: &str) -> serde_json::Value {
    for _ in 0..200 {
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!("/api/sources/{source_id}")))
            .await
            .unwrap();
        let body = body_json(resp).await;
        if body["status"] == "ready" || body["status"] == "failed" {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("source {source_id} never reached a terminal status");
}

async fn upload_markdown(
    app: &TestApp,
    project_id: &str,
    filename: &str,
    markdown: &str,
) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            filename,
            markdown.as_bytes(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let id = body_json(resp).await["id"].as_str().unwrap().to_string();
    let body = wait_for_ready(app, &id).await;
    assert_eq!(body["status"], "ready", "source {filename} should ingest");
    id
}

const MIETRECHT_MD: &str = "# Mietrecht\n\nDer Vermieter muss die Mietsache in einem vertragsgemaessen Zustand ueberlassen. Kuendigungsfristen im Mietrecht sind gesetzlich geregelt und schuetzen den Mieter vor kurzfristigem Verlust der Wohnung.\n";

fn base_deps(app: &TestApp, project_id: &str, mode: Mode, user_content: &str) -> TurnDeps {
    TurnDeps {
        state: app.state.clone(),
        provider: app.mock.clone() as Arc<dyn LlmProvider>,
        model_name: "qwen".to_string(),
        capabilities: None,
        project_id: project_id.to_string(),
        chat_id: "chat-1".to_string(),
        mode,
        history: Vec::new(),
        user_content: user_content.to_string(),
        seeded_citations: Vec::new(),
        fast: None,
        context_len: None,
        history_summary: None,
    }
}

async fn run(
    deps: TurnDeps,
    cancel: tokio_util::sync::CancellationToken,
) -> (agent::TurnOutcome, Vec<AgentEvent>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<AgentEvent>(256);
    let collector = tokio::spawn(async move {
        let mut out = Vec::new();
        while let Some(event) = rx.recv().await {
            out.push(event);
        }
        out
    });
    let outcome = agent::run_turn(deps, tx, cancel).await;
    let events = collector.await.unwrap();
    (outcome, events)
}

fn done(usage_tokens: u32) -> Result<StreamEvent, tekmeris_core::llm::LlmError> {
    Ok(StreamEvent::Done {
        finish_reason: Some("stop".into()),
        usage: Some(Usage {
            prompt_tokens: Some(usage_tokens),
            completion_tokens: Some(usage_tokens),
        }),
    })
}

#[tokio::test]
async fn retrieve_first_injects_excerpts_with_label_into_first_call() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Kündigungsfristen sind geregelt [S1].".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(
        &app,
        &project_id,
        Mode::General,
        "Was gilt zur Kündigungsfrist?",
    );
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.tool_runs.len(), 1);
    assert_eq!(outcome.tool_runs[0].tool, "search_sources");
    assert_eq!(outcome.used_labels, vec!["S1"]);

    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 1);
    let has_excerpt = requests[0]
        .messages
        .iter()
        .any(|m| m.content.contains("[S1]") && m.content.contains("Projektquellen"));
    assert!(has_excerpt, "first call should carry the retrieved excerpt");
}

#[tokio::test]
async fn native_tool_call_runs_and_second_call_sees_the_result() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("search_sources".into()),
            arguments_delta: r#"{"query": "Miete"}"#.into(),
        }),
        done(10),
    ]);
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Hier ist die Antwort.".into())),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::General, "Was gilt zur Miete?");
    let (outcome, events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.content, "Hier ist die Antwort.");
    assert_eq!(outcome.tool_runs.len(), 1);
    assert_eq!(outcome.tool_runs[0].status, "ok");

    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ToolStart { tool, .. } if tool == "search_sources")));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ToolResult { tool, .. } if tool == "search_sources")));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::AnswerReset {})));

    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 2);
    let second_has_result = requests[1].messages.iter().any(|m| {
        m.tool_call_id.as_deref() == Some("call-1") && m.name.as_deref() == Some("search_sources")
    });
    assert!(
        second_has_result,
        "second call should carry the tool result"
    );
}

#[tokio::test]
async fn fallback_mode_parses_and_runs_a_tool_block() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Ich suche das nach.\n```tool\n{\"tool\": \"search_sources\", \"arguments\": {\"query\": \"Miete\"}}\n```".into(),
        )),
        done(10),
    ]);
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Fertige Antwort.".into())),
        done(10),
    ]);

    let mut deps = base_deps(&app, &project_id, Mode::General, "Was gilt zur Miete?");
    deps.capabilities = Some(ModelCapabilities {
        streaming: true,
        tool_calling: false,
        json_schema: false,
        context_len: None,
        german_probe_ok: true,
    });
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.content, "Fertige Antwort.");
    assert_eq!(outcome.tool_runs.len(), 1);
    assert_eq!(outcome.tool_runs[0].tool, "search_sources");

    let requests = app.mock.received_stream_requests();
    assert!(requests[0].tools.is_none());
    let has_tool_instructions = requests[0]
        .messages
        .iter()
        .any(|m| m.content.contains("```tool"));
    assert!(has_tool_instructions);
}

#[tokio::test]
async fn invalid_arguments_twice_withdraws_tools_and_still_answers() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    for _ in 0..2 {
        app.mock.push_stream(vec![
            Ok(StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call-x".into()),
                name: Some("search_sources".into()),
                arguments_delta: "{}".into(),
            }),
            done(10),
        ]);
    }
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Antwort ohne Werkzeug.".into())),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::General, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.content, "Antwort ohne Werkzeug.");
    assert_eq!(outcome.tool_runs.len(), 2);
    assert!(outcome.tool_runs.iter().all(|r| r.status == "error"));

    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].tools.is_none());
}

#[tokio::test]
async fn disallowed_tool_is_reported_and_turn_still_completes() {
    let app = build(None).await;
    let project_id = create_project(&app, "learn").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("web_search".into()),
            arguments_delta: r#"{"query": "x"}"#.into(),
        }),
        done(10),
    ]);
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Ok, ohne Websuche.".into())),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::Learn, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.tool_runs.len(), 1);
    assert_eq!(outcome.tool_runs[0].status, "error");
    assert!(outcome.tool_runs[0].content.contains("nicht erlaubt"));
}

#[tokio::test]
async fn disallowed_tool_then_empty_answer_is_retried_without_tools() {
    let app = build(None).await;
    let project_id = create_project(&app, "learn").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("web_search".into()),
            arguments_delta: r#"{"query": "x"}"#.into(),
        }),
        done(10),
    ]);
    // The model answers with nothing after its tool call was rejected.
    app.mock.push_stream(vec![done(10)]);
    // The retry call (no tools offered) finally produces an answer.
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Doch, hier ist die Antwort.".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::Learn, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.content, "Doch, hier ist die Antwort.");

    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].tools.is_none());
    let has_retry_instruction = requests[2]
        .messages
        .iter()
        .any(|m| m.content.contains("Rufe kein Werkzeug auf."));
    assert!(has_retry_instruction);
}

#[tokio::test]
async fn empty_answer_twice_fails_the_turn() {
    let app = build(None).await;
    let project_id = create_project(&app, "learn").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("web_search".into()),
            arguments_delta: r#"{"query": "x"}"#.into(),
        }),
        done(10),
    ]);
    // The model answers with nothing, and the retry is empty too.
    app.mock.push_stream(vec![done(10)]);
    app.mock.push_stream(vec![done(10)]);

    let deps = base_deps(&app, &project_id, Mode::Learn, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(
        outcome.status,
        TurnStatus::Failed("Das Modell hat keine Antwort geliefert.".to_string())
    );
    assert_eq!(outcome.content, "");

    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn step_limit_forces_a_final_call_without_tools() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    for _ in 0..8 {
        app.mock.push_stream(vec![
            Ok(StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call-loop".into()),
                name: Some("search_sources".into()),
                arguments_delta: r#"{"query": "Miete"}"#.into(),
            }),
            done(10),
        ]);
    }
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Letzte Antwort.".into())),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::General, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert_eq!(outcome.content, "Letzte Antwort.");
    let requests = app.mock.received_stream_requests();
    assert_eq!(requests.len(), 9);
    assert!(requests.last().unwrap().tools.is_none());
}

#[tokio::test]
async fn unknown_label_is_removed_and_reported() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Geregelt in [S1, S9]. Weiteres unbelegt [S9].".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::General, "Kündigungsfrist?");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert!(!outcome.content.contains("S9"));
    assert!(outcome.content.contains("[S1]"));
    assert_eq!(outcome.unknown_labels, vec!["S9", "S9"]);
}

#[tokio::test]
async fn legal_mode_appends_footer_exactly_once() {
    let app = build(None).await;
    let project_id = create_project(&app, "legal").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Das ist keine Rechtsberatung konkret, hier die Antwort. Hinweis: Dies ist keine Rechtsberatung.".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::Legal, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    let occurrences = outcome
        .content
        .matches("Hinweis: Dies ist keine Rechtsberatung.")
        .count();
    assert_eq!(occurrences, 1);
}

#[tokio::test]
async fn invoice_mode_appends_its_own_distinct_footer_exactly_once() {
    let app = build(None).await;
    let project_id = create_project(&app, "invoice").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Für die Kleinbetragsrechnung reicht eine vereinfachte Angabe. Hinweis: Dies ist keine Rechts- oder Steuerberatung.".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::Invoice, "Frage");
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    let occurrences = outcome
        .content
        .matches("Hinweis: Dies ist keine Rechts- oder Steuerberatung.")
        .count();
    assert_eq!(occurrences, 1);
}

#[tokio::test]
async fn cancellation_mid_stream_returns_cancelled_with_partial_text() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    app.mock.push_stream_delayed(
        vec![
            Ok(StreamEvent::ContentDelta("Teil ".into())),
            Ok(StreamEvent::ContentDelta("Antwort".into())),
            done(10),
        ],
        Some(Duration::from_millis(200)),
    );

    let cancel = tokio_util::sync::CancellationToken::new();
    let deps = base_deps(&app, &project_id, Mode::General, "Frage");

    let cancel_clone = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        cancel_clone.cancel();
    });

    let (outcome, _events) = run(deps, cancel).await;
    assert_eq!(outcome.status, TurnStatus::Cancelled);
    assert_eq!(outcome.content, "Teil ");
    assert!(outcome.verification.is_none());
}

#[tokio::test]
async fn labels_stay_stable_across_two_turns_of_a_chat() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Erste Antwort [S1].".into())),
        done(10),
    ]);
    let deps1 = base_deps(&app, &project_id, Mode::General, "Kündigungsfrist?");
    let (outcome1, _) = run(deps1, tokio_util::sync::CancellationToken::new()).await;
    assert_eq!(outcome1.used_labels, vec!["S1"]);

    let seeded: Vec<CitationEntry> = outcome1.citations.clone();
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Zweite Antwort [S1].".into())),
        done(10),
    ]);
    let history = vec![
        ChatMessage::new(tekmeris_core::llm::Role::User, "Kündigungsfrist?"),
        ChatMessage::new(
            tekmeris_core::llm::Role::Assistant,
            outcome1.content.clone(),
        ),
    ];
    let mut deps2 = base_deps(&app, &project_id, Mode::General, "Und nochmal?");
    deps2.history = history;
    deps2.seeded_citations = seeded;
    let (outcome2, _) = run(deps2, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome2.used_labels, vec!["S1"]);
    assert_eq!(outcome2.citations.len(), 1);
}

#[tokio::test]
async fn cited_answer_runs_the_model_check_and_fills_the_report() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Kündigungsfristen sind gesetzlich geregelt [S1].".into(),
        )),
        done(10),
    ]);
    app.mock.push_response(ChatResponse {
        content: r#"{"results":[{"n":1,"verdict":"supported","reason":"steht so im Ausschnitt"}]}"#
            .into(),
        ..Default::default()
    });

    let deps = base_deps(
        &app,
        &project_id,
        Mode::General,
        "Was gilt zur Kündigungsfrist?",
    );
    let (outcome, events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    let report = outcome
        .verification
        .expect("expected a verification report");
    assert_eq!(report.method, "model");
    let cited = report
        .sentences
        .iter()
        .find(|s| s.labels.contains(&"S1".to_string()))
        .expect("expected the cited sentence to be checked");
    assert_eq!(cited.verdict, Verdict::Supported);
    assert_eq!(cited.note.as_deref(), Some("steht so im Ausschnitt"));

    let verifying_pos = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Verifying {}))
        .expect("expected a verifying event");
    let verification_pos = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Verification { .. }))
        .expect("expected a verification event");
    assert!(verifying_pos < verification_pos);
}

#[tokio::test]
async fn uncited_factual_sentence_in_research_mode_is_flagged() {
    let app = build(None).await;
    let project_id = create_project(&app, "research").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Die Kündigungsfrist im deutschen Mietrecht beträgt gesetzlich drei volle Monate."
                .into(),
        )),
        done(10),
    ]);

    let deps = base_deps(
        &app,
        &project_id,
        Mode::Research,
        "Was gilt zur Kündigungsfrist?",
    );
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    let report = outcome
        .verification
        .expect("expected a verification report");
    assert_eq!(report.counts.uncited, 1);
    assert!(report
        .sentences
        .iter()
        .any(|s| s.verdict == Verdict::Uncited));
}

#[tokio::test]
async fn plain_chat_in_general_mode_without_sources_has_no_verification() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Hallo, wie kann ich dir heute mit deinem Projekt oder Vorhaben helfen?".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(&app, &project_id, Mode::General, "Hallo");
    let (outcome, events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert!(outcome.verification.is_none());
    assert!(!events.iter().any(|e| matches!(
        e,
        AgentEvent::Verifying {} | AgentEvent::Verification { .. }
    )));
}

#[tokio::test]
async fn provider_error_on_the_check_call_still_completes_the_turn() {
    let app = build_without_embedder(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Der Vermieter muss die Mietsache ordentlich uebergeben [S1].".into(),
        )),
        done(10),
    ]);
    app.mock
        .push_response_error(LlmError::Other("connection dropped".into()));

    let deps = base_deps(
        &app,
        &project_id,
        Mode::General,
        "Was muss der Vermieter beachten?",
    );
    let (outcome, _events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    let report = outcome
        .verification
        .expect("expected a verification report");
    assert_eq!(report.method, "none");
    let cited = report
        .sentences
        .iter()
        .find(|s| s.labels.contains(&"S1".to_string()))
        .expect("expected the cited sentence to be checked");
    assert_eq!(cited.verdict, Verdict::Unchecked);
}

#[tokio::test]
async fn verification_disabled_via_settings_is_skipped() {
    let app = build(None).await;
    let project_id = create_project(&app, "general").await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;
    settings::set(
        &app.state.pool,
        "verification.enabled",
        &serde_json::json!(false),
    )
    .await
    .unwrap();

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Kündigungsfristen sind gesetzlich geregelt [S1].".into(),
        )),
        done(10),
    ]);

    let deps = base_deps(
        &app,
        &project_id,
        Mode::General,
        "Was gilt zur Kündigungsfrist?",
    );
    let (outcome, events) = run(deps, tokio_util::sync::CancellationToken::new()).await;

    assert_eq!(outcome.status, TurnStatus::Completed);
    assert!(outcome.verification.is_none());
    assert!(!events.iter().any(|e| matches!(
        e,
        AgentEvent::Verifying {} | AgentEvent::Verification { .. }
    )));
}
