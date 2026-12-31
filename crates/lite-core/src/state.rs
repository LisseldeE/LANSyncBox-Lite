// LANSyncBox Lite SQLite 同步状态库
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashState {
    Pending,
    Ok,
    Failed,
}

impl HashState {
    pub fn as_str(self) -> &'static str {
        match self {
            HashState::Pending => "pending",
            HashState::Ok => "ok",
            HashState::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "ok" => HashState::Ok,
            "failed" => HashState::Failed,
            _ => HashState::Pending,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Present,
    Deleted,
}

impl FileState {
    pub fn as_str(self) -> &'static str {
        match self {
            FileState::Present => "present",
            FileState::Deleted => "deleted",
        }
    }

    pub fn parse(raw: &str) -> Self {
        if raw == "deleted" {
            FileState::Deleted
        } else {
            FileState::Present
        }
    }
}

/// 状态库中的文件记录。
///
/// `id` 是跨端共享的逻辑文件 ID：文件内容变化会生成新 ID，旧 ID 连同旧 path/hash
/// 进入墓碑；改名保持同一 ID，只更新 path。
#[derive(Debug, Clone, PartialEq)]
pub struct FileRecord {
    pub id: String,
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: f64,
    /// 逻辑变更时间：用于改名/初始合并时的时间戳裁决。
    pub changed_at: f64,
    pub hash_state: HashState,
    pub state: FileState,
    pub version: u64,
    pub last_synced: Option<i64>,
    pub updated_at: i64,
}

impl FileRecord {
    pub fn present(
        id: impl Into<String>,
        path: impl Into<String>,
        hash: impl Into<String>,
        size: u64,
        mtime: f64,
        changed_at: f64,
    ) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            hash: hash.into(),
            size,
            mtime,
            changed_at,
            hash_state: HashState::Ok,
            state: FileState::Present,
            version: 0,
            last_synced: None,
            updated_at: now_unix(),
        }
    }
}

/// 生成新的逻辑文件 ID（UUID v4）。
pub fn new_file_id() -> String {
    Uuid::new_v4().to_string()
}

/// 当前 Unix 时间（秒，浮点）。
pub fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 每个同步项独立的状态库（SQLite + WAL）。
pub struct StateStore {
    conn: Connection,
}

const CREATE_FILES_SQL: &str = r#"
    CREATE TABLE IF NOT EXISTS meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS files (
        id TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        hash TEXT NOT NULL DEFAULT '',
        size INTEGER NOT NULL DEFAULT 0,
        mtime REAL NOT NULL DEFAULT 0,
        changed_at REAL NOT NULL DEFAULT 0,
        hash_state TEXT NOT NULL DEFAULT 'ok',
        state TEXT NOT NULL DEFAULT 'present',
        version INTEGER NOT NULL DEFAULT 0,
        last_synced INTEGER,
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_files_present_path
        ON files(path) WHERE state = 'present';
    CREATE INDEX IF NOT EXISTS idx_files_state ON files(state);
    CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);
"#;

const SELECT_COLUMNS: &str = "id, path, hash, size, mtime, changed_at, hash_state, state, version, last_synced, updated_at";

