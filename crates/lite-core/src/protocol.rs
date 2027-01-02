// LANSyncBox Lite 通信协议定义
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// 协议标识：Lite 与标准版彻底隔离，收到标准版握手直接拒绝。
pub const PROTOCOL_ID: &str = "lansyncbox-lite";
/// v3：配对流程支持目标端本地选择目录与双端确认。
pub const PROTOCOL_VERSION: u16 = 3;

/// UDP 发现专用端口，避开标准版 9527/9528-9537。
pub const DISCOVERY_PORT: u16 = 19528;
/// 配对服务 TCP 端口；与同步服务端口分开，配对时同步服务仍可常驻。
pub const PAIRING_PORT: u16 = 19529;
/// UDP 发现包前缀；标准版广播没有这个前缀，双方不会互相解析。
pub const DISCOVERY_MAGIC: &[u8] = b"LSBLITE_DISCOVERY_V1\n";
/// 单帧最大 4 MiB，避免异常长度导致内存占用。
pub const MAX_FRAME_SIZE: usize = 4 * 1024 * 1024;

/// 配对阶段 UDP 广播/应答包。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryPacket {
    pub device_id: String,
    pub name: String,
    pub tcp_port: u16,
    pub fingerprint: String,
    /// 是否处于「创建连接」、等待被加入的状态。
    pub pairing: bool,
    /// true 表示连接端发出的探测请求；false 表示目标端应答/广播。
    #[serde(default)]
    pub probe: bool,
}

impl DiscoveryPacket {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let payload = serde_json::to_vec(self)?;
        let mut out = Vec::with_capacity(DISCOVERY_MAGIC.len() + payload.len());
        out.extend_from_slice(DISCOVERY_MAGIC);
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode(data: &[u8]) -> Result<Self> {
        let Some(payload) = data.strip_prefix(DISCOVERY_MAGIC) else {
            return Err(Error::Protocol("不是 Lite 发现包".into()));
        };
        let packet: DiscoveryPacket = serde_json::from_slice(payload)?;
        if packet.device_id.trim().is_empty() {
            return Err(Error::Protocol("发现包缺少设备 ID".into()));
        }
        Ok(packet)
    }
}

