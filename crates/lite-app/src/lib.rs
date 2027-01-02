// LANSyncBox Lite 托盘应用与 Tauri 命令
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use lite_core::config::{
    Config, ConfigPaths, MirrorDirection, PeerConfig, SyncItemConfig, SyncMode,
};
use lite_core::discovery;
use lite_core::identity::DeviceIdentity;
use lite_core::logging::Logger;
use lite_core::pairing_service::{self, PairedConnection, PairingDraft, PairingServer};
use lite_core::protocol::{DISCOVERY_PORT, PAIRING_PORT};
use lite_core::sync_service::{SyncScheduler, SyncServer, SyncState, SyncStatusStore};
use lite_core::update::{self, UpdateInfo};
use lite_core::{app_version_serial, APP_DISPLAY_NAME, APP_VERSION};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

struct PairingRuntime {
    server: PairingServer,
    saved_ids: HashSet<String>,
}

struct PendingConnection {
    /// 配对服务地址（host + 配对端口），用于按需恢复连接。
    addr: SocketAddr,
    peer: PeerConfig,
    token: String,
    /// 首次浏览目录/创建同步项时才建立长连接。
    conn: Option<PairedConnection>,
}

struct AppState {
    paths: ConfigPaths,
    config: Mutex<Config>,
    identity: DeviceIdentity,
    logger: Logger,
    pairing: Mutex<Option<PairingRuntime>>,
    pending: Mutex<Option<PendingConnection>>,
    sync_status: SyncStatusStore,
    // 仅用于持有后台服务生命周期，避免被提前 drop
    _sync_server: Mutex<Option<SyncServer>>,
    sync_scheduler: Mutex<Option<SyncScheduler>>,
    update_info: Mutex<Option<UpdateInfo>>,
    update_downloaded: Mutex<Option<PathBuf>>,
    update_cancel: Mutex<Option<Arc<AtomicBool>>>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateCheckView {
    available: bool,
    version: String,
    current_version: String,
    changelog: Vec<String>,
    size: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgressView {
    phase: String,
    done: u64,
    total: u64,
    percent: Option<u32>,
}

#[derive(Debug, Serialize)]
struct SyncItemView {
    id: String,
    peer_id: String,
    peer_name: String,
    local_path: String,
    remote_path: String,
    mode: String,
    direction: Option<String>,
    enabled: bool,
    status: String,
    status_code: String,
    status_message: String,
    speed_bps: u64,
}

#[derive(Debug, Serialize)]
struct Dashboard {
    version: String,
    device_id: String,
    device_name: String,
    fingerprint: String,
    local_ip: String,
    listen_port: u16,
    autostart: bool,
    notifications: bool,
    language: String,
    sync_enabled: bool,
    first_run: bool,
    sync_items: Vec<SyncItemView>,
}

#[derive(Debug, Serialize)]
struct ConnectionModeInfo {
    code: String,
    tcp_port: u16,
    discovery_port: u16,
    device_id: String,
    device_name: String,
    fingerprint: String,
}

#[derive(Debug, Clone, Serialize)]
struct PairingDraftView {
    initiator_name: String,
    local_path: String,
    mode: String,
    direction: Option<String>,
    remote_path: Option<String>,
}

fn draft_view(draft: &PairingDraft) -> PairingDraftView {
    PairingDraftView {
        initiator_name: draft.initiator_name.clone(),
        local_path: draft.local_path.clone(),
        mode: draft.mode.as_str().to_string(),
        direction: draft.direction.map(|d| d.as_str().to_string()),
        remote_path: draft.remote_path.clone(),
    }
}

#[derive(Debug, Serialize)]
struct ConnectionModeStatus {
    active: bool,
    code: String,
    created_count: usize,
    paired_peer_name: Option<String>,
    draft: Option<PairingDraftView>,
}

#[derive(Debug, Serialize)]
struct DiscoveredPeerView {
    device_id: String,
    name: String,
    host: String,
    port: u16,
    fingerprint: String,
}

#[derive(Debug, Serialize)]
struct PeerView {
    device_id: String,
    name: String,
    fingerprint: String,
}

#[derive(Debug, Serialize)]
struct RemoteListingView {
    path: String,
    parent: Option<String>,
    dirs: Vec<String>,
    files: Vec<String>,
}

fn lock_err<T>(_: T) -> String {
    "内部状态锁失败".into()
}

fn build_dashboard(state: &AppState) -> Result<Dashboard, String> {
    let config = state.config.lock().map_err(lock_err)?;
    let sync_items = config
        .sync_items
        .iter()
        .filter(|item| !item.deleted)
        .map(|item| {
            let item_status = state.sync_status.get(&item.id);
            let speed_bps = if config.sync_enabled
                && item.enabled
                && item_status.state == SyncState::Syncing
            {
                item_status.speed_bps
            } else {
                0
            };
            let (status, status_code, status_message) = if !config.sync_enabled {
                ("已关闭".to_string(), "closed".to_string(), String::new())
            } else if !item.enabled {
                ("已停用".to_string(), "disabled".to_string(), String::new())
            } else {
                let (label, code) = match item_status.state {
                    SyncState::Disconnected => ("未连接", "disconnected"),
                    SyncState::Syncing => ("同步中", "syncing"),
                    SyncState::Synced => ("已同步", "synced"),
                    SyncState::Error => ("同步异常", "error"),
                };
                (label.to_string(), code.to_string(), item_status.message)
            };
            SyncItemView {
                id: item.id.clone(),
                peer_id: item.peer_id.clone(),
                peer_name: config
                    .peer(&item.peer_id)
                    .map(|peer| peer.name.clone())
                    .unwrap_or_default(),
                local_path: item.local_path.display().to_string(),
                remote_path: item.remote_path.clone(),
                mode: match item.mode {
                    SyncMode::TwoWay => "two_way".into(),
                    SyncMode::Mirror => "mirror".into(),
                },
                direction: item.direction.map(|direction| match direction {
                    MirrorDirection::LocalToRemote => "local_to_remote".into(),
                    MirrorDirection::RemoteToLocal => "remote_to_local".into(),
                }),
                enabled: item.enabled,
                status,
                status_code,
                status_message,
                speed_bps,
            }
        })
        .collect();
    Ok(Dashboard {
        version: app_version_serial(),
        device_id: config.device_id.clone(),
        device_name: config.device_name.clone(),
        fingerprint: state.identity.fingerprint().to_string(),
        local_ip: discovery::local_ipv4(),
        listen_port: config.listen_port,
        autostart: config.autostart,
        notifications: config.notifications,
        language: config.language.clone(),
        sync_enabled: config.sync_enabled,
        first_run: config.first_run,
        sync_items,
    })
}

#[tauri::command]
fn dashboard(state: State<'_, AppState>) -> Result<Dashboard, String> {
    // 同步服务/调度器可能已在对端请求下修改了磁盘配置（例如双端删除同步项），这里以磁盘为准刷新内存
    if let Ok(fresh) = Config::load_or_create(&state.paths.config_file) {
        if let Ok(mut config) = state.config.lock() {
            *config = fresh;
        }
    }
    build_dashboard(&state)
}

#[tauri::command]
fn hide_flyout(window: tauri::WebviewWindow) {
    let _ = window.hide();
}

fn open_folder(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn open_config_dir(state: State<'_, AppState>) -> Result<(), String> {
    open_folder(&state.paths.root)
}

#[tauri::command]
fn open_logs_dir(state: State<'_, AppState>) -> Result<(), String> {
    open_folder(&state.paths.root.join("logs"))
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("不支持的链接".into());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url.as_str()])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn check_update(state: State<'_, AppState>) -> Result<UpdateCheckView, String> {
    let info = tauri::async_runtime::spawn_blocking(|| {
        update::fetch_manifest(update::UPDATE_URL, Duration::from_secs(8))
    })
    .await
    .map_err(|err| format!("检查更新失败: {err}"))?
    .map_err(|err| err.to_string())?;
    let available = update::is_newer(&info.version, APP_VERSION);
    let current_version = app_version_serial();
    if available {
        state
            .logger
            .info("update", format!("发现新版本 {}", info.version));
        *state.update_info.lock().map_err(lock_err)? = Some(info.clone());
        *state.update_downloaded.lock().map_err(lock_err)? = None;
    } else {
        state.logger.info("update", "检查更新：当前已是最新版本");
        *state.update_info.lock().map_err(lock_err)? = None;
        *state.update_downloaded.lock().map_err(lock_err)? = None;
    }
    Ok(UpdateCheckView {
        available,
        version: info.version,
        current_version,
        changelog: info.changelog,
        size: info.size,
    })
}

#[tauri::command]
async fn download_update(
    app: AppHandle,
    state: State<'_, AppState>,
    language: String,
) -> Result<(), String> {
    let info = state
        .update_info
        .lock()
        .map_err(lock_err)?
        .clone()
        .ok_or_else(|| "请先检查更新".to_string())?;
    let updates_dir = state.paths.updates_dir();
    let cancel = Arc::new(AtomicBool::new(false));
    *state.update_cancel.lock().map_err(lock_err)? = Some(cancel.clone());
    let language = if language == "en-US" { "en-US" } else { "zh-CN" }.to_string();
    let progress_handle = app.clone();
    let verify_handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        update::download_package(
            &updates_dir,
            &info,
            &language,
            &cancel,
            |done, total| {
                let percent = if total > 0 {
                    Some(((done.min(total) * 100 / total) as u32).min(100))
                } else {
                    None
                };
                let _ = progress_handle.emit(
                    "update-progress",
                    UpdateProgressView {
                        phase: "downloading".into(),
                        done,
                        total,
                        percent,
                    },
                );
            },
            || {
                let _ = verify_handle.emit(
                    "update-progress",
                    UpdateProgressView {
                        phase: "verifying".into(),
                        done: 0,
                        total: 0,
                        percent: Some(100),
                    },
                );
            },
        )
    })
    .await
    .map_err(|err| format!("更新任务异常: {err}"))?;
    *state.update_cancel.lock().map_err(lock_err)? = None;
    let path = result.map_err(|err| err.to_string())?;
    state
        .logger
        .info("update", format!("更新包下载并校验完成: {}", path.display()));
    *state.update_downloaded.lock().map_err(lock_err)? = Some(path);
    Ok(())
}

