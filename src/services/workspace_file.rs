use crate::errors::{Error, Result};
use crate::schema::{ProjectConfig, Workspace, WorkspaceFile};
use crate::services::config::{self, Lock};
use crate::services::git;
use indexmap::IndexMap;
use std::fs;
use std::path::{Path, PathBuf};

// Where workspaces live: one `.ship/workspace.json` per provisioned worktree.
// There is no registry. The workspaces are whatever `git worktree list` finds
// with a file in it, so a worktree deleted behind ship's back (T3 Code cleans
// up settled threads on its own) simply stops being listed. What it left
// behind — a database, a route — is an orphan for `ship gc --orphans`.

const DIR: &str = ".ship";
const FILE: &str = "workspace.json";

fn dir(worktree: &str) -> PathBuf {
    Path::new(worktree).join(DIR)
}

pub fn path(worktree: &str) -> PathBuf {
    dir(worktree).join(FILE)
}

/// The worktree's workspace file; None when it was never provisioned.
pub fn read(worktree: &str) -> Result<Option<WorkspaceFile>> {
    let file = path(worktree);
    let Some(raw) = config::read_raw(&file)? else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| Error::ParseConfig {
            file: file.display().to_string(),
            detail: e.to_string(),
        })
}

/// `.ship/`, ignoring itself, so no repo needs a `.gitignore` entry and `git
/// status` stays clean.
fn ensure_dir(worktree: &str) -> Result<()> {
    let ignore = dir(worktree).join(".gitignore");
    if !ignore.exists() {
        config::write_atomic(&ignore, "*\n")?;
    }
    Ok(())
}

/// Writes the file atomically.
pub fn write(worktree: &str, file: &WorkspaceFile) -> Result<()> {
    ensure_dir(worktree)?;
    config::write_json(&path(worktree), file)
}

/// Held while one worktree provisions: a T3 setup script and a `ship up` that
/// start together run one after the other, and the second finds the work done.
pub fn lock(worktree: &str) -> Result<Lock> {
    ensure_dir(worktree)?;
    Lock::take(&dir(worktree))
}

/// Every provisioned workspace of `projects`.
pub fn scan(projects: &IndexMap<String, ProjectConfig>) -> Result<Vec<Workspace>> {
    refuse_legacy_registry()?;
    let mut found = Vec::new();
    for (alias, pc) in projects {
        // A project whose checkout is gone has no worktrees to list.
        let Ok(worktrees) = git::worktree_list(&pc.path) else {
            continue;
        };
        let main = canonical(&pc.path);
        for entry in worktrees {
            if canonical(&entry.path) == main {
                continue;
            }
            if let Some(file) = read(&entry.path)? {
                found.push(Workspace {
                    project: alias.clone(),
                    branch: entry.branch,
                    path: entry.path,
                    file,
                });
            }
        }
    }
    Ok(found)
}

/// The workspace whose worktree holds `dir`, read from that worktree's own
/// file — no scan. None in a main checkout, outside every project, and in a
/// worktree never provisioned.
pub fn current(dir: &str) -> Result<Option<Workspace>> {
    let Ok(Checkout::Worktree { alias, root, .. }) = checkout_of(dir) else {
        return Ok(None);
    };
    let Some(file) = read(&root)? else {
        return Ok(None);
    };
    Ok(Some(Workspace {
        project: alias,
        branch: git::current_branch(&root)?,
        path: root,
        file,
    }))
}

/// Every provisioned workspace of every registered project.
pub fn scan_all() -> Result<Vec<Workspace>> {
    scan(&config::load_config()?.projects)
}

/// Which checkout of a registered project a directory is in.
pub enum Checkout {
    Main {
        alias: String,
        project: ProjectConfig,
    },
    Worktree {
        alias: String,
        project: ProjectConfig,
        /// The worktree's root, the directory holding `.ship/`.
        root: String,
    },
}

/// The project whose main checkout owns `dir`'s repository, and whether `dir`
/// is in that main checkout or in one of its worktrees.
pub fn checkout_of(dir: &str) -> Result<Checkout> {
    let root = git::checkout_root_path(dir).map_err(|_| Error::NotInProjectCheckout {
        path: dir.to_string(),
    })?;
    let main = canonical(&git::main_checkout_path(dir)?);
    let Some((alias, project)) = config::load_config()?
        .projects
        .into_iter()
        .find(|(_, p)| canonical(&p.path) == main)
    else {
        return Err(Error::NotInProjectCheckout { path: root });
    };
    Ok(if canonical(&root) == main {
        Checkout::Main { alias, project }
    } else {
        Checkout::Worktree {
            alias,
            project,
            root,
        }
    })
}

/// Git reports resolved paths, the config holds them as typed: `/tmp/app` is
/// `/private/tmp/app` on macOS. A path that can't be resolved stays as is.
pub fn canonical(path: &str) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path.trim_end_matches('/')))
}

/// The registry from before workspace files. Its workspaces are invisible
/// here, and their databases and routes don't match id patterns, so nothing
/// would ever clean them up: refuse to run until it is migrated by hand
/// (MIGRATING.md) rather than lose track of them quietly.
fn refuse_legacy_registry() -> Result<()> {
    let registry = config::config_dir().join("workspaces.json");
    if registry.exists() {
        return Err(Error::LegacyRegistry {
            path: registry.display().to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::workspace_id::WorkspaceId;

    #[test]
    fn written_files_round_trip_and_ignore_themselves() {
        let wt = std::env::temp_dir().join(format!("ship-wsfile-{}", std::process::id()));
        let wt = wt.to_str().unwrap();
        let _ = fs::remove_dir_all(wt);
        assert_eq!(read(wt).unwrap(), None);

        let file = WorkspaceFile {
            id: WorkspaceId::from_draw(3),
            port: 5174,
            ports: IndexMap::new(),
            db_name: Some("app_bold_badger".into()),
            proxy_domain: "bold-badger.app.localhost".into(),
            created: "2026-12-11".into(),
            bare: false,
        };
        write(wt, &file).unwrap();
        assert_eq!(read(wt).unwrap(), Some(file));
        assert_eq!(
            fs::read_to_string(dir(wt).join(".gitignore")).unwrap(),
            "*\n"
        );
        let _ = fs::remove_dir_all(wt);
    }
}
