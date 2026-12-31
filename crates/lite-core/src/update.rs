// LANSyncBox Lite 在线更新模块：解析官网清单、下载安装包、校验与缓存管理
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::APP_DISPLAY_NAME;

/// 官网更新清单地址（纯文本，格式与完整版一致）。
pub const UPDATE_URL: &str = "https://lansyncbox.com/version/lite-v1";
/// 非 Windows 平台跳转的官网下载区。
pub const DOWNLOAD_PAGE_ZH: &str = "https://lansyncbox.com/#download";
pub const DOWNLOAD_PAGE_EN: &str = "https://lansyncbox.com/?lang=en#download";

const CHUNK_SIZE: usize = 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// 一次更新检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub sha256: String,
    pub url_zh_cn: String,
    pub url_en_us: String,
    pub changelog: Vec<String>,
    pub size: Option<u64>,
}

impl UpdateInfo {
    /// 按界面语言选择下载地址：中文优先中文地址，其余走英文地址。
    pub fn url_for(&self, language: &str) -> Option<&str> {
        let zh = language.trim().to_ascii_lowercase().starts_with("zh");
        let preferred = if zh {
            if !self.url_zh_cn.is_empty() {
                &self.url_zh_cn
            } else {
                &self.url_en_us
            }
        } else if !self.url_en_us.is_empty() {
            &self.url_en_us
        } else {
            &self.url_zh_cn
        };
        if preferred.is_empty() {
            None
        } else {
            Some(preferred.as_str())
        }
    }
}

fn clean(value: &str) -> String {
    value.trim().trim_matches('`').trim().to_string()
}

/// 提取版本号中的四段数字；无法解析返回 None。
pub fn version_tuple(version: &str) -> Option<(u64, u64, u64, u64)> {
    let start = version.find('R')?;
    let rest = &version[start + 1..];
    let bytes = rest.as_bytes();
    let mut nums = [0u64; 4];
    let mut index = 0usize;
    for (i, slot) in nums.iter_mut().enumerate() {
        let begin = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == begin {
            return None;
        }
        *slot = rest[begin..index].parse().ok()?;
        if i < 3 {
            if index >= bytes.len() || bytes[index] != b'.' {
                return None;
            }
            index += 1;
        }
    }
    Some((nums[0], nums[1], nums[2], nums[3]))
}