#[tauri::command]
fn cancel_update(state: State<'_, AppState>) -> Result<(), String> {
    if let Some(cancel) = state.update_cancel.lock().map_err(lock_err)?.as_ref() {
        cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[tauri::command]
fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path = state
            .update_downloaded
            .lock()
            .map_err(lock_err)?
            .clone()
            .ok_or_else(|| "尚未下载更新包".to_string())?;
        if !path.is_file() {
            return Err("更新包不存在，请重新下载".into());
        }
        // 与完整版一致：主程序退出后由 cmd 延迟静默运行 Inno 安装包；
        // 安装器会先结束旧进程并卸载旧版，安装完成后由 [Run] 拉起新版。
        let command = format!(
            "ping -n 3 127.0.0.1 >nul & start \"\" \"{}\" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-",
            path.display()
        );
        std::process::Command::new("cmd")
            .args(["/C", command.as_str()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("启动更新安装程序失败: {err}"))?;
        state
            .logger
            .info("update", format!("已启动更新安装程序: {}", path.display()));
        let handle = app.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            handle.exit(0);
        });
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, state);
        Err("当前平台请前往官网下载更新".into())
    }
}

#[tauri::command]
fn set_sync_item_enabled(
    state: State<'_, AppState>,
    item_id: String,
    enabled: bool,
) -> Result<Dashboard, String> {
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        let item = config
            .sync_items
            .iter_mut()
            .find(|item| item.id == item_id)
            .ok_or_else(|| "同步项不存在".to_string())?;
        item.enabled = enabled;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    if !enabled {
        state
            .sync_status
            .set(&item_id, SyncState::Disconnected, "已停用");
    }
    state.logger.info(
        "ui",
        format!("同步项 {item_id} {}", if enabled { "启用" } else { "停用" }),
    );
    if let Some(scheduler) = state.sync_scheduler.lock().map_err(lock_err)?.as_ref() {
        scheduler.trigger();
    }
    build_dashboard(&state)
}

