//! LANSyncBox Lite 核心库。
//!
//! Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
//! Licensed under the GNU General Public License v3.0.
//!
//! 本库不依赖任何 GUI 框架，供托盘外壳（Tauri）和测试直接使用。

pub mod config;
pub mod discovery;
pub mod engine;
pub mod error;
pub mod fs_layer;
pub mod identity;
pub mod logging;
pub mod pairing;
pub mod pairing_service;
pub mod protocol;
pub mod reconcile;
pub mod state;
pub mod sync_service;
pub mod transport;

pub use error::{Error, Result};

/// 对外展示名（带空格）；文件名/包名使用 `LANSyncBoxLite`。
pub const APP_DISPLAY_NAME: &str = "LANSyncBox Lite";
/// 配置目录名。
pub const CONFIG_DIR_NAME: &str = ".lansyncboxlite";
/// 程序版本（展示用，沿用标准版的 R 前缀格式）。
pub const APP_VERSION: &str = "R1.0.0.0";
