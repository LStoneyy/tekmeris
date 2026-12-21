//! Fetches the files `fastembed`/`hf-hub` need for a model and places them
//! straight into the on-disk cache layout `hf_hub::Cache` reads back
//! without ever touching the network itself.
//!
//! `hf_hub::CacheRepo::get` (what `fastembed` calls to resolve a file)
//! only ever looks at two things on disk: `refs/<revision>` for the
//! commit hash, and `snapshots/<commit hash>/<file>` for the file itself.
//! If both are already there it returns straight away, no request made.
//! Doing our own fetch instead of letting the library pull the files
//! itself means the Hugging Face credential, if one happens to sit in the
//! user's home directory, never gets read into a request here: this
//! client never looks at `HF_TOKEN` or any token file and never sets an
//! `Authorization` header.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::llm::http_client;

/// `hf_hub` only ever uses this as a directory name under `snapshots/`
/// and as the content of `refs/main`; it never has to be a real commit
/// hash, so a fixed value is fine since we keep a single snapshot per
/// repo.
const REVISION: &str = "local";

/// Default cap: refuses to finish a download past this size. Every file
/// these models need today is well under it, so hitting the cap means
/// something is wrong (wrong URL, or a redirect that landed on an error
/// page).
const DEFAULT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Where to fetch files from and how strict to be about redirects.
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    /// e.g. `https://huggingface.co`, no trailing slash.
    pub endpoint: String,
    /// Only meant for tests pointed at a local mock server: allows a
    /// redirect to stay on `http` as long as it stays on loopback. Real
    /// downloads only ever follow `https` redirects, matching the hub's
    /// own redirects to its CDN.
    pub allow_insecure_redirects_for_tests: bool,
    /// A single file past this size aborts the download. Tests lower
    /// this to exercise the cap without actually moving gigabytes.
    pub max_file_bytes: u64,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            endpoint: "https://huggingface.co".to_string(),
            allow_insecure_redirects_for_tests: false,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

/// Makes sure every file in `files` is present for `repo_id` inside the
/// hub cache layout rooted at `hub_dir`. A file already there is left
/// alone (no request at all); a `.part` left over from an earlier,
/// interrupted run is discarded and the file is fetched again from
/// scratch.
pub async fn ensure_model_cached(
    hub_dir: &Path,
    repo_id: &str,
    files: &[String],
    options: &DownloadOptions,
) -> anyhow::Result<()> {
    let client = build_client(options.allow_insecure_redirects_for_tests)?;
    let repo_dir = hub_dir.join(repo_folder_name(repo_id));
    let snapshot_dir = repo_dir.join("snapshots").join(REVISION);
    tokio::fs::create_dir_all(&snapshot_dir)
        .await
        .map_err(|e| anyhow::anyhow!("creating model cache dir {snapshot_dir:?}: {e}"))?;
    write_ref(&repo_dir).await?;

    for file in files {
        ensure_file(
            &client,
            &options.endpoint,
            repo_id,
            file,
            &snapshot_dir,
            options.max_file_bytes,
        )
        .await?;
    }
    Ok(())
}

/// The folder name `hf_hub::Repo::folder_name` computes for a model repo,
/// so the files land exactly where the library looks for them.
fn repo_folder_name(repo_id: &str) -> String {
    format!("models--{repo_id}").replace('/', "--")
}

async fn write_ref(repo_dir: &Path) -> anyhow::Result<()> {
    let refs_dir = repo_dir.join("refs");
    tokio::fs::create_dir_all(&refs_dir)
        .await
        .map_err(|e| anyhow::anyhow!("creating {refs_dir:?}: {e}"))?;
    // `main`, not `REVISION`: this is the branch name hf-hub looks under,
    // and its content is the commit hash, which for us is `REVISION`.
    tokio::fs::write(refs_dir.join("main"), REVISION)
        .await
        .map_err(|e| anyhow::anyhow!("writing {refs_dir:?}/main: {e}"))?;
    Ok(())
}

async fn ensure_file(
    client: &reqwest::Client,
    endpoint: &str,
    repo_id: &str,
    file: &str,
    snapshot_dir: &Path,
    max_file_bytes: u64,
) -> anyhow::Result<()> {
    let dest = snapshot_dir.join(file);
    if dest.exists() {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| anyhow::anyhow!("creating {parent:?}: {e}"))?;
    }

    let part_path = PathBuf::from(format!("{}.part", dest.display()));
    let _ = tokio::fs::remove_file(&part_path).await;

    let url = format!("{endpoint}/{repo_id}/resolve/main/{file}");
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("fetching {url}: {e}"))?;

    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("fetching {url}: server returned {status}");
    }
    if let Some(len) = response.content_length() {
        if len > max_file_bytes {
            anyhow::bail!(
                "fetching {url}: reported size {len} exceeds the {max_file_bytes} byte cap"
            );
        }
    }

    let result = download_body(response, &part_path, max_file_bytes).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
        result?;
    }

    tokio::fs::rename(&part_path, &dest)
        .await
        .map_err(|e| anyhow::anyhow!("renaming {part_path:?} to {dest:?}: {e}"))?;
    Ok(())
}