#[tauri::command]
fn remove_sync_item(state: State<'_, AppState>, item_id: String) -> Result<Dashboard, String> {
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        let Some(item) = config.sync_items.iter_mut().find(|item| item.id == item_id) else {
            return Err("同步项不存在".into());
        };
        // 保留墓碑，由调度器通知目标端删除；目标端离线时会在其上线后继续重试
        item.deleted = true;
        item.enabled = false;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    let db = state.paths.state_db(&item_id);
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_file(db.with_file_name(format!("{item_id}.db-wal")));
    let _ = std::fs::remove_file(db.with_file_name(format!("{item_id}.db-shm")));
    state.sync_status.remove(&item_id);
    state
        .logger
        .info("ui", format!("删除同步项 {item_id}，等待同步到目标端"));
    if let Some(scheduler) = state.sync_scheduler.lock().map_err(lock_err)?.as_ref() {
        scheduler.trigger();
    }
    build_dashboard(&state)
}

#[tauri::command]
fn set_autostart(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<Dashboard, String> {
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        config.autostart = enabled;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    if enabled {
        app.autolaunch()
            .enable()
            .map_err(|err| format!("开启开机自启失败: {err}"))?;
    } else {
        app.autolaunch()
            .disable()
            .map_err(|err| format!("关闭开机自启失败: {err}"))?;
    }
    state.logger.info(
        "ui",
        format!("开机自启 {}", if enabled { "开启" } else { "关闭" }),
    );
    build_dashboard(&state)
}

#[tauri::command]
fn set_notifications(state: State<'_, AppState>, enabled: bool) -> Result<Dashboard, String> {
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        config.notifications = enabled;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    state.logger.info(
        "ui",
        format!("系统通知 {}", if enabled { "开启" } else { "关闭" }),
    );
    build_dashboard(&state)
}

#[tauri::command]
fn set_language(state: State<'_, AppState>, language: String) -> Result<Dashboard, String> {
    let language = match language.as_str() {
        "zh-CN" | "en-US" => language,
        _ => return Err("不支持的语言".into()),
    };
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        config.language = language.clone();
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    state.logger.info("ui", format!("切换语言为 {language}"));
    build_dashboard(&state)
}

#[tauri::command]
fn complete_first_run(state: State<'_, AppState>) -> Result<Dashboard, String> {
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        if config.first_run {
            config.first_run = false;
            config
                .save(&state.paths.config_file)
                .map_err(|err| format!("保存配置失败: {err}"))?;
            state.logger.info("ui", "首次运行配置向导已完成");
        }
    }
    build_dashboard(&state)
}

#[tauri::command]
fn set_sync_enabled(state: State<'_, AppState>, enabled: bool) -> Result<Dashboard, String> {
    let item_ids: Vec<String> = {
        let mut config = state.config.lock().map_err(lock_err)?;
        config.sync_enabled = enabled;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
        config
            .sync_items
            .iter()
            .filter(|item| !item.deleted)
            .map(|item| item.id.clone())
            .collect()
    };
    // 切换后清空旧的展示状态，开启时由调度器重新计算
    for item_id in item_ids {
        state.sync_status.set(&item_id, SyncState::Disconnected, "");
    }
    state.logger.info(
        "ui",
        format!("同步开关 {}", if enabled { "开启" } else { "关闭" }),
    );
    if let Some(scheduler) = state.sync_scheduler.lock().map_err(lock_err)?.as_ref() {
        scheduler.trigger();
    }
    build_dashboard(&state)
}

