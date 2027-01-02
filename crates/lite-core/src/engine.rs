// LANSyncBox Lite 同步引擎：扫描、哈希、状态库与文件收发
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::config::{MirrorDirection, SyncMode};
use crate::error::Result;
use crate::fs_layer;
use crate::reconcile::{reconcile, Action, EntryMap, SyncEntry, Tombstone, TombstoneMap};
use crate::state::{new_file_id, now_f64, now_unix, FileRecord, HashState, StateStore};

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
    /// 识别为改名/移动的条目数。
    pub renamed: usize,
}

/// 单个同步项的核心引擎：文件系统扫描 -> 状态库 -> 对账计划。
///
/// 双向模式使用逻辑文件 ID：内容变化视为新文件（新 ID + 旧 ID 墓碑），
/// 改名保持同一 ID，删除需要 id + path + hash 三码一致。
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
    /// - 未变化文件按 size + mtime 跳过哈希；
    /// - 同路径内容变化：旧记录转为墓碑（保留旧 ID/path/hash），新内容生成新 ID；
    /// - 文件消失且同哈希新路径出现：视为改名，保持 ID 并更新时间戳；
    /// - 其余消失的 present 记录写入墓碑。
    pub fn scan_and_update_state(&mut self) -> Result<ScanReport> {
        let files = fs_layer::scan(&self.root)?;
        let empty_dirs = fs_layer::scan_empty_dirs(&self.root)?;
        let mut report = ScanReport {
            seen: files.len() + empty_dirs.len(),
            ..Default::default()
        };
        let mut seen_paths = HashSet::with_capacity(files.len() + empty_dirs.len());
        let mut new_files: Vec<fs_layer::HashedFile> = Vec::new();

        for meta in files {
            seen_paths.insert(meta.rel_path.clone());
            let existing = self.state.get_present_by_path(&meta.rel_path)?;
            if let Some(record) = &existing {
                if record.hash_state == HashState::Ok
                    && record.size == meta.size
                    && (record.mtime - meta.mtime).abs() < 1e-6
                {
                    report.unchanged += 1;
                    continue;
                }
                match fs_layer::wait_and_hash(
                    &meta.abs_path,
                    &meta.rel_path,
                    self.settle,
                    self.hash_timeout,
                ) {
                    Ok(hashed) => {
                        if hashed.hash == record.hash {
                            // 内容未变，仅元数据变化：保持逻辑 ID 与变更时间
                            self.state.update_meta(
                                &record.id,
                                hashed.meta.size,
                                hashed.meta.mtime,
                            )?;
                        } else {
                            // 内容变化：视为新文件，旧 ID 连同旧 path/hash 进入墓碑
                            let record = FileRecord::present(
                                new_file_id(),
                                hashed.meta.rel_path.clone(),
                                hashed.hash,
                                hashed.meta.size,
                                hashed.meta.mtime,
                                hashed.meta.mtime,
                            );
                            self.state.upsert_present(&record)?;
                        }
                        report.hashed += 1;
                    }
                    Err(_) => {
                        // 文件可能仍在保存/被占用：不更新状态库，等待下一轮扫描
                        report.skipped_unstable += 1;
                    }
                }
            } else {
                // 该路径没有 present 记录：可能是新增文件，也可能是改名目标，稍后匹配
                match fs_layer::wait_and_hash(
                    &meta.abs_path,
                    &meta.rel_path,
                    self.settle,
                    self.hash_timeout,
                ) {
                    Ok(hashed) => new_files.push(hashed),
                    Err(_) => report.skipped_unstable += 1,
                }
            }
        }

        // 空目录：以 `/` 结尾的目录标记条目参与同步
        for rel_path in &empty_dirs {
            seen_paths.insert(rel_path.clone());
            let existing = self.state.get_present_by_path(rel_path)?;
            if let Some(record) = &existing {
                if record.hash == DIR_MARKER {
                    report.unchanged += 1;
                    continue;
                }
            }
            let record = FileRecord::present(
                new_file_id(),
                rel_path.clone(),
                DIR_MARKER.to_string(),
                0,
                0.0,
                now_f64(),
            );
            self.state.upsert_present(&record)?;
            report.hashed += 1;
        }

        // 从磁盘消失的 present 记录：先按哈希匹配改名目标，匹配不到则写墓碑
        let disappeared: Vec<FileRecord> = self
            .state
            .list_present()?
            .into_iter()
            .filter(|record| !seen_paths.contains(&record.path))
            .collect();
        for record in disappeared {
            if !is_dir_path(&record.path) {
                if let Some(pos) = new_files.iter().position(|item| item.hash == record.hash) {
                    let hashed = new_files.remove(pos);
                    // 改名保持逻辑 ID；时间戳单调递增，确保改名方在裁决中胜出
                    let changed_at = now_f64().max(record.changed_at + 0.001);
                    self.state.rename_record(
                        &record.id,
                        &hashed.meta.rel_path,
                        hashed.meta.size,
                        hashed.meta.mtime,
                        changed_at,
                    )?;
                    report.renamed += 1;
                    continue;
                }
            }
            self.state.mark_deleted(&record.id)?;
            report.removed += 1;
        }

        // 剩下的新路径都是真正的新增文件
        for hashed in new_files {
            let record = FileRecord::present(
                new_file_id(),
                hashed.meta.rel_path.clone(),
                hashed.hash,
                hashed.meta.size,
                hashed.meta.mtime,
                hashed.meta.mtime,
            );
            self.state.upsert_present(&record)?;
            report.hashed += 1;
        }

        Ok(report)
    }

    /// 当前本地存在的文件/空目录摘要（按 path 索引）。
    pub fn local_entries(&self) -> Result<EntryMap> {
        let mut map = EntryMap::new();
        for record in self.state.list_present()? {
            if record.hash.is_empty() {
                continue;
            }
            map.insert(record.path.clone(), entry_from_record(record));
        }
        Ok(map)
    }

    /// 当前本地删除墓碑（按逻辑 ID 索引，包含三码 id + path + hash）。
    pub fn local_tombstones(&self) -> Result<TombstoneMap> {
        let mut map = TombstoneMap::new();
        for record in self.state.list_deleted()? {
            if record.hash.is_empty() {
                continue;
            }
            map.insert(
                record.id.clone(),
                Tombstone {
                    id: record.id,
                    path: record.path,
                    hash: record.hash,
                },
            );
        }
        Ok(map)
    }

    /// 与远端摘要、远端墓碑对账，生成同步计划。
    pub fn plan(
        &self,
        mode: SyncMode,
        direction: Option<MirrorDirection>,
        remote: &EntryMap,
        remote_tombstones: &TombstoneMap,
    ) -> Result<Vec<Action>> {
        let local = self.local_entries()?;
        let local_tombstones = self.local_tombstones()?;
        reconcile(
            mode,
            direction,
            &local,
            remote,
            &local_tombstones,
            remote_tombstones,
        )
    }

    /// 文件同步成功后记录基线时间。
    pub fn mark_synced(&self, path: &str, timestamp: i64) -> Result<()> {
        self.state.set_last_synced(path, timestamp)?;
        Ok(())
    }

    pub fn mark_synced_now(&self, path: &str) -> Result<()> {
        self.mark_synced(path, now_unix())
    }

    /// 把本地文件的安全绝对路径解析出来。
    pub fn local_path(&self, rel_path: &str) -> Result<PathBuf> {
        fs_layer::safe_join(&self.root, rel_path)
    }

    /// 获取可传输的记录；状态库缺失时现场哈希并生成新的逻辑 ID 入库。
    pub fn transfer_entry(&self, rel_path: &str) -> Result<SyncEntry> {
        if let Some(record) = self.state.get_present_by_path(rel_path)? {
            if !record.hash.is_empty() {
                return Ok(entry_from_record(record));
            }
        }
        let abs = self.local_path(rel_path)?;
        let hashed = fs_layer::wait_and_hash(&abs, rel_path, self.settle, self.hash_timeout)?;
        let record = FileRecord::present(
            new_file_id(),
            rel_path.to_string(),
            hashed.hash,
            hashed.meta.size,
            hashed.meta.mtime,
            hashed.meta.mtime,
        );
        self.state.upsert_present(&record)?;
        Ok(entry_from_record(record))
    }

    /// 发送前检查本地文件的大小和修改时间是否仍与同步条目一致，避免把正在写入的半成品传出去。
    pub fn file_matches_entry(&self, entry: &SyncEntry) -> Result<bool> {
        let abs = self.local_path(&entry.path)?;
        let meta = match fs::metadata(&abs) {
            Ok(meta) => meta,
            Err(_) => return Ok(false),
        };
        if !meta.is_file() {
            return Ok(false);
        }
        let mtime = fs_layer::mtime_secs(&meta);
        Ok(meta.len() == entry.size && (mtime - entry.mtime).abs() < 1e-6)
    }

    /// 把本地文件原始字节写入流（上传时使用）。
    pub fn copy_file_to_writer<W: Write>(&self, rel_path: &str, writer: &mut W) -> Result<()> {
        self.copy_file_to_writer_with_progress(rel_path, writer, |_| {})
    }

    /// 把本地文件原始字节写入流，并按块回调已写字节数（用于统计传输速度）。
    pub fn copy_file_to_writer_with_progress<W: Write, F: FnMut(u64)>(
        &self,
        rel_path: &str,
        writer: &mut W,
        mut on_progress: F,
    ) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        let mut file = File::open(abs)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buf)?;
            if read == 0 {
                break;
            }
            writer.write_all(&buf[..read])?;
            on_progress(read as u64);
        }
        writer.flush()?;
        Ok(())
    }

    /// 冲突副本等场景：现场哈希并登记为一个新的逻辑文件（新 ID）。
    pub fn register_local_file(&self, rel_path: &str) -> Result<SyncEntry> {
        let abs = self.local_path(rel_path)?;
        let hashed = fs_layer::wait_and_hash(&abs, rel_path, self.settle, self.hash_timeout)?;
        let record = FileRecord::present(
            new_file_id(),
            rel_path.to_string(),
            hashed.hash,
            hashed.meta.size,
            hashed.meta.mtime,
            hashed.meta.mtime,
        );
        self.state.upsert_present(&record)?;
        Ok(entry_from_record(record))
    }

    /// 从流中接收文件并原子落盘，校验哈希后按发送端逻辑 ID 写入状态库。
    #[allow(clippy::too_many_arguments)]
    pub fn receive_file_from_reader<R: Read>(
        &self,
        rel_path: &str,
        id: &str,
        expected_hash: &str,
        size: u64,
        fallback_mtime: f64,
        changed_at: f64,
        reader: &mut R,
    ) -> Result<()> {
        self.receive_file_from_reader_with_progress(
            rel_path,
            id,
            expected_hash,
            size,
            fallback_mtime,
            changed_at,
            reader,
            |_| {},
        )
    }

    /// 从流中接收文件，并按块回调已接收字节数（用于统计传输速度）。
    #[allow(clippy::too_many_arguments)]
    pub fn receive_file_from_reader_with_progress<R: Read, F: FnMut(u64)>(
        &self,
        rel_path: &str,
        id: &str,
        expected_hash: &str,
        size: u64,
        fallback_mtime: f64,
        changed_at: f64,
        reader: &mut R,
        mut on_progress: F,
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
                on_progress(want as u64);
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
            let record_id = if id.is_empty() {
                new_file_id()
            } else {
                id.to_string()
            };
            let mut record = FileRecord::present(
                record_id,
                rel_path,
                actual_hash.clone(),
                final_meta.len(),
                final_mtime,
                changed_at,
            );
            record.last_synced = Some(now_unix());
            // 同路径上的旧记录自动转为墓碑（旧 ID/path/hash 保留）
            self.state.upsert_present(&record)?;
            Ok(())
        })();

        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// 创建空目录并记录发送端逻辑 ID（被动端处理 CreateDirRequest）。
    pub fn create_dir_with_record(
        &self,
        rel_path: &str,
        id: &str,
        changed_at: f64,
    ) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        fs::create_dir_all(&abs)?;
        let record_id = if id.is_empty() {
            new_file_id()
        } else {
            id.to_string()
        };
        let mut record = FileRecord::present(
            record_id,
            rel_path.to_string(),
            DIR_MARKER.to_string(),
            0,
            0.0,
            changed_at,
        );
        record.last_synced = Some(now_unix());
        self.state.upsert_present(&record)?;
        Ok(())
    }

    /// 本地创建远端已有的空目录并采用远端记录。
    pub fn create_dir_from_entry(&self, entry: &SyncEntry) -> Result<()> {
        let abs = self.local_path(&entry.path)?;
        fs::create_dir_all(&abs)?;
        let mut record = FileRecord::present(
            entry.id.clone(),
            entry.path.clone(),
            DIR_MARKER.to_string(),
            0,
            0.0,
            entry.changed_at,
        );
        record.last_synced = Some(now_unix());
        self.state.upsert_present(&record)?;
        Ok(())
    }

    /// 删除本地文件/空目录并清理其 present 记录（镜像清理或墓碑删除时使用）。
    pub fn delete_file_and_forget(&self, rel_path: &str) -> Result<()> {
        let abs = self.local_path(rel_path)?;
        if is_dir_path(rel_path) {
            match fs::remove_dir(&abs) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    // 目录已非空时不能删除内容，只清理状态记录，交给后续文件同步处理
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
        self.state.purge_present_by_path(rel_path)?;
        Ok(())
    }

    /// 三码一致（id + path + hash）且磁盘元数据未变化时才执行删除。
    ///
    /// 返回 `Ok(true)` 表示已删除，`Ok(false)` 表示版本已变化/不存在而跳过。
    pub fn delete_matching(&self, id: &str, path: &str, hash: &str) -> Result<bool> {
        let Some(record) = self.state.get_present_by_path(path)? else {
            return Ok(false);
        };
        if record.id != id || record.path != path || record.hash != hash {
            return Ok(false);
        }
        if !is_dir_path(path) {
            let abs = self.local_path(path)?;
            match fs::metadata(&abs) {
                Ok(meta) => {
                    if meta.len() != record.size
                        || (fs_layer::mtime_secs(&meta) - record.mtime).abs() > 1e-6
                    {
                        // 磁盘内容已变化但尚未重新扫描，跳过删除等待下一轮
                        return Ok(false);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        self.delete_file_and_forget(path)?;
        // 删除文件/空目录后，向上清理已经变空的父目录：
        // 避免源端删除整棵目录树后，接收端残留空目录并在下一轮被当成新增空目录同步回去
        self.prune_empty_parents(path)?;
        Ok(true)
    }

    /// 从给定相对路径开始向上清理空目录，直到同步根目录或遇到非空目录为止。
    fn prune_empty_parents(&self, rel_path: &str) -> Result<()> {
        let mut current = rel_path.trim_end_matches('/');
        while let Some((parent, _)) = current.rsplit_once('/') {
            if parent.is_empty() {
                break;
            }
            let parent_rel = format!("{parent}/");
            let abs = self.local_path(&parent_rel)?;
            match fs::read_dir(&abs) {
                Ok(mut entries) => {
                    if entries.next().is_some() {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    current = parent;
                    continue;
                }
                Err(_) => break,
            }
            // 目录即将被清理，若状态库里还残留它的空目录记录一并清掉
            self.state.purge_present_by_path(&parent_rel)?;
            match fs::remove_dir(&abs) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => break,
            }
            current = parent;
        }
        Ok(())
    }

    /// 本地按远端胜出的路径改名（同逻辑 ID）。
    pub fn rename_local_file(
        &self,
        id: &str,
        from: &str,
        to: &str,
        changed_at: f64,
    ) -> Result<()> {
        if from == to {
            return Ok(());
        }
        let Some(record) = self.state.get_present_by_path(from)? else {
            return Ok(());
        };
        if record.id != id {
            return Ok(());
        }
        let from_abs = self.local_path(from)?;
        let to_abs = self.local_path(to)?;
        rename_on_disk(from, &from_abs, to, &to_abs)?;
        let (size, mtime) = if is_dir_path(to) {
            (0, 0.0)
        } else {
            let meta = fs::metadata(&to_abs)?;
            (meta.len(), fs_layer::mtime_secs(&meta))
        };
        self.state
            .rename_record(id, to, size, mtime, changed_at)?;
        Ok(())
    }

    /// 被动端执行改名请求：三码（id + from + hash）一致才执行。
    pub fn rename_remote_file(
        &self,
        id: &str,
        from: &str,
        to: &str,
        hash: &str,
        changed_at: f64,
    ) -> Result<bool> {
        if from == to {
            return Ok(true);
        }
        let Some(record) = self.state.get_present_by_path(from)? else {
            return Ok(false);
        };
        if record.id != id || record.path != from || record.hash != hash {
            return Ok(false);
        }
        if !is_dir_path(from) {
            let from_abs = self.local_path(from)?;
            match fs::metadata(&from_abs) {
                Ok(meta) => {
                    if meta.len() != record.size
                        || (fs_layer::mtime_secs(&meta) - record.mtime).abs() > 1e-6
                    {
                        return Ok(false);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(err) => return Err(err.into()),
            }
        }
        let from_abs = self.local_path(from)?;
        let to_abs = self.local_path(to)?;
        rename_on_disk(from, &from_abs, to, &to_abs)?;
        let (size, mtime) = if is_dir_path(to) {
            (0, 0.0)
        } else {
            let meta = fs::metadata(&to_abs)?;
            (meta.len(), fs_layer::mtime_secs(&meta))
        };
        self.state
            .rename_record(id, to, size, mtime, changed_at)?;
        Ok(true)
    }

    /// 内容一致但 ID 不同：目标端把路径上的记录 ID 换成主动端 ID。
    pub fn adopt_id_at_path(
        &self,
        path: &str,
        expected_hash: &str,
        new_id: &str,
        changed_at: f64,
    ) -> Result<bool> {
        let Some(record) = self.state.get_present_by_path(path)? else {
            return Ok(false);
        };
        if record.hash != expected_hash {
            return Ok(false);
        }
        if record.id != new_id {
            self.state
                .replace_id_at_path(&record.id, new_id, path, changed_at)?;
        }
        Ok(true)
    }

    /// 内容一致但 ID 不同：本地采用远端 ID。
    pub fn adopt_remote_entry(&self, entry: &SyncEntry) -> Result<()> {
        let Some(record) = self.state.get_present_by_path(&entry.path)? else {
            return Ok(());
        };
        if record.hash != entry.hash {
            return Ok(());
        }
        if record.id != entry.id {
            self.state
                .replace_id_at_path(&record.id, &entry.id, &entry.path, entry.changed_at)?;
        }
        Ok(())
    }

    /// 清理指定墓碑（对端确认删除后调用）。
    pub fn purge_tombstone(&self, id: &str) -> Result<()> {
        self.state.purge_tombstone(id)?;
        Ok(())
    }

    /// 对端回执 ok 后，按三码清理本地墓碑。
    pub fn purge_matching_tombstone(&self, id: &str, path: &str, hash: &str) -> Result<()> {
        self.state.purge_matching_tombstone(id, path, hash)?;
        Ok(())
    }

    /// 清理全部墓碑（镜像模式不使用墓碑，避免长期累积）。
    pub fn purge_all_tombstones(&self) -> Result<()> {
        self.state.purge_all_tombstones()?;
        Ok(())
    }
}

fn entry_from_record(record: FileRecord) -> SyncEntry {
    SyncEntry {
        id: record.id,
        path: record.path,
        hash: record.hash,
        size: record.size,
        mtime: record.mtime,
        changed_at: record.changed_at,
    }
}

fn rename_on_disk(from_rel: &str, from_abs: &Path, to_rel: &str, to_abs: &Path) -> Result<()> {
    if let Some(parent) = to_abs.parent() {
        fs::create_dir_all(parent)?;
    }
    if to_abs.exists() {
        if is_dir_path(to_rel) || is_dir_path(from_rel) {
            let _ = fs::remove_dir(to_abs);
        } else {
            let _ = fs::remove_file(to_abs);
        }
    }
    fs::rename(from_abs, to_abs)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::FileState;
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

        // 内容变化：同路径生成新 ID，旧 ID 连同旧 path/hash 进入墓碑
        let old_id = eng.local_entries().unwrap()["a.txt"].id.clone();
        let old_hash = eng.local_entries().unwrap()["a.txt"].hash.clone();
        fs::write(root.join("a.txt"), "one-updated").unwrap();
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.hashed, 1);
        let updated = eng.local_entries().unwrap();
        assert_ne!(updated["a.txt"].id, old_id);
        assert_ne!(updated["a.txt"].hash, old_hash);
        let tombs = eng.local_tombstones().unwrap();
        let old_tomb = tombs.get(&old_id).unwrap();
        assert_eq!(old_tomb.path, "a.txt");
        assert_eq!(old_tomb.hash, old_hash);

        // 删除文件写入墓碑
        fs::remove_file(root.join("sub").join("b.txt")).unwrap();
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.removed, 1);
        let local = eng.local_entries().unwrap();
        assert_eq!(local.len(), 2);
        assert!(local.contains_key("a.txt"));
        // 子目录清空后作为空目录条目参与同步
        assert_eq!(local["sub/"].hash, DIR_MARKER);
        assert_eq!(
            eng.state()
                .list_deleted()
                .unwrap()
                .iter()
                .filter(|r| r.state == FileState::Deleted)
                .count(),
            2
        );
    }

    #[test]
    fn scan_detects_rename_and_keeps_id() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("old.txt"), "same content").unwrap();
        let db = dir.path().join("state.db");

        let mut eng = engine(&root, &db);
        eng.scan_and_update_state().unwrap();
        let before = eng.local_entries().unwrap()["old.txt"].clone();

        fs::rename(root.join("old.txt"), root.join("new.txt")).unwrap();
        let report = eng.scan_and_update_state().unwrap();
        assert_eq!(report.renamed, 1);
        assert_eq!(report.removed, 0);

        let after = eng.local_entries().unwrap();
        assert!(!after.contains_key("old.txt"));
        let renamed = &after["new.txt"];
        assert_eq!(renamed.id, before.id);
        assert_eq!(renamed.hash, before.hash);
        assert!(renamed.changed_at >= before.changed_at);
        assert!(eng.local_tombstones().unwrap().is_empty());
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
    fn plan_uses_id_model_after_sync() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), "hello").unwrap();
        let mut eng = engine(&root, &dir.path().join("state.db"));
        eng.scan_and_update_state().unwrap();
        let local = eng.local_entries().unwrap();

        // 远端已有同样内容、同 ID：不应产生动作
        let actions = eng
            .plan(SyncMode::TwoWay, None, &local, &TombstoneMap::new())
            .unwrap();
        assert!(actions.is_empty());

        // 远端删除（墓碑三码一致）-> 删除本地
        let entry = local["a.txt"].clone();
        let mut remote_tombs = TombstoneMap::new();
        remote_tombs.insert(
            entry.id.clone(),
            Tombstone {
                id: entry.id.clone(),
                path: entry.path.clone(),
                hash: entry.hash.clone(),
            },
        );
        let actions = eng
            .plan(SyncMode::TwoWay, None, &EntryMap::new(), &remote_tombs)
            .unwrap();
        assert_eq!(
            actions,
            vec![Action::DeleteLocal {
                tombstone: Tombstone {
                    id: entry.id.clone(),
                    path: entry.path.clone(),
                    hash: entry.hash.clone(),
                }
            }]
        );

        // 本地修改后（新 ID + 旧墓碑）对远端旧版本：先三码删除旧版本再上传新版本
        fs::write(root.join("a.txt"), "changed").unwrap();
        eng.scan_and_update_state().unwrap();
        let actions = eng
            .plan(SyncMode::TwoWay, None, &local, &TombstoneMap::new())
            .unwrap();
        assert_eq!(
            actions,
            vec![
                Action::DeleteRemote {
                    tombstone: Tombstone {
                        id: entry.id.clone(),
                        path: entry.path.clone(),
                        hash: entry.hash.clone(),
                    }
                },
                Action::Upload {
                    entry: eng.local_entries().unwrap()["a.txt"].clone()
                }
            ]
        );
    }

    #[test]
    fn delete_matching_prunes_empty_parent_dirs() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sync");
        fs::create_dir_all(root.join("tree").join("sub")).unwrap();
        fs::write(root.join("tree").join("sub").join("file.txt"), "data").unwrap();
        let mut eng = engine(&root, &dir.path().join("state.db"));
        eng.scan_and_update_state().unwrap();

        let entry = eng.local_entries().unwrap()["tree/sub/file.txt"].clone();
        let deleted = eng
            .delete_matching(&entry.id, &entry.path, &entry.hash)
            .unwrap();
        assert!(deleted);
        assert!(!root.join("tree").join("sub").exists());
        assert!(!root.join("tree").exists());
    }
}
