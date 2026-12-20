use anyhow::{Context, Result, ensure};
pub use stashfinder_windows::portable::show_error;
use stashfinder_windows::{
    ipc,
    portable::{ClientKind, Layout, confirm_index_backend, is_elevated},
    session::ManagedSession,
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    utils::config::{AppDirectoriesOverride, AppDirectoryOverrides, Config},
};

static PORTABLE: OnceLock<Option<Layout>> = OnceLock::new();
static INSTALLED: OnceLock<bool> = OnceLock::new();
static WINDOWS_SERVICE: OnceLock<bool> = OnceLock::new();
static BACKEND_DEFERRED: AtomicBool = AtomicBool::new(false);
static PROFILE: OnceLock<(PathBuf, Option<String>)> = OnceLock::new();

pub fn preferences_path(config: &Path) -> Result<PathBuf> {
    match PROFILE.get() {
        Some((root, seed)) => crate::preferences::initialize_profile(config, root, seed.as_deref()),
        None => Ok(config.join("preferences.json")),
    }
}

fn load_profile() -> Result<()> {
    let reply = tauri::async_runtime::block_on(request(stashfinder_core::Action::LibraryInfo))
        .context("无法读取当前目录库。如需恢复或回退，请使用 --library-restore 或 --library-rollback 启动")?;
    let stashfinder_core::Response::LibraryInfo { path, preferences } = reply else {
        anyhow::bail!("后台未返回目录库位置，请检查版本");
    };
    ensure!(
        PROFILE.set((path, preferences)).is_ok(),
        "目录库位置已初始化"
    );
    Ok(())
}
pub fn pipe() -> &'static str {
    PORTABLE
        .get()
        .and_then(Option::as_ref)
        .map(|layout| layout.pipe.as_str())
        .unwrap_or_else(|| {
            if installed() {
                stashfinder_windows::scm::INSTALLED_PIPE
            } else {
                ipc::DEFAULT_PIPE
            }
        })
}
fn installed() -> bool {
    INSTALLED.get().copied().unwrap_or(false)
}
fn windows_service() -> bool {
    WINDOWS_SERVICE.get().copied().unwrap_or(false)
}

pub fn deferred() -> bool {
    BACKEND_DEFERRED.load(Ordering::Relaxed)
}

fn ensure_backend_requested() -> Result<()> {
    ensure!(
        !BACKEND_DEFERRED.load(Ordering::Relaxed),
        "本次未启动索引后台。可在概览中启动。"
    );
    Ok(())
}

pub async fn status() -> Result<stashfinder_core::Status> {
    ensure_backend_requested()?;
    if windows_service() {
        stashfinder_windows::scm::installed_status()
            .await
            .map_err(connection_error)
    } else {
        ipc::status(pipe()).await.map_err(connection_error)
    }
}

pub async fn snapshot() -> Result<stashfinder_core::assets::Snapshot> {
    ensure_backend_requested()?;
    if windows_service() {
        status().await?;
    }
    ipc::snapshot(pipe()).await.map_err(connection_error)
}

pub async fn request(action: stashfinder_core::Action) -> Result<stashfinder_core::Response> {
    ensure_backend_requested()?;
    if windows_service() {
        status().await?;
    }
    ipc::request(pipe(), action).await.map_err(connection_error)
}

fn connection_error(error: anyhow::Error) -> anyhow::Error {
    if error
        .downcast_ref::<tokio::time::error::Elapsed>()
        .is_none()
    {
        return error;
    }
    if windows_service() {
        error.context("Windows 后台服务已报告运行，但索引连接尚未就绪，请在设置中重试")
    } else if installed() {
        error.context("桌面管理的索引后台未响应，请退出并重新打开 StashFinder")
    } else if active() {
        error.context("便携后台未响应，请退出并重新启动 StashFinder")
    } else {
        error.context("未连接开发后台。请在仓库根目录运行 pnpm dev，或打开已安装版或完整便携包")
    }
}
pub fn active() -> bool {
    PORTABLE.get().is_some_and(Option::is_some)
}
pub fn configure(config: &mut Config, layout: Option<&Layout>) {
    if let Some(layout) = layout {
        // WebView2 uses Tauri's app-local default. WindowConfig::data_directory
        // resolves relative paths against OS local data, bypassing this override.
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                config: Some(layout.config.clone()),
                data: Some(layout.local.clone()),
                local_data: Some(layout.local.clone()),
                cache: Some(layout.local.join("cache")),
                log: Some(layout.local.join("logs")),
            }));
    }
}

pub struct Session {
    _backend: Option<ManagedSession>,
    _lock: Option<File>,
}
impl Session {
    pub fn resume(&mut self) -> Result<bool> {
        ensure!(deferred(), "索引后台已启动");
        let Some(backend) = ManagedSession::start(
            &std::env::current_exe()?,
            PORTABLE.get().and_then(Option::as_ref),
            || Ok(true),
        )?
        else {
            return Ok(false);
        };
        BACKEND_DEFERRED.store(false, Ordering::Relaxed);
        if let Err(error) = load_profile() {
            BACKEND_DEFERRED.store(true, Ordering::Relaxed);
            return Err(error);
        }
        self._backend = Some(backend);
        Ok(true)
    }
    fn defer(lock: Option<File>) -> Self {
        BACKEND_DEFERRED.store(true, Ordering::Relaxed);
        Self {
            _backend: None,
            _lock: lock,
        }
    }
}

