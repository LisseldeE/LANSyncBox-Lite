// LANSyncBox Lite 同步对账计划
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{MirrorDirection, SyncMode};
use crate::error::{Error, Result};

/// 参与对账的文件摘要（包含跨端共享的逻辑文件 ID）。
#[derive(Debug, Clone, PartialEq)]
pub struct SyncEntry {
    pub id: String,
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: f64,
    /// 逻辑变更时间，用于改名/初始合并的时间戳裁决。
    pub changed_at: f64,
}

/// 删除墓碑：必须 id + path + hash 三码一致才允许执行删除。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub id: String,
    pub path: String,
    pub hash: String,
}

impl Tombstone {
    pub fn matches(&self, entry: &SyncEntry) -> bool {
        self.id == entry.id && self.path == entry.path && self.hash == entry.hash
    }
}

pub type EntryMap = BTreeMap<String, SyncEntry>;
pub type TombstoneMap = BTreeMap<String, Tombstone>;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// 本地 -> 远端
    Upload { entry: SyncEntry },
    /// 远端 -> 本地
    Download { entry: SyncEntry },
    /// 同一逻辑 ID 改名：让远端把 from 改名为 to
    RenameRemote {
        id: String,
        from: String,
        to: String,
        hash: String,
        changed_at: f64,
    },
    /// 同一逻辑 ID 改名：本地把 from 改名为 to
    RenameLocal {
        id: String,
        from: String,
        to: String,
        changed_at: f64,
    },
    /// 内容一致但 ID 不同：本地采用远端 ID
    AdoptLocal { entry: SyncEntry },
    /// 内容一致但 ID 不同：让远端采用本地 ID
    AdoptRemote { entry: SyncEntry },
    /// 删除远端文件（双向：墓碑三码；镜像：id/hash 为空，按路径删除）
    DeleteRemote { tombstone: Tombstone },
    /// 删除本地文件（双向：远端墓碑三码匹配；镜像：id/hash 为空，按路径删除）
    DeleteLocal { tombstone: Tombstone },
    /// 远端墓碑不适用于本地当前文件，仅回执让远端清理墓碑
    AckRemoteTombstone { tombstone: Tombstone },
    /// 本地墓碑在远端没有匹配文件，直接清理
    PurgeLocalTombstone { id: String },
    /// 双方同时修改/修改与删除冲突，需要生成冲突副本
    Conflict { path: String },
}

/// 根据本地、远端、墓碑生成同步计划。
///
/// - 双向：逻辑文件 ID 模型；内容变化视为新文件（旧 ID 进墓碑），改名保持 ID，
///   删除必须 id + path + hash 三码一致，初始同内容不同 ID 按时间戳合并。
/// - 镜像：保持原有 path + hash 语义，不使用墓碑与 ID。
pub fn reconcile(
    mode: SyncMode,
    direction: Option<MirrorDirection>,
    local: &EntryMap,
    remote: &EntryMap,
    local_tombstones: &TombstoneMap,
    remote_tombstones: &TombstoneMap,
) -> Result<Vec<Action>> {
    match mode {
        SyncMode::TwoWay => Ok(reconcile_two_way(
            local,
            remote,
            local_tombstones,
            remote_tombstones,
        )),
        SyncMode::Mirror => {
            let direction = direction.ok_or_else(|| Error::Config("镜像同步缺少方向".into()))?;
            Ok(match direction {
                MirrorDirection::LocalToRemote => mirror(local, remote, true),
                MirrorDirection::RemoteToLocal => mirror(local, remote, false),
            })
        }
    }
}

fn take_by_id(
    by_id: &mut BTreeMap<String, SyncEntry>,
    by_path: &mut BTreeMap<String, SyncEntry>,
    id: &str,
) -> Option<SyncEntry> {
    let entry = by_id.remove(id)?;
    by_path.remove(&entry.path);
    Some(entry)
}