/// 配对后 TCP/TLS 连接上的应用层消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireMessage {
    Hello {
        protocol_id: String,
        protocol_version: u16,
        device_id: String,
        name: String,
        fingerprint: String,
        pairing: bool,
        #[serde(default)]
        listen_port: u16,
        /// 已通过校验码配对后用于恢复连接的会话令牌。
        #[serde(default)]
        resume_token: Option<String>,
    },
    HelloAck {
        protocol_id: String,
        protocol_version: u16,
        device_id: String,
        name: String,
        fingerprint: String,
        accepted: bool,
        #[serde(default)]
        listen_port: u16,
    },
    PairRequest {
        code: String,
    },
    PairResponse {
        ok: bool,
        message: String,
        /// 配对成功后签发的会话令牌，用于后续目录浏览/创建同步项时恢复连接。
        #[serde(default)]
        session_token: Option<String>,
    },
    ListDirsRequest {
        path: String,
    },
    ListDirsResponse {
        path: String,
        #[serde(default)]
        parent: Option<String>,
        dirs: Vec<String>,
        files: Vec<String>,
    },
    CreateSyncItemRequest {
        item: WireSyncItem,
    },
    CreateSyncItemResponse {
        ok: bool,
        message: String,
    },
    /// 加入连接端选择好本地目录与同步方式后，通知目标端开始选择目标目录。
    PrepareSyncItemRequest {
        local_path: String,
        mode: String,
        direction: Option<String>,
    },
    PrepareSyncItemResponse {
        ok: bool,
        message: String,
    },
    /// 加入连接端轮询目标端选目录进度，以及目标端确认后的最终同步项。
    PairingStatusRequest,
    PairingStatusResponse {
        #[serde(default)]
        draft_active: bool,
        #[serde(default)]
        remote_path: Option<String>,
        #[serde(default)]
        completed_item: Option<WireSyncItem>,
    },
    /// 加入连接端取消当前选目录流程，让目标端回到校验码界面。
    ResetPairingRequest,
    ResetPairingResponse {
        ok: bool,
        message: String,
    },
    /// 加入连接端取消本次添加配置，通知目标端结束配对并返回主界面。
    CancelPairingRequest,
    CancelPairingResponse {
        ok: bool,
        message: String,
    },
    /// 同步连接：请求目标端某个同步项的当前文件摘要与墓碑。
    SyncListRequest {
        item_id: String,
    },
    SyncListResponse {
        item_id: String,
        entries: Vec<WireFileEntry>,
        #[serde(default)]
        tombstones: Vec<WireTombstone>,
    },
    /// 上传：控制帧 -> UploadReady -> 原始字节流 -> UploadResult
    UploadStart {
        item_id: String,
        id: String,
        path: String,
        size: u64,
        hash: String,
        mtime: f64,
        changed_at: f64,
    },
    UploadReady {
        ok: bool,
        message: String,
    },
    UploadResult {
        ok: bool,
        message: String,
    },
    /// 在目标端创建空目录。
    CreateDirRequest {
        item_id: String,
        id: String,
        path: String,
        changed_at: f64,
    },
    CreateDirResult {
        ok: bool,
        message: String,
    },
    /// 下载：DownloadRequest -> DownloadStart -> 原始字节流 -> DownloadAck
    DownloadRequest {
        item_id: String,
        path: String,
    },
    DownloadStart {
        ok: bool,
        id: String,
        size: u64,
        hash: String,
        mtime: f64,
        changed_at: f64,
        message: String,
    },
    DownloadAck {
        ok: bool,
    },
    /// 删除：双向要求 id + path + hash 三码一致；镜像模式下 id/hash 为空，按路径删除。
    DeleteRequest {
        item_id: String,
        id: String,
        path: String,
        hash: String,
    },
    DeleteResult {
        ok: bool,
        message: String,
    },
    /// 主动端处理完远端墓碑后回执，目标端据此清理墓碑。
    TombstoneResult {
        item_id: String,
        id: String,
        path: String,
        hash: String,
        ok: bool,
    },
    /// 同路径同内容但 ID 不同：请求目标端采用主动端的逻辑 ID。
    AdoptRequest {
        item_id: String,
        id: String,
        path: String,
        hash: String,
        changed_at: f64,
    },
    AdoptResult {
        ok: bool,
        message: String,
    },
    /// 同一逻辑 ID 改名：把目标端的 from 改名为 to。
    RenameRequest {
        item_id: String,
        id: String,
        from: String,
        to: String,
        hash: String,
        changed_at: f64,
    },
    RenameResult {
        ok: bool,
        message: String,
    },
    /// 删除整个同步项（双端配置同步移除）。
    DeleteItemRequest {
        item_id: String,
    },
    DeleteItemResult {
        ok: bool,
        message: String,
    },
    Error {
        message: String,
    },
}

/// 同步连接中传输的文件摘要。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireFileEntry {
    pub id: String,
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: f64,
    pub changed_at: f64,
}

/// 同步连接中传输的删除墓碑（三码：id + path + hash）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireTombstone {
    pub id: String,
    pub path: String,
    pub hash: String,
}

/// 通过协议传输的同步项配置（与 `config::SyncItemConfig` 对应）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireSyncItem {
    pub id: String,
    pub peer_id: String,
    pub local_path: String,
    pub remote_path: String,
    pub mode: String,
    pub direction: Option<String>,
    pub enabled: bool,
}

impl WireMessage {
    pub fn hello(
        device_id: impl Into<String>,
        name: impl Into<String>,
        fingerprint: impl Into<String>,
        pairing: bool,
        listen_port: u16,
    ) -> Self {
        WireMessage::Hello {
            protocol_id: PROTOCOL_ID.to_string(),
            protocol_version: PROTOCOL_VERSION,
            device_id: device_id.into(),
            name: name.into(),
            fingerprint: fingerprint.into(),
            pairing,
            listen_port,
            resume_token: None,
        }
    }

    /// 使用配对会话令牌恢复连接（无需再次输入校验码）。
    pub fn hello_resume(
        device_id: impl Into<String>,
        name: impl Into<String>,
        fingerprint: impl Into<String>,
        pairing: bool,
        listen_port: u16,
        resume_token: impl Into<String>,
    ) -> Self {
        WireMessage::Hello {
            protocol_id: PROTOCOL_ID.to_string(),
            protocol_version: PROTOCOL_VERSION,
            device_id: device_id.into(),
            name: name.into(),
            fingerprint: fingerprint.into(),
            pairing,
            listen_port,
            resume_token: Some(resume_token.into()),
        }
    }