/// 严格解析 `R数字.数字.数字.数字`（用于清单首行）。
fn parse_exact_version(line: &str) -> Option<(u64, u64, u64, u64)> {
    let rest = line.strip_prefix('R')?;
    let mut parts = rest.split('.');
    let mut nums = [0u64; 4];
    for slot in &mut nums {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((nums[0], nums[1], nums[2], nums[3]))
}

/// latest 是否比 current 新（按四段版本号逐段比较）。
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (version_tuple(latest), version_tuple(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// 解析官网纯文本更新清单。
///
/// 格式：首行版本号；`# win_sha256: ...`、`# win_url_zh_CN: ...`、
/// `# win_url_en_US: ...`、`# size: ...`；`# log` 后的 `- 条目` 为更新日志。
pub fn parse_manifest(text: &str) -> Result<UpdateInfo> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let Some(first) = lines.first() else {
        return Err(Error::Update("更新清单为空".into()));
    };
    let first = clean(first.trim_start_matches('#'));
    if parse_exact_version(&first).is_none() {
        return Err(Error::Update("无法解析更新清单中的版本号".into()));
    }
    let version = first;

    let mut meta: HashMap<String, String> = HashMap::new();
    let mut changelog = Vec::new();
    let mut in_log = false;
    for line in &lines[1..] {
        if let Some(body) = line.strip_prefix('#') {
            let body = body.trim();
            if body.eq_ignore_ascii_case("log") {
                in_log = true;
                continue;
            }
            if in_log {
                continue;
            }
            if let Some((key, value)) = body.split_once(':') {
                meta.insert(key.trim().to_ascii_lowercase(), clean(value));
            }
            continue;
        }
        if in_log {
            if let Some(item) = line.strip_prefix('-') {
                let item = item.trim();
                if !item.is_empty() {
                    changelog.push(item.to_string());
                }
            }
        }
    }

    let sha256 = meta
        .get("win_sha256")
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| {
            value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .unwrap_or_default();
    let url_zh_cn = meta.get("win_url_zh_cn").cloned().unwrap_or_default();
    let url_en_us = meta.get("win_url_en_us").cloned().unwrap_or_default();
    let size = meta
        .get("size")
        .and_then(|value| value.parse::<u64>().ok());

    Ok(UpdateInfo {
        version,
        sha256,
        url_zh_cn,
        url_en_us,
        changelog,
        size,
    })
}

/// 拉取并解析官网更新清单。
pub fn fetch_manifest(url: &str, timeout: Duration) -> Result<UpdateInfo> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .build();
    let response = agent
        .get(url)
        .set("User-Agent", APP_DISPLAY_NAME)
        .call()
        .map_err(|err| Error::Update(format!("无法获取更新清单: {err}")))?;
    let mut body = String::new();
    response
        .into_reader()
        .take(MAX_MANIFEST_BYTES)
        .read_to_string(&mut body)
        .map_err(|err| Error::Update(format!("读取更新清单失败: {err}")))?;
    parse_manifest(&body)
}

/// 把版本号转成可安全用于文件名的片段。
pub fn safe_version(version: &str) -> String {
    let out: String = version
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "latest".into()
    } else {
        out
    }
}

/// 安装包缓存路径：`配置目录/updates/LANSyncBoxLite_Setup_<版本>.exe`。
pub fn package_path(updates_dir: &Path, info: &UpdateInfo) -> PathBuf {
    updates_dir.join(format!(
        "LANSyncBoxLite_Setup_{}.exe",
        safe_version(&info.version)
    ))
}

/// 下载安装包到更新缓存并校验 sha256；中断时保留 `.part` 供下次续传。
pub fn download_package(
    updates_dir: &Path,
    info: &UpdateInfo,
    language: &str,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
    on_verify: impl FnOnce(),
) -> Result<PathBuf> {
    let url = info
        .url_for(language)
        .ok_or_else(|| Error::Update("更新清单未提供当前语言的下载地址".into()))?;
    let expected = info.sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Update(
            "更新清单缺少合法的 win_sha256（需 64 位十六进制）".into(),
        ));
    }

    fs::create_dir_all(updates_dir)?;
    let target = package_path(updates_dir, info);
    let part = PathBuf::from(format!("{}.part", target.display()));
    let _ = fs::remove_file(&target);

    let mut existing = fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();

    let response = loop {
        let mut request = agent.get(url).set("User-Agent", APP_DISPLAY_NAME);
        if existing > 0 {
            request = request.set("Range", &format!("bytes={existing}-"));
        }
        match request.call() {
            Ok(response) => break response,
            Err(ureq::Error::Status(416, _)) if existing > 0 => {
                let _ = fs::remove_file(&part);
                existing = 0;
            }
            Err(err) => return Err(Error::Update(format!("无法下载安装包: {err}"))),
        }
    };

    let status = response.status();
    if existing > 0 && status != 206 {
        // 服务端不支持断点续传，从头写入
        existing = 0;
    }
    let content_length = response
        .header("Content-Length")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let total = if existing > 0 {
        existing + content_length
    } else if content_length > 0 {
        content_length
    } else {
        info.size.unwrap_or(0)
    };
    let mut done = existing;
    progress(done, total);

    let mut reader = response.into_reader();
    {
        let mut file = if existing > 0 {
            fs::OpenOptions::new().append(true).open(&part)?
        } else {
            File::create(&part)?
        };
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Update("已取消下载".into()));
            }
            let read = reader.read(&mut buf)?;
            if read == 0 {
                break;
            }
            file.write_all(&buf[..read])?;
            done += read as u64;
            progress(done, total);
        }
        file.flush()?;
        file.sync_all()?;
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Update("已取消下载".into()));
    }
    if let Some(size) = info.size {
        if size > 0 && done != size {
            let _ = fs::remove_file(&part);
            return Err(Error::Update(format!(
                "安装包大小不符: 期望 {size}，实际 {done}"
            )));
        }
    }

    on_verify();
    let digest = hash_file(&part)?;
    if digest.to_ascii_lowercase() != expected {
        let _ = fs::remove_file(&part);
        return Err(Error::Update("安装包校验失败（sha256 不匹配）".into()));
    }
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    fs::rename(&part, &target)?;
    Ok(target)
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 清空更新缓存目录（启动时调用；失败静默忽略）。
pub fn clear_cache(updates_dir: &Path) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use tempfile::tempdir;

    const MANIFEST: &str = r#"
