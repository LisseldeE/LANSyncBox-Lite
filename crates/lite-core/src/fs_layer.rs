// LANSyncBox Lite 文件系统扫描与哈希层
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// 自有传输临时文件前缀；启动清扫只认这个前缀。
pub const TRANSFER_TEMP_PREFIX: &str = ".lsblite_";
pub const TRANSFER_TEMP_SUFFIX: &str = ".part";

/// 判断文件名是否属于不应进入同步的临时/中间态文件。
pub fn is_transient_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if name.starts_with("~$") {
        return true;
    }
    if lower == ".ds_store" || lower == "thumbs.db" || lower == "desktop.ini" {
        return true;
    }
    if lower.ends_with(".tmp")
        || lower.ends_with(".part")
        || lower.ends_with(".swp")
        || lower.ends_with(".swx")
        || lower.ends_with(".crdownload")
        || lower.ends_with(".download")
    {
        return true;
    }
    if name.starts_with(TRANSFER_TEMP_PREFIX) && lower.ends_with(TRANSFER_TEMP_SUFFIX) {
        return true;
    }
    false
}

/// 是否为 Lite 自己产生的传输临时文件。
pub fn is_own_transfer_temp(name: &str) -> bool {
    name.starts_with(TRANSFER_TEMP_PREFIX) && name.ends_with(TRANSFER_TEMP_SUFFIX)
}

/// 生成接收端临时文件名，完成后原子改名为正式文件名。
pub fn transfer_temp_name(original_name: &str) -> String {
    format!(
        "{TRANSFER_TEMP_PREFIX}{original_name}.{}{TRANSFER_TEMP_SUFFIX}",
        std::process::id()
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileMeta {
    /// 相对同步根目录的路径，统一使用 `/` 分隔。
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub size: u64,
    pub mtime: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HashedFile {
    pub meta: FileMeta,
    pub hash: String,
    pub file_id: String,
}

/// 递归扫描目录，跳过临时文件和符号链接；结果按相对路径排序。
pub fn scan(root: &Path) -> Result<Vec<FileMeta>> {
    if !root.is_dir() {
        return Err(Error::Filesystem(format!(
            "同步根目录不存在或不是目录: {}",
            root.display()
        )));
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)?;
        for entry in entries {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let abs_path = entry.path();
            if file_type.is_dir() {
                stack.push(abs_path);
                continue;
            }
            if !file_type.is_file() || is_transient_name(&name) {
                continue;
            }
            let meta = entry.metadata()?;
            let rel_path = relative_path(root, &abs_path)?;
            out.push(FileMeta {
                rel_path,
                abs_path,
                size: meta.len(),
                mtime: mtime_secs(&meta),
            });
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

/// 递归扫描空目录，返回以 `/` 结尾的相对路径；非空目录会由其中的文件隐式创建。
pub fn scan_empty_dirs(root: &Path) -> Result<Vec<String>> {
    if !root.is_dir() {
        return Err(Error::Filesystem(format!(
            "同步根目录不存在或不是目录: {}",
            root.display()
        )));
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut has_content = false;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                has_content = true;
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if file_type.is_dir() {
                has_content = true;
                stack.push(entry.path());
            } else if file_type.is_file() {
                if is_transient_name(&name) {
                    continue;
                }
                has_content = true;
            } else {
                has_content = true;
            }
        }
        if !has_content && dir != root {
            let rel = relative_path(root, &dir)?;
            out.push(format!("{rel}/"));
        }
    }
    out.sort();
    Ok(out)
}

/// 将绝对路径转为 `/` 分隔的相对路径。
pub fn relative_path(root: &Path, path: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| Error::Filesystem("路径不在同步根目录内".into()))?;
    let parts: Vec<String> = rel
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_string())
        .collect();
    if parts.iter().any(|p| p == ".." || p.is_empty()) {
        return Err(Error::Filesystem("相对路径包含非法片段".into()));
    }
    Ok(parts.join("/"))
}

/// 判断路径是否安全地落在根目录内（防路径穿越）。
pub fn safe_join(root: &Path, rel_path: &str) -> Result<PathBuf> {
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(Error::Filesystem("不允许绝对路径".into()));
    }
    let mut out = root.to_path_buf();
    for part in rel_path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(Error::Filesystem("路径包含非法片段".into()));
        }
        out.push(part);
    }
    Ok(out)
}

