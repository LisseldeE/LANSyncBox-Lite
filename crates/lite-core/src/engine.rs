// LANSyncBox Lite 同步引擎：扫描、哈希、状态库与文件收发
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::config::{MirrorDirection, SyncMode};
use crate::error::Result;
use crate::fs_layer::{self, FileMeta};
use crate::reconcile::{reconcile, Action, BaselineMap, EntryMap, SyncEntry};
use crate::state::{now_unix, FileRecord, FileState, HashState, StateStore};

/// 空目录在状态库/协议中的固定标记哈希。
pub const DIR_MARKER: &str = "__lsblite_dir__";

pub fn is_dir_path(rel_path: &str) -> bool {
    rel_path.ends_with('/')
}

/// 单次扫描入库的结果统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub seen: usize,
    pub hashed: usize,
    pub unchanged: usize,
    pub skipped_unstable: usize,
    pub removed: usize,
}

/// 单个同步项的核心引擎：文件系统扫描 -> 状态库 -> 对账计划。
///
/// 这里不包含网络传输；传输层拿到 `plan()` 的结果后执行上传/下载，
/// 成功后调用 `mark_synced()` 更新基线。
pub struct SyncEngine {
    root: PathBuf,
    state: StateStore,
    settle: Duration,
    hash_timeout: Duration,
}