R1.2.0.0
# win_sha256: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
# win_url_zh_CN: `https://lansyncbox.com/downloads/LANSyncBoxLite_Setup_R1.2.0.0.exe`
# win_url_en_US: `https://lansyncbox.com/downloads/LANSyncBoxLite_Setup_R1.2.0.0_en.exe`
# size: 1024
# log
- 新增自动更新
- 修复若干问题
"#;

    #[test]
    fn parses_manifest_fields_and_changelog() {
        let info = parse_manifest(MANIFEST).unwrap();
        assert_eq!(info.version, "R1.2.0.0");
        assert_eq!(info.sha256.len(), 64);
        assert!(info.url_zh_cn.ends_with("LANSyncBoxLite_Setup_R1.2.0.0.exe"));
        assert_eq!(info.size, Some(1024));
        assert_eq!(info.changelog, vec!["新增自动更新", "修复若干问题"]);
        assert_eq!(info.url_for("zh-CN"), Some(info.url_zh_cn.as_str()));
        assert_eq!(info.url_for("en-US"), Some(info.url_en_us.as_str()));
    }

    #[test]
    fn rejects_invalid_manifest_version() {
        assert!(parse_manifest("").is_err());
        assert!(parse_manifest("1.2.0.0\n# log\n- a").is_err());
        assert!(parse_manifest("R1.2.0\n# log\n- a").is_err());
    }

    #[test]
    fn compares_four_part_versions() {
        assert!(is_newer("R1.0.0.1", "R1.0.0.0"));
        assert!(!is_newer("R1.0.0.0", "R1.0.0.0"));
        assert!(!is_newer("R0.9.9.9", "R1.0.0.0"));
        assert!(is_newer("R1.2.3.4.L2612.WH", "R1.2.3.3"));
        assert!(!is_newer("invalid", "R1.0.0.0"));
    }

    #[test]
    fn builds_safe_package_name() {
        let info = UpdateInfo {
            version: "R1.2.0.0.L2612.WH".into(),
            sha256: String::new(),
            url_zh_cn: String::new(),
            url_en_us: String::new(),
            changelog: Vec::new(),
            size: None,
        };
        let path = package_path(Path::new("updates"), &info);
        assert!(path.ends_with("LANSyncBoxLite_Setup_R1.2.0.0.L2612.WH.exe"));
    }

    #[test]
    fn downloads_and_verifies_package_from_http() {
        let body = b"fake-installer-bytes".to_vec();
        let digest = {
            let mut hasher = Sha256::new();
            hasher.update(&body);
            hex::encode(hasher.finalize())
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_body = body.clone();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&server_body);
                let _ = stream.flush();
            }
        });

        let dir = tempdir().unwrap();
        let info = UpdateInfo {
            version: "R9.9.9.9".into(),
            sha256: digest,
            url_zh_cn: format!("http://{addr}/setup.exe"),
            url_en_us: String::new(),
            changelog: Vec::new(),
            size: Some(body.len() as u64),
        };
        let mut progress_calls = 0usize;
        let mut last_done = 0u64;
        let path = download_package(
            dir.path(),
            &info,
            "zh-CN",
            &AtomicBool::new(false),
            |done, _total| {
                progress_calls += 1;
                last_done = done;
            },
            || {},
        )
        .unwrap();
        server.join().unwrap();

        assert_eq!(fs::read(&path).unwrap(), body);
        assert_eq!(last_done, body.len() as u64);
        assert!(progress_calls >= 2);
        assert!(path.exists());
        assert!(!PathBuf::from(format!("{}.part", path.display())).exists());
    }

    #[test]
    fn rejects_checksum_mismatch_and_removes_part() {
        let body = b"tampered".to_vec();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_body = body.clone();
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&server_body);
                let _ = stream.flush();
            }
        });
        let dir = tempdir().unwrap();
        let info = UpdateInfo {
            version: "R9.9.9.9".into(),
            sha256: "0".repeat(64),
            url_zh_cn: format!("http://{addr}/setup.exe"),
            url_en_us: String::new(),
            changelog: Vec::new(),
            size: None,
        };
        let result = download_package(
            dir.path(),
            &info,
            "zh-CN",
            &AtomicBool::new(false),
            |_, _| {},
            || {},
        );
        server.join().unwrap();
        assert!(result.is_err());
        assert!(!package_path(dir.path(), &info).exists());
        assert!(!PathBuf::from(format!(
            "{}.part",
            package_path(dir.path(), &info).display()
        ))
        .exists());
    }
}