impl StateStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<()> {
        let has_table: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'files'",
            [],
            |row| row.get::<_, i64>(0).map(|n| n > 0),
        )?;
        let has_id_column = if has_table {
            self.conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('files') WHERE name = 'id'",
                [],
                |row| row.get::<_, i64>(0).map(|n| n > 0),
            )?
        } else {
            false
        };
        let mut legacy_present = Vec::new();
        if has_table && !has_id_column {
            // 旧版状态库按 path 主键、file_id=哈希且依赖 synced_hash 基线：
            // 迁移为逻辑 ID 模型时保留当前存在的文件，旧墓碑/基线不再适用。
            legacy_present = self.read_legacy_present()?;
            self.conn.execute_batch("DROP TABLE files;")?;
        }
        self.conn.execute_batch(CREATE_FILES_SQL)?;
        if !legacy_present.is_empty() {
            let tx = self.conn.unchecked_transaction()?;
            for (path, hash, size, mtime, version, last_synced, updated_at) in legacy_present {
                tx.execute(
                    "INSERT OR REPLACE INTO files
                        (id, path, hash, size, mtime, changed_at, hash_state, state,
                         version, last_synced, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'ok', 'present', ?7, ?8, ?9)",
                    params![
                        new_file_id(),
                        path,
                        hash,
                        size,
                        mtime,
                        mtime,
                        version,
                        last_synced,
                        updated_at
                    ],
                )?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn read_legacy_present(
        &self,
    ) -> Result<Vec<(String, String, i64, f64, i64, Option<i64>, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT path, hash, size, mtime, version, last_synced, updated_at
             FROM files WHERE state = 'present' AND hash <> ''",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 写入/更新一个存在的文件；同一路径上其他 present 记录自动转为墓碑。
    pub fn upsert_present(&self, record: &FileRecord) -> Result<()> {
        let now = now_unix();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE files
             SET state = 'deleted', size = 0, version = version + 1, updated_at = ?3
             WHERE path = ?1 AND state = 'present' AND id <> ?2",
            params![record.path, record.id, now],
        )?;
        tx.execute(
            r#"
            INSERT INTO files
                (id, path, hash, size, mtime, changed_at, hash_state, state,
                 version, last_synced, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'present', ?8, ?9, ?10)
            ON CONFLICT(id) DO UPDATE SET
                path = excluded.path,
                hash = excluded.hash,
                size = excluded.size,
                mtime = excluded.mtime,
                changed_at = excluded.changed_at,
                hash_state = excluded.hash_state,
                state = 'present',
                version = files.version + 1,
                last_synced = excluded.last_synced,
                updated_at = excluded.updated_at
            "#,
            params![
                record.id,
                record.path,
                record.hash,
                record.size as i64,
                record.mtime,
                record.changed_at,
                record.hash_state.as_str(),
                record.version.max(1) as i64,
                record.last_synced,
                record.updated_at,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 内容哈希未变，仅更新文件元数据（保留 ID 与 changed_at）。
    pub fn update_meta(&self, id: &str, size: u64, mtime: f64) -> Result<()> {
        self.conn.execute(
            "UPDATE files
             SET size = ?2, mtime = ?3, version = version + 1, updated_at = ?4
             WHERE id = ?1 AND state = 'present'",
            params![id, size as i64, mtime, now_unix()],
        )?;
        Ok(())
    }

    /// 改名/移动：保持 ID 与哈希，只更新路径；目标路径上的其他 present 记录转为墓碑。
    pub fn rename_record(
        &self,
        id: &str,
        new_path: &str,
        size: u64,
        mtime: f64,
        changed_at: f64,
    ) -> Result<()> {
        let now = now_unix();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE files
             SET state = 'deleted', size = 0, version = version + 1, updated_at = ?3
             WHERE path = ?1 AND state = 'present' AND id <> ?2",
            params![new_path, id, now],
        )?;
        let changed = tx.execute(
            "UPDATE files
             SET path = ?2, size = ?3, mtime = ?4, changed_at = ?5,
                 version = version + 1, updated_at = ?6
             WHERE id = ?1 AND state = 'present'",
            params![id, new_path, size as i64, mtime, changed_at, now],
        )?;
        if changed == 0 {
            return Err(Error::State(format!("待改名的文件记录不存在: {id}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// 标记删除并保留墓碑（id + path + hash 三码，供对端校验删除）。
    pub fn mark_deleted(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE files
             SET state = 'deleted', size = 0, version = version + 1, updated_at = ?2
             WHERE id = ?1 AND state = 'present'",
            params![id, now_unix()],
        )?;
        Ok(())
    }

    /// 把路径上 present 记录的 ID 换成合并胜出的 ID（内容一致时使用）。
    pub fn replace_id_at_path(
        &self,
        old_id: &str,
        new_id: &str,
        path: &str,
        changed_at: f64,
    ) -> Result<()> {
        let now = now_unix();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM files WHERE id = ?1 AND id <> ?2",
            params![new_id, old_id],
        )?;
        let changed = tx.execute(
            "UPDATE files
             SET id = ?2, changed_at = ?3, version = version + 1, updated_at = ?4
             WHERE id = ?1 AND state = 'present' AND path = ?5",
            params![old_id, new_id, changed_at, now, path],
        )?;
        if changed == 0 {
            return Err(Error::State("待合并的文件记录不存在".into()));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_present_by_path(&self, path: &str) -> Result<Option<FileRecord>> {
        let record = self
            .conn
            .query_row(
                &format!(
                    "SELECT {SELECT_COLUMNS} FROM files WHERE path = ?1 AND state = 'present'"
                ),
                params![path],
                row_to_record,
            )
            .optional()?;
        Ok(record)
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<FileRecord>> {
        let record = self
            .conn
            .query_row(
                &format!("SELECT {SELECT_COLUMNS} FROM files WHERE id = ?1"),
                params![id],
                row_to_record,
            )
            .optional()?;
        Ok(record)
    }

    pub fn list_present(&self) -> Result<Vec<FileRecord>> {
        self.list_by_state("present")
    }

    pub fn list_deleted(&self) -> Result<Vec<FileRecord>> {
        self.list_by_state("deleted")
    }

    pub fn list_all(&self) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM files ORDER BY path, id"
        ))?;
        let rows = stmt.query_map([], row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn list_by_state(&self, state: &str) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SELECT_COLUMNS} FROM files WHERE state = ?1 ORDER BY path, id"
        ))?;
        let rows = stmt.query_map(params![state], row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_last_synced(&self, path: &str, timestamp: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET last_synced = ?2 WHERE path = ?1 AND state = 'present'",
            params![path, timestamp],
        )?;
        Ok(())
    }

    /// 物理删除指定 ID 的记录（清理墓碑/合并旧 ID 时使用）。
    pub fn purge(&self, id: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM files WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    pub fn purge_tombstone(&self, id: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "DELETE FROM files WHERE id = ?1 AND state = 'deleted'",
            params![id],
        )?;
        Ok(changed > 0)
    }

    /// 仅在墓碑的 id + path + hash 三码一致时清理。
    pub fn purge_matching_tombstone(&self, id: &str, path: &str, hash: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "DELETE FROM files
             WHERE id = ?1 AND path = ?2 AND hash = ?3 AND state = 'deleted'",
            params![id, path, hash],
        )?;
        Ok(changed > 0)
    }

    pub fn purge_all_tombstones(&self) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE state = 'deleted'", [])?;
        Ok(())
    }

    pub fn purge_present_by_path(&self, path: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "DELETE FROM files WHERE path = ?1 AND state = 'present'",
            params![path],
        )?;
        Ok(changed > 0)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let value = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    /// 在事务中执行批量写入。
    pub fn transaction<T>(
        &mut self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = self.conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRecord> {
    let hash_state: String = row.get(6)?;
    let state: String = row.get(7)?;
    Ok(FileRecord {
        id: row.get(0)?,
        path: row.get(1)?,
        hash: row.get(2)?,
        size: row.get::<_, i64>(3)?.max(0) as u64,
        mtime: row.get(4)?,
        changed_at: row.get(5)?,
        hash_state: HashState::parse(&hash_state),
        state: FileState::parse(&state),
        version: row.get::<_, i64>(8)?.max(0) as u64,
        last_synced: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn persists_records_and_tombstones_across_reopen() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state").join("item-1.db");
        let id = "id-a";
        {
            let store = StateStore::open(&path).unwrap();
            store
                .upsert_present(&FileRecord::present(
                    id,
                    "docs/a.txt",
                    "hash-a",
                    3,
                    1.0,
                    1.0,
                ))
                .unwrap();
            store.set_last_synced("docs/a.txt", 123).unwrap();
            store.set_meta("schema_version", "2").unwrap();
        }
        {
            let store = StateStore::open(&path).unwrap();
            let record = store.get_present_by_path("docs/a.txt").unwrap().unwrap();
            assert_eq!(record.id, id);
            assert_eq!(record.hash, "hash-a");
            assert_eq!(record.version, 1);
            assert_eq!(record.last_synced, Some(123));
            assert_eq!(
                store.get_meta("schema_version").unwrap().as_deref(),
                Some("2")
            );

            store.mark_deleted(id).unwrap();
            let tomb = store.get_by_id(id).unwrap().unwrap();
            assert_eq!(tomb.state, FileState::Deleted);
            assert_eq!(tomb.hash, "hash-a");
            assert_eq!(tomb.path, "docs/a.txt");
            assert_eq!(tomb.version, 2);
            assert!(store.list_present().unwrap().is_empty());
            assert_eq!(store.list_deleted().unwrap().len(), 1);
        }
    }

    #[test]
    fn new_content_at_same_path_tombstones_old_id() {
        let dir = tempdir().unwrap();
        let store = StateStore::open(&dir.path().join("s.db")).unwrap();
        store
            .upsert_present(&FileRecord::present("id-1", "a.txt", "h1", 1, 1.0, 1.0))
            .unwrap();
        store
            .upsert_present(&FileRecord::present("id-2", "a.txt", "h2", 2, 2.0, 2.0))
            .unwrap();

        let present = store.list_present().unwrap();
        assert_eq!(present.len(), 1);
        assert_eq!(present[0].id, "id-2");
        let deleted = store.list_deleted().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].id, "id-1");
        assert_eq!(deleted[0].hash, "h1");
        assert_eq!(deleted[0].path, "a.txt");
    }

    #[test]
    fn replace_id_merges_same_content_record() {
        let dir = tempdir().unwrap();
        let store = StateStore::open(&dir.path().join("s.db")).unwrap();
        store
            .upsert_present(&FileRecord::present("old-id", "a.txt", "h1", 1, 1.0, 1.0))
            .unwrap();
        store
            .replace_id_at_path("old-id", "new-id", "a.txt", 5.0)
            .unwrap();
        assert!(store.get_by_id("old-id").unwrap().is_none());
        let record = store.get_by_id("new-id").unwrap().unwrap();
        assert_eq!(record.path, "a.txt");
        assert_eq!(record.changed_at, 5.0);
    }

    #[test]
    fn transaction_rolls_back_on_error() {
        let dir = tempdir().unwrap();
        let mut store = StateStore::open(&dir.path().join("s.db")).unwrap();
        let result: Result<()> = store.transaction(|tx| {
            tx.execute(
                "INSERT INTO files(id, path, hash, size, mtime, changed_at, hash_state, state, version, updated_at)
                 VALUES ('a', 'a', 'h', 1, 1, 1, 'ok', 'present', 1, 0)",
                [],
            )?;
            Err(crate::Error::State("boom".into()))
        });
        assert!(result.is_err());
        assert!(store.get_by_id("a").unwrap().is_none());
    }
}
