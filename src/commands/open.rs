use crate::commands::list;
use crate::domain::workspace_locate::find_workspace;
use crate::errors::{Error, Result};
use crate::fmt::bold;
use crate::prompt;
use crate::schema::Workspace;
use crate::services::database::{self, DbTarget};
use crate::services::{config, editor, shell, workspace_file};
use crate::ui::Row;
use crate::util::cwd_string;
use std::process::ExitCode;

// ---------------------------------------------------------------------------
// ship open [branch-or-target] [target]
// ---------------------------------------------------------------------------

const TARGETS: &[&str] = &["editor", "url", "db"];

/// Split the two positional args into a branch query and a target. The first
/// arg is a target keyword when it is one of TARGETS; otherwise it is a branch
/// query and the second arg (if any) is the target. Defaults to "editor".
fn split_args(first: Option<&str>, second: Option<&str>) -> (Option<String>, String) {
    match first {
        Some(f) if TARGETS.contains(&f) => (None, f.to_string()),
        Some(f) => (Some(f.to_string()), second.unwrap_or("editor").to_string()),
        None => (None, "editor".to_string()),
    }
}

/// The queried workspace, else the one you are in, else a picker. A query that
/// matches nothing is an error, never a picker.
fn resolve_workspace(
    branch_arg: Option<&str>,
    workspaces: &[Workspace],
    cwd: &str,
) -> Result<Workspace> {
    if let Some(query) = branch_arg {
        return find_workspace(workspaces, query).cloned().ok_or_else(|| {
            Error::WorkspaceNotFound {
                query: query.to_string(),
            }
        });
    }
    if let Some(w) = workspace_file::current(cwd)? {
        return Ok(w);
    }
    if workspaces.is_empty() {
        return Err(Error::NoActiveWorkspaces);
    }
    let mut listed = workspaces.to_vec();
    listed.sort_by(Workspace::listing_order);
    let rows = listed
        .into_iter()
        .map(|w| {
            let cells = list::cells(&w);
            Row::new(w, cells)
        })
        .collect();
    prompt::pick(
        "Select a workspace",
        &list::COLUMNS,
        rows,
        "a branch: ship open <branch> [editor|url|db]",
    )
}

pub fn run(first: Option<String>, second: Option<String>) -> ExitCode {
    super::finish(run_inner(first, second))
}

fn run_inner(first: Option<String>, second: Option<String>) -> Result<()> {
    let workspaces = workspace_file::scan_all()?;
    let (branch_arg, target) = split_args(first.as_deref(), second.as_deref());
    let workspace = resolve_workspace(branch_arg.as_deref(), &workspaces, &cwd_string())?;
    let project_config = config::get_project(&workspace.project)?;

    match target.as_str() {
        "editor" => {
            println!("  Opening {}...", bold(workspace.label()));
            editor::open(&workspace.path);
        }
        "url" => {
            let url = format!("https://{}", workspace.file.proxy_domain);
            println!("  Opening {}...", bold(&url));
            shell::exec("open", &[&url])?;
        }
        "db" => {
            let (Some(db), Some(name)) = (&project_config.database, &workspace.file.db_name) else {
                return Err(Error::NoDatabase {
                    alias: workspace.project.clone(),
                });
            };
            println!("  Connecting to {}...", bold(name));
            database::session(DbTarget::from(db), name)?;
        }
        other => {
            return Err(Error::UnknownTarget {
                target: other.to_string(),
            })
        }
    }
    Ok(())
}
