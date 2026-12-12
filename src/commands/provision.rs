use super::create::{finish_provision, print_ready, provision_and_print_workspace};
use crate::errors::{Error, Result};
use crate::services::workspace::ProvisionInput;
use crate::services::workspace_file::{self, Checkout};
use crate::util::cwd_string;
use std::process::ExitCode;

// ---------------------------------------------------------------------------
// ship provision [path] [--bare]
//
// Give the worktree at `path` (default: the current directory) everything a
// workspace has. Whoever made the worktree — T3 Code, rex, git, ship create —
// calls this; it can run any number of times, and a run that died halfway
// resumes. Never opens an editor: another tool made the worktree and owns the
// window.
// ---------------------------------------------------------------------------

pub fn run(path: Option<String>, bare: bool) -> ExitCode {
    finish_provision(provision_checkout(&path.unwrap_or_else(cwd_string), bare))
}

fn provision_checkout(dir: &str, bare: bool) -> Result<()> {
    let (alias, project, root) = match workspace_file::checkout_of(dir)? {
        Checkout::Worktree {
            alias,
            project,
            root,
        } => (alias, project, root),
        Checkout::Main { .. } => {
            return Err(Error::ProvisionMainCheckout {
                path: dir.to_string(),
            })
        }
    };
    let outcome = provision_and_print_workspace(&ProvisionInput {
        project_alias: &alias,
        project_config: &project,
        worktree: &root,
        bare,
    })?;
    if !outcome.already_complete {
        print_ready();
    }
    Ok(())
}
