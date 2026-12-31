// LANSyncBox Lite 配对服务与连接端操作
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::BTreeMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::config::{Config, MirrorDirection, PeerConfig, SyncItemConfig, SyncMode};
use crate::discovery;
use crate::error::{Error, Result};
use crate::identity::{self, DeviceIdentity};
use crate::pairing::PairingSession;
use crate::protocol::{DiscoveryPacket, WireMessage, WireSyncItem};
use crate::transport::{self, ClientStream};

/// 连接端发现到的目标端。
#[derive(Debug, Clone)]
pub struct DiscoveredPeer {
    pub addr: SocketAddr,
    pub packet: DiscoveryPacket,
}

/// 目标端「进入连接模式」时启动的配对服务。
///
/// - UDP：应答连接端的探测；
/// - TCP + TLS：接受配对连接，校验 4 位码，允许浏览目录、创建同步项；
/// - 向导关闭时调用 `stop()`，校验码随之失效。
pub struct PairingServer {
    stop: Arc<AtomicBool>,
    tcp_port: u16,
    discovery_port: u16,
    code: String,
    created_items: Arc<Mutex<Vec<SyncItemConfig>>>,
    paired_peer: Arc<Mutex<Option<PeerConfig>>>,
    handles: Vec<JoinHandle<()>>,
}

impl PairingServer {
    pub fn start(
        identity: &DeviceIdentity,
        config: &Config,
        pairing_port: u16,
        discovery_port: u16,
        ttl: Duration,
    ) -> Result<Self> {
        let session = Arc::new(Mutex::new(PairingSession::new(ttl)));
        let code = session
            .lock()
            .map_err(|_| Error::Pairing("配对会话锁失败".into()))?
            .code()
            .to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let created_items = Arc::new(Mutex::new(Vec::new()));
        let paired_peer: Arc<Mutex<Option<PeerConfig>>> = Arc::new(Mutex::new(None));
        let session_token: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, pairing_port))?;
        listener.set_nonblocking(true)?;
        let tcp_port = listener.local_addr()?.port();

        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, discovery_port))?;
        udp.set_read_timeout(Some(Duration::from_millis(150)))?;
        udp.set_broadcast(true)?;
        let discovery_port = udp.local_addr()?.port();

        let udp_identity = identity.clone();
        let udp_device_id = config.device_id.clone();
        let udp_device_name = config.device_name.clone();
        let udp_stop = stop.clone();
        let udp_handle = thread::Builder::new()
            .name("lsb-lite-discovery".into())
            .spawn(move || {
                let response = DiscoveryPacket {
                    device_id: udp_device_id,
                    name: udp_device_name,
                    tcp_port,
                    fingerprint: udp_identity.fingerprint().to_string(),
                    pairing: true,
                    probe: false,
                };
                let mut buf = [0u8; 4096];
                while !udp_stop.load(Ordering::Relaxed) {
                    match udp.recv_from(&mut buf) {
                        Ok((len, addr)) => {
                            let Ok(packet) = DiscoveryPacket::decode(&buf[..len]) else {
                                continue;
                            };
                            if packet.probe && !packet.pairing {
                                if let Ok(bytes) = response.encode() {
                                    let _ = udp.send_to(&bytes, addr);
                                }
                            }
                        }
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        // Windows 上 UDP 可能收到 ICMP 触发的 ConnectionReset，不能因此让发现线程退出
                        Err(_) => thread::sleep(Duration::from_millis(50)),
                    }
                }
            })?;

        let tcp_identity = identity.clone();
        let tcp_device_id = config.device_id.clone();
        let tcp_device_name = config.device_name.clone();
        let tcp_sync_port = config.listen_port;
        let tcp_session = session.clone();
        let tcp_created = created_items.clone();
        let tcp_peer = paired_peer.clone();
        let tcp_token = session_token.clone();
        let tcp_stop = stop.clone();
        let tcp_handle = thread::Builder::new()
            .name("lsb-lite-pairing".into())
            .spawn(move || {
                let server_identity = ServerIdentity {
                    identity: &tcp_identity,
                    device_id: &tcp_device_id,
                    device_name: &tcp_device_name,
                    sync_port: tcp_sync_port,
                };
                while !tcp_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, addr)) => {
                            let _ = handle_connection_full(
                                stream,
                                addr,
                                &server_identity,
                                &tcp_session,
                                &tcp_created,
                                &tcp_peer,
                                &tcp_token,
                            );
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(15));
                        }
                        Err(_) => break,
                    }
                }
            })?;

        Ok(Self {
            stop,
            tcp_port,
            discovery_port,
            code,
            created_items,
            paired_peer,
            handles: vec![udp_handle, tcp_handle],
        })
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn tcp_port(&self) -> u16 {
        self.tcp_port
    }

    pub fn discovery_port(&self) -> u16 {
        self.discovery_port
    }

    pub fn created_items(&self) -> Vec<SyncItemConfig> {
        self.created_items
            .lock()
            .map(|items| items.clone())
            .unwrap_or_default()
    }

    pub fn paired_peer(&self) -> Option<PeerConfig> {
        self.paired_peer.lock().ok().and_then(|peer| peer.clone())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for PairingServer {
    fn drop(&mut self) {
        self.stop();
    }
}

type DirListing = (String, Option<String>, Vec<String>, Vec<String>);

fn list_dirs(path: &str) -> Result<DirListing> {
    let base = if path.trim().is_empty() {
        dirs::home_dir().ok_or_else(|| Error::Filesystem("无法获取用户目录".into()))?
    } else {
        PathBuf::from(path)
    };
    let entries = fs::read_dir(&base)?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if file_type.is_dir() {
            dirs.push(name);
        } else if file_type.is_file() {
            files.push(name);
        }
    }
    dirs.sort();
    files.sort();
    let parent = base.parent().map(|p| p.display().to_string());
    Ok((base.display().to_string(), parent, dirs, files))
}

