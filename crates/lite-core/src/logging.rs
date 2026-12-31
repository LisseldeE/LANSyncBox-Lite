// LANSyncBox Lite 运行日志模块
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// 极简滚动日志：写入 `logs/lite.log`，超过 1 MiB 轮转为 `lite.log.1`。
#[derive(Debug, Clone)]
pub struct Logger {
    file: PathBuf,
}

impl Logger {
    pub fn new(dir: &Path) -> Self {
        let _ = fs::create_dir_all(dir);
        Self {
            file: dir.join("lite.log"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    pub fn info(&self, scope: &str, message: impl AsRef<str>) {
        self.write("INFO", scope, message.as_ref());
    }

    pub fn warn(&self, scope: &str, message: impl AsRef<str>) {
        self.write("WARN", scope, message.as_ref());
    }

    pub fn error(&self, scope: &str, message: impl AsRef<str>) {
        self.write("ERROR", scope, message.as_ref());
    }

    fn write(&self, level: &str, scope: &str, message: &str) {
        self.rotate_if_needed();
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
        {
            let _ = writeln!(
                file,
                "[{}] [{}] [{}] {}",
                format_timestamp(),
                level,
                scope,
                message.replace(['\r', '\n'], " ")
            );
        }
    }

    fn rotate_if_needed(&self) {
        if let Ok(meta) = fs::metadata(&self.file) {
            if meta.len() > MAX_LOG_BYTES {
                let backup = self.file.with_extension("log.1");
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(&self.file, &backup);
            }
        }
    }
}

fn format_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// 将 Unix 天数转换为公历年月日（Howard Hinnant 算法）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn writes_log_lines() {
        let dir = tempdir().unwrap();
        let logger = Logger::new(dir.path());
        logger.info("test", "hello\nworld");
        let text = fs::read_to_string(logger.path()).unwrap();
        assert!(text.contains("[INFO] [test] hello world"));
        assert!(text.contains("UTC]"));
    }

    #[test]
    fn civil_date_conversion() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