fn reconcile_two_way(
    local: &EntryMap,
    remote: &EntryMap,
    local_tombstones: &TombstoneMap,
    remote_tombstones: &TombstoneMap,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut local_by_id: BTreeMap<String, SyncEntry> = local
        .values()
        .cloned()
        .map(|entry| (entry.id.clone(), entry))
        .collect();
    let mut local_by_path: BTreeMap<String, SyncEntry> = local
        .values()
        .cloned()
        .map(|entry| (entry.path.clone(), entry))
        .collect();
    let mut remote_by_id: BTreeMap<String, SyncEntry> = remote
        .values()
        .cloned()
        .map(|entry| (entry.id.clone(), entry))
        .collect();
    let mut remote_by_path: BTreeMap<String, SyncEntry> = remote
        .values()
        .cloned()
        .map(|entry| (entry.path.clone(), entry))
        .collect();

    // 1. 远端墓碑：三码一致才删除本地；否则只回执清理远端墓碑
    for tomb in remote_tombstones.values() {
        let matched = local_by_path
            .get(&tomb.path)
            .map(|entry| tomb.matches(entry))
            .unwrap_or(false);
        if matched {
            take_by_id(&mut local_by_id, &mut local_by_path, &tomb.id);
            actions.push(Action::DeleteLocal {
                tombstone: tomb.clone(),
            });
        } else {
            actions.push(Action::AckRemoteTombstone {
                tombstone: tomb.clone(),
            });
        }
    }

    // 2. 本地墓碑：远端存在三码一致的文件才发起删除；否则直接清理本地墓碑
    for tomb in local_tombstones.values() {
        let matched = remote_by_path
            .get(&tomb.path)
            .map(|entry| tomb.matches(entry))
            .unwrap_or(false);
        if matched {
            take_by_id(&mut remote_by_id, &mut remote_by_path, &tomb.id);
            actions.push(Action::DeleteRemote {
                tombstone: tomb.clone(),
            });
        } else {
            actions.push(Action::PurgeLocalTombstone {
                id: tomb.id.clone(),
            });
        }
    }

    // 3. 同一逻辑 ID 在双端都存在：一致 / 改名 / 冲突
    let common_ids: Vec<String> = local_by_id
        .keys()
        .filter(|id| remote_by_id.contains_key(*id))
        .cloned()
        .collect();
    for id in common_ids {
        let Some(local_entry) = local_by_id.get(&id).cloned() else {
            continue;
        };
        let Some(remote_entry) = remote_by_id.get(&id).cloned() else {
            continue;
        };
        take_by_id(&mut local_by_id, &mut local_by_path, &id);
        take_by_id(&mut remote_by_id, &mut remote_by_path, &id);

        if local_entry.path == remote_entry.path {
            if local_entry.hash != remote_entry.hash {
                actions.push(Action::Conflict {
                    path: local_entry.path,
                });
            }
            continue;
        }
        if local_entry.hash == remote_entry.hash {
            // 同 ID 同哈希不同路径 = 改名：时间戳新的路径胜出，平局取字典序较小路径
            let local_wins = local_entry.changed_at > remote_entry.changed_at
                || (local_entry.changed_at == remote_entry.changed_at
                    && local_entry.path < remote_entry.path);
            if local_wins {
                actions.push(Action::RenameRemote {
                    id: id.clone(),
                    from: remote_entry.path,
                    to: local_entry.path,
                    hash: local_entry.hash,
                    changed_at: local_entry.changed_at,
                });
            } else {
                actions.push(Action::RenameLocal {
                    id: id.clone(),
                    from: local_entry.path,
                    to: remote_entry.path,
                    changed_at: remote_entry.changed_at,
                });
            }
        } else {
            // 逻辑 ID 相同但哈希不同（正常流程不会出现），按冲突兜底
            actions.push(Action::Conflict {
                path: local_entry.path,
            });
        }
    }

    // 4. 同路径但不同 ID：内容一致则合并 ID；内容不同则冲突
    let common_paths: Vec<String> = local_by_path
        .keys()
        .filter(|path| remote_by_path.contains_key(*path))
        .cloned()
        .collect();
    for path in common_paths {
        let Some(local_entry) = local_by_path.get(&path).cloned() else {
            continue;
        };
        let Some(remote_entry) = remote_by_path.get(&path).cloned() else {
            continue;
        };
        take_by_id(&mut local_by_id, &mut local_by_path, &local_entry.id);
        take_by_id(&mut remote_by_id, &mut remote_by_path, &remote_entry.id);

        if local_entry.hash == remote_entry.hash {
            // 同 path、同哈希、同 name 视为同一文件：最后修改时间胜出，
            // 时间戳也相同则比较 UUID（随机 ID 等价于随机选一个），两端结果一致
            let local_wins = local_entry.changed_at > remote_entry.changed_at
                || (local_entry.changed_at == remote_entry.changed_at
                    && local_entry.id < remote_entry.id);
            if local_wins {
                actions.push(Action::AdoptRemote {
                    entry: local_entry,
                });
            } else {
                actions.push(Action::AdoptLocal {
                    entry: remote_entry,
                });
            }
        } else {
            actions.push(Action::Conflict { path });
        }
    }

    // 5. 剩余单端存在的条目：本地新增上传，远端新增下载
    let mut uploads: Vec<SyncEntry> = local_by_id.into_values().collect();
    uploads.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in uploads {
        actions.push(Action::Upload { entry });
    }
    let mut downloads: Vec<SyncEntry> = remote_by_id.into_values().collect();
    downloads.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in downloads {
        actions.push(Action::Download { entry });
    }

    actions
}