/// 连接端广播探测，收集当前处于连接模式的目标端。
pub fn discover_peers(
    local: &Config,
    discovery_port: u16,
    timeout: Duration,
) -> Result<Vec<DiscoveredPeer>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let probe = DiscoveryPacket {
        device_id: local.device_id.clone(),
        name: local.device_name.clone(),
        tcp_port: local.listen_port,
        fingerprint: String::new(),
        pairing: false,
        probe: true,
    };
    let bytes = probe.encode()?;
    let targets = discovery::probe_targets(discovery_port);
    let send_probe = |socket: &UdpSocket| {
        for target in &targets {
            let _ = socket.send_to(&bytes, target);
        }
    };
    send_probe(&socket);

    socket.set_read_timeout(Some(Duration::from_millis(80)))?;
    let deadline = Instant::now() + timeout;
    let mut last_probe = Instant::now();
    let mut peers: BTreeMap<String, DiscoveredPeer> = BTreeMap::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        if last_probe.elapsed() >= Duration::from_millis(400) {
            send_probe(&socket);
            last_probe = Instant::now();
        }
        match socket.recv_from(&mut buf) {
            Ok((len, addr)) => {
                let Ok(packet) = DiscoveryPacket::decode(&buf[..len]) else {
                    continue;
                };
                if packet.probe || !packet.pairing || packet.device_id == local.device_id {
                    continue;
                }
                let peer_addr = SocketAddr::new(addr.ip(), packet.tcp_port);
                peers
                    .entry(packet.device_id.clone())
                    .or_insert(DiscoveredPeer {
                        addr: peer_addr,
                        packet,
                    });
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            // Windows 上向无监听地址发包后，recv_from 可能返回 ConnectionReset；
            // 这是瞬态错误，不能中断接收，否则会漏掉随后到达的目标端应答。
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
    Ok(peers.into_values().collect())
}

/// 连接端与目标端建立配对连接后的会话。
pub struct PairedConnection {
    stream: ClientStream,
    peer: PeerConfig,
    resume_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteListing {
    pub path: String,
    pub parent: Option<String>,
    pub dirs: Vec<String>,
    pub files: Vec<String>,
}

impl PairedConnection {
    /// 用 TLS 指纹 + 4 位校验码完成配对。
    pub fn connect(
        addr: SocketAddr,
        expected_fingerprint: &str,
        code: &str,
        local: &Config,
        identity: &DeviceIdentity,
        timeout: Duration,
    ) -> Result<Self> {
        let mut stream = transport::connect(addr, expected_fingerprint, timeout)?;
        transport::write_frame(
            &mut stream,
            &WireMessage::hello(
                local.device_id.clone(),
                local.device_name.clone(),
                identity.fingerprint().to_string(),
                false,
                local.listen_port,
            ),
        )?;
        let ack = transport::read_frame(&mut stream)?;
        ack.validate_hello()?;
        let WireMessage::HelloAck {
            device_id,
            name,
            fingerprint,
            accepted,
            listen_port,
            ..
        } = ack
        else {
            return Err(Error::Protocol("期望 HelloAck 消息".into()));
        };
        if !accepted {
            return Err(Error::Pairing("目标端拒绝连接".into()));
        }
        if !identity::constant_time_eq(
            fingerprint.trim().to_ascii_lowercase().as_bytes(),
            expected_fingerprint.trim().to_ascii_lowercase().as_bytes(),
        ) {
            return Err(Error::Pairing("目标端证书指纹与发现包不一致".into()));
        }

        transport::write_frame(
            &mut stream,
            &WireMessage::PairRequest {
                code: code.trim().to_string(),
            },
        )?;
        let response = transport::read_frame(&mut stream)?;
        let WireMessage::PairResponse {
            ok,
            message,
            session_token,
        } = response
        else {
            return Err(Error::Protocol("期望 PairResponse 消息".into()));
        };
        if !ok {
            return Err(Error::Pairing(if message.is_empty() {
                "校验码无效或已过期".into()
            } else {
                message
            }));
        }

        let peer = PeerConfig {
            device_id,
            name,
            fingerprint: fingerprint.trim().to_ascii_lowercase(),
            host: addr.ip().to_string(),
            // 目标端在 HelloAck 里告知同步服务端口；旧对端未提供时退回连接端口
            port: if listen_port > 0 {
                listen_port
            } else {
                addr.port()
            },
        };
        Ok(Self {
            stream,
            peer,
            resume_token: session_token,
        })
    }

    /// 使用配对成功后签发的会话令牌恢复连接（无需再次输入校验码）。
    pub fn resume(
        addr: SocketAddr,
        expected_fingerprint: &str,
        expected_device_id: &str,
        resume_token: &str,
        local: &Config,
        identity: &DeviceIdentity,
        timeout: Duration,
    ) -> Result<Self> {
        let mut stream = transport::connect(addr, expected_fingerprint, timeout)?;
        transport::write_frame(
            &mut stream,
            &WireMessage::hello_resume(
                local.device_id.clone(),
                local.device_name.clone(),
                identity.fingerprint().to_string(),
                false,
                local.listen_port,
                resume_token,
            ),
        )?;
        let ack = transport::read_frame(&mut stream)?;
        ack.validate_hello()?;
        let WireMessage::HelloAck {
            device_id,
            name,
            fingerprint,
            accepted,
            listen_port,
            ..
        } = ack
        else {
            return Err(Error::Protocol("期望 HelloAck 消息".into()));
        };
        if !accepted {
            return Err(Error::Pairing("目标端拒绝恢复连接".into()));
        }
        if !identity::constant_time_eq(
            fingerprint.trim().to_ascii_lowercase().as_bytes(),
            expected_fingerprint.trim().to_ascii_lowercase().as_bytes(),
        ) {
            return Err(Error::Pairing("目标端证书指纹与配对时不一致".into()));
        }
        if !device_id.eq_ignore_ascii_case(expected_device_id) {
            return Err(Error::Pairing("目标端设备身份与配对时不一致".into()));
        }
        let peer = PeerConfig {
            device_id,
            name,
            fingerprint: fingerprint.trim().to_ascii_lowercase(),
            host: addr.ip().to_string(),
            port: if listen_port > 0 {
                listen_port
            } else {
                addr.port()
            },
        };
        Ok(Self {
            stream,
            peer,
            resume_token: Some(resume_token.to_string()),
        })
    }

    pub fn peer(&self) -> &PeerConfig {
        &self.peer
    }

    pub fn resume_token(&self) -> Option<&str> {
        self.resume_token.as_deref()
    }

    /// 浏览目标端目录；空路径表示目标端用户目录。
    pub fn list_dirs(&mut self, path: &str) -> Result<RemoteListing> {
        transport::write_frame(
            &mut self.stream,
            &WireMessage::ListDirsRequest {
                path: path.to_string(),
            },
        )?;
        match transport::read_frame(&mut self.stream)? {
            WireMessage::ListDirsResponse {
                path,
                parent,
                dirs,
                files,
            } => Ok(RemoteListing {
                path,
                parent,
                dirs,
                files,
            }),
            WireMessage::Error { message } => Err(Error::Protocol(message)),
            other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
        }
    }

    /// 把同步项配置发送给目标端保存。
    pub fn create_sync_item(&mut self, item: &SyncItemConfig) -> Result<()> {
        item.validate()?;
        transport::write_frame(
            &mut self.stream,
            &WireMessage::CreateSyncItemRequest {
                item: wire_from_config(item),
            },
        )?;
        match transport::read_frame(&mut self.stream)? {
            WireMessage::CreateSyncItemResponse { ok, message } => {
                if ok {
                    Ok(())
                } else {
                    Err(Error::Pairing(if message.is_empty() {
                        "目标端拒绝同步项".into()
                    } else {
                        message
                    }))
                }
            }
            WireMessage::Error { message } => Err(Error::Protocol(message)),
            other => Err(Error::Protocol(format!("未知响应: {other:?}"))),
        }
    }
}

pub fn wire_from_config(item: &SyncItemConfig) -> WireSyncItem {
    WireSyncItem {
        id: item.id.clone(),
        peer_id: item.peer_id.clone(),
        local_path: item.local_path.display().to_string(),
        remote_path: item.remote_path.clone(),
        mode: item.mode.as_str().to_string(),
        direction: item.direction.map(|d| d.as_str().to_string()),
        enabled: item.enabled,
    }
}

pub fn config_from_wire(item: &WireSyncItem) -> Result<SyncItemConfig> {
    let mode = SyncMode::parse(&item.mode)?;
    let direction = match item.direction.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(MirrorDirection::parse(raw)?),
        _ => None,
    };
    let config = SyncItemConfig {
        id: item.id.clone(),
        peer_id: item.peer_id.clone(),
        local_path: PathBuf::from(&item.local_path),
        remote_path: item.remote_path.clone(),
        mode,
        direction,
        enabled: item.enabled,
        deleted: false,
    };
    config.validate()?;
    Ok(config)
}

/// 目标端收到连接端发来的同步项后，构造本机对应的同步项（路径互换、镜像方向取反）。
pub fn mirror_item_for_target(
    initiator_item: &SyncItemConfig,
    initiator_device_id: &str,
) -> SyncItemConfig {
    let direction = initiator_item.direction.map(|d| match d {
        MirrorDirection::LocalToRemote => MirrorDirection::RemoteToLocal,
        MirrorDirection::RemoteToLocal => MirrorDirection::LocalToRemote,
    });
    SyncItemConfig {
        id: initiator_item.id.clone(),
        peer_id: initiator_device_id.to_string(),
        local_path: PathBuf::from(&initiator_item.remote_path),
        remote_path: initiator_item.local_path.display().to_string(),
        mode: initiator_item.mode,
        direction,
        enabled: initiator_item.enabled,
        deleted: false,
    }
}

struct ServerIdentity<'a> {
    identity: &'a DeviceIdentity,
    device_id: &'a str,
    device_name: &'a str,
    sync_port: u16,
}

