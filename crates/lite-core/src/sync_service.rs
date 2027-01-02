// LANSyncBox Lite 同步服务、调度器与传输执行
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;

use crate::config::{Config, ConfigPaths, PeerConfig, SyncItemConfig, SyncMode};
use crate::engine::{is_dir_path, SyncEngine};
use crate::error::{Error, Result};
use crate::identity::DeviceIdentity;
use crate::logging::Logger;
use crate::protocol::{WireFileEntry, WireMessage, WireTombstone};
use crate::reconcile::{Action, EntryMap, SyncEntry, Tombstone, TombstoneMap};
use crate::state::now_unix;
use crate::transport::{self, ClientStream};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Disconnected,
    Syncing,
    Synced,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemSyncStatus {
    pub state: SyncState,
    pub message: String,
    pub last_sync: Option<i64>,
    /// 平滑后的传输速度（字节/秒），仅同步中有效。
    pub speed_bps: u64,
}

impl Default for ItemSyncStatus {
    fn default() -> Self {
        Self {
            state: SyncState::Disconnected,
            message: String::new(),
            last_sync: None,
            speed_bps: 0,
        }
    }
}

/// 同步项状态表：调度器与同步服务共享，供 UI 查询。
#[derive(Clone, Default)]
pub struct SyncStatusStore {
    inner: Arc<Mutex<HashMap<String, ItemSyncStatus>>>,
}

/// 传输速度统计：按 500ms 窗口采样并做简单平滑，只写入状态表供首页 2 秒轮询读取。
struct SpeedTracker<'a> {
    status: &'a SyncStatusStore,
    item_id: &'a str,
    window_bytes: u64,
    window_start: Instant,
    speed_bps: u64,
    last_emit: Instant,
}

impl<'a> SpeedTracker<'a> {
    fn new(status: &'a SyncStatusStore, item_id: &'a str) -> Self {
        let now = Instant::now();
        Self {
            status,
            item_id,
            window_bytes: 0,
            window_start: now,
            speed_bps: 0,
            last_emit: now,
        }
    }

    fn add_bytes(&mut self, delta: u64) {
        self.window_bytes = self.window_bytes.saturating_add(delta);
        let now = Instant::now();
        let dt = now.duration_since(self.window_start);
        if dt >= Duration::from_millis(500) {
            let instant = self.window_bytes as f64 / dt.as_secs_f64();
            self.speed_bps = if self.speed_bps == 0 {
                instant.round() as u64
            } else {
                (self.speed_bps as f64 * 0.5 + instant * 0.5).round() as u64
            };
            self.window_bytes = 0;
            self.window_start = now;
        }
        if self.speed_bps > 0 && now.duration_since(self.last_emit) >= Duration::from_millis(500) {
            self.status.set_speed(self.item_id, self.speed_bps);
            self.last_emit = now;
        }
    }

    fn stop(&mut self) {
        self.status.set_speed(self.item_id, 0);
    }
}

impl SyncStatusStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, item_id: &str, state: SyncState, message: impl Into<String>) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        let previous = map.get(item_id).cloned().unwrap_or_default();
        let last_sync = if state == SyncState::Synced {
            Some(now_unix())
        } else {
            previous.last_sync
        };
        map.insert(
            item_id.to_string(),
            ItemSyncStatus {
                state,
                message: message.into(),
                last_sync,
                speed_bps: 0,
            },
        );
    }

    pub fn set_syncing(&self, item_id: &str) {
        self.set(item_id, SyncState::Syncing, "");
    }

    /// 更新传输速度；仅同步中生效，状态切换为其它状态后自动归零。
    pub fn set_speed(&self, item_id: &str, speed_bps: u64) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        let Some(status) = map.get_mut(item_id) else {
            return;
        };
        if status.state != SyncState::Syncing {
            status.speed_bps = 0;
            return;
        }
        status.speed_bps = speed_bps;
    }

    pub fn get(&self, item_id: &str) -> ItemSyncStatus {
        self.inner
            .lock()
            .ok()
            .and_then(|map| map.get(item_id).cloned())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> HashMap<String, ItemSyncStatus> {
        self.inner.lock().map(|map| map.clone()).unwrap_or_default()
    }

    pub fn remove(&self, item_id: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(item_id);
        }
    }
}

fn open_engine(item: &SyncItemConfig, paths: &ConfigPaths) -> Result<SyncEngine> {
    SyncEngine::open(
        &item.local_path,
        &paths.state_db(&item.id),
        Duration::from_millis(120),
        Duration::from_secs(10),
    )
}

/// 常驻同步服务：监听 TCP + TLS，处理已配对设备发来的列表、上传、下载、删除请求。
pub struct SyncServer {
    stop: Arc<AtomicBool>,
    port: u16,
    handle: Option<JoinHandle<()>>,
}

impl SyncServer {
    pub fn start(
        identity: &DeviceIdentity,
        config_path: PathBuf,
        paths: ConfigPaths,
        port: u16,
        status: SyncStatusStore,
        logger: Logger,
    ) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let identity = identity.clone();
        let server_logger = logger.clone();
        logger.info("server", format!("同步服务监听 0.0.0.0:{port}"));
        let handle = thread::Builder::new()
            .name("lsb-lite-sync-server".into())
            .spawn(move || {
                while !stop_thread.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, addr)) => {
                            if let Err(err) = handle_sync_connection(
                                stream,
                                addr,
                                &identity,
                                port,
                                &config_path,
                                &paths,
                                &status,
                                &server_logger,
                            ) {
                                server_logger.error("server", format!("同步连接异常: {err}"));
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(20));
                        }
                        Err(err) => {
                            server_logger.error("server", format!("监听失败: {err}"));
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            stop,
            port,
            handle: Some(handle),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SyncServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn item_for_peer<'a>(
    config: &'a Config,
    item_id: &str,
    peer_device_id: &str,
) -> Result<&'a SyncItemConfig> {
    let item = config
        .sync_item(item_id)
        .ok_or_else(|| Error::Protocol(format!("未知同步项: {item_id}")))?;
    if item.peer_id != peer_device_id {
        return Err(Error::Protocol("同步项不属于当前设备".into()));
    }
    if item.deleted {
        return Err(Error::Protocol("同步项已删除".into()));
    }
    Ok(item)
}

