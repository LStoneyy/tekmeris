//! Recipes: fixed multi-step workflows run as a state machine, where the
//! model only ever makes small, schema-bound decisions rather than
//! driving the whole turn itself the way the agent loop does. A recipe
//! run reuses the chat's own event stream (see
//! [`crate::harness::agent::AgentEvent`]) and, at the end, produces the
//! same [`crate::harness::agent::TurnOutcome`] shape a normal turn does,
//! so persistence, the SSE mapping and the stored message format are all
//! shared rather than duplicated.

pub mod invoice_items_research;
pub mod literature_review;
pub mod slides_from_outline;
pub mod thesis_scaffold;

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use crate::harness::agent::TurnOutcome;
use crate::harness::json_repair::extract_json;
use crate::llm::probe::ModelCapabilities;
use crate::llm::{ChatMessage, ChatRequest, LlmProvider, Role};

#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
    #[error("Anfrage an das Sprachmodell fehlgeschlagen: {0}")]
    Llm(String),
    #[error("Die Antwort des Sprachmodells passte nicht zum erwarteten Format: {0}")]
    InvalidResponse(String),
    #[error("Datenbankfehler: {0}")]
    Db(#[from] crate::db::DbError),
}

/// Model's chat endpoint itself failed (connection refused, timeout, 5xx)
/// rather than just answering with something that didn't parse. Shared
/// across recipes so every "model unreachable" failure reads the same.
pub(crate) const MODEL_UNREACHABLE: &str = "Das Modell ist nicht erreichbar.";

/// A recipe's result: the same [`TurnOutcome`] shape a normal turn
/// produces, plus the `(asset_id, version)` pairs of any document asset
/// versions the recipe created, so the route can link them to the
/// persisted assistant message once it exists.
pub struct RecipeOutcome {
    pub turn: TurnOutcome,
    pub created_assets: Vec<(String, i64)>,
}

impl From<TurnOutcome> for RecipeOutcome {
    fn from(turn: TurnOutcome) -> Self {
        Self {
            turn,
            created_assets: Vec::new(),
        }
    }
}

