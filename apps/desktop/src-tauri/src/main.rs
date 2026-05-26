use harness_ui_server::{spawn, UiServerConfig, UiServerHandle};
use std::sync::Mutex;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

struct DesktopServer {
    _server: Mutex<UiServerHandle>,
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|error| format!("failed to resolve local app data directory: {error}"))?;
            std::fs::create_dir_all(&data_dir).map_err(|error| {
                format!(
                    "failed to create local app data directory {}: {error}",
                    data_dir.display()
                )
            })?;

            let server = tauri::async_runtime::block_on(spawn(UiServerConfig {
                settings_db_path: data_dir.join("harness.sqlite3"),
            }))
            .map_err(|error| format!("failed to start local UI server: {error:#}"))?;

            let window_url = url::Url::parse(server.base_url())
                .map_err(|error| format!("failed to parse local UI URL: {error}"))?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(window_url))
                .title("Community AI Harness")
                .inner_size(1040.0, 760.0)
                .min_inner_size(760.0, 560.0)
                .build()
                .map_err(|error| format!("failed to open desktop window: {error}"))?;

            app.manage(DesktopServer {
                _server: Mutex::new(server),
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Community AI Harness");
}