    pub fn hello_ack(
        device_id: impl Into<String>,
        name: impl Into<String>,
        fingerprint: impl Into<String>,
        accepted: bool,
        listen_port: u16,
    ) -> Self {
        WireMessage::HelloAck {
            protocol_id: PROTOCOL_ID.to_string(),
            protocol_version: PROTOCOL_VERSION,
            device_id: device_id.into(),
            name: name.into(),
            fingerprint: fingerprint.into(),
            accepted,
            listen_port,
        }
    }

    /// 校验握手消息是否来自 Lite 且版本一致。
    pub fn validate_hello(&self) -> Result<()> {
        match self {
            WireMessage::Hello {
                protocol_id,
                protocol_version,
                ..
            }
            | WireMessage::HelloAck {
                protocol_id,
                protocol_version,
                ..
            } => {
                if protocol_id != PROTOCOL_ID {
                    return Err(Error::Protocol(format!(
                        "协议不匹配: 期望 {PROTOCOL_ID}, 收到 {protocol_id}"
                    )));
                }
                if *protocol_version != PROTOCOL_VERSION {
                    return Err(Error::Protocol(format!(
                        "协议版本不匹配: 期望 {PROTOCOL_VERSION}, 收到 {protocol_version}"
                    )));
                }
                Ok(())
            }
            _ => Err(Error::Protocol("当前消息不是握手消息".into())),
        }
    }
}

/// 编码长度前缀帧：4 字节大端长度 + JSON 负载。
pub fn encode_frame(message: &WireMessage) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(message)?;
    if payload.len() > MAX_FRAME_SIZE {
        return Err(Error::Protocol("消息超过最大帧长度".into()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// 解码一帧，返回消息与消耗的字节数。
pub fn decode_frame(data: &[u8]) -> Result<(WireMessage, usize)> {
    if data.len() < 4 {
        return Err(Error::Protocol("帧长度不足".into()));
    }
    let len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(Error::Protocol("帧长度超过上限".into()));
    }
    if data.len() < 4 + len {
        return Err(Error::Protocol("帧数据不完整".into()));
    }
    let message: WireMessage = serde_json::from_slice(&data[4..4 + len])?;
    Ok((message, 4 + len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_roundtrip_and_magic_isolation() {
        let packet = DiscoveryPacket {
            device_id: "dev-1".into(),
            name: "书房电脑".into(),
            tcp_port: 19527,
            fingerprint: "ab".repeat(32),
            pairing: true,
            probe: false,
        };
        let encoded = packet.encode().unwrap();
        assert!(encoded.starts_with(DISCOVERY_MAGIC));
        assert_eq!(DiscoveryPacket::decode(&encoded).unwrap(), packet);

        // 标准版广播包没有 Lite magic，必须拒绝
        let standard = br#"{"room_code":"123456","port":9527}"#;
        assert!(DiscoveryPacket::decode(standard).is_err());
    }

    #[test]
    fn frame_roundtrip_and_validation() {
        let msg = WireMessage::hello("dev-1", "书房电脑", "ff".repeat(32), false, 19527);
        msg.validate_hello().unwrap();
        let bytes = encode_frame(&msg).unwrap();
        let (decoded, consumed) = decode_frame(&bytes).unwrap();
        assert_eq!(decoded, msg);
        assert_eq!(consumed, bytes.len());

        let standard = WireMessage::Hello {
            protocol_id: "lansyncbox".into(),
            protocol_version: 1,
            device_id: "x".into(),
            name: "x".into(),
            fingerprint: String::new(),
            pairing: false,
            listen_port: 0,
            resume_token: None,
        };
        assert!(standard.validate_hello().is_err());
    }

    #[test]
    fn rejects_incomplete_and_oversized_frames() {
        assert!(decode_frame(&[0, 0]).is_err());
        let mut huge = Vec::new();
        huge.extend_from_slice(&((MAX_FRAME_SIZE + 1) as u32).to_be_bytes());
        assert!(decode_frame(&huge).is_err());
        let bytes = encode_frame(&WireMessage::Error {
            message: "x".into(),
        })
        .unwrap();
        assert!(decode_frame(&bytes[..bytes.len() - 1]).is_err());
    }
}