/// Polls `asset_id`/`version` until it leaves `rendering` (LaTeX and
/// `.pptx` versions both render in the background and start out that
/// way), sleeping `interval` between checks, up to `deadline` in total.
/// Returns `None` only if `cancel` fires mid-poll; a deadline hit
/// returns whatever the last poll saw (normally still `rendering`).
/// Shared by `thesis_scaffold` and `slides_from_outline`, the two
/// recipes that set a document asset and then wait for it.
pub(crate) async fn wait_for_asset_version(
    state: &crate::state::AppState,
    asset_id: &str,
    version: i64,
    interval: std::time::Duration,
    deadline: std::time::Duration,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<crate::db::assets::AssetVersionRecord> {
    let deadline_at = tokio::time::Instant::now() + deadline;
    loop {
        let current = crate::db::assets::get_version(&state.pool, asset_id, version)
            .await
            .ok();
        match &current {
            Some(v) if v.status != "rendering" => return current,
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline_at {
            return current;
        }
        tokio::select! {
            _ = cancel.cancelled() => return None,
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

/// How many times [`decide`] asks the model for a schema-matching JSON
/// decision in total: the first try plus two retries that feed the
/// previous (invalid) reply and the validation problem back.
const MAX_DECIDE_ATTEMPTS: usize = 3;

/// One model call that must come back as JSON matching `schema`. The
/// schema binds the reply where the model supports that and is shown in
/// the prompt in any case; validation on our side is "did `T` deserialize
/// from it", not full JSON Schema validation. Retries up to twice,
/// showing the model its own invalid reply and asking again, before
/// giving up.
pub async fn decide<T: DeserializeOwned>(
    provider: &Arc<dyn LlmProvider>,
    model: &str,
    capabilities: Option<&ModelCapabilities>,
    system: &str,
    user: &str,
    schema: &Value,
) -> Result<T, RecipeError> {
    // A model that supports it is bound to the schema itself: left to a
    // plain "answer in JSON", models invent their own structure and key
    // names. Every model additionally sees the schema in the prompt.
    let mut response_format = if capabilities.map(|c| c.json_schema).unwrap_or(false) {
        Some(serde_json::json!({
            "type": "json_schema",
            "json_schema": { "name": "decision", "strict": true, "schema": schema }
        }))
    } else {
        None
    };

    let system = format!(
        "{system}\n\nAntworte ausschließlich mit einem JSON-Objekt, das genau diesem Schema \
         entspricht (dieselben Schlüssel, keine weiteren): {schema}"
    );
    let mut messages = vec![
        ChatMessage::new(Role::System, system),
        ChatMessage::new(Role::User, user),
    ];
    let mut last_reply = String::new();

    for attempt in 0..MAX_DECIDE_ATTEMPTS {
        let request = ChatRequest {
            model: model.to_string(),
            messages: messages.clone(),
            response_format: response_format.clone(),
            temperature: Some(0.2),
            ..Default::default()
        };
        let response = match provider.chat(request).await {
            Ok(response) => response,
            // A strict `response_format` is occasionally what makes a
            // provider reject the request outright (an unsupported
            // schema shape, a model that lies about supporting it,
            // etc.). The schema is already spelled out in the system
            // prompt, so on the very first attempt it's worth one retry
            // without it before giving up on the whole call.
            Err(_) if attempt == 0 && response_format.is_some() => {
                response_format = None;
                let fallback_request = ChatRequest {
                    model: model.to_string(),
                    messages: messages.clone(),
                    response_format: None,
                    temperature: Some(0.2),
                    ..Default::default()
                };
                provider
                    .chat(fallback_request)
                    .await
                    .map_err(|e| RecipeError::Llm(e.to_string()))?
            }
            Err(e) => return Err(RecipeError::Llm(e.to_string())),
        };
        tracing::debug!(attempt, reply = %response.content, "recipe decision reply");

        if let Some(value) =
            extract_json(&response.content).and_then(|v| serde_json::from_value::<T>(v).ok())
        {
            return Ok(value);
        }

        last_reply = response.content.clone();
        if attempt + 1 < MAX_DECIDE_ATTEMPTS {
            messages.push(ChatMessage::new(Role::Assistant, response.content));
            messages.push(ChatMessage::new(
                Role::User,
                format!(
                    "Das war kein gültiges JSON passend zu diesem Schema: {schema}. \
                     Antworte jetzt ausschließlich mit dem geforderten JSON, ohne weiteren Text und ohne Code-Block."
                ),
            ));
        }
    }
    Err(RecipeError::InvalidResponse(last_reply))
}

/// For a field that isn't wrapped in `Option<T>` but is still optional in
/// a strict `json_schema` answer (so the schema marks it `required` and
/// nullable instead of just omitting it): maps an explicit JSON `null` to
/// `T::default()`, the same outcome a missing key already gets via
/// `#[serde(default)]`. Used as `deserialize_with` alongside
/// `#[serde(default)]` on such fields.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Walks a `json_schema` recursively and asserts the two rules strict
/// mode needs: every object schema sets `"additionalProperties": false`,
/// and lists every one of its `"properties"` keys in `"required"` (a
/// property that is merely optional for the Rust side is still required
/// to be *present*, just nullable - see [`null_as_default`]).
#[cfg(test)]
pub(crate) fn assert_strict_json_schema(schema: &Value) {
    if let Some(map) = schema.as_object() {
        if map.contains_key("properties")
            || map.get("type") == Some(&Value::String("object".into()))
        {
            assert_eq!(
                map.get("additionalProperties"),
                Some(&Value::Bool(false)),
                "object schema must set additionalProperties: false: {schema}"
            );
            let properties = map
                .get("properties")
                .and_then(|p| p.as_object())
                .cloned()
                .unwrap_or_default();
            let required: Vec<&str> = map
                .get("required")
                .and_then(|r| r.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            for key in properties.keys() {
                assert!(
                    required.contains(&key.as_str()),
                    "property {key:?} must be listed in required: {schema}"
                );
            }
        }
        for value in map.values() {
            assert_strict_json_schema(value);
        }
    } else if let Some(items) = schema.as_array() {
        for item in items {
            assert_strict_json_schema(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::mock::MockProvider;
    use crate::llm::ChatResponse;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Decision {
        queries: Vec<String>,
    }

    fn schema() -> Value {
        json!({ "type": "object", "properties": { "queries": { "type": "array" } } })
    }

    #[tokio::test]
    async fn returns_the_decision_when_the_first_reply_is_valid_json() {
        let provider_impl = MockProvider::new();
        provider_impl.push_response(ChatResponse {
            content: r#"{"queries": ["a", "b"]}"#.to_string(),
            ..Default::default()
        });
        let provider: Arc<dyn LlmProvider> = Arc::new(provider_impl);

        let decision: Decision = decide(&provider, "m", None, "sys", "user", &schema())
            .await
            .unwrap();
        assert_eq!(decision.queries, vec!["a", "b"]);
    }

    #[tokio::test]
    async fn repairs_on_retry_after_an_invalid_first_reply() {
        let provider_impl = MockProvider::new();
        provider_impl.push_response(ChatResponse {
            content: "das ist kein JSON".to_string(),
            ..Default::default()
        });
        provider_impl.push_response(ChatResponse {
            content: r#"{"queries": ["repariert"]}"#.to_string(),
            ..Default::default()
        });
        let provider: Arc<dyn LlmProvider> = Arc::new(provider_impl);

        let decision: Decision = decide(&provider, "m", None, "sys", "user", &schema())
            .await
            .unwrap();
        assert_eq!(decision.queries, vec!["repariert"]);
    }

    #[tokio::test]
    async fn retries_once_without_response_format_after_a_first_attempt_provider_error() {
        let provider_impl = Arc::new(MockProvider::new());
        provider_impl.push_response_error(crate::llm::LlmError::Api {
            status: 400,
            message: "unsupported response_format".into(),
        });
        provider_impl.push_response(ChatResponse {
            content: r#"{"queries": ["fallback"]}"#.to_string(),
            ..Default::default()
        });
        let provider: Arc<dyn LlmProvider> = provider_impl.clone();
        let capabilities = ModelCapabilities {
            json_schema: true,
            ..Default::default()
        };

        let decision: Decision = decide(
            &provider,
            "m",
            Some(&capabilities),
            "sys",
            "user",
            &schema(),
        )
        .await
        .unwrap();
        assert_eq!(decision.queries, vec!["fallback"]);

        let sent = provider_impl.received_chat_requests();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].response_format.is_some());
        assert!(sent[1].response_format.is_none());
    }

    #[tokio::test]
    async fn gives_up_with_llm_error_when_the_fallback_also_fails() {
        let provider_impl = MockProvider::new();
        provider_impl.push_response_error(crate::llm::LlmError::Api {
            status: 400,
            message: "unsupported response_format".into(),
        });
        provider_impl.push_response_error(crate::llm::LlmError::Http("connection reset".into()));
        let provider: Arc<dyn LlmProvider> = Arc::new(provider_impl);
        let capabilities = ModelCapabilities {
            json_schema: true,
            ..Default::default()
        };

        let result: Result<Decision, RecipeError> = decide(
            &provider,
            "m",
            Some(&capabilities),
            "sys",
            "user",
            &schema(),
        )
        .await;
        assert!(matches!(result, Err(RecipeError::Llm(_))));
    }

    #[tokio::test]
    async fn gives_up_after_exhausting_every_retry() {
        let provider_impl = Arc::new(MockProvider::new());
        for _ in 0..3 {
            provider_impl.push_response(ChatResponse {
                content: "immer noch kein JSON".to_string(),
                ..Default::default()
            });
        }
        let provider: Arc<dyn LlmProvider> = provider_impl.clone();

        let result: Result<Decision, RecipeError> =
            decide(&provider, "m", None, "sys", "user", &schema()).await;
        assert!(matches!(result, Err(RecipeError::InvalidResponse(_))));
        // One initial try plus two retries, no more.
        assert_eq!(provider_impl.received_chat_requests().len(), 3);
    }
}