impl SyncEngine {
    /// 打开同步项：清理自己的传输临时文件，并加载/创建状态库。
    pub fn open(
        root: impl Into<PathBuf>,
        db_path: &Path,
        settle: Duration,
        hash_timeout: Duration,
    ) -> Result<Self> {
        let root = root.into();
        fs_layer::sweep_own_temp(&root)?;
        let state = StateStore::open(db_path)?;
        Ok(Self {
            root,
            state,
            settle,
            hash_timeout,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state(&self) -> &StateStore {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut StateStore {
        &mut self.state
    }

    /// 扫描本地目录并更新状态库。
    ///
    /// 未变化文件按 size + mtime 直接跳过哈希；不稳定/正在保存的文件跳过并保留旧记录；
    /// 从磁盘消失的已记录文件写入墓碑。
    pub fn scan_and_update_state(&mut self) -> Result<ScanReport> {
        let files = fs_layer::scan(&self.root)?;
        let empty_dirs = fs_layer::scan_empty_dirs(&self.root)?;
        let mut report = ScanReport {
            seen: files.len() + empty_dirs.len(),
            ..Default::default()
        };
        let mut seen_paths = HashSet::with_capacity(files.len() + empty_dirs.len());

        for meta in files {
            seen_paths.insert(meta.rel_path.clone());
            let existing = self.state.get(&meta.rel_path)?;
            if let Some(record) = &existing {
                if record.state == FileState::Present
                    && record.hash_state == HashState::Ok
                    && record.size == meta.size
                    && (record.mtime - meta.mtime).abs() < 1e-6
                {
                    report.unchanged += 1;
                    continue;
                }
            }

            match fs_layer::wait_and_hash(
                &meta.abs_path,
                &meta.rel_path,
                self.settle,
                self.hash_timeout,
            ) {
                Ok(hashed) => {
                    let mut record = FileRecord::present(
                        hashed.meta.rel_path.clone(),
                        hashed.file_id,
                        hashed.hash,
                        hashed.meta.size,
                        hashed.meta.mtime,
                    );
                    // 基线代表上次同步成功的内容：即使本地内容变化也要保留旧基线，
                    // 否则「本地修改 + 远端删除」会被误判为普通新增。
                    if let Some(old) = &existing {
                        record.synced_hash = old.synced_hash.clone();
                        record.last_synced = old.last_synced;
                    }
                    self.state.upsert_present(&record)?;
                    report.hashed += 1;
                }
                Err(_) => {
                    // 文件可能仍在保存/被占用：不更新状态库，等待下一轮扫描
                    report.skipped_unstable += 1;
                }
            }
        }

        for rel_path in empty_dirs {
            seen_paths.insert(rel_path.clone());
            let existing = self.state.get(&rel_path)?;
            if let Some(record) = &existing {
                if record.state == FileState::Present
                    && record.hash_state == HashState::Ok
                    && record.hash == DIR_MARKER
                {
                    report.unchanged += 1;
                    continue;
                }
            }
            let mut record = FileRecord::present(
                rel_path.clone(),
                rel_path.clone(),
                DIR_MARKER.to_string(),
                0,
                0.0,
            );
            if let Some(old) = &existing {
                record.synced_hash = old.synced_hash.clone();
                record.last_synced = old.last_synced;
            }
            self.state.upsert_present(&record)?;
            report.hashed += 1;
        }

        for record in self.state.list_present()? {
            if !seen_paths.contains(&record.path) {
                self.state.mark_deleted(&record.path)?;
                report.removed += 1;
            }
        }
        Ok(report)
    }

    /// 当前本地存在的文件摘要。
    pub fn local_entries(&self) -> Result<EntryMap> {
        let mut map = EntryMap::new();
        for record in self.state.list_present()? {
            if record.hash.is_empty() {
                continue;
            }
            map.insert(
                record.path.clone(),
                SyncEntry {
                    path: record.path,
                    hash: record.hash,
                    size: record.size,
                    mtime: record.mtime,
                },
            );
        }
        Ok(map)
    }

    /// 上次同步成功的 path -> hash 基线（含已同步过的墓碑）。
    pub fn baseline(&self) -> Result<BaselineMap> {
        let mut map = BaselineMap::new();
        for record in self.state.list_all()? {
            if !record.synced_hash.is_empty() {
                map.insert(record.path, record.synced_hash);
            }
        }
        Ok(map)
    }

    /// 与远端摘要对账，生成同步计划。
    pub fn plan(
        &self,
        mode: SyncMode,
        direction: Option<MirrorDirection>,
        remote: &EntryMap,
    ) -> Result<Vec<Action>> {
        let local = self.local_entries()?;
        let baseline = self.baseline()?;
        reconcile(mode, direction, &local, remote, &baseline)
    }

    /// 文件同步成功后记录基线时间。
    pub fn mark_synced(&self, path: &str, timestamp: i64) -> Result<()> {
        self.state.set_last_synced(path, timestamp)?;
        Ok(())
    }

    pub fn mark_synced_now(&self, path: &str) -> Result<()> {
        self.mark_synced(path, now_unix())
    }

    /// 远端删除后本地也删除文件，并更新状态库墓碑。
    pub fn delete_local_file(&self, rel_path: &str) -> Result<()> {
        let abs = fs_layer::safe_join(&self.root, rel_path)?;
        match std::fs::remove_file(&abs) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        self.state.mark_deleted(rel_path)?;
        Ok(())
    }

    /// 把本地文件的安全绝对路径解析出来。
    pub fn local_path(&self, rel_path: &str) -> Result<PathBuf> {
        fs_layer::safe_join(&self.root, rel_path)
    }

    /// 获取文件传输所需元数据；状态库缺失时现场哈希并入库。
    pub fn file_transfer_info(&self, rel_path: &str) -> Result<(u64, String, f64)> {
        if let Some(record) = self.state.get(rel_path)? {
            if record.state == FileState::Present && !record.hash.is_empty() {
                return Ok((record.size, record.hash, record.mtime));
            }
        }
        let abs = self.local_path(rel_path)?;
        let hashed = fs_layer::wait_and_hash(&abs, rel_path, self.settle, self.hash_timeout)?;
        let record = FileRecord::present(
            rel_path,
            hashed.file_id,
            hashed.hash.clone(),
            hashed.meta.size,
            hashed.meta.mtime,
        );
        self.state.upsert_present(&record)?;
        Ok((record.size, record.hash, record.mtime))
    }

    /// 把本地文件原始字节写入流（上传时使用）。
    pub fn copy_file_to_writer<W: Write>(&self, rel_path: &str, writer: &mut W) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        let mut file = File::open(abs)?;
        std::io::copy(&mut file, writer)?;
        writer.flush()?;
        Ok(())
    }

    /// 从流中接收文件并原子落盘，校验哈希后写入状态库并标记已同步。
    pub fn receive_file_from_reader<R: Read>(
        &self,
        rel_path: &str,
        expected_hash: &str,
        size: u64,
        fallback_mtime: f64,
        reader: &mut R,
    ) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        let parent = abs
            .parent()
            .ok_or_else(|| crate::Error::Filesystem("目标路径缺少父目录".into()))?;
        fs::create_dir_all(parent)?;
        let file_name = abs
            .file_name()
            .ok_or_else(|| crate::Error::Filesystem("目标路径缺少文件名".into()))?
            .to_string_lossy()
            .to_string();
        let tmp = parent.join(fs_layer::transfer_temp_name(&file_name));

        let result = (|| -> Result<()> {
            let mut out = File::create(&tmp)?;
            let mut remaining = size;
            let mut buf = vec![0u8; 64 * 1024];
            while remaining > 0 {
                let want = remaining.min(buf.len() as u64) as usize;
                reader.read_exact(&mut buf[..want])?;
                out.write_all(&buf[..want])?;
                remaining -= want as u64;
            }
            out.flush()?;
            out.sync_all()?;

            let actual_hash = fs_layer::hash_file(&tmp)?;
            if actual_hash != expected_hash {
                return Err(crate::Error::Filesystem(format!(
                    "文件校验失败: {rel_path}"
                )));
            }
            if let Err(err) = fs::rename(&tmp, &abs) {
                // Windows 上目标已存在时某些情况需要先移除再改名
                let _ = fs::remove_file(&abs);
                fs::rename(&tmp, &abs).map_err(|_| err)?;
            }
            let final_meta = fs::metadata(&abs)?;
            let final_mtime = final_meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(fallback_mtime);
            let mut record = FileRecord::present(
                rel_path,
                actual_hash.clone(),
                actual_hash,
                final_meta.len(),
                final_mtime,
            );
            record.synced_hash = record.hash.clone();
            record.last_synced = Some(now_unix());
            self.state.upsert_present(&record)?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// 创建目录并记录为已同步的空目录条目。
    pub fn create_dir_and_mark(&self, rel_path: &str) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        fs::create_dir_all(&abs)?;
        self.mark_dir_synced_now(rel_path)?;
        Ok(())
    }

    /// 将空目录条目记录为已同步（写入基线）。
    pub fn mark_dir_synced_now(&self, rel_path: &str) -> Result<()> {
        let mut record = FileRecord::present(
            rel_path.to_string(),
            rel_path.to_string(),
            DIR_MARKER.to_string(),
            0,
            0.0,
        );
        if let Some(old) = self.state.get(rel_path)? {
            record.synced_hash = old.synced_hash;
            record.last_synced = old.last_synced;
        }
        record.synced_hash = DIR_MARKER.to_string();
        record.last_synced = Some(now_unix());
        self.state.upsert_present(&record)?;
        Ok(())
    }

    /// 删除本地文件/空目录并清除状态记录（远端删除或镜像清理时使用）。
    pub fn delete_file_and_forget(&self, rel_path: &str) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        if is_dir_path(rel_path) {
            match fs::remove_dir(&abs) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    // 目录已非空时不能删除内容，只清理状态基线，交给后续文件同步处理
                    if !abs.is_dir() {
                        return Err(err.into());
                    }
                }
            }
        } else {
            match fs::remove_file(&abs) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        self.state.purge(rel_path)?;
        Ok(())
    }

    /// 只清除本地状态记录（删除同步完成后清理墓碑）。
    pub fn forget_path(&self, rel_path: &str) -> Result<()> {
        self.state.purge(rel_path)?;
        Ok(())
    }
}

/// 用于测试/外部比较的辅助：从扫描结果构造空摘要映射。
pub fn entries_from_meta(metas: &[FileMeta]) -> BTreeMap<String, SyncEntry> {
    metas
        .iter()
        .map(|meta| {
            (
                meta.rel_path.clone(),
                SyncEntry {
                    path: meta.rel_path.clone(),
                    hash: String::new(),
                    size: meta.size,
                    mtime: meta.mtime,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn engine(dir: &Path, db: &Path) -> SyncEngine {
        SyncEngine::open(dir, db, Duration::from_millis(0), Duration::from_secs(2)).unwrap()
    }

    #[test]
    fn scan_hashes_files_and_tracks_changes() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.txt"), "one").unwrap();
        fs::write(root.join("sub").join("b.txt"), "two").unwrap();
        fs::write(root.join("~$temp.docx"), "ignored").unwrap();
        let db = dir.path().join("state.db");

        let mut eng = engine(&root, &db);
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.seen, 2);
        assert_eq!(report.hashed, 2);
        assert_eq!(report.removed, 0);

        let local = eng.local_entries().unwrap();
        assert_eq!(local.len(), 2);
        assert_eq!(local["a.txt"].size, 3);

        // 未变化文件不重复哈希
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.unchanged, 2);
        assert_eq!(report.hashed, 0);

        // 修改文件后重新哈希；旧基线保留，用于后续冲突/删除判断
        eng.mark_synced_now("a.txt").unwrap();
        let old_hash = eng.baseline().unwrap()["a.txt"].clone();
        fs::write(root.join("a.txt"), "one-updated").unwrap();
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.hashed, 1);
        assert_eq!(eng.baseline().unwrap()["a.txt"], old_hash);
        assert_ne!(eng.local_entries().unwrap()["a.txt"].hash, old_hash);

        // 删除文件写入墓碑
        fs::remove_file(root.join("sub").join("b.txt")).unwrap();
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.removed, 1);
        let local = eng.local_entries().unwrap();
        assert_eq!(local.len(), 2);
        assert!(local.contains_key("a.txt"));
        // 子目录清空后作为空目录条目参与同步
        assert_eq!(local["sub/"].hash, DIR_MARKER);
        assert_eq!(eng.state().list_deleted().unwrap().len(), 1);
    }

    #[test]
    fn open_sweeps_only_own_transfer_temps() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".lsblite_a.txt.123.part"), "own").unwrap();
        fs::write(root.join("user.tmp"), "user").unwrap();
        let _eng = engine(&root, &dir.path().join("state.db"));
        assert!(!root.join(".lsblite_a.txt.123.part").exists());
        assert!(root.join("user.tmp").exists());
    }

    #[test]
    fn plan_uses_baseline_after_sync() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), "hello").unwrap();
        let mut eng = engine(&root, &dir.path().join("state.db"));
        eng.scan_and_update_state().unwrap();
        let local = eng.local_entries().unwrap();
        let hash = local["a.txt"].hash.clone();

        // 远端已有同样内容：不应产生动作
        let actions = eng.plan(SyncMode::TwoWay, None, &local).unwrap();
        assert!(actions.is_empty());

        // 标记同步后远端删除 -> 本地删除
        eng.mark_synced_now("a.txt").unwrap();
        let empty = EntryMap::new();
        let actions = eng.plan(SyncMode::TwoWay, None, &empty).unwrap();
        assert_eq!(
            actions,
            vec![Action::DeleteLocal {
                path: "a.txt".into()
            }]
        );

        // 基线存在但本地修改 -> 冲突
        eng.mark_synced_now("a.txt").unwrap();
        fs::write(root.join("a.txt"), "changed").unwrap();
        eng.scan_and_update_state().unwrap();
        let actions = eng.plan(SyncMode::TwoWay, None, &empty).unwrap();
        assert_eq!(
            actions,
            vec![Action::Conflict {
                path: "a.txt".into()
            }]
        );
        let _ = hash;
    }
}