async fn download_body(
    response: reqwest::Response,
    part_path: &Path,
    max_file_bytes: u64,
) -> anyhow::Result<()> {
    let mut out = tokio::fs::File::create(part_path)
        .await
        .map_err(|e| anyhow::anyhow!("creating {part_path:?}: {e}"))?;
    let mut stream = response.bytes_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow::anyhow!("reading download: {e}"))?;
        total += chunk.len() as u64;
        if total > max_file_bytes {
            anyhow::bail!("download exceeded the {max_file_bytes} byte cap");
        }
        out.write_all(&chunk)
            .await
            .map_err(|e| anyhow::anyhow!("writing {part_path:?}: {e}"))?;
    }
    out.flush()
        .await
        .map_err(|e| anyhow::anyhow!("writing {part_path:?}: {e}"))?;
    Ok(())
}

fn build_client(allow_insecure_redirects_for_tests: bool) -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(IDLE_READ_TIMEOUT)
        .user_agent(http_client::user_agent())
        .redirect(redirect_policy(allow_insecure_redirects_for_tests))
        .build()
        .map_err(|e| anyhow::anyhow!("building model download client: {e}"))
}

/// The hub resolves `.../resolve/main/<file>` with a redirect to its CDN;
/// this only ever allows following that redirect onto another `https`
/// host, so a compromised or misconfigured endpoint can't turn the
/// download into a plaintext request.
fn redirect_policy(allow_insecure_redirects_for_tests: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        let url = attempt.url();
        let loopback = matches!(
            url.host_str(),
            Some("127.0.0.1") | Some("localhost") | Some("::1")
        );
        let ok = url.scheme() == "https"
            || (allow_insecure_redirects_for_tests && url.scheme() == "http" && loopback);
        if ok {
            attempt.follow()
        } else {
            attempt.error("refusing a redirect to a non-https host")
        }
    })
}

