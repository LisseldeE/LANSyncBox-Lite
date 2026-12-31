// LANSyncBox Lite 同步对账计划
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{MirrorDirection, SyncMode};
use crate::error::{Error, Result};

/// 参与对账的文件摘要（只关心内容身份）。
#[derive(Debug, Clone, PartialEq)]
pub struct SyncEntry {
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: f64,
}

pub type EntryMap = BTreeMap<String, SyncEntry>;
/// 上次同步成功时的 path -> hash 基线。
pub type BaselineMap = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 本地 -> 远端
    Upload { path: String },
    /// 远端 -> 本地
    Download { path: String },
    /// 删除远端文件
    DeleteRemote { path: String },
    /// 删除本地文件
    DeleteLocal { path: String },
    /// 双方同时修改/修改与删除冲突，需要生成冲突副本
    Conflict { path: String },
}

impl Action {
    pub fn path(&self) -> &str {
        match self {
            Action::Upload { path }
            | Action::Download { path }
            | Action::DeleteRemote { path }
            | Action::DeleteLocal { path }
            | Action::Conflict { path } => path,
        }
    }
}

/// 根据本地、远端与基线生成同步计划。
///
/// - 双向：比较双方相对基线的变化；双方同时变化生成 Conflict，不静默覆盖。
/// - 镜像：以指定源端为准，目标端多余文件删除。
pub fn reconcile(
    mode: SyncMode,
    direction: Option<MirrorDirection>,
    local: &EntryMap,
    remote: &EntryMap,
    baseline: &BaselineMap,
) -> Result<Vec<Action>> {
    match mode {
        SyncMode::TwoWay => Ok(reconcile_two_way(local, remote, baseline)),
        SyncMode::Mirror => {
            let direction = direction.ok_or_else(|| Error::Config("镜像同步缺少方向".into()))?;
            Ok(match direction {
                MirrorDirection::LocalToRemote => mirror(local, remote, true),
                MirrorDirection::RemoteToLocal => mirror(local, remote, false),
            })
        }
    }
}

