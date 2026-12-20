mod core_runtime;

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Manager};

/// Port and token the frontend needs to talk to the embedded core. Handed
/// out through the `core_info` command once the core has started.
#[derive(Clone, Serialize)]
pub struct CoreInfo {
    pub port: u16,
    pub token: String,
}

struct CoreState(Mutex<Option<CoreInfo>>);

#[tauri::command]
fn core_info(state: tauri::State<CoreState>) -> Result<CoreInfo, String> {
    state
        .0
        .lock()
        .expect("core state mutex poisoned")
        .clone()
        .ok_or_else(|| "der eingebettete Kern ist noch nicht bereit".to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    tauri::Builder::default()
        .manage(CoreState(Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![core_info])
        .setup(|app| {
            // Bind before the window loads so `core_info` always has an
            // answer by the time the frontend asks for it.
            let handle = app.handle().clone();
            if let Err(err) = tauri::async_runtime::block_on(start_core(&handle)) {
                tracing::error!(error = %err, "failed to start embedded core");
                show_startup_error(&handle, &err.to_string());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Binds a listener, generates a fresh token, builds the core config and
/// spawns `tekmeris_core::serve` on Tauri's async runtime. Stores the
/// resulting port/token pair in managed state for `core_info` to hand out.
async fn start_core(app: &AppHandle) -> anyhow::Result<()> {
    let env_data_dir = std::env::var("TEKMERIS_DATA_DIR").ok();
    let app_data_dir = app.path().app_data_dir()?;
    let data_dir = core_runtime::resolve_data_dir(app_data_dir, env_data_dir);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let bind: std::net::SocketAddr = listener.local_addr()?;
    let port = bind.port();
    let token = core_runtime::generate_token();

    let config = core_runtime::build_core_config(data_dir, bind, token.clone());

    app.state::<CoreState>()
        .0
        .lock()
        .expect("core state mutex poisoned")
        .replace(CoreInfo { port, token });

    tauri::async_runtime::spawn(async move {
        if let Err(err) = tekmeris_core::serve(config, listener).await {
            tracing::error!(error = %err, "embedded core exited with an error");
        }
    });

    Ok(())
}

/// Replaces the main window's content with a plain error page. Used when
/// the embedded core fails to start, so the user sees why instead of a
/// window stuck on a blank page or a frontend that can never reach its
/// backend.
fn show_startup_error(app: &AppHandle, message: &str) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let text = format!("Tekmeris konnte nicht gestartet werden:\n\n{message}");
    let Ok(literal) = serde_json::to_string(&text) else {
        return;
    };
    let script = format!(
        "window.addEventListener('DOMContentLoaded', () => {{ \
            const pre = document.createElement('pre'); \
            pre.style.cssText = 'padding:2rem;font-family:monospace;white-space:pre-wrap'; \
            pre.textContent = {literal}; \
            document.body.replaceChildren(pre); }});"
    );
    let _ = window.eval(&script);
}