/// 启动清扫：只删除 Lite 自己遗留的 `.lsblite_*.part`，不碰用户临时文件。
pub fn sweep_own_temp(root: &Path) -> Result<usize> {
    if !root.is_dir() {
        return Ok(0);
    }
    let mut removed = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() && is_own_transfer_temp(&name) {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// 流式计算 SHA-256，返回十六进制小写。
pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 等待文件稳定并完成哈希：mtime 超过 settle 窗口，且哈希前后元数据不变。
pub fn wait_and_hash(
    abs_path: &Path,
    rel_path: &str,
    settle: Duration,
    timeout: Duration,
) -> Result<HashedFile> {
    let deadline = Instant::now() + timeout;
    loop {
        let first = snapshot_meta(abs_path, rel_path)?;
        let age = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
            - first.mtime;
        if age >= settle.as_secs_f64() {
            thread::sleep(Duration::from_millis(20));
            let second = snapshot_meta(abs_path, rel_path)?;
            if second.size == first.size && (second.mtime - first.mtime).abs() < f64::EPSILON {
                let hash = hash_file(abs_path)?;
                let third = snapshot_meta(abs_path, rel_path)?;
                if third.size == first.size && (third.mtime - first.mtime).abs() < f64::EPSILON {
                    let file_id = hash.clone();
                    return Ok(HashedFile {
                        meta: third,
                        hash,
                        file_id,
                    });
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(Error::Filesystem(format!("等待文件稳定超时: {rel_path}")));
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn snapshot_meta(abs_path: &Path, rel_path: &str) -> Result<FileMeta> {
    let meta = fs::metadata(abs_path)?;
    if !meta.is_file() {
        return Err(Error::Filesystem(format!("不是普通文件: {rel_path}")));
    }
    Ok(FileMeta {
        rel_path: rel_path.to_string(),
        abs_path: abs_path.to_path_buf(),
        size: meta.len(),
        mtime: mtime_secs(&meta),
    })
}

fn mtime_secs(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn transient_name_rules() {
        for name in [
            "~$report.docx",
            "a.tmp",
            "a.part",
            ".lsblite_a.part",
            "a.swp",
            ".DS_Store",
            "Thumbs.db",
            "desktop.ini",
        ] {
            assert!(is_transient_name(name), "{name} 应被忽略");
        }
        for name in ["a.txt", "photo.jpg", "notes.md", "archive.zip"] {
            assert!(!is_transient_name(name), "{name} 不应被忽略");
        }
        assert!(is_own_transfer_temp(".lsblite_a.part"));
        assert!(!is_own_transfer_temp("a.part"));
    }

    #[test]
    fn scan_skips_temp_files_and_normalizes_paths() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("docs").join("sub")).unwrap();
        fs::write(dir.path().join("root.txt"), "root").unwrap();
        fs::write(dir.path().join("docs").join("a.txt"), "a").unwrap();
        fs::write(dir.path().join("docs").join("sub").join("b.txt"), "b").unwrap();
        fs::write(dir.path().join("docs").join("~$a.docx"), "temp").unwrap();
        fs::write(dir.path().join("docs").join(".lsblite_x.part"), "temp").unwrap();

        let files = scan(dir.path()).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["docs/a.txt", "docs/sub/b.txt", "root.txt"]);
    }

    #[test]
    fn safe_join_rejects_escape() {
        let root = Path::new("/tmp/root");
        assert!(safe_join(root, "a/b.txt").is_ok());
        assert!(safe_join(root, "../etc/passwd").is_err());
        assert!(safe_join(root, "/abs").is_err());
        assert!(safe_join(root, "C:/Windows").is_err());
    }

    #[test]
    fn hash_and_wait_for_old_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "hello lansync").unwrap();
        let expected = hash_file(&path).unwrap();
        assert_eq!(expected.len(), 64);
        let hashed = wait_and_hash(
            &path,
            "a.txt",
            Duration::from_millis(0),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(hashed.hash, expected);
        assert_eq!(hashed.file_id, expected);
        assert_eq!(hashed.meta.size, 13);
    }
}
