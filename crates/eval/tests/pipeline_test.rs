//! Runs the whole `run` pipeline offline: a `MockProvider` stands in for
//! the real LLM endpoint, there are no local embedding/reranker models,
//! and everything else - state, provider/model/project rows, PDF
//! ingestion, one chat per question through the real router - is the
//! genuine production path. Checks the report's shape, not any
//! particular model's answer quality.

use std::path::PathBuf;
use std::sync::Arc;

use tekmeris_core::llm::mock::MockProvider;
use tekmeris_core::llm::{LlmError, LlmProvider, StreamEvent, Usage};
use tekmeris_eval::runner::{self, EvalConfig};

fn eval_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("eval")
}

fn done() -> Result<StreamEvent, LlmError> {
    Ok(StreamEvent::Done {
        finish_reason: Some("stop".into()),
        usage: Some(Usage {
            prompt_tokens: Some(10),
            completion_tokens: Some(10),
        }),
    })
}

#[tokio::test]
async fn run_pipeline_offline_with_a_mock_provider_produces_a_shaped_report() {
    let eval_dir = eval_dir();
    let pdfs_dir = eval_dir.join("pdfs");
    tekmeris_eval::pdf::generate_all(&eval_dir.join("corpus"), &pdfs_dir)
        .expect("generate the sample PDFs first");

    let mock = Arc::new(MockProvider::new());
    for _ in 0..10 {
        mock.push_stream(vec![
            Ok(StreamEvent::ContentDelta(
                "Laut den Projektquellen gilt das so [S1].".into(),
            )),
            done(),
        ]);
    }

    let data_dir = tempfile::tempdir().expect("create temp data dir");
    let config = EvalConfig {
        base_url: "http://mock.invalid".into(),
        model: "mock-model".into(),
        api_key: None,
        fast_model: None,
        data_dir: Some(data_dir.path().to_path_buf()),
        mode: "research".into(),
        min_pass: 8,
        json_report: None,
        no_local_models: true,
        corpus_pdfs_dir: pdfs_dir,
        questions_path: eval_dir.join("questions.json"),
    };

    let report = runner::run_with_provider_override(config, mock.clone() as Arc<dyn LlmProvider>)
        .await
        .expect("the pipeline should run end to end without a real LLM or local models");

    assert_eq!(report.total, 10);
    assert_eq!(report.results.len(), 10);
    for result in &report.results {
        assert!(
            result.error.is_none(),
            "{}: unexpected error: {:?}",
            result.id,
            result.error
        );
        assert!(!result.answer.is_empty(), "{}: empty answer", result.id);
    }

    // One model call per question; the up-front `search_sources` tool
    // call that `research` mode makes does not go through the provider.
    let requests = mock.received_stream_requests();
    assert_eq!(requests.len(), 10, "exactly one model call per question");
}
