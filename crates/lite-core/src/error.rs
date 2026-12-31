// LANSyncBox Lite 统一错误类型
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use thiserror::Error;

/// 核心库统一错误类型。
#[derive(Debug, Error)]
pub enum Error {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),

    #[error("状态库错误: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("证书生成错误: {0}")]
    Certificate(#[from] rcgen::Error),

    #[error("配置错误: {0}")]
    Config(String),

    #[error("协议错误: {0}")]
    Protocol(String),

    #[error("配对错误: {0}")]
    Pairing(String),

    #[error("身份错误: {0}")]
    Identity(String),

    #[error("状态库错误: {0}")]
    State(String),

    #[error("文件系统错误: {0}")]
    Filesystem(String),

    #[error("更新错误: {0}")]
    Update(String),
}

pub type Result<T> = std::result::Result<T, Error>;