fn remove_state_db(paths: &ConfigPaths, item_id: &str) {
    let db = paths.state_db(item_id);
    let _ = fs::remove_file(&db);
    let _ = fs::remove_file(db.with_file_name(format!("{item_id}.db-wal")));
    let _ = fs::remove_file(db.with_file_name(format!("{item_id}.db-shm")));
}

fn connect_sync_peer(
    config: &Config,
    identity: &DeviceIdentity,
    peer: &PeerConfig,
) -> Result<ClientStream> {
    let addr: SocketAddr = format!("{}:{}", peer.host, peer.port)
        .parse()
        .map_err(|_| Error::Config("目标端地址无效".into()))?;
    let mut stream = transport::connect(addr, &peer.fingerprint, Duration::from_secs(5))?;
    transport::write_frame(
        &mut stream,
        &WireMessage::hello(
            config.device_id.clone(),
            config.device_name.clone(),
            identity.fingerprint().to_string(),
            false,
            config.listen_port,
        ),
    )?;
    let ack = transport::read_frame(&mut stream)?;
    ack.validate_hello()?;
    let WireMessage::HelloAck {
        accepted,
        fingerprint,
        ..
    } = ack
    else {
        return Err(Error::Protocol("期望 HelloAck 消息".into()));
    };
    if !accepted {
        return Err(Error::Pairing("目标端拒绝同步连接".into()));
    }
    if !fingerprint
        .trim()
        .eq_ignore_ascii_case(peer.fingerprint.trim())
    {
        return Err(Error::Pairing("目标端证书指纹与配对记录不一致".into()));
    }
    Ok(stream)
}