pub fn start(config: &mut Config) -> Result<Option<Session>> {
    let executable = std::env::current_exe()?;
    let layout = Layout::discover(&executable)?;
    let installed =
        layout.is_none() && stashfinder_windows::storage::is_installed_program(&executable)?;
    ensure!(INSTALLED.set(installed).is_ok(), "运行模式已初始化");
    let windows_service = installed && stashfinder_windows::scm::registered()?;
    ensure!(
        WINDOWS_SERVICE.set(windows_service).is_ok(),
        "运行模式已初始化"
    );
    configure(config, layout.as_ref());
    ensure!(PORTABLE.set(layout.clone()).is_ok(), "运行模式已初始化");
    if layout.is_none() && (!installed || windows_service) {
        if windows_service {
            load_profile()?;
        }
        return Ok(None);
    }
    ensure!(
        !is_elevated(),
        "请以普通权限双击 StashFinder。程序会单独为索引后台申请管理员权限。"
    );
    let lock = layout.as_ref().map(Layout::lock).transpose()?;
    let session = ManagedSession::start(&executable, layout.as_ref(), || {
        confirm_index_backend(ClientKind::Desktop)
    })
    .context(
        "索引后台启动失败。如需恢复或回退，请使用 --library-restore 或 --library-rollback 启动",
    )?;
    if session.is_some() {
        load_profile()?;
    }
    Ok(Some(match session {
        Some(backend) => Session {
            _backend: Some(backend),
            _lock: lock,
        },
        None => Session::defer(lock),
    }))
}

pub fn setup(app: &tauri::AppHandle) -> Result<()> {
    if windows_service() {
        tauri::async_runtime::spawn(async {
            if let Err(error) = status().await {
                eprintln!("installed backend startup: {error:#}");
            }
        });
    }
    if !active() {
        return Ok(());
    }
    let show = MenuItem::with_id(app, "portable-show", "显示 StashFinder", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "portable-exit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &exit])?;
    TrayIconBuilder::with_id("portable")
        .icon(app.default_window_icon().context("应用图标缺失")?.clone())
        .tooltip("StashFinder 便携版")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id.as_ref() == "portable-exit" {
                app_exit(app.clone());
            } else if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) && let Some(window) = tray.app_handle().get_webview_window("main")
            {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        })
        .build(app)?;
    Ok(())
}

#[tauri::command]
pub fn app_exit(app: tauri::AppHandle) {
    if app.state::<crate::search_export::SearchExport>().cancel() {
        return;
    }
    if crate::file_operations::prevent_close(&app.state::<crate::file_operations::Operations>()) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    } else {
        app.exit(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferring_the_backend_preserves_the_portable_lock_and_explains_its_absence() {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("StashFinder.exe");
        std::fs::write(&executable, b"test").unwrap();
        std::fs::write(root.path().join("portable.json"), br#"{"version":1}"#).unwrap();
        let layout = Layout::discover(&executable).unwrap().unwrap();

        let session = Session::defer(Some(layout.lock().unwrap()));
        assert!(layout.lock().is_err());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let status_error = runtime.block_on(status()).unwrap_err();
        let snapshot_error = runtime.block_on(snapshot()).unwrap_err();
        let request_error = runtime
            .block_on(request(stashfinder_core::Action::Refresh))
            .unwrap_err();
        assert!(status_error.to_string().contains("本次未启动索引后台"));
        assert_eq!(snapshot_error.to_string(), status_error.to_string());
        assert_eq!(request_error.to_string(), status_error.to_string());

        drop(session);
        assert!(layout.lock().is_ok());
    }

    #[test]
    fn portable_overrides_every_tauri_directory_and_webview_storage() {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("StashFinder.exe");
        std::fs::write(&executable, b"test").unwrap();
        std::fs::write(root.path().join("portable.json"), br#"{"version":1}"#).unwrap();
        let layout = stashfinder_windows::portable::Layout::discover(&executable)
            .unwrap()
            .unwrap();
        let mut config = tauri::utils::config::Config::default();
        config.app.windows.push(Default::default());
        configure(&mut config, Some(&layout));
        let value = serde_json::to_value(&config).unwrap();
        let overrides = &value["app"]["appDirectoriesOverride"];
        for key in ["config", "data", "localData", "cache", "log"] {
            let path = std::path::Path::new(overrides[key].as_str().unwrap());
            assert!(
                path.starts_with(&layout.root),
                "{key} escaped the portable directory"
            );
        }
        assert!(config.app.windows[0].data_directory.is_none());
        assert_eq!(
            overrides["localData"].as_str(),
            Some(layout.local.to_string_lossy().as_ref())
        );
    }
    #[test]
    fn normal_distribution_keeps_tauri_directory_defaults() {
        let mut config = tauri::utils::config::Config::default();
        let before = serde_json::to_value(&config).unwrap();
        configure(&mut config, None);
        assert_eq!(serde_json::to_value(&config).unwrap(), before);
    }
}