fn reconcile_two_way(local: &EntryMap, remote: &EntryMap, baseline: &BaselineMap) -> Vec<Action> {
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    paths.extend(local.keys().map(String::as_str));
    paths.extend(remote.keys().map(String::as_str));
    paths.extend(baseline.keys().map(String::as_str));

    let mut actions = Vec::new();
    for path in paths {
        let l = local.get(path);
        let r = remote.get(path);
        let b = baseline.get(path).map(String::as_str);
        match (l, r) {
            (Some(l), Some(r)) if l.hash == r.hash => {}
            (Some(l), Some(r)) => {
                let local_changed = b != Some(l.hash.as_str());
                let remote_changed = b != Some(r.hash.as_str());
                match (local_changed, remote_changed) {
                    (true, false) => actions.push(Action::Upload { path: path.into() }),
                    (false, true) => actions.push(Action::Download { path: path.into() }),
                    (true, true) | (false, false) => {
                        actions.push(Action::Conflict { path: path.into() })
                    }
                }
            }
            (Some(l), None) => {
                if let Some(base_hash) = b {
                    if base_hash == l.hash {
                        // 本地未变、远端删除 -> 删除本地
                        actions.push(Action::DeleteLocal { path: path.into() });
                    } else {
                        // 本地修改、远端删除 -> 冲突
                        actions.push(Action::Conflict { path: path.into() });
                    }
                } else {
                    // 本地新增
                    actions.push(Action::Upload { path: path.into() });
                }
            }
            (None, Some(r)) => {
                if let Some(base_hash) = b {
                    if base_hash == r.hash {
                        // 远端未变、本地删除 -> 删除远端
                        actions.push(Action::DeleteRemote { path: path.into() });
                    } else {
                        actions.push(Action::Conflict { path: path.into() });
                    }
                } else {
                    // 远端新增
                    actions.push(Action::Download { path: path.into() });
                }
            }
            (None, None) => {
                // 双方都删除，无需操作
            }
        }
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
            (Some(_), _) => {
                if local_is_source {
                    actions.push(Action::Upload { path: path.into() });
                } else {
                    actions.push(Action::Download { path: path.into() });
                }
            }
            (None, Some(_)) => {
                if local_is_source {
                    actions.push(Action::DeleteRemote { path: path.into() });
                } else {
                    actions.push(Action::DeleteLocal { path: path.into() });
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

    fn entry(path: &str, hash: &str) -> SyncEntry {
        SyncEntry {
            path: path.into(),
            hash: hash.into(),
            size: 1,
            mtime: 0.0,
        }
    }

    fn map(items: &[(&str, &str)]) -> EntryMap {
        items
            .iter()
            .map(|(path, hash)| (path.to_string(), entry(path, hash)))
            .collect()
    }

    fn baseline(items: &[(&str, &str)]) -> BaselineMap {
        items
            .iter()
            .map(|(path, hash)| (path.to_string(), hash.to_string()))
            .collect()
    }

    #[test]
    fn two_way_one_side_changes() {
        let local = map(&[("a.txt", "v2"), ("b.txt", "b1")]);
        let remote = map(&[("a.txt", "v1"), ("b.txt", "b1")]);
        let base = baseline(&[("a.txt", "v1"), ("b.txt", "b1")]);
        let actions = reconcile(SyncMode::TwoWay, None, &local, &remote, &base).unwrap();
        assert_eq!(
            actions,
            vec![Action::Upload {
                path: "a.txt".into()
            }]
        );

        let actions = reconcile(SyncMode::TwoWay, None, &remote, &local, &base).unwrap();
        assert_eq!(
            actions,
            vec![Action::Download {
                path: "a.txt".into()
            }]
        );
    }

    #[test]
    fn two_way_both_change_conflicts() {
        let local = map(&[("a.txt", "local")]);
        let remote = map(&[("a.txt", "remote")]);
        let base = baseline(&[("a.txt", "base")]);
        let actions = reconcile(SyncMode::TwoWay, None, &local, &remote, &base).unwrap();
        assert_eq!(
            actions,
            vec![Action::Conflict {
                path: "a.txt".into()
            }]
        );
    }

    #[test]
    fn two_way_new_and_deleted_files() {
        let local = map(&[("new.txt", "n")]);
        let remote = map(&[("new-remote.txt", "r"), ("gone.txt", "g")]);
        let base = baseline(&[("gone.txt", "g")]);
        let actions = reconcile(SyncMode::TwoWay, None, &local, &remote, &base).unwrap();
        assert!(actions.contains(&Action::Upload {
            path: "new.txt".into()
        }));
        assert!(actions.contains(&Action::Download {
            path: "new-remote.txt".into()
        }));
        assert!(actions.contains(&Action::DeleteRemote {
            path: "gone.txt".into()
        }));
    }

    #[test]
    fn two_way_modified_vs_deleted_conflicts() {
        let local = map(&[("a.txt", "changed")]);
        let remote = map(&[]);
        let base = baseline(&[("a.txt", "old")]);
        let actions = reconcile(SyncMode::TwoWay, None, &local, &remote, &base).unwrap();
        assert_eq!(
            actions,
            vec![Action::Conflict {
                path: "a.txt".into()
            }]
        );
    }

    #[test]
    fn mirror_propagates_source_and_removes_extra_target() {
        let local = map(&[("a.txt", "a1"), ("new.txt", "n1")]);
        let remote = map(&[("a.txt", "old"), ("extra.txt", "e1")]);
        let actions = reconcile(
            SyncMode::Mirror,
            Some(MirrorDirection::LocalToRemote),
            &local,
            &remote,
            &baseline(&[]),
        )
        .unwrap();
        assert!(actions.contains(&Action::Upload {
            path: "a.txt".into()
        }));
        assert!(actions.contains(&Action::Upload {
            path: "new.txt".into()
        }));
        assert!(actions.contains(&Action::DeleteRemote {
            path: "extra.txt".into()
        }));

        let reverse = reconcile(
            SyncMode::Mirror,
            Some(MirrorDirection::RemoteToLocal),
            &local,
            &remote,
            &baseline(&[]),
        )
        .unwrap();
        assert!(reverse.contains(&Action::Download {
            path: "a.txt".into()
        }));
        assert!(reverse.contains(&Action::DeleteLocal {
            path: "new.txt".into()
        }));
    }

    #[test]
    fn mirror_requires_direction() {
        assert!(reconcile(SyncMode::Mirror, None, &map(&[]), &map(&[]), &baseline(&[])).is_err());
    }
}