/// 目标端处理配对连接：握手、校验码、目录浏览、创建同步项。
fn handle_connection_full(
    tcp: TcpStream,
    peer_addr: SocketAddr,
    server: &ServerIdentity<'_>,
    session: &Arc<Mutex<PairingSession>>,
    created_items: &Arc<Mutex<Vec<SyncItemConfig>>>,
    paired_peer: &Arc<Mutex<Option<PeerConfig>>>,
    session_token: &Arc<Mutex<Option<String>>>,
) -> Result<()> {
    let mut stream = transport::accept(tcp, server.identity, Duration::from_secs(3))?;
    let hello = transport::read_frame(&mut stream)?;
    hello.validate_hello()?;
    let WireMessage::Hello {
        device_id: peer_device_id,
        name: peer_name,
        fingerprint: peer_fingerprint,
        listen_port,
        resume_token,
        ..
    } = hello
    else {
        return Err(Error::Protocol("期望 Hello 消息".into()));
    };
    if peer_device_id.trim().is_empty() {
        return Err(Error::Protocol("Hello 缺少设备 ID".into()));
    }

    let resume_token = resume_token.filter(|token| !token.trim().is_empty());
    if let Some(token) = &resume_token {
        let token_ok = session_token
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .map(|stored| identity::constant_time_eq(stored.as_bytes(), token.trim().as_bytes()))
            .unwrap_or(false);
        let peer_ok = paired_peer
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .map(|peer| {
                peer.device_id == peer_device_id
                    && peer
                        .fingerprint
                        .eq_ignore_ascii_case(peer_fingerprint.trim())
            })
            .unwrap_or(false);
        if !token_ok || !peer_ok {
            let _ = transport::write_frame(
                &mut stream,
                &WireMessage::hello_ack(
                    server.device_id,
                    server.device_name,
                    server.identity.fingerprint().to_string(),
                    false,
                    server.sync_port,
                ),
            );
            return Ok(());
        }
    }

    transport::write_frame(
        &mut stream,
        &WireMessage::hello_ack(
            server.device_id,
            server.device_name,
            server.identity.fingerprint().to_string(),
            true,
            server.sync_port,
        ),
    )?;

    if resume_token.is_none() {
        let request = transport::read_frame(&mut stream)?;
        let WireMessage::PairRequest { code } = request else {
            return Err(Error::Protocol("期望 PairRequest 消息".into()));
        };
        let verified = session
            .lock()
            .map_err(|_| Error::Pairing("配对会话锁失败".into()))?
            .verify(&code);
        if !verified {
            let _ = transport::write_frame(
                &mut stream,
                &WireMessage::PairResponse {
                    ok: false,
                    message: "校验码无效或已过期".into(),
                    session_token: None,
                },
            );
            return Ok(());
        }

        let token = uuid::Uuid::new_v4().to_string();
        if let Ok(mut slot) = session_token.lock() {
            *slot = Some(token.clone());
        }
        if let Ok(mut slot) = paired_peer.lock() {
            *slot = Some(PeerConfig {
                device_id: peer_device_id.clone(),
                name: peer_name.clone(),
                fingerprint: peer_fingerprint.trim().to_ascii_lowercase(),
                host: peer_addr.ip().to_string(),
                port: listen_port,
            });
        }
        transport::write_frame(
            &mut stream,
            &WireMessage::PairResponse {
                ok: true,
                message: String::new(),
                session_token: Some(token),
            },
        )?;
    }

    loop {
        let message = match transport::read_frame(&mut stream) {
            Ok(message) => message,
            Err(_) => break,
        };
        match message {
            WireMessage::ListDirsRequest { path } => match list_dirs(&path) {
                Ok((path, parent, dirs, files)) => {
                    transport::write_frame(
                        &mut stream,
                        &WireMessage::ListDirsResponse {
                            path,
                            parent,
                            dirs,
                            files,
                        },
                    )?;
                }
                Err(err) => {
                    transport::write_frame(
                        &mut stream,
                        &WireMessage::Error {
                            message: err.to_string(),
                        },
                    )?;
                }
            },
            WireMessage::CreateSyncItemRequest { item } => {
                match config_from_wire(&item) {
                    Ok(item) => {
                        // 目标端保存的是本机视角：路径互换、镜像方向取反
                        let target_item = mirror_item_for_target(&item, &peer_device_id);
                        if let Ok(mut items) = created_items.lock() {
                            items.push(target_item);
                        }
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::CreateSyncItemResponse {
                                ok: true,
                                message: String::new(),
                            },
                        )?;
                    }
                    Err(err) => {
                        transport::write_frame(
                            &mut stream,
                            &WireMessage::CreateSyncItemResponse {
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
                        message: "不支持的配对消息".into(),
                    },
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn target_config() -> Config {
        Config {
            device_id: "target-device".into(),
            device_name: "目标端".into(),
            listen_port: 0,
            ..Default::default()
        }
    }

    fn initiator_config() -> Config {
        Config {
            device_id: "initiator-device".into(),
            device_name: "连接端".into(),
            listen_port: 19527,
            ..Default::default()
        }
    }

    #[test]
    fn discovery_pair_browse_and_create_item() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("docs")).unwrap();
        fs::write(dir.path().join("docs").join("a.txt"), "a").unwrap();

        let target_id = DeviceIdentity::generate().unwrap();
        let initiator_id = DeviceIdentity::generate().unwrap();
        let target = target_config();
        let initiator = initiator_config();
        let mut server =
            PairingServer::start(&target_id, &target, 0, 0, Duration::from_secs(30)).unwrap();

        let peers = discover_peers(
            &initiator,
            server.discovery_port(),
            Duration::from_millis(600),
        )
        .unwrap();
        assert_eq!(peers.len(), 1);
        let peer = &peers[0];
        assert_eq!(peer.packet.device_id, "target-device");
        assert_eq!(peer.packet.fingerprint, target_id.fingerprint());
        assert_eq!(peer.addr.port(), server.tcp_port());

        let wrong = if server.code() == "0000" {
            "0001"
        } else {
            "0000"
        };
        assert!(PairedConnection::connect(
            peer.addr,
            &peer.packet.fingerprint,
            wrong,
            &initiator,
            &initiator_id,
            Duration::from_secs(2),
        )
        .is_err());

        let mut conn = PairedConnection::connect(
            peer.addr,
            &peer.packet.fingerprint,
            server.code(),
            &initiator,
            &initiator_id,
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(conn.peer().device_id, "target-device");
        assert_eq!(conn.peer().fingerprint, target_id.fingerprint());

        let listing = conn.list_dirs(&dir.path().to_string_lossy()).unwrap();
        assert_eq!(listing.dirs, vec!["docs"]);
        assert!(listing.files.is_empty());
        assert!(listing.parent.is_some());

        let item = SyncItemConfig {
            id: "item-1".into(),
            peer_id: "target-device".into(),
            local_path: dir.path().join("local"),
            remote_path: dir.path().join("docs").display().to_string(),
            mode: SyncMode::TwoWay,
            direction: None,
            enabled: true,
            deleted: false,
        };
        conn.create_sync_item(&item).unwrap();
        drop(conn);
        server.stop();

        let peer_record = server.paired_peer().unwrap();
        assert_eq!(peer_record.device_id, "initiator-device");
        assert_eq!(peer_record.port, 19527);

        let created = server.created_items();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].id, "item-1");
        assert_eq!(created[0].peer_id, "initiator-device");
        assert_eq!(
            created[0].local_path.display().to_string(),
            item.remote_path
        );
        assert_eq!(
            created[0].remote_path,
            item.local_path.display().to_string()
        );
    }
}
