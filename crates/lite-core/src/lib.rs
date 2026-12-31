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
pub mod update;

pub use error::{Error, Result};

/// 对外展示名（带空格）；文件名/包名使用 `LANSyncBoxLite`。
pub const APP_DISPLAY_NAME: &str = "LANSyncBox Lite";
/// 配置目录名。
pub const CONFIG_DIR_NAME: &str = ".lansyncboxlite";
/// 程序版本（展示用，沿用标准版的 R 前缀格式）。
pub const APP_VERSION: &str = "R1.0.0.0";
/// 构建保留时间（YYMM，发布时手动填写）。
pub const APP_SERIAL_DATE: &str = "2612";

/// 当前系统平台字母：Windows → W，Linux → L，macOS → M。
pub fn app_platform_letter() -> &'static str {
    if cfg!(target_os = "windows") {
        "W"
    } else if cfg!(target_os = "macos") {
        "M"
    } else {
        "L"
    }
}

/// 完整展示版本号，例如 `R1.0.0.0.L2612.WH`（L=Lite 前缀，H=固定发布源标识）。
pub fn app_version_serial() -> String {
    format!(
        "{}.L{}.{}H",
        APP_VERSION,
        APP_SERIAL_DATE,
        app_platform_letter()
    )
}
