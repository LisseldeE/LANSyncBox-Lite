// LANSyncBox Lite 配置读写模块
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::{APP_DISPLAY_NAME, CONFIG_DIR_NAME};

/// Lite 默认 TCP 同步端口（与标准版 9527 错开）。
pub const DEFAULT_TCP_PORT: u16 = 19527;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    TwoWay,
    Mirror,
}

impl SyncMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SyncMode::TwoWay => "two_way",
            SyncMode::Mirror => "mirror",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "two_way" | "twoway" | "双向" => Ok(SyncMode::TwoWay),
            "mirror" | "镜像" => Ok(SyncMode::Mirror),
            other => Err(Error::Config(format!("未知同步模式: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorDirection {
    LocalToRemote,
    RemoteToLocal,
}

impl MirrorDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            MirrorDirection::LocalToRemote => "local_to_remote",
            MirrorDirection::RemoteToLocal => "remote_to_local",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local_to_remote" | "local->remote" | "本机到目标端" => {
                Ok(MirrorDirection::LocalToRemote)
            }
            "remote_to_local" | "remote->local" | "目标端到本机" => {
                Ok(MirrorDirection::RemoteToLocal)
            }
            other => Err(Error::Config(format!("未知镜像方向: {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerConfig {
    pub device_id: String,
    pub name: String,
    pub fingerprint: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncItemConfig {
    pub id: String,
    pub peer_id: String,
    pub local_path: PathBuf,
    pub remote_path: String,
    pub mode: SyncMode,
    pub direction: Option<MirrorDirection>,
    pub enabled: bool,
    /// 删除墓碑：本端已删除但尚未通知目标端，调度器会继续尝试同步删除。
    #[serde(default)]
    pub deleted: bool,
}

impl SyncItemConfig {
    /// 镜像模式必须指定方向；双向模式方向无意义。
    pub fn validate(&self) -> Result<()> {
        if self.peer_id.trim().is_empty() {
            return Err(Error::Config("同步项缺少目标设备".into()));
        }
        if self.local_path.as_os_str().is_empty() {
            return Err(Error::Config("同步项缺少本地目录".into()));
        }
        if self.remote_path.trim().is_empty() {
            return Err(Error::Config("同步项缺少目标目录".into()));
        }
        if self.mode == SyncMode::Mirror && self.direction.is_none() {
            return Err(Error::Config("镜像同步项必须指定方向".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub device_id: String,
    pub device_name: String,
    pub listen_port: u16,
    pub autostart: bool,
    /// 是否启用系统通知（默认开启）。
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// 界面与通知语言：zh-CN 或 en-US。
    #[serde(default = "default_language")]
    pub language: String,
    /// 全局同步开关：关闭后不参与任何同步（默认开启）。
    #[serde(default = "default_true")]
    pub sync_enabled: bool,
    /// 是否尚未完成首次运行配置向导。
    #[serde(default = "default_true")]
    pub first_run: bool,
    pub peers: Vec<PeerConfig>,
    pub sync_items: Vec<SyncItemConfig>,
}

fn default_true() -> bool {
    true
}

fn default_language() -> String {
    "zh-CN".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            device_id: Uuid::new_v4().to_string(),
            device_name: default_device_name(),
            listen_port: DEFAULT_TCP_PORT,
            autostart: true,
            notifications: true,
            language: default_language(),
            sync_enabled: true,
            first_run: true,
            peers: Vec::new(),
            sync_items: Vec::new(),
        }
    }
}

impl Config {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load(path)
        } else {
            let config = Self::default();
            config.save(path)?;
            Ok(config)
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        Self::parse_ini(&text)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("ini.tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            use std::io::Write;
            file.write_all(self.to_ini().as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn peer(&self, device_id: &str) -> Option<&PeerConfig> {
        self.peers.iter().find(|p| p.device_id == device_id)
    }

    pub fn upsert_peer(&mut self, peer: PeerConfig) {
        if let Some(slot) = self
            .peers
            .iter_mut()
            .find(|p| p.device_id == peer.device_id)
        {
            *slot = peer;
        } else {
            self.peers.push(peer);
        }
    }

    pub fn remove_peer(&mut self, device_id: &str) -> bool {
        let before = self.peers.len();
        self.peers.retain(|p| p.device_id != device_id);
        self.peers.len() != before
    }

    pub fn sync_item(&self, id: &str) -> Option<&SyncItemConfig> {
        self.sync_items.iter().find(|item| item.id == id)
    }

    pub fn upsert_sync_item(&mut self, item: SyncItemConfig) -> Result<()> {
        item.validate()?;
        if let Some(slot) = self.sync_items.iter_mut().find(|i| i.id == item.id) {
            *slot = item;
        } else {
            self.sync_items.push(item);
        }
        Ok(())
    }

    pub fn remove_sync_item(&mut self, id: &str) -> bool {
        let before = self.sync_items.len();
        self.sync_items.retain(|item| item.id != id);
        self.sync_items.len() != before
    }

    pub fn to_ini(&self) -> String {
        let mut out = String::new();
        out.push_str("[device]\n");
        out.push_str(&format!("id={}\n", self.device_id));
        out.push_str(&format!("name={}\n", self.device_name));
        out.push_str(&format!("listen_port={}\n", self.listen_port));
        out.push_str(&format!("autostart={}\n", self.autostart));
        out.push_str(&format!("notifications={}\n", self.notifications));
        out.push_str(&format!("language={}\n", self.language));
        out.push_str(&format!("sync_enabled={}\n", self.sync_enabled));
        out.push_str(&format!("first_run={}\n", self.first_run));

        let mut peers: Vec<&PeerConfig> = self.peers.iter().collect();
        peers.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        for peer in peers {
            out.push_str(&format!("\n[peer:{}]\n", peer.device_id));
            out.push_str(&format!("name={}\n", peer.name));
            out.push_str(&format!("fingerprint={}\n", peer.fingerprint));
            out.push_str(&format!("host={}\n", peer.host));
            out.push_str(&format!("port={}\n", peer.port));
        }

        let mut items: Vec<&SyncItemConfig> = self.sync_items.iter().collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        for item in items {
            out.push_str(&format!("\n[sync:{}]\n", item.id));
            out.push_str(&format!("peer_id={}\n", item.peer_id));
            out.push_str(&format!("local_path={}\n", item.local_path.display()));
            out.push_str(&format!("remote_path={}\n", item.remote_path));
            out.push_str(&format!("mode={}\n", item.mode.as_str()));
            if let Some(direction) = item.direction {
                out.push_str(&format!("direction={}\n", direction.as_str()));
            }
            out.push_str(&format!("enabled={}\n", item.enabled));
            if item.deleted {
                out.push_str("deleted=true\n");
            }
        }
        out
    }

    pub fn parse_ini(text: &str) -> Result<Self> {
        let mut device_id = None;
        let mut device_name = None;
        let mut listen_port = DEFAULT_TCP_PORT;
        let mut autostart = true;
        let mut notifications = true;
        let mut language = default_language();
        let mut sync_enabled = true;
        // 旧配置没有该字段时视为已完成首次向导，避免升级后突然弹出
        let mut first_run = false;
        let mut peers = Vec::new();
        let mut sync_items = Vec::new();

        let mut section = String::new();
        let mut current: Vec<(String, String)> = Vec::new();

        let flush = |section: &str,
                     current: &mut Vec<(String, String)>,
                     peers: &mut Vec<PeerConfig>,
                     sync_items: &mut Vec<SyncItemConfig>|
         -> Result<()> {
            if current.is_empty() {
                return Ok(());
            }
            let get = |key: &str| -> Option<&str> {
                current
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
            };
            if let Some(id) = section.strip_prefix("peer:") {
                peers.push(PeerConfig {
                    device_id: id.to_string(),
                    name: get("name").unwrap_or_default().to_string(),
                    fingerprint: get("fingerprint").unwrap_or_default().to_string(),
                    host: get("host").unwrap_or_default().to_string(),
                    port: get("port")
                        .unwrap_or("0")
                        .parse()
                        .map_err(|_| Error::Config("目标端端口无效".into()))?,
                });
            } else if let Some(id) = section.strip_prefix("sync:") {
                let mode = SyncMode::parse(get("mode").unwrap_or("two_way"))?;
                let direction = match get("direction") {
                    Some(raw) if !raw.trim().is_empty() => Some(MirrorDirection::parse(raw)?),
                    _ => None,
                };
                let item = SyncItemConfig {
                    id: id.to_string(),
                    peer_id: get("peer_id").unwrap_or_default().to_string(),
                    local_path: PathBuf::from(get("local_path").unwrap_or_default()),
                    remote_path: get("remote_path").unwrap_or_default().to_string(),
                    mode,
                    direction,
                    enabled: get("enabled").map(parse_bool).transpose()?.unwrap_or(true),
                    deleted: get("deleted").map(parse_bool).transpose()?.unwrap_or(false),
                };
                item.validate()?;
                sync_items.push(item);
            }
            current.clear();
            Ok(())
        };

        for (line_no, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                flush(&section, &mut current, &mut peers, &mut sync_items)?;
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(Error::Config(format!(
                    "config.ini 第 {} 行格式无效",
                    line_no + 1
                )));
            };
            let key = key.trim().to_string();
            let value = value.trim().to_string();
            if section == "device" {
                match key.as_str() {
                    "id" => device_id = Some(value),
                    "name" => device_name = Some(value),
                    "listen_port" => {
                        listen_port = value
                            .parse()
                            .map_err(|_| Error::Config("监听端口无效".into()))?;
                    }
                    "autostart" => autostart = parse_bool(&value)?,
                    "notifications" => notifications = parse_bool(&value)?,
                    "language" => language = value.trim().to_string(),
                    "sync_enabled" => sync_enabled = parse_bool(&value)?,
                    "first_run" => first_run = parse_bool(&value)?,
                    _ => {}
                }
            } else {
                current.push((key, value));
            }
        }
        flush(&section, &mut current, &mut peers, &mut sync_items)?;

        let mut config = Config {
            device_id: device_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            device_name: device_name.unwrap_or_else(default_device_name),
            listen_port,
            autostart,
            notifications,
            language,
            sync_enabled,
            first_run,
            peers,
            sync_items,
        };
        // 去重：后出现的同 id 项覆盖先出现的项
        let mut dedup_peers: Vec<PeerConfig> = Vec::new();
        for peer in config.peers.drain(..) {
            if let Some(slot) = dedup_peers
                .iter_mut()
                .find(|p| p.device_id == peer.device_id)
            {
                *slot = peer;
            } else {
                dedup_peers.push(peer);
            }
        }
        config.peers = dedup_peers;
        Ok(config)
    }
}

fn parse_bool(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(Error::Config(format!("布尔值无效: {other}"))),
    }
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| APP_DISPLAY_NAME.to_string())
}

/// 配置目录路径集合。
#[derive(Debug, Clone)]
pub struct ConfigPaths {
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub state_dir: PathBuf,
    pub identity_dir: PathBuf,
}

impl ConfigPaths {
    pub fn default_root() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(CONFIG_DIR_NAME)
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config_file: root.join("config.ini"),
            state_dir: root.join("state"),
            identity_dir: root.join("identity"),
            root,
        }
    }

    pub fn default_paths() -> Self {
        Self::new(Self::default_root())
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.state_dir)?;
        fs::create_dir_all(&self.identity_dir)?;
        Ok(())
    }

    pub fn state_db(&self, item_id: &str) -> PathBuf {
        self.state_dir.join(format!("{item_id}.db"))
    }

    /// 更新缓存目录：配置目录下的 `updates/`。
    pub fn updates_dir(&self) -> PathBuf {
        self.root.join("updates")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn ini_roundtrip_preserves_peers_and_sync_items() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.ini");
        let mut config = Config {
            device_name: "书房 电脑".into(),
            ..Default::default()
        };
        config.upsert_peer(PeerConfig {
            device_id: "peer-1".into(),
            name: "办公室".into(),
            fingerprint: "ab".repeat(32),
            host: "192.168.1.20".into(),
            port: 19527,
        });
        config
            .upsert_sync_item(SyncItemConfig {
                id: "item-1".into(),
                peer_id: "peer-1".into(),
                local_path: PathBuf::from(r"C:\Users\测试\文档\同步 目录"),
                remote_path: r"D:\Sync Target".into(),
                mode: SyncMode::Mirror,
                direction: Some(MirrorDirection::LocalToRemote),
                enabled: true,
                deleted: false,
            })
            .unwrap();
        config.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.device_id, config.device_id);
        assert_eq!(loaded.device_name, "书房 电脑");
        assert_eq!(loaded.peers, config.peers);
        assert_eq!(loaded.sync_items, config.sync_items);
    }

    #[test]
    fn load_or_create_writes_default_config() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sub").join("config.ini");
        let config = Config::load_or_create(&path).unwrap();
        assert!(path.exists());
        assert_eq!(config.listen_port, DEFAULT_TCP_PORT);
        assert!(config.autostart);
        assert!(config.notifications);
        assert_eq!(config.language, "zh-CN");
        assert!(config.sync_enabled);
        assert!(config.first_run);
        assert!(!config.device_id.is_empty());
    }

    #[test]
    fn sync_enabled_roundtrip_and_legacy_default() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.ini");
        let mut config = Config::default();
        config.sync_enabled = false;
        config.save(&path).unwrap();
        assert!(!Config::load(&path).unwrap().sync_enabled);

        // 旧配置没有该字段时按开启处理
        let legacy = Config::parse_ini("[device]\nid=dev\nname=旧设备\n").unwrap();
        assert!(legacy.sync_enabled);
        assert!(!legacy.first_run);
    }

    #[test]
    fn first_run_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.ini");
        let mut config = Config::default();
        assert!(config.first_run);
        config.first_run = false;
        config.save(&path).unwrap();
        assert!(!Config::load(&path).unwrap().first_run);
    }

    #[test]
    fn mirror_item_requires_direction() {
        let item = SyncItemConfig {
            id: "i".into(),
            peer_id: "p".into(),
            local_path: PathBuf::from("a"),
            remote_path: "b".into(),
            mode: SyncMode::Mirror,
            direction: None,
            enabled: true,
            deleted: false,
        };
        assert!(item.validate().is_err());
    }
}