/// Serialises the tests in this module and in `fastembed`'s that mutate
/// `HF_HOME`/`HF_TOKEN`/`HF_ENDPOINT`: those are process-global, so two
/// such tests running on different threads at once could each see the
/// other's value.
#[cfg(test)]
pub(crate) static ENV_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn repo_folder_name_matches_hf_hub() {
        assert_eq!(
            repo_folder_name("intfloat/multilingual-e5-small"),
            "models--intfloat--multilingual-e5-small"
        );
    }

    #[tokio::test]
    async fn downloads_land_in_the_hf_hub_cache_layout() {
        let server = MockServer::start().await;
        let files = [
            "onnx/model.onnx",
            "onnx/model.onnx_data",
            "tokenizer.json",
            "config.json",
            "special_tokens_map.json",
            "tokenizer_config.json",
        ];
        for file in files {
            Mock::given(method("GET"))
                .and(path(format!(
                    "/intfloat/multilingual-e5-small/resolve/main/{file}"
                )))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(file.as_bytes().to_vec()))
                .mount(&server)
                .await;
        }

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        let file_list: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        ensure_model_cached(
            &hub_dir,
            "intfloat/multilingual-e5-small",
            &file_list,
            &options,
        )
        .await
        .unwrap();

        let repo_dir = hub_dir.join("models--intfloat--multilingual-e5-small");
        assert_eq!(
            std::fs::read_to_string(repo_dir.join("refs").join("main")).unwrap(),
            "local"
        );

        // The library resolves files purely from disk; confirm it finds
        // every one of them without any network call of its own.
        let cache = hf_hub::Cache::new(hub_dir);
        let repo = cache.model("intfloat/multilingual-e5-small".to_string());
        for file in files {
            let expected = repo_dir.join("snapshots").join("local").join(file);
            assert_eq!(std::fs::read(&expected).unwrap(), file.as_bytes());
            assert!(!PathBuf::from(format!("{}.part", expected.display())).exists());
            assert_eq!(repo.get(file), Some(expected));
        }
    }

    // The guard only serialises tests that change the process environment.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn never_sends_an_authorization_header_even_with_a_fake_token_present() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/org/model/resolve/main/config.json"))
            .respond_with(move |req: &wiremock::Request| {
                if req.headers.contains_key("authorization") {
                    ResponseTemplate::new(500)
                } else {
                    ResponseTemplate::new(200).set_body_bytes(b"{}".to_vec())
                }
            })
            .mount(&server)
            .await;

        let _guard = ENV_TEST_LOCK.lock().unwrap();

        // A fake credential file and a fake `HF_TOKEN`, as if a real one
        // were sitting in the user's home directory - the request must
        // still carry no `Authorization` header.
        let fake_home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(fake_home.path().join("hub")).unwrap();
        std::fs::write(fake_home.path().join("token"), "fake-token-for-test-only").unwrap();
        // SAFETY: test-only, not run in parallel with anything else that
        // reads HF_TOKEN/HF_HOME.
        unsafe {
            std::env::set_var("HF_TOKEN", "fake-token-for-test-only");
            std::env::set_var("HF_HOME", fake_home.path());
        }

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        let result = ensure_model_cached(
            &hub_dir,
            "org/model",
            &["config.json".to_string()],
            &options,
        )
        .await;

        // SAFETY: see above.
        unsafe {
            std::env::remove_var("HF_TOKEN");
            std::env::remove_var("HF_HOME");
        }

        result.unwrap();
    }

    #[tokio::test]
    async fn sends_the_app_user_agent() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/org/model/resolve/main/config.json"))
            .respond_with(move |req: &wiremock::Request| {
                let ua = req
                    .headers
                    .get("user-agent")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if ua.starts_with("tekmeris/") {
                    ResponseTemplate::new(200).set_body_bytes(b"{}".to_vec())
                } else {
                    ResponseTemplate::new(500)
                }
            })
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        ensure_model_cached(
            &hub_dir,
            "org/model",
            &["config.json".to_string()],
            &options,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn skips_a_file_that_is_already_cached() {
        let server = MockServer::start().await;
        // No mock registered for this path at all: a second request
        // would make wiremock fail the test with "no matching stub".
        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let snapshot_dir = hub_dir
            .join("models--org--model")
            .join("snapshots")
            .join("local");
        std::fs::create_dir_all(&snapshot_dir).unwrap();
        std::fs::write(snapshot_dir.join("config.json"), b"already here").unwrap();

        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        ensure_model_cached(
            &hub_dir,
            "org/model",
            &["config.json".to_string()],
            &options,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read(snapshot_dir.join("config.json")).unwrap(),
            b"already here"
        );
    }

    #[tokio::test]
    async fn a_404_leaves_no_partial_file_behind() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/org/model/resolve/main/missing.onnx"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        let result = ensure_model_cached(
            &hub_dir,
            "org/model",
            &["missing.onnx".to_string()],
            &options,
        )
        .await;
        assert!(result.is_err());

        let snapshot_dir = hub_dir
            .join("models--org--model")
            .join("snapshots")
            .join("local");
        assert!(!snapshot_dir.join("missing.onnx").exists());
        assert!(!snapshot_dir.join("missing.onnx.part").exists());
    }

    #[tokio::test]
    async fn a_file_over_the_size_cap_is_refused_and_leaves_no_partial_file() {
        let server = MockServer::start().await;
        // A tiny cap, and a body that reports its real (over-the-cap)
        // size up front, so the cap is checked against the honest
        // `Content-Length` before any byte of the body is read.
        Mock::given(method("GET"))
            .and(path("/org/model/resolve/main/huge.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 64]))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            max_file_bytes: 8,
        };
        let result =
            ensure_model_cached(&hub_dir, "org/model", &["huge.bin".to_string()], &options).await;
        assert!(result.is_err());

        let snapshot_dir = hub_dir
            .join("models--org--model")
            .join("snapshots")
            .join("local");
        assert!(!snapshot_dir.join("huge.bin").exists());
        assert!(!snapshot_dir.join("huge.bin.part").exists());
    }

    #[tokio::test]
    async fn refuses_a_redirect_to_a_non_https_host() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/org/model/resolve/main/model.onnx"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "http://example-cdn.test/file"),
            )
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let hub_dir = tmp.path().join("hub");
        // Redirects to loopback are allowed for tests, but this redirect
        // target is a different, non-loopback host, so it must still be
        // refused.
        let options = DownloadOptions {
            endpoint: server.uri(),
            allow_insecure_redirects_for_tests: true,
            ..Default::default()
        };
        let result =
            ensure_model_cached(&hub_dir, "org/model", &["model.onnx".to_string()], &options).await;
        assert!(result.is_err());
    }
}