#[allow(clippy::too_many_arguments)]
fn handle_sync_connection(
    tcp: TcpStream,
    peer_addr: SocketAddr,
    identity: &DeviceIdentity,
    port: u16,
    config_path: &Path,
    paths: &ConfigPaths,
    status: &SyncStatusStore,
    logger: &Logger,
) -> Result<()> {
    let mut config = Config::load_or_create(config_path)?;
    if !config.sync_enabled {
        // 同步开关关闭：保持端口占用但不做任何回应，直接丢弃连接
        drop(tcp);
        return Ok(());
    }
    let mut stream = transport::accept(tcp, identity, Duration::from_secs(5))?;
    let hello = transport::read_frame(&mut stream)?;
    hello.validate_hello()?;
    let WireMessage::Hello {
        device_id: peer_device_id,
        fingerprint: peer_fingerprint,
        ..
    } = hello
    else {
        return Err(Error::Protocol("期望 Hello 消息".into()));
    };

    let Some(peer) = config.peer(&peer_device_id) else {
        transport::write_frame(
            &mut stream,
            &WireMessage::hello_ack(
                config.device_id.clone(),
                config.device_name.clone(),
                identity.fingerprint().to_string(),
                false,
                port,
            ),
        )?;
        return Ok(());
    };
    if !peer
        .fingerprint
        .trim()
        .eq_ignore_ascii_case(peer_fingerprint.trim())
    {
        logger.warn(
            "server",
            format!(
                "拒绝指纹不匹配的设备 {} ({})",
                peer_device_id,
                peer_addr.ip()
            ),
        );
        transport::write_frame(
            &mut stream,
            &WireMessage::hello_ack(
                config.device_id.clone(),
                config.device_name.clone(),
                identity.fingerprint().to_string(),
                false,
                port,
            ),
        )?;
        return Ok(());
    }
    transport::write_frame(
        &mut stream,
        &WireMessage::hello_ack(
            config.device_id.clone(),
            config.device_name.clone(),
            identity.fingerprint().to_string(),
            true,
            port,
        ),
    )?;
    logger.info(
        "server",
        format!("设备 {} ({}) 已连接同步服务", peer.name, peer_addr.ip()),
    );

    loop {
        let message = match transport::read_frame(&mut stream) {
            Ok(message) => message,
            Err(_) => break,
        };
        match message {
            WireMessage::SyncListRequest { item_id } => {
                let item = match item_for_peer(&config, &item_id, &peer_device_id) {
                    Ok(item) => item,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::Error {
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                let result = (|| -> Result<(Vec<WireFileEntry>, Vec<WireTombstone>)> {
                    let mut engine = open_engine(item, paths)?;
                    engine.scan_and_update_state()?;
                    if item.mode == SyncMode::Mirror {
                        // 镜像模式沿用 path + hash 语义，不保留墓碑
                        engine.purge_all_tombstones()?;
                    }
                    let entries = engine.local_entries()?;
                    let tombstones = engine.local_tombstones()?;
                    Ok((
                        entries
                            .into_values()
                            .map(|entry| WireFileEntry {
                                id: entry.id,
                                path: entry.path,
                                hash: entry.hash,
                                size: entry.size,
                                mtime: entry.mtime,
                                changed_at: entry.changed_at,
                            })
                            .collect(),
                        tombstones
                            .into_values()
                            .map(|tomb| WireTombstone {
                                id: tomb.id,
                                path: tomb.path,
                                hash: tomb.hash,
                            })
                            .collect(),
                    ))
                })();
                match result {
                    Ok((entries, tombstones)) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::SyncListResponse {
                                item_id,
                                entries,
                                tombstones,
                            },
                        )?;
                        status.set(&item.id, SyncState::Synced, "");
                    }
                    Err(err) => {
                        status.set(&item.id, SyncState::Error, err.to_string());
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::Error {
                                message: err.to_string(),
                            },
                        )?;
                    }
                }
            }
            WireMessage::UploadStart {
                item_id,
                id,
                path,
                size,
                hash,
                mtime,
                changed_at,
            } => {
                let item = match item_for_peer(&config, &item_id, &peer_device_id) {
                    Ok(item) => item,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::UploadReady {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                let engine = match open_engine(item, paths) {
                    Ok(engine) => engine,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::UploadReady {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                if engine.local_path(&path).is_err() {
                    transport::write_frame(
                        &mut stream,
                        &WireMessage::UploadReady {
                            ok: false,
                            message: "文件路径非法".into(),
                        },
                    )?;
                    continue;
                }
                transport::write_frame(
                    &mut stream,
                    &WireMessage::UploadReady {
                        ok: true,
                        message: String::new(),
                    },
                )?;
                status.set_syncing(&item_id);
                let mut tracker = SpeedTracker::new(status, &item_id);
                let result = engine.receive_file_from_reader_with_progress(
                    &path,
                    &id,
                    &hash,
                    size,
                    mtime,
                    changed_at,
                    &mut stream,
                    |delta| tracker.add_bytes(delta),
                );
                match result {
                    Ok(()) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::UploadResult {
                                ok: true,
                                message: String::new(),
                            },
                        )?;
                        status.set(&item.id, SyncState::Synced, "");
                        logger.info("sync", format!("收到文件 {path}"));
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::UploadResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item.id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::CreateDirRequest {
                item_id,
                id,
                path,
                changed_at,
            } => {
                let result = (|| -> Result<()> {
                    let item = item_for_peer(&config, &item_id, &peer_device_id)?;
                    let engine = open_engine(item, paths)?;
                    status.set_syncing(&item_id);
                    engine.create_dir_with_record(&path, &id, changed_at)?;
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::CreateDirResult {
                                ok: true,
                                message: String::new(),
                            },
                        )?;
                        status.set(&item_id, SyncState::Synced, "");
                        logger.info("sync", format!("创建目录 {path}"));
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::CreateDirResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item_id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::DownloadRequest { item_id, path } => {
                let item = match item_for_peer(&config, &item_id, &peer_device_id) {
                    Ok(item) => item,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DownloadStart {
                                ok: false,
                                id: String::new(),
                                size: 0,
                                hash: String::new(),
                                mtime: 0.0,
                                changed_at: 0.0,
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                let engine = match open_engine(item, paths) {
                    Ok(engine) => engine,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DownloadStart {
                                ok: false,
                                id: String::new(),
                                size: 0,
                                hash: String::new(),
                                mtime: 0.0,
                                changed_at: 0.0,
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                match engine.transfer_entry(&path) {
                    Ok(entry) => {
                        if !engine.file_matches_entry(&entry)? {
                            transport::write_frame(
                                &mut stream,
                                &WireMessage::DownloadStart {
                                    ok: false,
                                    id: String::new(),
                                    size: 0,
                                    hash: String::new(),
                                    mtime: 0.0,
                                    changed_at: 0.0,
                                    message: FILE_BUSY_MESSAGE.to_string(),
                                },
                            )?;
                            status.set(&item.id, SyncState::Synced, "");
                            continue;
                        }
                        status.set_syncing(&item_id);
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DownloadStart {
                                ok: true,
                                id: entry.id.clone(),
                                size: entry.size,
                                hash: entry.hash.clone(),
                                mtime: entry.mtime,
                                changed_at: entry.changed_at,
                                message: String::new(),
                            },
                        )?;
                        let mut tracker = SpeedTracker::new(status, &item_id);
                        if let Err(err) = engine.copy_file_to_writer_with_progress(
                            &path,
                            &mut stream,
                            |delta| tracker.add_bytes(delta),
                        ) {
                            status.set(&item.id, SyncState::Error, err.to_string());
                            break;
                        }
                        match transport::read_frame(&mut stream) {
                            Ok(WireMessage::DownloadAck { ok: true }) => {
                                let _ = engine.mark_synced_now(&path);
                                status.set(&item.id, SyncState::Synced, "");
                                logger.info("sync", format!("发送文件 {path}"));
                            }
                            Ok(WireMessage::DownloadAck { ok: false }) => {
                                status.set(&item.id, SyncState::Error, "对端校验下载文件失败");
                            }
                            _ => break,
                        }
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DownloadStart {
                                ok: false,
                                id: String::new(),
                                size: 0,
                                hash: String::new(),
                                mtime: 0.0,
                                changed_at: 0.0,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item.id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::DeleteRequest {
                item_id,
                id,
                path,
                hash,
            } => {
                let item = match item_for_peer(&config, &item_id, &peer_device_id) {
                    Ok(item) => item,
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DeleteResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        continue;
                    }
                };
                let result = open_engine(item, paths).and_then(|engine| {
                    if id.is_empty() && hash.is_empty() {
                        // 镜像模式：按路径删除
                        engine.delete_file_and_forget(&path)?;
                        Ok(true)
                    } else {
                        // 双向模式：id + path + hash 三码一致才删除
                        engine.delete_matching(&id, &path, &hash)
                    }
                });
                match result {
                    Ok(deleted) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DeleteResult {
                                ok: true,
                                message: String::new(),
                            },
                        )?;
                        status.set(&item.id, SyncState::Synced, "");
                        if deleted {
                            logger.info("sync", format!("删除文件 {path}"));
                        } else {
                            logger.info("sync", format!("版本已变化，跳过删除 {path}"));
                        }
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DeleteResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item.id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::TombstoneResult {
                item_id,
                id,
                path,
                hash,
                ok,
            } => {
                if ok {
                    if let Ok(item) = item_for_peer(&config, &item_id, &peer_device_id) {
                        if let Ok(engine) = open_engine(item, paths) {
                            let _ = engine.purge_matching_tombstone(&id, &path, &hash);
                        }
                    }
                }
                // 回执消息不需要响应
            }
            WireMessage::AdoptRequest {
                item_id,
                id,
                path,
                hash,
                changed_at,
            } => {
                let result = (|| -> Result<bool> {
                    let item = item_for_peer(&config, &item_id, &peer_device_id)?;
                    let engine = open_engine(item, paths)?;
                    status.set_syncing(&item_id);
                    engine.adopt_id_at_path(&path, &hash, &id, changed_at)
                })();
                match result {
                    Ok(adopted) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::AdoptResult {
                                ok: adopted,
                                message: if adopted {
                                    String::new()
                                } else {
                                    "文件内容已变化，跳过合并".into()
                                },
                            },
                        )?;
                        status.set(&item_id, SyncState::Synced, "");
                        if adopted {
                            logger.info("sync", format!("合并逻辑 ID {path}"));
                        }
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::AdoptResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item_id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::RenameRequest {
                item_id,
                id,
                from,
                to,
                hash,
                changed_at,
            } => {
                let result = (|| -> Result<bool> {
                    let item = item_for_peer(&config, &item_id, &peer_device_id)?;
                    let engine = open_engine(item, paths)?;
                    status.set_syncing(&item_id);
                    engine.rename_remote_file(&id, &from, &to, &hash, changed_at)
                })();
                match result {
                    Ok(applied) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::RenameResult {
                                ok: true,
                                message: if applied {
                                    String::new()
                                } else {
                                    "版本已变化，跳过改名".into()
                                },
                            },
                        )?;
                        status.set(&item_id, SyncState::Synced, "");
                        if applied {
                            logger.info("sync", format!("改名 {from} -> {to}"));
                        }
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::RenameResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                        status.set(&item_id, SyncState::Error, err.to_string());
                    }
                }
            }
            WireMessage::DeleteItemRequest { item_id } => {
                let result = (|| -> Result<()> {
                    let owner = config.sync_item(&item_id).map(|item| item.peer_id.clone());
                    if let Some(owner) = owner {
                        if owner != peer_device_id {
                            return Err(Error::Protocol("同步项不属于当前设备".into()));
                        }
                        config.remove_sync_item(&item_id);
                        if !config.sync_items.iter().any(|other| other.peer_id == owner) {
                            config.remove_peer(&owner);
                        }
                        config.save(config_path)?;
                    }
                    remove_state_db(paths, &item_id);
                    status.remove(&item_id);
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DeleteItemResult {
                                ok: true,
                                message: String::new(),
                            },
                        )?;
                        logger.info("sync", format!("已按对端请求删除同步项 {item_id}"));
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::DeleteItemResult {
                                ok: false,
                                message: err.to_string(),
                            },
                        )?;
                    }
                }
            }
            _ => {
                transport::write_frame(
                    &mut stream,
                    &WireMessage::Error {
                        message: "不支持的同步消息".into(),
                    },
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted: usize,
    pub conflicts: usize,
    pub renamed: usize,
}

/// 连接端执行一次同步项对账与传输。
pub fn sync_item_once(
    config: &Config,
    paths: &ConfigPaths,
    identity: &DeviceIdentity,
    item: &SyncItemConfig,
) -> Result<SyncOutcome> {
    sync_item_once_inner(config, paths, identity, item, None)
}

fn sync_item_once_with_status(
    config: &Config,
    paths: &ConfigPaths,
    identity: &DeviceIdentity,
    item: &SyncItemConfig,
    status: &SyncStatusStore,
) -> Result<SyncOutcome> {
    sync_item_once_inner(config, paths, identity, item, Some(status))
}

fn sync_item_once_inner(
    config: &Config,
    paths: &ConfigPaths,
    identity: &DeviceIdentity,
    item: &SyncItemConfig,
    status: Option<&SyncStatusStore>,
) -> Result<SyncOutcome> {
    item.validate()?;
    let peer = config
        .peer(&item.peer_id)
        .ok_or_else(|| Error::Config("同步项缺少目标端配置".into()))?;
    let mut engine = open_engine(item, paths)?;
    engine.scan_and_update_state()?;
    if item.mode == SyncMode::Mirror {
        // 镜像模式不使用墓碑与逻辑 ID 对账，清理扫描产生的墓碑避免累积
        engine.purge_all_tombstones()?;
    }

    let mut stream = connect_sync_peer(config, identity, peer)?;

    transport::write_frame(
        &mut stream,
        &WireMessage::SyncListRequest {
            item_id: item.id.clone(),
        },
    )?;
    let (remote_entries, remote_tombstone_wire) = match transport::read_frame(&mut stream)? {
        WireMessage::SyncListResponse {
            entries, tombstones, ..
        } => (entries, tombstones),
        WireMessage::Error { message } => return Err(Error::Protocol(message)),
        other => return Err(Error::Protocol(format!("未知响应: {other:?}"))),
    };
    let remote: EntryMap = remote_entries
        .into_iter()
        .map(|entry| {
            (
                entry.path.clone(),
                SyncEntry {
                    id: entry.id,
                    path: entry.path,
                    hash: entry.hash,
                    size: entry.size,
                    mtime: entry.mtime,
                    changed_at: entry.changed_at,
                },
            )
        })
        .collect();
    let remote_tombstones: TombstoneMap = remote_tombstone_wire
        .into_iter()
        .map(|tomb| {
            (
                tomb.id.clone(),
                Tombstone {
                    id: tomb.id,
                    path: tomb.path,
                    hash: tomb.hash,
                },
            )
        })
        .collect();

    let actions = engine.plan(item.mode, item.direction, &remote, &remote_tombstones)?;
    // 只有存在实际同步动作时才进入「同步中」，避免空对账周期导致状态闪烁
    if let Some(status) = status {
        if !actions.is_empty() {
            status.set_syncing(&item.id);
        }
    }
    let mut tracker = if !actions.is_empty() {
        status.map(|store| SpeedTracker::new(store, &item.id))
    } else {
        None
    };
    let mut outcome = SyncOutcome::default();
    for action in actions {
        match action {
            Action::Upload { entry } => {
                if is_dir_path(&entry.path) {
                    create_remote_dir(&mut stream, &item.id, &entry)?;
                    engine.mark_synced_now(&entry.path)?;
                    outcome.uploaded += 1;
                } else if upload_entry(&mut engine, &mut stream, &item.id, &entry, &mut |delta| {
                    if let Some(tracker) = tracker.as_mut() {
                        tracker.add_bytes(delta);
                    }
                })? {
                    outcome.uploaded += 1;
                }
            }
            Action::Download { entry } => {
                if is_dir_path(&entry.path) {
                    engine.create_dir_from_entry(&entry)?;
                    outcome.downloaded += 1;
                } else if download_file(
                    &mut engine,
                    &mut stream,
                    &item.id,
                    &entry.path,
                    &mut |delta| {
                        if let Some(tracker) = tracker.as_mut() {
                            tracker.add_bytes(delta);
                        }
                    },
                )? {
                    outcome.downloaded += 1;
                }
            }
            Action::RenameRemote {
                id,
                from,
                to,
                hash,
                changed_at,
            } => {
                rename_remote(
                    &mut stream,
                    &item.id,
                    &id,
                    &from,
                    &to,
                    &hash,
                    changed_at,
                )?;
                outcome.renamed += 1;
            }
            Action::RenameLocal {
                id,
                from,
                to,
                changed_at,
            } => {
                engine.rename_local_file(&id, &from, &to, changed_at)?;
                outcome.renamed += 1;
            }
            Action::AdoptRemote { entry } => {
                let _ = adopt_remote(&mut stream, &item.id, &entry)?;
            }
            Action::AdoptLocal { entry } => {
                engine.adopt_remote_entry(&entry)?;
            }
            Action::DeleteRemote { tombstone } => {
                delete_remote_file(&mut engine, &mut stream, &item.id, &tombstone)?;
                outcome.deleted += 1;
            }
            Action::DeleteLocal { tombstone } => {
                if tombstone.id.is_empty() {
                    // 镜像模式：本地多余文件直接删除
                    engine.delete_file_and_forget(&tombstone.path)?;
                } else {
                    // 远端墓碑三码匹配：删除本地并回执让远端清理墓碑
                    let _ = engine.delete_matching(
                        &tombstone.id,
                        &tombstone.path,
                        &tombstone.hash,
                    )?;
                    send_tombstone_result(&mut stream, &item.id, &tombstone, true)?;
                }
                outcome.deleted += 1;
            }
            Action::AckRemoteTombstone { tombstone } => {
                send_tombstone_result(&mut stream, &item.id, &tombstone, true)?;
            }
            Action::PurgeLocalTombstone { id } => {
                engine.purge_tombstone(&id)?;
            }
            Action::Conflict { path } => {
                // 目录标记没有内容冲突，跳过让下一轮按最新目录状态重新对账
                if is_dir_path(&path) {
                    continue;
                }
                resolve_conflict(&mut engine, &mut stream, &item.id, &path)?;
                outcome.conflicts += 1;
            }
        }
    }
    if let Some(tracker) = tracker.as_mut() {
        tracker.stop();
    }
    Ok(outcome)
}

fn remove_tombstone_file(paths: &ConfigPaths, item_id: &str) -> Result<()> {
    let mut config = Config::load_or_create(&paths.config_file)?;
    if let Some(owner) = config.sync_item(item_id).map(|item| item.peer_id.clone()) {
        config.remove_sync_item(item_id);
        if !config.sync_items.iter().any(|other| other.peer_id == owner) {
            config.remove_peer(&owner);
        }
        config.save(&paths.config_file)?;
    }
    Ok(())
}

/// 将本地删除墓碑同步给目标端；目标端离线时保留墓碑，稍后重试。
pub fn propagate_item_deletion(
    config: &Config,
    paths: &ConfigPaths,
    identity: &DeviceIdentity,
    item: &SyncItemConfig,
) -> Result<()> {
    let Some(peer) = config.peer(&item.peer_id) else {
        remove_tombstone_file(paths, &item.id)?;
        remove_state_db(paths, &item.id);
        return Ok(());
    };
    let mut stream = connect_sync_peer(config, identity, peer)?;
    transport::write_frame(
        &mut stream,
        &WireMessage::DeleteItemRequest {
            item_id: item.id.clone(),
        },
    )?;
    match transport::read_frame(&mut stream)? {
        WireMessage::DeleteItemResult { ok: true, .. } => {
            remove_tombstone_file(paths, &item.id)?;
            remove_state_db(paths, &item.id);
            Ok(())
        }
        WireMessage::DeleteItemResult { ok: false, message } => {
            Err(Error::Protocol(if message.is_empty() {
                "目标端删除同步项失败".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

fn create_remote_dir(
    stream: &mut ClientStream,
    item_id: &str,
    entry: &SyncEntry,
) -> Result<()> {
    transport::write_frame(
        stream,
        &WireMessage::CreateDirRequest {
            item_id: item_id.to_string(),
            id: entry.id.clone(),
            path: entry.path.clone(),
            changed_at: entry.changed_at,
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::CreateDirResult { ok: true, .. } => Ok(()),
        WireMessage::CreateDirResult { ok: false, message } => {
            Err(Error::Protocol(if message.is_empty() {
                "目标端创建目录失败".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

/// 被动端发现待发送文件正在变化时返回给主动端的内部标记。
const FILE_BUSY_MESSAGE: &str = "file_busy";

/// 返回 `Ok(true)` 表示已发送完成；`Ok(false)` 表示文件在发送前已变化，跳过本轮。
fn upload_entry<F: FnMut(u64)>(
    engine: &mut SyncEngine,
    stream: &mut ClientStream,
    item_id: &str,
    entry: &SyncEntry,
    on_progress: &mut F,
) -> Result<bool> {
    if !engine.file_matches_entry(entry)? {
        return Ok(false);
    }
    transport::write_frame(
        stream,
        &WireMessage::UploadStart {
            item_id: item_id.to_string(),
            id: entry.id.clone(),
            path: entry.path.clone(),
            size: entry.size,
            hash: entry.hash.clone(),
            mtime: entry.mtime,
            changed_at: entry.changed_at,
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::UploadReady { ok: true, .. } => {}
        WireMessage::UploadReady { ok: false, message } => {
            return Err(Error::Protocol(if message.is_empty() {
                "目标端拒绝上传".into()
            } else {
                message
            }))
        }
        other => return Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
    engine.copy_file_to_writer_with_progress(&entry.path, stream, on_progress)?;
    match transport::read_frame(stream)? {
        WireMessage::UploadResult { ok: true, .. } => {
            engine.mark_synced_now(&entry.path)?;
            Ok(true)
        }
        WireMessage::UploadResult { ok: false, message } => {
            Err(Error::Protocol(if message.is_empty() {
                "目标端写入文件失败".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

/// 返回 `Ok(true)` 表示已接收完成；`Ok(false)` 表示对端文件正在变化，跳过本轮。
fn download_file<F: FnMut(u64)>(
    engine: &mut SyncEngine,
    stream: &mut ClientStream,
    item_id: &str,
    path: &str,
    on_progress: &mut F,
) -> Result<bool> {
    transport::write_frame(
        stream,
        &WireMessage::DownloadRequest {
            item_id: item_id.to_string(),
            path: path.to_string(),
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::DownloadStart {
            ok: true,
            id,
            size,
            hash,
            mtime,
            changed_at,
            ..
        } => {
            let result = engine.receive_file_from_reader_with_progress(
                path,
                &id,
                &hash,
                size,
                mtime,
                changed_at,
                stream,
                on_progress,
            );
            let ok = result.is_ok();
            let _ = transport::write_frame(stream, &WireMessage::DownloadAck { ok });
            result.map(|_| true)
        }
        WireMessage::DownloadStart {
            ok: false, message, ..
        } => {
            if message == FILE_BUSY_MESSAGE {
                return Ok(false);
            }
            Err(Error::Protocol(if message.is_empty() {
                "目标端无法读取文件".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

fn delete_remote_file(
    engine: &mut SyncEngine,
    stream: &mut ClientStream,
    item_id: &str,
    tombstone: &Tombstone,
) -> Result<()> {
    transport::write_frame(
        stream,
        &WireMessage::DeleteRequest {
            item_id: item_id.to_string(),
            id: tombstone.id.clone(),
            path: tombstone.path.clone(),
            hash: tombstone.hash.clone(),
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::DeleteResult { ok: true, .. } => {
            if !tombstone.id.is_empty() {
                engine.purge_tombstone(&tombstone.id)?;
            }
            Ok(())
        }
        WireMessage::DeleteResult { ok: false, message } => {
            Err(Error::Protocol(if message.is_empty() {
                "目标端删除文件失败".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

fn send_tombstone_result(
    stream: &mut ClientStream,
    item_id: &str,
    tombstone: &Tombstone,
    ok: bool,
) -> Result<()> {
    transport::write_frame(
        stream,
        &WireMessage::TombstoneResult {
            item_id: item_id.to_string(),
            id: tombstone.id.clone(),
            path: tombstone.path.clone(),
            hash: tombstone.hash.clone(),
            ok,
        },
    )
}

fn adopt_remote(stream: &mut ClientStream, item_id: &str, entry: &SyncEntry) -> Result<bool> {
    transport::write_frame(
        stream,
        &WireMessage::AdoptRequest {
            item_id: item_id.to_string(),
            id: entry.id.clone(),
            path: entry.path.clone(),
            hash: entry.hash.clone(),
            changed_at: entry.changed_at,
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::AdoptResult { ok, .. } => Ok(ok),
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

#[allow(clippy::too_many_arguments)]
fn rename_remote(
    stream: &mut ClientStream,
    item_id: &str,
    id: &str,
    from: &str,
    to: &str,
    hash: &str,
    changed_at: f64,
) -> Result<()> {
    transport::write_frame(
        stream,
        &WireMessage::RenameRequest {
            item_id: item_id.to_string(),
            id: id.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            hash: hash.to_string(),
            changed_at,
        },
    )?;
    match transport::read_frame(stream)? {
        WireMessage::RenameResult { ok: true, .. } => Ok(()),
        WireMessage::RenameResult { ok: false, message } => {
            Err(Error::Protocol(if message.is_empty() {
                "目标端改名失败".into()
            } else {
                message
            }))
        }
        other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
    }
}

fn conflict_copy_path(engine: &SyncEngine, path: &str) -> String {
    let (stem, ext) = match path.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (path, String::new()),
    };
    let base = format!("{stem} (conflict-{})", now_unix());
    let mut candidate = format!("{base}{ext}");
    let mut index = 2;
    while engine
        .local_path(&candidate)
        .map(|abs| abs.exists())
        .unwrap_or(false)
    {
        candidate = format!("{base}-{index}{ext}");
        index += 1;
    }
    candidate
}

/// 冲突处理：保留本地版本为冲突副本（新逻辑 ID）并同步到对端，再用远端版本覆盖原文件。
fn resolve_conflict(
    engine: &mut SyncEngine,
    stream: &mut ClientStream,
    item_id: &str,
    path: &str,
) -> Result<()> {
    let abs = engine.local_path(path)?;
    let conflict_rel = conflict_copy_path(engine, path);
    let conflict_abs = engine.local_path(&conflict_rel)?;
    fs::copy(&abs, &conflict_abs)?;
    let conflict_entry = engine.register_local_file(&conflict_rel)?;
    if !upload_entry(engine, stream, item_id, &conflict_entry, &mut |_| {})? {
        return Ok(());
    }
    let _ = download_file(engine, stream, item_id, path, &mut |_| {})?;
    Ok(())
}

/// 单个目录的文件监听器及其暂停标记；同步该目录期间暂停监听，避免自身写入触发下一轮同步。
struct WatchedPath {
    _watcher: RecommendedWatcher,
    paused: Arc<AtomicBool>,
}

/// 后台同步调度器：文件监听 + 周期全量对账兜底。
///
/// 为避免双端同时发起冲突，只有设备 ID 较小的一端主动连接，另一端由 `SyncServer` 被动响应。
pub struct SyncScheduler {
    stop: Arc<AtomicBool>,
    wake: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SyncScheduler {
    pub fn start(
        paths: ConfigPaths,
        identity: DeviceIdentity,
        interval: Duration,
        status: SyncStatusStore,
        logger: Logger,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let wake_thread = wake.clone();
        let scheduler_logger = logger.clone();
        logger.info("scheduler", "同步调度器启动");
        let handle = thread::Builder::new()
            .name("lsb-lite-sync-scheduler".into())
            .spawn(move || {
                let mut watchers: HashMap<PathBuf, WatchedPath> = HashMap::new();
                while !stop_thread.load(Ordering::Relaxed) {
                    let config = match Config::load_or_create(&paths.config_file) {
                        Ok(config) => config,
                        Err(err) => {
                            scheduler_logger.error("scheduler", format!("读取配置失败: {err}"));
                            wait_for_wake_or_timeout(&stop_thread, &wake_thread, interval);
                            continue;
                        }
                    };

                    if !config.sync_enabled {
                        // 同步开关关闭：停止文件监听，跳过全部同步与删除通知
                        watchers.clear();
                        wait_for_wake_or_timeout(&stop_thread, &wake_thread, interval);
                        continue;
                    }

                    // 按当前启用的同步项维护文件监听器
                    let wanted: HashSet<PathBuf> = config
                        .sync_items
                        .iter()
                        .filter(|item| item.enabled && !item.deleted)
                        .map(|item| item.local_path.clone())
                        .collect();
                    watchers.retain(|path, _| {
                        let keep = wanted.contains(path);
                        if !keep {
                            scheduler_logger
                                .info("watcher", format!("停止监听 {}", path.display()));
                        }
                        keep
                    });
                    for path in &wanted {
                        if watchers.contains_key(path) || !path.is_dir() {
                            continue;
                        }
                        let paused = Arc::new(AtomicBool::new(false));
                        let paused_cb = paused.clone();
                        let wake_cb = wake_thread.clone();
                        let watcher_result = notify::recommended_watcher(
                            move |res: notify::Result<notify::Event>| {
                                if paused_cb.load(Ordering::Relaxed) {
                                    return;
                                }
                                if let Ok(event) = res {
                                    if !matches!(event.kind, EventKind::Access(_)) {
                                        wake_cb.store(true, Ordering::Relaxed);
                                    }
                                }
                            },
                        );
                        match watcher_result {
                            Ok(mut watcher) => {
                                if watcher.watch(path, RecursiveMode::Recursive).is_ok() {
                                    scheduler_logger
                                        .info("watcher", format!("开始监听 {}", path.display()));
                                    watchers.insert(
                                        path.clone(),
                                        WatchedPath {
                                            _watcher: watcher,
                                            paused,
                                        },
                                    );
                                } else {
                                    scheduler_logger.warn(
                                        "watcher",
                                        format!("监听失败，退回周期扫描: {}", path.display()),
                                    );
                                }
                            }
                            Err(err) => scheduler_logger
                                .warn("watcher", format!("创建监听器失败，退回周期扫描: {err}")),
                        }
                    }

                    for item in &config.sync_items {
                        if stop_thread.load(Ordering::Relaxed) {
                            break;
                        }
                        if item.deleted {
                            // 删除墓碑不受主动端设备 ID 顺序限制，双端都会尝试通知对端
                            if config.peer(&item.peer_id).is_none() {
                                let _ = remove_tombstone_file(&paths, &item.id);
                                status.remove(&item.id);
                                continue;
                            }
                            if propagate_item_deletion(&config, &paths, &identity, item).is_ok() {
                                scheduler_logger
                                    .info("sync", format!("已同步删除同步项 {}", item.id));
                                status.remove(&item.id);
                            }
                            continue;
                        }
                        if !item.enabled {
                            continue;
                        }
                        let Some(peer) = config.peer(&item.peer_id) else {
                            status.set(&item.id, SyncState::Error, "目标端配置缺失");
                            continue;
                        };
                        if config.device_id.as_str() >= peer.device_id.as_str() {
                            // 被动端等待对端连接；若长时间没有对端同步请求，说明对端已离线
                            let current = status.get(&item.id);
                            if current.state == SyncState::Synced
                                && now_unix() - current.last_sync.unwrap_or(0) >= OFFLINE_AFTER_SECS
                            {
                                status.set(&item.id, SyncState::Disconnected, "目标端未连接");
                            }
                            continue;
                        }
                        let previous_state = status.get(&item.id).state;
                        // 同步该目录期间暂停监听，传输完成后再恢复，避免自身写入触发立即再次同步
                        let paused = watchers
                            .get(&item.local_path)
                            .map(|watched| watched.paused.clone());
                        if let Some(flag) = &paused {
                            flag.store(true, Ordering::Relaxed);
                        }
                        let sync_result =
                            sync_item_once_with_status(&config, &paths, &identity, item, &status);
                        if let Some(flag) = &paused {
                            flag.store(false, Ordering::Relaxed);
                        }
                        match sync_result {
                            Ok(outcome) => {
                                if outcome.uploaded
                                    + outcome.downloaded
                                    + outcome.deleted
                                    + outcome.conflicts
                                    + outcome.renamed
                                    > 0
                                {
                                    scheduler_logger.info(
                                        "sync",
                                        format!(
                                            "同步项 {}: 上传 {} 下载 {} 删除 {} 冲突 {} 改名 {}",
                                            item.id,
                                            outcome.uploaded,
                                            outcome.downloaded,
                                            outcome.deleted,
                                            outcome.conflicts,
                                            outcome.renamed
                                        ),
                                    );
                                }
                                status.set(&item.id, SyncState::Synced, "");
                            }
                            Err(err) => {
                                if is_offline_error(&err) {
                                    if previous_state != SyncState::Disconnected {
                                        scheduler_logger.info(
                                            "sync",
                                            format!("同步项 {} 目标端未连接", item.id),
                                        );
                                        status.set(
                                            &item.id,
                                            SyncState::Disconnected,
                                            "目标端未连接",
                                        );
                                    }
                                } else {
                                    scheduler_logger
                                        .error("sync", format!("同步项 {} 失败: {err}", item.id));
                                    status.set(&item.id, SyncState::Error, err.to_string());
                                }
                            }
                        }
                    }

                    wait_for_wake_or_timeout(&stop_thread, &wake_thread, interval);
                }
            })
            .ok();
        Self { stop, wake, handle }
    }

    /// 立即触发一次对账（例如用户点击「立即同步」或配对完成后）。
    pub fn trigger(&self) {
        self.wake.store(true, Ordering::Relaxed);
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SyncScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 被动端超过这个时间没有收到主动端的同步请求，就认为对端已离线。
const OFFLINE_AFTER_SECS: i64 = 8;

fn is_offline_error(err: &Error) -> bool {
    match err {
        Error::Io(io) => {
            matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::UnexpectedEof
            ) || matches!(
                io.raw_os_error(),
                Some(10051 | 10053 | 10054 | 10060 | 10061 | 10064 | 10065)
            )
        }
        _ => false,
    }
}

fn wait_for_wake_or_timeout(stop: &AtomicBool, wake: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed)
        && !wake.load(Ordering::Relaxed)
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(100));
    }
    if wake.swap(false, Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        // 文件事件防抖，避免保存过程中的连续事件触发多次扫描
        thread::sleep(Duration::from_millis(300));
        wake.store(false, Ordering::Relaxed);
    }
}

/// 镜像/双向配置辅助：判断某个同步项是否应由本机主动发起连接。
pub fn should_initiate(local_device_id: &str, peer_device_id: &str) -> bool {
    local_device_id < peer_device_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{MirrorDirection, PeerConfig, SyncMode};
    use tempfile::tempdir;

    fn make_item(id: &str, peer_id: &str, local: PathBuf, remote: String) -> SyncItemConfig {
        SyncItemConfig {
            id: id.into(),
            peer_id: peer_id.into(),
            local_path: local,
            remote_path: remote,
            mode: SyncMode::TwoWay,
            direction: None,
            enabled: true,
            deleted: false,
        }
    }

    #[test]
    fn sync_upload_download_and_delete() {
        let dir = tempdir().unwrap();
        let a_root = dir.path().join("a");
        let b_root = dir.path().join("b");
        fs::create_dir_all(&a_root).unwrap();
        fs::create_dir_all(&b_root).unwrap();
        fs::write(a_root.join("from-a.txt"), "hello a").unwrap();
        fs::write(b_root.join("from-b.txt"), "hello b").unwrap();

        let a_id = DeviceIdentity::generate().unwrap();
        let b_id = DeviceIdentity::generate().unwrap();
        let a_paths = ConfigPaths::new(dir.path().join("a-config"));
        let b_paths = ConfigPaths::new(dir.path().join("b-config"));
        a_paths.ensure().unwrap();
        b_paths.ensure().unwrap();

        let mut b_config = Config {
            device_id: "device-b".into(),
            device_name: "B".into(),
            listen_port: 0,
            ..Default::default()
        };
        let b_status = SyncStatusStore::new();
        let logger = Logger::new(&dir.path().join("logs"));
        let mut server = SyncServer::start(
            &b_id,
            b_paths.config_file.clone(),
            b_paths.clone(),
            0,
            b_status.clone(),
            logger,
        )
        .unwrap();
        b_config.listen_port = server.port();
        b_config.upsert_peer(PeerConfig {
            device_id: "device-a".into(),
            name: "A".into(),
            fingerprint: a_id.fingerprint().to_string(),
            host: "127.0.0.1".into(),
            port: 19527,
        });
        b_config
            .upsert_sync_item(make_item(
                "item-1",
                "device-a",
                b_root.clone(),
                a_root.display().to_string(),
            ))
            .unwrap();
        b_config.save(&b_paths.config_file).unwrap();

        let mut a_config = Config {
            device_id: "device-a".into(),
            device_name: "A".into(),
            listen_port: 19527,
            ..Default::default()
        };
        a_config.upsert_peer(PeerConfig {
            device_id: "device-b".into(),
            name: "B".into(),
            fingerprint: b_id.fingerprint().to_string(),
            host: "127.0.0.1".into(),
            port: server.port(),
        });
        let item = make_item(
            "item-1",
            "device-b",
            a_root.clone(),
            b_root.display().to_string(),
        );
        a_config.upsert_sync_item(item.clone()).unwrap();
        a_config.save(&a_paths.config_file).unwrap();

        let outcome = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert_eq!(outcome.uploaded, 1);
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(
            fs::read_to_string(a_root.join("from-b.txt")).unwrap(),
            "hello b"
        );
        assert_eq!(
            fs::read_to_string(b_root.join("from-a.txt")).unwrap(),
            "hello a"
        );

        // 删除 A 的文件 -> 同步删除 B
        fs::remove_file(a_root.join("from-a.txt")).unwrap();
        let outcome = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert!(outcome.deleted >= 1);
        assert!(!b_root.join("from-a.txt").exists());

        // 修改 B 的文件 -> 同步到 A
        fs::write(b_root.join("from-b.txt"), "hello b2").unwrap();
        let outcome = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(
            fs::read_to_string(a_root.join("from-b.txt")).unwrap(),
            "hello b2"
        );

        // B 改名 -> A 跟随改名（保持同一逻辑 ID）
        fs::rename(b_root.join("from-b.txt"), b_root.join("moved.txt")).unwrap();
        let outcome = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert_eq!(outcome.renamed, 1);
        assert!(!a_root.join("from-b.txt").exists());
        assert_eq!(
            fs::read_to_string(a_root.join("moved.txt")).unwrap(),
            "hello b2"
        );

        // 删除整棵目录（含文件与空子目录）：对端离线期间删除，恢复后不应把空目录同步回来
        fs::create_dir_all(a_root.join("tree").join("empty")).unwrap();
        fs::write(a_root.join("tree").join("sub.txt"), "tree file").unwrap();
        let _ = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert!(b_root.join("tree").join("sub.txt").exists());
        assert!(b_root.join("tree").join("empty").is_dir());

        // 模拟 B 离线：不执行同步，A 删除整个目录
        fs::remove_dir_all(a_root.join("tree")).unwrap();
        let outcome = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert!(outcome.deleted >= 2);
        assert!(!b_root.join("tree").exists());
        // 再同步一轮，确认空目录没有复活到删除端
        let _ = sync_item_once(&a_config, &a_paths, &a_id, &item).unwrap();
        assert!(!a_root.join("tree").exists());
        assert!(!b_root.join("tree").exists());

        // 镜像模式：B 多出的文件会被删除
        let mut mirror_item = item.clone();
        mirror_item.mode = SyncMode::Mirror;
        mirror_item.direction = Some(MirrorDirection::LocalToRemote);
        fs::write(b_root.join("extra.txt"), "extra").unwrap();
        let _ = sync_item_once(&a_config, &a_paths, &a_id, &mirror_item).unwrap();
        assert!(!b_root.join("extra.txt").exists());

        server.stop();
    }

    #[test]
    fn server_stays_silent_when_sync_disabled() {
        let dir = tempdir().unwrap();
        let identity = DeviceIdentity::generate().unwrap();
        let paths = ConfigPaths::new(dir.path().join("config"));
        paths.ensure().unwrap();
        Config {
            device_id: "device-b".into(),
            device_name: "B".into(),
            listen_port: 0,
            sync_enabled: false,
            ..Default::default()
        }
        .save(&paths.config_file)
        .unwrap();

        let server = SyncServer::start(
            &identity,
            paths.config_file.clone(),
            paths.clone(),
            0,
            SyncStatusStore::new(),
            Logger::new(&dir.path().join("logs")),
        )
        .unwrap();
        let port = server.port();
        // 端口仍被占用，但连接不会被回应
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        let err = transport::connect(
            SocketAddr::from(([127, 0, 0, 1], port)),
            &identity.fingerprint().to_string(),
            Duration::from_millis(800),
        )
        .expect_err("关闭同步时服务端不应完成握手");
        assert!(is_offline_error(&err), "对端不回应应按离线处理: {err}");
    }
}
