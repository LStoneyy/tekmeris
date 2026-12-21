//! Unpaywall OA PDF lookup. Unpaywall requires a contact email on every
//! request, so this is only ever called when `literature.contact_email`
//! is configured; callers that have no email just skip this step and
//! rely on whatever `oa_pdf_url` the search providers already found.

use serde::Deserialize;

use super::providers::{LitError, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT};

pub const DEFAULT_UNPAYWALL_BASE: &str = "https://api.unpaywall.org";

#[derive(Debug, Deserialize, Default)]
struct UnpaywallResponse {
    #[serde(default, rename = "best_oa_location")]
    best_oa_location: Option<UnpaywallLocation>,
}

#[derive(Debug, Deserialize, Default)]
struct UnpaywallLocation {
    #[serde(default)]
    url_for_pdf: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

fn map_reqwest_error(err: reqwest::Error) -> LitError {
    if err.is_timeout() {
        LitError::Timeout
    } else {
        LitError::Network(err.to_string())
    }
}

/// Looks up `doi` (already normalised) in Unpaywall and returns the best
/// open-access PDF URL it knows about, if any. `email` must be non-empty
/// (checked by the caller via `literature.contact_email`); this function
/// still guards against an empty string being passed by mistake.
pub async fn lookup(
    http: &reqwest::Client,
    base_url: &str,
    doi: &str,
    email: &str,
) -> Result<Option<String>, LitError> {
    if email.trim().is_empty() {
        return Ok(None);
    }
    let base = base_url.trim_end_matches('/');
    let resp = http
        .get(format!("{base}/v2/{doi}"))
        .query(&[("email", email)])
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(map_reqwest_error)?;

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(LitError::RateLimited);
    }
    if !status.is_success() {
        return Err(LitError::Upstream(format!("status {status}")));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_RESPONSE_BYTES {
            return Err(LitError::TooLarge);
        }
    }
    let bytes = resp.bytes().await.map_err(map_reqwest_error)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(LitError::TooLarge);
    }
    let parsed: UnpaywallResponse =
        serde_json::from_slice(&bytes).map_err(|e| LitError::Parse(e.to_string()))?;
    Ok(parsed
        .best_oa_location
        .and_then(|loc| loc.url_for_pdf.or(loc.url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_for_pdf_from_best_oa_location() {
        let json = r#"{"best_oa_location": {"url_for_pdf": "https://example.org/a.pdf", "url": "https://example.org/a"}}"#;
        let parsed: UnpaywallResponse = serde_json::from_str(json).unwrap();
        assert_eq!(
            parsed.best_oa_location.unwrap().url_for_pdf.as_deref(),
            Some("https://example.org/a.pdf")
        );
    }

    #[tokio::test]
    async fn empty_email_skips_the_request_entirely() {
        let http = reqwest::Client::new();
        let result = lookup(&http, "http://127.0.0.1:1", "10.1/x", "").await;
        assert_eq!(result.unwrap(), None);
    }
}
