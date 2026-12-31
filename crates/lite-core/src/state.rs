// LANSyncBox Lite SQLite 同步状态库
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::Result;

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
#[derive(Debug, Clone, PartialEq)]
pub struct FileRecord {
    pub path: String,
    pub file_id: String,
    pub hash: String,
    /// 上次同步成功时的内容哈希（基线）；当前 hash 变化后仍保留，用于冲突/删除判断。
    pub synced_hash: String,
    pub size: u64,
    pub mtime: f64,
    pub hash_state: HashState,
    pub state: FileState,
    pub version: u64,
    pub last_synced: Option<i64>,
    pub updated_at: i64,
}

impl FileRecord {
    pub fn present(
        path: impl Into<String>,
        file_id: impl Into<String>,
        hash: impl Into<String>,
        size: u64,
        mtime: f64,
    ) -> Self {
        Self {
            path: path.into(),
            file_id: file_id.into(),
            hash: hash.into(),
            synced_hash: String::new(),
            size,
            mtime,
            hash_state: HashState::Ok,
            state: FileState::Present,
            version: 0,
            last_synced: None,
            updated_at: now_unix(),
        }
    }
}

/// 每个同步项独立的状态库（SQLite + WAL）。
pub struct StateStore {
    conn: Connection,
}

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
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS files (
                path TEXT PRIMARY KEY,
                file_id TEXT NOT NULL,
                hash TEXT NOT NULL DEFAULT '',
                synced_hash TEXT NOT NULL DEFAULT '',
                size INTEGER NOT NULL DEFAULT 0,
                mtime REAL NOT NULL DEFAULT 0,
                hash_state TEXT NOT NULL DEFAULT 'pending',
                state TEXT NOT NULL DEFAULT 'present',
                version INTEGER NOT NULL DEFAULT 0,
                last_synced INTEGER,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_files_state ON files(state);
            CREATE INDEX IF NOT EXISTS idx_files_hash ON files(hash);
            "#,
        )?;
        // 兼容早期没有 synced_hash 列的数据库
        let has_synced_hash: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('files') WHERE name = 'synced_hash'",
            [],
            |row| row.get::<_, i64>(0).map(|n| n > 0),
        )?;
        if !has_synced_hash {
            self.conn.execute(
                "ALTER TABLE files ADD COLUMN synced_hash TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        Ok(())
    }

    /// 写入/更新一个存在的文件；版本号自增。
    pub fn upsert_present(&self, record: &FileRecord) -> Result<()> {
        self.conn.execute(
            r#"
            INSERT INTO files
                (path, file_id, hash, synced_hash, size, mtime, hash_state, state,
                 version, last_synced, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'present', ?8, ?9, ?10)
            ON CONFLICT(path) DO UPDATE SET
                file_id = excluded.file_id,
                hash = excluded.hash,
                synced_hash = excluded.synced_hash,
                size = excluded.size,
                mtime = excluded.mtime,
                hash_state = excluded.hash_state,
                state = 'present',
                version = files.version + 1,
                last_synced = excluded.last_synced,
                updated_at = excluded.updated_at
            "#,
            params![
                record.path,
                record.file_id,
                record.hash,
                record.synced_hash,
                record.size as i64,
                record.mtime,
                record.hash_state.as_str(),
                record.version.max(1) as i64,
                record.last_synced,
                record.updated_at,
            ],
        )?;
        Ok(())
    }

    /// 标记删除并保留墓碑；不存在时插入一条墓碑记录。
    pub fn mark_deleted(&self, path: &str) -> Result<()> {
        let now = now_unix();
        let changed = self.conn.execute(
            r#"
            UPDATE files
            SET state = 'deleted', size = 0, hash_state = 'ok',
                version = version + 1, updated_at = ?2
            WHERE path = ?1
            "#,
            params![path, now],
        )?;
        if changed == 0 {
            self.conn.execute(
                r#"
                INSERT INTO files
                    (path, file_id, hash, size, mtime, hash_state, state, version, last_synced, updated_at)
                VALUES (?1, '', '', 0, 0, 'ok', 'deleted', 1, NULL, ?2)
                "#,
                params![path, now],
            )?;
        }
        Ok(())
    }

    pub fn get(&self, path: &str) -> Result<Option<FileRecord>> {
        let record = self
            .conn
            .query_row(
                r#"
                SELECT path, file_id, hash, synced_hash, size, mtime, hash_state, state,
                       version, last_synced, updated_at
                FROM files WHERE path = ?1
                "#,
                params![path],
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
        let mut stmt = self.conn.prepare(
            r#"
            SELECT path, file_id, hash, synced_hash, size, mtime, hash_state, state,
                   version, last_synced, updated_at
            FROM files ORDER BY path
            "#,
        )?;
        let rows = stmt.query_map([], row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn list_by_state(&self, state: &str) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT path, file_id, hash, synced_hash, size, mtime, hash_state, state,
                   version, last_synced, updated_at
            FROM files WHERE state = ?1 ORDER BY path
            "#,
        )?;
        let rows = stmt.query_map(params![state], row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_last_synced(&self, path: &str, timestamp: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET last_synced = ?2, synced_hash = hash WHERE path = ?1",
            params![path, timestamp],
        )?;
        Ok(())
    }

    /// 物理删除记录（清理过期墓碑时使用）。
    pub fn purge(&self, path: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM files WHERE path = ?1", params![path])?;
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
        path: row.get(0)?,
        file_id: row.get(1)?,
        hash: row.get(2)?,
        synced_hash: row.get(3)?,
        size: row.get::<_, i64>(4)?.max(0) as u64,
        mtime: row.get(5)?,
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
        {
            let store = StateStore::open(&path).unwrap();
            store
                .upsert_present(&FileRecord::present("docs/a.txt", "id-a", "hash-a", 3, 1.0))
                .unwrap();
            store.set_last_synced("docs/a.txt", 123).unwrap();
            store.set_meta("schema_version", "1").unwrap();
        }
        {
            let store = StateStore::open(&path).unwrap();
            let record = store.get("docs/a.txt").unwrap().unwrap();
            assert_eq!(record.hash, "hash-a");
            assert_eq!(record.version, 1);
            assert_eq!(record.last_synced, Some(123));
            assert_eq!(
                store.get_meta("schema_version").unwrap().as_deref(),
                Some("1")
            );

            store.mark_deleted("docs/a.txt").unwrap();
            let tomb = store.get("docs/a.txt").unwrap().unwrap();
            assert_eq!(tomb.state, FileState::Deleted);
            assert_eq!(tomb.hash, "hash-a");
            assert_eq!(tomb.version, 2);
            assert!(store.list_present().unwrap().is_empty());
            assert_eq!(store.list_deleted().unwrap().len(), 1);
        }
    }

    #[test]
    fn transaction_rolls_back_on_error() {
        let dir = tempdir().unwrap();
        let mut store = StateStore::open(&dir.path().join("s.db")).unwrap();
        let result: Result<()> = store.transaction(|tx| {
            tx.execute(
                "INSERT INTO files(path, file_id, hash, size, mtime, hash_state, state, version, updated_at)
                 VALUES ('a', 'id', 'h', 1, 1, 'ok', 'present', 1, 0)",
                [],
            )?;
            Err(crate::Error::State("boom".into()))
        });
        assert!(result.is_err());
        assert!(store.get("a").unwrap().is_none());
    }
}