#[tauri::command]
async fn pick_folder() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .pick_folder()
            .map(|path| path.display().to_string())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
fn start_connection_mode(state: State<'_, AppState>) -> Result<ConnectionModeInfo, String> {
    let config = state.config.lock().map_err(lock_err)?.clone();
    // 上一轮目标端已确认但加入端尚未领取结果时，先留出短暂时间让加入端完成写入
    {
        let pairing = state.pairing.lock().map_err(lock_err)?;
        let waiting = pairing
            .as_ref()
            .map(|runtime| {
                runtime.server.has_pending_completion() && !runtime.server.is_finished()
            })
            .unwrap_or(false);
        drop(pairing);
        if waiting {
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(100));
                let guard = state.pairing.lock().map_err(lock_err)?;
                let done = guard
                    .as_ref()
                    .map(|runtime| {
                        runtime.server.is_finished() || !runtime.server.has_pending_completion()
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }
    }
    let mut pairing = state.pairing.lock().map_err(lock_err)?;
    // 清理已完成或已交付结果的残留配对运行时
    let stale = pairing
        .as_ref()
        .map(|runtime| runtime.server.is_finished() || runtime.server.has_pending_completion())
        .unwrap_or(false);
    if stale {
        if let Some(mut old) = pairing.take() {
            old.server.stop();
        }
    }
    if let Some(runtime) = pairing.as_ref() {
        return Ok(ConnectionModeInfo {
            code: runtime.server.code().to_string(),
            tcp_port: runtime.server.tcp_port(),
            discovery_port: runtime.server.discovery_port(),
            device_id: config.device_id,
            device_name: config.device_name,
            fingerprint: state.identity.fingerprint().to_string(),
        });
    }
    let server = PairingServer::start(
        &state.identity,
        &config,
        PAIRING_PORT,
        DISCOVERY_PORT,
        Duration::from_secs(300),
    )
    .map_err(|err| format!("创建连接失败: {err}"))?;
    let info = ConnectionModeInfo {
        code: server.code().to_string(),
        tcp_port: server.tcp_port(),
        discovery_port: server.discovery_port(),
        device_id: config.device_id,
        device_name: config.device_name,
        fingerprint: state.identity.fingerprint().to_string(),
    };
    state
        .logger
        .info("pairing", format!("创建连接已开启，校验码 {}", info.code));
    *pairing = Some(PairingRuntime {
        server,
        saved_ids: HashSet::new(),
    });
    Ok(info)
}

fn merge_pairing_results(
    state: &AppState,
    items: Vec<SyncItemConfig>,
    peer: Option<PeerConfig>,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(lock_err)?;
    let mut changed = false;
    if let Some(peer) = peer {
        if config.peer(&peer.device_id) != Some(&peer) {
            config.upsert_peer(peer);
            changed = true;
        }
    }
    for item in items {
        config
            .upsert_sync_item(item)
            .map_err(|err| err.to_string())?;
        changed = true;
    }
    if changed {
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    drop(config);
    if changed {
        if let Some(scheduler) = state.sync_scheduler.lock().map_err(lock_err)?.as_ref() {
            scheduler.trigger();
        }
    }
    Ok(())
}

#[tauri::command]
fn connection_mode_status(state: State<'_, AppState>) -> Result<ConnectionModeStatus, String> {
    let (new_items, peer, code, created_count, paired_peer_name, draft) = {
        let mut pairing = state.pairing.lock().map_err(lock_err)?;
        if pairing
            .as_ref()
            .map(|runtime| runtime.server.is_finished())
            .unwrap_or(false)
        {
            if let Some(mut runtime) = pairing.take() {
                runtime.server.stop();
                let items = runtime.server.created_items();
                let peer = runtime.server.paired_peer();
                drop(pairing);
                merge_pairing_results(&state, items, peer)?;
            }
            return Ok(ConnectionModeStatus {
                active: false,
                code: String::new(),
                created_count: 0,
                paired_peer_name: None,
                draft: None,
            });
        }
        let Some(runtime) = pairing.as_mut() else {
            return Ok(ConnectionModeStatus {
                active: false,
                code: String::new(),
                created_count: 0,
                paired_peer_name: None,
                draft: None,
            });
        };
        let all_items = runtime.server.created_items();
        let mut new_items = Vec::new();
        for item in all_items {
            if runtime.saved_ids.insert(item.id.clone()) {
                new_items.push(item);
            }
        }
        let peer = runtime.server.paired_peer();
        let paired_peer_name = peer.as_ref().map(|peer| peer.name.clone());
        let draft = runtime.server.draft().map(|draft| draft_view(&draft));
        (
            new_items,
            peer,
            runtime.server.code().to_string(),
            runtime.saved_ids.len(),
            paired_peer_name,
            draft,
        )
    };
    if !new_items.is_empty() || peer.is_some() {
        merge_pairing_results(&state, new_items, peer)?;
    }
    Ok(ConnectionModeStatus {
        active: true,
        code,
        created_count,
        paired_peer_name,
        draft,
    })
}

#[tauri::command]
fn stop_connection_mode(state: State<'_, AppState>) -> Result<(), String> {
    let runtime = state.pairing.lock().map_err(lock_err)?.take();
    if let Some(mut runtime) = runtime {
        let items = runtime.server.created_items();
        let peer = runtime.server.paired_peer();
        runtime.server.stop();
        merge_pairing_results(&state, items, peer)?;
        state.logger.info("pairing", "创建连接已关闭");
    }
    Ok(())
}

#[tauri::command]
fn select_pairing_remote_path(
    state: State<'_, AppState>,
    path: String,
) -> Result<PairingDraftView, String> {
    let pairing = state.pairing.lock().map_err(lock_err)?;
    let runtime = pairing
        .as_ref()
        .ok_or_else(|| "创建连接已关闭".to_string())?;
    let draft = runtime
        .server
        .set_remote_path(&path)
        .map_err(|err| err.to_string())?;
    Ok(draft_view(&draft))
}

#[tauri::command]
fn clear_pairing_remote_path(state: State<'_, AppState>) -> Result<(), String> {
    if let Some(runtime) = state.pairing.lock().map_err(lock_err)?.as_ref() {
        runtime.server.clear_remote_path();
    }
    Ok(())
}

#[tauri::command]
fn clear_pairing_draft(state: State<'_, AppState>) -> Result<(), String> {
    if let Some(runtime) = state.pairing.lock().map_err(lock_err)?.as_ref() {
        runtime.server.clear_draft();
    }
    Ok(())
}

#[tauri::command]
fn confirm_pairing_from_target(state: State<'_, AppState>) -> Result<Dashboard, String> {
    let (item, peer) = {
        let pairing = state.pairing.lock().map_err(lock_err)?;
        let runtime = pairing
            .as_ref()
            .ok_or_else(|| "创建连接已关闭".to_string())?;
        let item = runtime
            .server
            .confirm_from_target()
            .map_err(|err| err.to_string())?;
        (item, runtime.server.paired_peer())
    };
    let item_id = item.id.clone();
    merge_pairing_results(&state, vec![item], peer)?;
    state
        .logger
        .info("pairing", format!("目标端已确认同步项 {item_id}"));
    build_dashboard(&state)
}

#[tauri::command]
fn discover_peers(state: State<'_, AppState>) -> Result<Vec<DiscoveredPeerView>, String> {
    let config = state.config.lock().map_err(lock_err)?.clone();
    let peers =
        pairing_service::discover_peers(&config, DISCOVERY_PORT, Duration::from_millis(1400))
            .map_err(|err| format!("搜索设备失败: {err}"))?;
    state.logger.info(
        "discovery",
        format!("发现 {} 个已创建连接的设备", peers.len()),
    );
    Ok(peers
        .into_iter()
        .map(|peer| DiscoveredPeerView {
            device_id: peer.packet.device_id,
            name: peer.packet.name,
            host: peer.addr.ip().to_string(),
            port: peer.addr.port(),
            fingerprint: peer.packet.fingerprint,
        })
        .collect())
}

#[tauri::command]
fn connect_peer(
    state: State<'_, AppState>,
    device_id: String,
    host: String,
    port: u16,
    fingerprint: String,
    code: String,
) -> Result<PeerView, String> {
    let config = state.config.lock().map_err(lock_err)?.clone();
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|_| "目标端地址无效".to_string())?;
    let conn = PairedConnection::connect(
        addr,
        &fingerprint,
        &code,
        &config,
        &state.identity,
        Duration::from_secs(5),
    )
    .map_err(|err| err.to_string())?;
    if !device_id.is_empty() && conn.peer().device_id != device_id {
        return Err("目标端设备身份与发现结果不一致".into());
    }
    let peer = conn.peer().clone();
    let token = conn
        .resume_token()
        .map(str::to_string)
        .ok_or_else(|| "目标端未返回配对会话令牌".to_string())?;
    let view = PeerView {
        device_id: peer.device_id.clone(),
        name: peer.name.clone(),
        fingerprint: peer.fingerprint.clone(),
    };
    // 校验码验证完成后先释放连接，后续浏览目录/创建同步项时用会话令牌按需重连
    drop(conn);
    *state.pending.lock().map_err(lock_err)? = Some(PendingConnection {
        addr,
        peer,
        token,
        conn: None,
    });
    Ok(view)
}

fn with_pending_connection<T>(
    state: &AppState,
    error_prefix: &str,
    action: impl Fn(&mut PairedConnection) -> lite_core::Result<T>,
) -> Result<T, String> {
    let config = state.config.lock().map_err(lock_err)?.clone();
    let identity = state.identity.clone();
    let mut guard = state.pending.lock().map_err(lock_err)?;
    let Some(pending) = guard.as_mut() else {
        return Err("尚未连接目标端".into());
    };
    for attempt in 0..2 {
        if pending.conn.is_none() {
            let conn = PairedConnection::resume(
                pending.addr,
                &pending.peer.fingerprint,
                &pending.peer.device_id,
                &pending.token,
                &config,
                &identity,
                Duration::from_secs(5),
            )
            .map_err(|err| format!("{error_prefix}: 连接目标端失败: {err}"))?;
            pending.conn = Some(conn);
        }
        let result = action(pending.conn.as_mut().expect("连接已建立"));
        match result {
            Ok(value) => return Ok(value),
            Err(err) => {
                pending.conn = None;
                if attempt == 1 {
                    return Err(format!("{error_prefix}: {err}"));
                }
            }
        }
    }
    unreachable!("连接重试循环必然返回")
}

#[tauri::command]
fn cancel_pending(state: State<'_, AppState>) -> Result<(), String> {
    let pending = state.pending.lock().map_err(lock_err)?.take();
    if let Some(mut pending) = pending {
        let config = state.config.lock().map_err(lock_err)?.clone();
        let identity = state.identity.clone();
        // 后台通知目标端结束本次配对并返回主界面，避免关闭向导时阻塞界面
        let _ = thread::Builder::new()
            .name("lsb-lite-pair-cancel".into())
            .spawn(move || {
                if pending.conn.is_none() {
                    if let Ok(conn) = PairedConnection::resume(
                        pending.addr,
                        &pending.peer.fingerprint,
                        &pending.peer.device_id,
                        &pending.token,
                        &config,
                        &identity,
                        Duration::from_secs(3),
                    ) {
                        pending.conn = Some(conn);
                    }
                }
                if let Some(conn) = pending.conn.as_mut() {
                    let _ = conn.cancel_pairing();
                }
            });
    }
    Ok(())
}

#[tauri::command]
fn browse_remote(state: State<'_, AppState>, path: String) -> Result<RemoteListingView, String> {
    let listing = with_pending_connection(&state, "读取目标端目录失败", |conn| {
        conn.list_dirs(&path)
    })?;
    Ok(RemoteListingView {
        path: listing.path,
        parent: listing.parent,
        dirs: listing.dirs,
        files: listing.files,
    })
}

#[tauri::command]
fn create_sync_item(
    state: State<'_, AppState>,
    local_path: String,
    remote_path: String,
    mode: String,
    direction: Option<String>,
) -> Result<Dashboard, String> {
    let mode = SyncMode::parse(&mode).map_err(|err| err.to_string())?;
    let direction = match mode {
        SyncMode::TwoWay => None,
        SyncMode::Mirror => Some(
            MirrorDirection::parse(
                direction
                    .as_deref()
                    .ok_or_else(|| "镜像模式需要选择同步方向".to_string())?,
            )
            .map_err(|err| err.to_string())?,
        ),
    };
    if !PathBuf::from(&local_path).is_dir() {
        return Err("本地目录不存在或不是文件夹".into());
    }
    if remote_path.trim().is_empty() {
        return Err("尚未选择目标端目录".into());
    }

    let peer_id = {
        let guard = state.pending.lock().map_err(lock_err)?;
        let Some(pending) = guard.as_ref() else {
            return Err("尚未连接目标端".into());
        };
        pending.peer.device_id.clone()
    };
    let item = SyncItemConfig {
        id: uuid::Uuid::new_v4().to_string(),
        peer_id,
        local_path: PathBuf::from(&local_path),
        remote_path: remote_path.clone(),
        mode,
        direction,
        enabled: true,
        deleted: false,
    };
    item.validate().map_err(|err| err.to_string())?;
    with_pending_connection(&state, "写入目标端配置失败", |conn| {
        conn.create_sync_item(&item)
    })?;
    let peer = state
        .pending
        .lock()
        .map_err(lock_err)?
        .take()
        .map(|pending| pending.peer)
        .ok_or_else(|| "连接已关闭".to_string())?;
    let item_id = item.id.clone();
    {
        let mut config = state.config.lock().map_err(lock_err)?;
        config.upsert_peer(peer);
        config
            .upsert_sync_item(item)
            .map_err(|err| err.to_string())?;
        config
            .save(&state.paths.config_file)
            .map_err(|err| format!("保存配置失败: {err}"))?;
    }
    state
        .logger
        .info("pairing", format!("已创建同步项 {item_id}"));
    if let Some(scheduler) = state.sync_scheduler.lock().map_err(lock_err)?.as_ref() {
        scheduler.trigger();
    }
    build_dashboard(&state)
}

#[derive(Debug, Serialize)]
struct PairingProgressView {
    draft_active: bool,
    remote_path: Option<String>,
    dashboard: Option<Dashboard>,
}

#[tauri::command]
fn prepare_sync_item(
    state: State<'_, AppState>,
    local_path: String,
    mode: String,
    direction: Option<String>,
) -> Result<(), String> {
    let mode = SyncMode::parse(&mode).map_err(|err| err.to_string())?;
    let direction = match mode {
        SyncMode::TwoWay => None,
        SyncMode::Mirror => Some(
            MirrorDirection::parse(
                direction
                    .as_deref()
                    .ok_or_else(|| "镜像模式需要选择同步方向".to_string())?,
            )
            .map_err(|err| err.to_string())?,
        ),
    };
    if !PathBuf::from(&local_path).is_dir() {
        return Err("本地目录不存在或不是文件夹".into());
    }
    with_pending_connection(&state, "通知目标端选择目录失败", |conn| {
        conn.prepare_sync_item(
            &local_path,
            mode.as_str(),
            direction.map(|value| value.as_str()),
        )
    })
}

#[tauri::command]
fn pairing_progress(state: State<'_, AppState>) -> Result<PairingProgressView, String> {
    let status = with_pending_connection(&state, "等待目标端选择目录失败", |conn| {
        conn.pairing_status()
    })?;
    if let Some(item) = status.completed_item {
        let peer = state
            .pending
            .lock()
            .map_err(lock_err)?
            .as_ref()
            .map(|pending| pending.peer.clone());
        let item_id = item.id.clone();
        merge_pairing_results(&state, vec![item], peer)?;
        state.pending.lock().map_err(lock_err)?.take();
        state
            .logger
            .info("pairing", format!("目标端已确认，已保存同步项 {item_id}"));
        return Ok(PairingProgressView {
            draft_active: true,
            remote_path: status.remote_path,
            dashboard: Some(build_dashboard(&state)?),
        });
    }
    Ok(PairingProgressView {
        draft_active: status.draft_active,
        remote_path: status.remote_path,
        dashboard: None,
    })
}

#[tauri::command]
fn reset_pairing_draft(state: State<'_, AppState>) -> Result<(), String> {
    // 尽力通知目标端清空草稿；连接断开时忽略错误，本端仍可正常返回
    let _ = with_pending_connection(&state, "取消选择目录失败", |conn| conn.reset_pairing());
    Ok(())
}

fn ensure_flyout_window(app: &AppHandle, show: bool) -> Option<tauri::WebviewWindow> {
    if let Some(window) = app.get_webview_window("flyout") {
        if show {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        return Some(window);
    }
    // 启动时预先创建隐藏窗口，让 WebView 提前完成加载；首次点击托盘时直接显示，避免白屏闪烁。
    let result = WebviewWindowBuilder::new(app, "flyout", WebviewUrl::App("index.html".into()))
        .title("LANSyncBox Lite")
        .inner_size(360.0, 560.0)
        .min_inner_size(340.0, 460.0)
        .resizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .center()
        .background_color(Color(20, 20, 22, 255))
        .visible(show)
        .build();
    match result {
        Ok(window) => {
            if show {
                let _ = window.set_focus();
            }
            Some(window)
        }
        Err(err) => {
            if let Some(state) = app.try_state::<AppState>() {
                state.logger.error("app", format!("创建浮窗失败: {err}"));
            }
            None
        }
    }
}

#[cfg(windows)]
const WINDOWS_APP_ID: &str = "com.lisselde.lansyncboxlite";

/// 清理本应用在 Windows 通知中心里的历史记录，避免同步状态通知长期留存。
#[cfg(windows)]
fn clear_windows_notification_history(logger: &Logger) {
    use windows::core::HSTRING;
    use windows::UI::Notifications::ToastNotificationManager;
    // 未打包桌面应用没有包标识，Clear() 会返回 0x80070490；必须按 AUMID 调用 ClearWithId
    let app_id = HSTRING::from(WINDOWS_APP_ID);
    match ToastNotificationManager::History().and_then(|history| history.ClearWithId(&app_id)) {
        Ok(()) => logger.info("notify", "已清理 Windows 通知历史"),
        Err(err) => logger.warn("notify", format!("清理 Windows 通知历史失败: {err}")),
    }
}

/// 为便携版/未安装场景注册 Windows 通知应用标识，确保通知显示应用名称和图标。
#[cfg(windows)]
fn ensure_windows_notification_identity(paths: &ConfigPaths, logger: &Logger) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const APP_ID: &str = WINDOWS_APP_ID;

    // 让当前进程与 Toast 使用同一个 AUMID，通知历史清理才能定位到本应用
    let app_id = HSTRING::from(APP_ID);
    if let Err(err) = unsafe { SetCurrentProcessExplicitAppUserModelID(&app_id) } {
        logger.warn("notify", format!("设置进程通知标识失败: {err}"));
    }

    let icon_path = paths.root.join("icon.png");
    if !icon_path.exists() {
        let _ = std::fs::create_dir_all(&paths.root);
        let _ = std::fs::write(&icon_path, include_bytes!("../icons/icon.png"));
    }
    let icon = icon_path.to_string_lossy().to_string();
    let key = format!(r"HKCU\Software\Classes\AppUserModelId\{APP_ID}");
    for (name, value) in [("DisplayName", APP_DISPLAY_NAME), ("IconUri", icon.as_str())] {
        if let Err(err) = Command::new("reg")
            .args([
                "add",
                key.as_str(),
                "/v",
                name,
                "/t",
                "REG_SZ",
                "/d",
                value,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
        {
            logger.warn("notify", format!("注册 Windows 通知标识失败: {err}"));
        }
    }
}

fn show_flyout(app: &AppHandle) {
    let _ = ensure_flyout_window(app, true);
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_flyout(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            dashboard,
            hide_flyout,
            open_config_dir,
            open_logs_dir,
            open_url,
            check_update,
            download_update,
            cancel_update,
            install_update,
            pick_folder,
            start_connection_mode,
            connection_mode_status,
            stop_connection_mode,
            select_pairing_remote_path,
            clear_pairing_remote_path,
            clear_pairing_draft,
            confirm_pairing_from_target,
            discover_peers,
            connect_peer,
            cancel_pending,
            browse_remote,
            prepare_sync_item,
            pairing_progress,
            reset_pairing_draft,
            create_sync_item,
            set_sync_item_enabled,
            remove_sync_item,
            set_autostart,
            set_notifications,
            set_language,
            set_sync_enabled,
            complete_first_run
        ])
        .setup(|app| {
            let paths = ConfigPaths::default_paths();
            paths.ensure()?;
            // 清理上次下载完成但未安装的更新包与残留临时文件
            update::clear_cache(&paths.updates_dir());
            let config = Config::load_or_create(&paths.config_file)?;
            let first_run = config.first_run;
            let identity = DeviceIdentity::load_or_create(&paths.identity_dir)?;

            if config.autostart {
                let _ = app.autolaunch().enable();
            }

            let logger = Logger::new(&paths.root.join("logs"));
            logger.info(
                "app",
                format!(
                    "LANSyncBox Lite {} 启动，设备 {}",
                    app_version_serial(),
                    config.device_id
                ),
            );
            let sync_status = SyncStatusStore::new();
            let sync_server = match SyncServer::start(
                &identity,
                paths.config_file.clone(),
                paths.clone(),
                config.listen_port,
                sync_status.clone(),
                logger.clone(),
            ) {
                Ok(server) => Some(server),
                Err(err) => {
                    logger.error("server", format!("同步服务启动失败: {err}"));
                    None
                }
            };
            let sync_scheduler = SyncScheduler::start(
                paths.clone(),
                identity.clone(),
                Duration::from_secs(3),
                sync_status.clone(),
                logger.clone(),
            );

            let notify_paths = paths.clone();
            let notify_logger = logger.clone();
            let notify_status = sync_status.clone();
            #[cfg(windows)]
            {
                ensure_windows_notification_identity(&notify_paths, &notify_logger);
                // 启动时清掉上次异常退出可能残留的通知历史
                clear_windows_notification_history(&notify_logger);
            }
            app.manage(AppState {
                paths,
                config: Mutex::new(config),
                identity,
                logger,
                pairing: Mutex::new(None),
                pending: Mutex::new(None),
                sync_status,
                _sync_server: Mutex::new(sync_server),
                sync_scheduler: Mutex::new(Some(sync_scheduler)),
                update_info: Mutex::new(None),
                update_downloaded: Mutex::new(None),
                update_cancel: Mutex::new(None),
            });

            let action_handle = app.handle().clone();
            let _ = app.handle().notification().on_action(move |action| {
                if action.action_id() == "tap" {
                    show_flyout(&action_handle);
                }
            });

            // 监听同步连接状态变化：连接建立时发送「同步已启用」，连接断开后发送「同步已暂停」。
            // 启动时尚未连接过（was_connected 初始为 false），不会误发暂停通知。
            let notify_handle = app.handle().clone();
            let _ = thread::Builder::new()
                .name("lsb-lite-notify".into())
                .spawn(move || {
                    let mut was_connected = false;
                    loop {
                        thread::sleep(Duration::from_millis(500));
                        let connected = notify_status.snapshot().values().any(|item| {
                            matches!(item.state, SyncState::Syncing | SyncState::Synced)
                        });
                        if connected == was_connected {
                            continue;
                        }
                        was_connected = connected;
                        let config = match Config::load_or_create(&notify_paths.config_file) {
                            Ok(config) => config,
                            Err(_) => continue,
                        };
                        if !config.notifications {
                            continue;
                        }
                        // 用户手动关闭同步总开关、停用或删除同步项时不发送暂停通知
                        if !connected
                            && (!config.sync_enabled
                                || !config
                                    .sync_items
                                    .iter()
                                    .any(|item| item.enabled && !item.deleted))
                        {
                            continue;
                        }
                        let (title, log_text) = if config.language == "en-US" {
                            if connected {
                                ("Sync enabled", "已发送「Sync enabled」系统通知")
                            } else {
                                ("Sync paused", "已发送「Sync paused」系统通知")
                            }
                        } else if connected {
                            ("同步已启用", "已发送「同步已启用」系统通知")
                        } else {
                            ("同步已暂停", "已发送「同步已暂停」系统通知")
                        };
                        match notify_handle.notification().builder().title(title).show() {
                            Ok(()) => {
                                notify_logger.info("notify", log_text);
                                #[cfg(windows)]
                                {
                                    // 等横幅展示结束后清掉通知中心历史，避免状态通知堆积
                                    let clear_logger = notify_logger.clone();
                                    let _ = thread::Builder::new()
                                        .name("lsb-lite-notify-clear".into())
                                        .spawn(move || {
                                            thread::sleep(Duration::from_secs(6));
                                            clear_windows_notification_history(&clear_logger);
                                        });
                                }
                            }
                            Err(err) => {
                                notify_logger
                                    .warn("notify", format!("发送系统通知失败: {err}"));
                            }
                        }
                    }
                });

            // 首次运行自动弹出配置向导；之后保持隐藏，仅在点击托盘时显示
            let _ = ensure_flyout_window(app.handle(), first_run);

            let show_item =
                MenuItem::with_id(app, "show", "打开 LANSyncBox Lite", true, None::<&str>)?;
            let settings_item = MenuItem::with_id(app, "settings", "设置", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &settings_item, &quit_item])?;

            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or_else(|| std::io::Error::other("缺少应用图标"))?;

            TrayIconBuilder::with_id("main")
                .icon(icon)
                .tooltip("LANSyncBox Lite")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_flyout(app),
                    "settings" => {
                        show_flyout(app);
                        let _ = app.emit("open-settings", ());
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_flyout(tray.app_handle());
                    }
                })
                .build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "flyout" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("运行 LANSyncBox Lite 失败");
}