fn mirror(local: &EntryMap, remote: &EntryMap, local_is_source: bool) -> Vec<Action> {
    let (source, target) = if local_is_source {
        (local, remote)
    } else {
        (remote, local)
    };
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    paths.extend(source.keys().map(String::as_str));
    paths.extend(target.keys().map(String::as_str));

    let mut actions = Vec::new();
    for path in paths {
        match (source.get(path), target.get(path)) {
            (Some(src), Some(dst)) if src.hash == dst.hash => {}
            (Some(src), _) => {
                if local_is_source {
                    actions.push(Action::Upload {
                        entry: src.clone(),
                    });
                } else {
                    actions.push(Action::Download {
                        entry: src.clone(),
                    });
                }
            }
            (None, Some(_)) => {
                let tombstone = Tombstone {
                    id: String::new(),
                    path: path.to_string(),
                    hash: String::new(),
                };
                if local_is_source {
                    actions.push(Action::DeleteRemote { tombstone });
                } else {
                    actions.push(Action::DeleteLocal { tombstone });
                }
            }
            (None, None) => {}
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, path: &str, hash: &str, changed_at: f64) -> SyncEntry {
        SyncEntry {
            id: id.into(),
            path: path.into(),
            hash: hash.into(),
            size: 1,
            mtime: changed_at,
            changed_at,
        }
    }

    fn map(items: &[SyncEntry]) -> EntryMap {
        items
            .iter()
            .map(|entry| (entry.path.clone(), entry.clone()))
            .collect()
    }

    fn tombs(items: &[Tombstone]) -> TombstoneMap {
        items
            .iter()
            .map(|tomb| (tomb.id.clone(), tomb.clone()))
            .collect()
    }

    fn tomb(id: &str, path: &str, hash: &str) -> Tombstone {
        Tombstone {
            id: id.into(),
            path: path.into(),
            hash: hash.into(),
        }
    }

    fn plan(
        local: &[SyncEntry],
        remote: &[SyncEntry],
        local_tombs: &[Tombstone],
        remote_tombs: &[Tombstone],
    ) -> Vec<Action> {
        reconcile(
            SyncMode::TwoWay,
            None,
            &map(local),
            &map(remote),
            &tombs(local_tombs),
            &tombs(remote_tombs),
        )
        .unwrap()
    }

    #[test]
    fn two_way_new_files_upload_and_download() {
        let local = [entry("id-new", "new.txt", "n", 1.0)];
        let remote = [entry("id-remote", "new-remote.txt", "r", 1.0)];
        let actions = plan(&local, &remote, &[], &[]);
        assert!(actions.contains(&Action::Upload {
            entry: local[0].clone()
        }));
        assert!(actions.contains(&Action::Download {
            entry: remote[0].clone()
        }));
    }

    #[test]
    fn two_way_local_content_change_deletes_old_and_uploads_new() {
        // 本地：旧 ID 进墓碑 + 同路径新 ID；远端仍是旧 ID
        let local = [entry("id-new", "a.txt", "v2", 2.0)];
        let remote = [entry("id-old", "a.txt", "v1", 1.0)];
        let local_tombs = [tomb("id-old", "a.txt", "v1")];
        let actions = plan(&local, &remote, &local_tombs, &[]);
        assert_eq!(
            actions,
            vec![
                Action::DeleteRemote {
                    tombstone: tomb("id-old", "a.txt", "v1")
                },
                Action::Upload {
                    entry: local[0].clone()
                }
            ]
        );
    }

    #[test]
    fn two_way_remote_content_change_deletes_local_and_downloads_new() {
        let local = [entry("id-old", "a.txt", "v1", 1.0)];
        let remote = [entry("id-new", "a.txt", "v2", 2.0)];
        let remote_tombs = [tomb("id-old", "a.txt", "v1")];
        let actions = plan(&local, &remote, &[], &remote_tombs);
        assert_eq!(
            actions,
            vec![
                Action::DeleteLocal {
                    tombstone: tomb("id-old", "a.txt", "v1")
                },
                Action::Download {
                    entry: remote[0].clone()
                }
            ]
        );
    }

    #[test]
    fn two_way_delete_requires_three_code_match() {
        // 三码一致：删除远端
        let local_tombs = [tomb("id-1", "a.txt", "v1")];
        let remote = [entry("id-1", "a.txt", "v1", 1.0)];
        let actions = plan(&[], &remote, &local_tombs, &[]);
        assert_eq!(
            actions,
            vec![Action::DeleteRemote {
                tombstone: tomb("id-1", "a.txt", "v1")
            }]
        );

        // 哈希已变化：不删除，只清理本地墓碑并下载新版本
        let remote_changed = [entry("id-2", "a.txt", "v2", 2.0)];
        let actions = plan(&[], &remote_changed, &local_tombs, &[]);
        assert_eq!(
            actions,
            vec![
                Action::PurgeLocalTombstone {
                    id: "id-1".into()
                },
                Action::Download {
                    entry: remote_changed[0].clone()
                }
            ]
        );

        // 同 ID 但哈希不同：三码不一致，不删除
        let remote_wrong_hash = [entry("id-1", "a.txt", "other", 1.0)];
        let actions = plan(&[], &remote_wrong_hash, &local_tombs, &[]);
        assert_eq!(
            actions,
            vec![
                Action::PurgeLocalTombstone {
                    id: "id-1".into()
                },
                Action::Download {
                    entry: remote_wrong_hash[0].clone()
                }
            ]
        );
    }

    #[test]
    fn two_way_remote_tombstone_mismatch_acks_without_delete() {
        let local = [entry("id-2", "a.txt", "v2", 2.0)];
        let remote_tombs = [tomb("id-1", "a.txt", "v1")];
        let actions = plan(&local, &[], &[], &remote_tombs);
        assert_eq!(
            actions,
            vec![
                Action::AckRemoteTombstone {
                    tombstone: tomb("id-1", "a.txt", "v1")
                },
                Action::Upload {
                    entry: local[0].clone()
                }
            ]
        );
    }

    #[test]
    fn two_way_both_deleted_cleans_tombstones() {
        let t = tomb("id-1", "a.txt", "v1");
        let actions = plan(&[], &[], &[t.clone()], &[t.clone()]);
        assert_eq!(
            actions,
            vec![
                Action::AckRemoteTombstone { tombstone: t.clone() },
                Action::PurgeLocalTombstone {
                    id: "id-1".into()
                }
            ]
        );
    }

    #[test]
    fn two_way_rename_uses_timestamp() {
        let local = [entry("id-1", "renamed.txt", "h", 5.0)];
        let remote = [entry("id-1", "old.txt", "h", 1.0)];
        let actions = plan(&local, &remote, &[], &[]);
        assert_eq!(
            actions,
            vec![Action::RenameRemote {
                id: "id-1".into(),
                from: "old.txt".into(),
                to: "renamed.txt".into(),
                hash: "h".into(),
                changed_at: 5.0,
            }]
        );

        // 远端时间戳更新：本地跟着改名
        let local_old = [entry("id-1", "old.txt", "h", 1.0)];
        let remote_new = [entry("id-1", "renamed.txt", "h", 5.0)];
        let actions = plan(&local_old, &remote_new, &[], &[]);
        assert_eq!(
            actions,
            vec![Action::RenameLocal {
                id: "id-1".into(),
                from: "old.txt".into(),
                to: "renamed.txt".into(),
                changed_at: 5.0,
            }]
        );
    }

    #[test]
    fn two_way_same_content_merges_id_by_timestamp_then_id() {
        let local = [entry("id-a", "a.txt", "h", 5.0)];
        let remote = [entry("id-b", "a.txt", "h", 1.0)];
        let actions = plan(&local, &remote, &[], &[]);
        assert_eq!(
            actions,
            vec![Action::AdoptRemote {
                entry: local[0].clone()
            }]
        );

        // 时间戳相同：比较 ID 字典序，双端计算出的胜者一致
        let local_tie = [entry("id-a", "a.txt", "h", 1.0)];
        let remote_tie = [entry("id-b", "a.txt", "h", 1.0)];
        let actions = plan(&local_tie, &remote_tie, &[], &[]);
        assert_eq!(
            actions,
            vec![Action::AdoptRemote {
                entry: local_tie[0].clone()
            }]
        );
        let actions_reversed = plan(&remote_tie, &local_tie, &[], &[]);
        assert_eq!(
            actions_reversed,
            vec![Action::AdoptLocal {
                entry: local_tie[0].clone()
            }]
        );
    }

    #[test]
    fn two_way_same_path_different_content_conflicts() {
        let local = [entry("id-a", "a.txt", "local", 1.0)];
        let remote = [entry("id-b", "a.txt", "remote", 2.0)];
        let actions = plan(&local, &remote, &[], &[]);
        assert_eq!(
            actions,
            vec![Action::Conflict {
                path: "a.txt".into()
            }]
        );
    }

    #[test]
    fn mirror_propagates_source_and_removes_extra_target() {
        let local = [
            entry("id-a", "a.txt", "a1", 1.0),
            entry("id-n", "new.txt", "n1", 1.0),
        ];
        let remote = [entry("id-b", "a.txt", "old", 1.0), entry("id-e", "extra.txt", "e1", 1.0)];
        let actions = reconcile(
            SyncMode::Mirror,
            Some(MirrorDirection::LocalToRemote),
            &map(&local),
            &map(&remote),
            &tombs(&[]),
            &tombs(&[]),
        )
        .unwrap();
        assert!(actions.contains(&Action::Upload {
            entry: local[0].clone()
        }));
        assert!(actions.contains(&Action::Upload {
            entry: local[1].clone()
        }));
        assert!(actions.contains(&Action::DeleteRemote {
            tombstone: Tombstone {
                id: String::new(),
                path: "extra.txt".into(),
                hash: String::new(),
            }
        }));

        let reverse = reconcile(
            SyncMode::Mirror,
            Some(MirrorDirection::RemoteToLocal),
            &map(&local),
            &map(&remote),
            &tombs(&[]),
            &tombs(&[]),
        )
        .unwrap();
        assert!(reverse.contains(&Action::Download {
            entry: remote[0].clone()
        }));
        assert!(reverse.contains(&Action::DeleteLocal {
            tombstone: Tombstone {
                id: String::new(),
                path: "new.txt".into(),
                hash: String::new(),
            }
        }));
    }

    #[test]
    fn mirror_requires_direction() {
        assert!(reconcile(
            SyncMode::Mirror,
            None,
            &map(&[]),
            &map(&[]),
            &tombs(&[]),
            &tombs(&[])
        )
        .is_err());
    }
}
