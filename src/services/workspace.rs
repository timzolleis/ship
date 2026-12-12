use crate::domain::env_patch::{DatabaseTarget, EnvPatchContext};
use crate::domain::local_branch::{self, LocalBranchAction};
use crate::domain::ports as domain_ports;
use crate::domain::remote_branch::{PullRequestBranchState, RemoteBranchAction};
use crate::domain::removal::Removal;
use crate::domain::workspace_id::{random_draw, WorkspaceId};
use crate::domain::workspace_name::{resource_names, worktree_dir_relative, worktree_in_root};
use crate::errors::{Error, Result};
use crate::schema::{
    DatabaseConfig, EnvConfig, EnvVarType, ExecutionRuntime, ProjectConfig, Workspace,
    WorkspaceFile,
};
use crate::services::copy::{self, CopyOutcome, CopyStatus};
use crate::services::database::{self, DbTarget};
use crate::services::env::{self, PatchResult};
use crate::services::shell::{self, NON_INTERACTIVE_ENV};
use crate::services::{agent, config, git, ports, proxy, workspace_file};
use crate::util::resolve_path;
use indexmap::IndexMap;
use std::sync::mpsc;

// The deep orchestrator. The provisioning state machine
// (probe → resume-from-any-partial-state → execute) lives here, off the
// commands. Events are collected and rendered by the caller afterwards
// (matches the TS version, which buffered before streaming).

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Done,
    SkippedExisting,
    Warning,
}

#[derive(Debug, Clone)]
pub struct StepEvent<S: Copy> {
    pub step: S,
    pub status: Status,
    pub detail: Option<String>,
}

fn step<S: Copy>(s: S, status: Status, detail: Option<String>) -> StepEvent<S> {
    StepEvent {
        step: s,
        status,
        detail,
    }
}

// A path that vanished (a teammate's local certs) must not fail the whole
// create — it degrades to a warning line.
fn copy_status(outcomes: &[CopyOutcome]) -> Status {
    if outcomes.iter().any(|o| {
        matches!(
            o.status,
            CopyStatus::MissingSource | CopyStatus::OutsideProject
        )
    }) {
        Status::Warning
    } else if outcomes
        .iter()
        .all(|o| matches!(o.status, CopyStatus::SkippedExisting))
    {
        Status::SkippedExisting
    } else {
        Status::Done
    }
}

fn copy_detail(outcomes: &[CopyOutcome]) -> String {
    let mut copied = 0;
    let mut bytes = 0;
    let mut skipped = 0;
    let mut problems = Vec::new();

    for o in outcomes {
        match &o.status {
            CopyStatus::Copied { files, bytes: b } => {
                copied += files;
                bytes += b;
            }
            CopyStatus::SkippedExisting => skipped += 1,
            CopyStatus::MissingSource => problems.push(format!("{} not found", o.path)),
            CopyStatus::OutsideProject => {
                problems.push(format!("{} is outside the project", o.path))
            }
        }
    }

    let mut parts = Vec::new();
    if copied > 0 {
        parts.push(format!(
            "{copied} file{} ({})",
            crate::util::plural(copied),
            copy::human_size(bytes)
        ));
    }
    if skipped > 0 {
        parts.push(format!("{skipped} already present"));
    }
    parts.extend(problems);
    parts.join(", ")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProvisionStep {
    Probe,
    /// The workspace file: id, ports and names drawn and written.
    WorkspaceFile,
    SyncBase,
    Worktree,
    Database,
    Copy,
    Env,
    Install,
    Db,
    ProxyRoute,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TeardownStep {
    ProxyRoute,
    Database,
    Worktree,
    Branch,
    RemoteBranch,
    AgentSessions,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResetStep {
    Drop,
    Clone,
    Db,
}

// Run every command in a scope, in order, in `dir`. Non-interactive env.
fn run_scope(dir: &str, cmds: &[String]) -> Result<()> {
    for cmd in cmds {
        shell::exec_in_dir_checked(dir, cmd, NON_INTERACTIVE_ENV)?;
    }
    Ok(())
}

/// `pnpm install` from the local store first: with a warm store and a
/// lockfile that is ~5 s, and a miss falls back to the command as written.
fn run_install(dir: &str, cmds: &[String]) -> Result<()> {
    for cmd in cmds {
        let offline = cmd.trim_start().starts_with("pnpm install")
            && shell::succeeds_in_dir(
                dir,
                &format!("{cmd} --offline --frozen-lockfile"),
                NON_INTERACTIVE_ENV,
            );
        if !offline {
            shell::exec_in_dir_checked(dir, cmd, NON_INTERACTIVE_ENV)?;
        }
    }
    Ok(())
}

pub struct ProvisionInput<'a> {
    pub project_alias: &'a str,
    pub project_config: &'a ProjectConfig,
    /// The worktree's root. Any checkout of the project but the main one.
    pub worktree: &'a str,
    /// Copied files, .env files and install only: no database, port or route.
    pub bare: bool,
}

pub struct ProvisionOutcome {
    pub events: Vec<StepEvent<ProvisionStep>>,
    pub workspace: Workspace,
    pub already_complete: bool,
    pub env_changes: Vec<PatchResult>,
}

#[derive(Clone, Copy)]
pub struct TeardownOptions {
    pub force: bool,
    pub remote_branch: RemoteBranchAction,
    /// What the local-branch step knows about the PR; `NoPullRequest` when
    /// nobody looked it up.
    pub pull_request: PullRequestBranchState,
}

fn runtime_label(db: &DatabaseConfig) -> String {
    match &db.runtime {
        ExecutionRuntime::Docker { container } => format!("docker:{container}"),
        ExecutionRuntime::Local => "local".to_string(),
    }
}

fn today_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

// -- worktree ---------------------------------------------------------------

/// Where `ship create` puts the branch: wherever it is already checked out —
/// another tool may have made the worktree — else `pattern_dir`. The main
/// checkout never counts: a workspace needs its own worktree.
fn worktree_dir_for(
    worktrees: &[git::WorktreeEntry],
    main_checkout: &str,
    branch: &str,
    pattern_dir: String,
) -> String {
    let main = main_checkout.trim_end_matches('/');
    worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some(branch) && w.path.trim_end_matches('/') != main)
        .map(|w| w.path.clone())
        .unwrap_or(pattern_dir)
}

/// The branch's worktree: found where it is checked out, else added at the
/// project's pattern dir (or under `worktreeRoot`), branching a new branch
/// from the freshly fetched base. Returns its path; nothing is provisioned.
pub fn ensure_worktree(
    alias: &str,
    pc: &ProjectConfig,
    branch: &str,
    base_branch: Option<&str>,
    events: &mut Vec<StepEvent<ProvisionStep>>,
) -> Result<String> {
    let worktrees = git::worktree_list(&pc.path).unwrap_or_default();
    let relative = match config::load_config()?.worktree_root {
        Some(root) => worktree_in_root(&root, &pc.path, branch),
        None => worktree_dir_relative(&pc.worktree, alias, branch),
    };
    let dir = worktree_dir_for(
        &worktrees,
        &pc.path,
        branch,
        resolve_path(&pc.path, &relative),
    );

    if worktrees.iter().any(|w| w.path == dir) {
        events.push(step(ProvisionStep::SyncBase, Status::SkippedExisting, None));
        events.push(step(ProvisionStep::Worktree, Status::SkippedExisting, None));
        return Ok(dir);
    }
    // The base checkout is never pulled, installed, or migrated here — the
    // workspace's own db scope migrates its clone, and `ship sync` updates the
    // base checkout.
    let fetched = git::fetch(&pc.path);
    let base_ref = git::resolve_base(&pc.path, base_branch);
    events.push(match fetched {
        Ok(()) => step(
            ProvisionStep::SyncBase,
            Status::Done,
            Some(base_ref.clone()),
        ),
        Err(e) => step(
            ProvisionStep::SyncBase,
            Status::Warning,
            Some(format!("fetch failed, branching from {base_ref}: {e}")),
        ),
    });
    git::worktree_add(&pc.path, &dir, branch, Some(&base_ref))?;
    events.push(step(ProvisionStep::Worktree, Status::Done, None));
    Ok(dir)
}

// -- provision --------------------------------------------------------------

/// Fails when the project has a database and its server doesn't answer. Runs
/// before anything is created — `ship create` calls it before making the
/// worktree, so a stopped container leaves nothing behind.
pub fn check_database(pc: &ProjectConfig) -> Result<()> {
    match &pc.database {
        Some(d) if !database::ping(DbTarget::from(d)) => Err(Error::DatabaseUnreachable {
            runtime: runtime_label(d),
        }),
        _ => Ok(()),
    }
}

/// The project's database and this workspace's name in it; None when the
/// project has no database.
fn database_of<'a>(
    pc: &'a ProjectConfig,
    file: &'a WorkspaceFile,
) -> Option<(&'a DatabaseConfig, &'a str)> {
    pc.database.as_ref().zip(file.db_name.as_deref())
}

/// A new workspace's id, port and names, or a bare one's upgrade. Runs under
/// the config-dir lock, so two worktrees provisioning at once never pick the
/// same id or port. An id is only taken when nothing answers to its names: a
/// live workspace's id, an orphan's route or database.
fn allocate(
    alias: &str,
    pc: &ProjectConfig,
    worktree: &str,
    bare: Option<&WorkspaceFile>,
) -> Result<WorkspaceFile> {
    let _lock = config::Lock::take(&config::config_dir())?;
    let live = ids_of_others(worktree)?;
    let routes = proxy::get_routes()?;
    let target = pc.database.as_ref().map(DbTarget::from);
    let clashes = |id: &WorkspaceId| {
        let names = resource_names(&pc.worktree, pc.database.as_ref(), alias, id);
        live.contains(id)
            || routes.iter().any(|r| r.serves(&names.proxy_domain))
            || target
                .zip(names.db_name.as_deref())
                .is_some_and(|(t, name)| database::exists(t, name))
    };
    let id = match bare {
        // A bare workspace keeps its id unless an orphan took its names since.
        Some(file) if !clashes(&file.id) => file.id.clone(),
        _ => WorkspaceId::generate(random_draw, 64, |id| clashes(id))
            .ok_or(Error::NoFreeWorkspaceId)?,
    };
    let names = resource_names(&pc.worktree, pc.database.as_ref(), alias, &id);
    let mut used = ports::used()?;
    let port = ports::allocate(&mut used);
    let named = domain_ports::assign(&pc.ports, &IndexMap::new(), &mut used);
    Ok(WorkspaceFile {
        id,
        port,
        ports: named,
        db_name: names.db_name,
        proxy_domain: names.proxy_domain,
        created: bare.map_or_else(today_iso, |f| f.created.clone()),
        bare: false,
    })
}

/// Every live workspace's id but `worktree`'s own: a bare workspace being
/// upgraded must not clash with itself.
fn ids_of_others(worktree: &str) -> Result<Vec<WorkspaceId>> {
    let own = workspace_file::canonical(worktree);
    Ok(workspace_file::scan_all()?
        .into_iter()
        .filter(|w| workspace_file::canonical(&w.path) != own)
        .map(|w| w.file.id)
        .collect())
}

/// A port the project named after the workspace was provisioned gets its
/// value; names it no longer declares drop.
fn with_named_ports(pc: &ProjectConfig, file: WorkspaceFile) -> Result<WorkspaceFile> {
    let declared: Vec<&String> = pc.ports.keys().collect();
    let current: Vec<&String> = file.ports.keys().collect();
    if declared == current {
        return Ok(file);
    }
    let _lock = config::Lock::take(&config::config_dir())?;
    let mut used = ports::used()?;
    let ports = domain_ports::assign(&pc.ports, &file.ports, &mut used);
    Ok(WorkspaceFile { ports, ..file })
}

/// Gives the worktree everything a workspace has: its file (id, ports,
/// names), copied local files, patched .env files, a database clone, the
/// install and db scopes, and its route. Probes before it creates, so a run
/// that died halfway resumes, and a finished one returns `already_complete`
/// without touching anything. Concurrent runs for one worktree queue on its
/// lock.
pub fn provision(input: &ProvisionInput) -> Result<ProvisionOutcome> {
    let pc = input.project_config;
    let alias = input.project_alias;
    let worktree = input.worktree;
    ports::check(pc)?;
    // Before any lock: migrating takes the config-dir lock `allocate` holds.
    workspace_file::migrate_registry()?;
    let _held = workspace_file::lock(worktree)?;
    let existing = workspace_file::read(worktree)?;
    let branch = git::current_branch(worktree)?;
    let workspace_of = |file: WorkspaceFile| Workspace {
        project: alias.to_string(),
        branch: branch.clone(),
        path: worktree.to_string(),
        file,
    };

    if input.bare {
        return provision_bare(input, existing, workspace_of);
    }

    // Fail before any mutation when the database is down.
    check_database(pc)?;

    let mut events: Vec<StepEvent<ProvisionStep>> = Vec::new();
    let (file, registered) = match existing {
        Some(file) if !file.bare => {
            let updated = with_named_ports(pc, file.clone())?;
            if updated != file {
                workspace_file::write(worktree, &updated)?;
            }
            (updated, false)
        }
        bare => {
            let file = allocate(alias, pc, worktree, bare.as_ref())?;
            workspace_file::write(worktree, &file)?;
            (file, true)
        }
    };

    let db = database_of(pc, &file);
    let db_exists = db.is_some_and(|(d, name)| database::exists(DbTarget::from(d), name));
    let route_exists = proxy::get_routes()
        .unwrap_or_default()
        .iter()
        .any(|r| r.serves(&file.proxy_domain));

    if !registered && (db.is_none() || db_exists) && route_exists {
        return Ok(ProvisionOutcome {
            events,
            workspace: workspace_of(file),
            already_complete: true,
            env_changes: vec![],
        });
    }

    events.push(if registered {
        step(
            ProvisionStep::WorkspaceFile,
            Status::Done,
            Some(file.id.to_string()),
        )
    } else {
        step(
            ProvisionStep::Probe,
            Status::Done,
            Some("resuming partial setup".to_string()),
        )
    });

    // Local state before install/db so migrations and seeds see it.
    if !pc.copy.is_empty() {
        let outcomes = copy::copy_paths(&pc.path, worktree, &pc.copy)?;
        events.push(step(
            ProvisionStep::Copy,
            copy_status(&outcomes),
            Some(copy_detail(&outcomes)),
        ));
    }

    let env_changes = env::patch_env_files(
        &pc.path,
        worktree,
        &pc.env,
        &EnvPatchContext {
            database: file
                .db_name
                .clone()
                .map_or(DatabaseTarget::Unchanged, DatabaseTarget::Named),
            proxy_domain: file.proxy_domain.clone(),
            port: file.port,
            ports: file.ports.clone(),
        },
    )?;
    let change_count: usize = env_changes.iter().map(|r| r.changes.len()).sum();
    events.push(step(
        ProvisionStep::Env,
        Status::Done,
        Some(format!("{change_count} changes")),
    ));

    // Database clone and install scope, side by side: neither reads the
    // other's output; only the db scope needs both. The clone captures its
    // output, so the install's streamed output stays readable.
    let (cloned, installed) = std::thread::scope(|s| {
        let clone = db.filter(|_| !db_exists).map(|(d, name)| {
            s.spawn(move || database::clone_db(DbTarget::from(d), &d.source, name))
        });
        let installed =
            (!pc.commands.install.is_empty()).then(|| run_install(worktree, &pc.commands.install));
        let cloned = clone.map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        (cloned, installed)
    });
    match cloned {
        None if db.is_some() => {
            events.push(step(ProvisionStep::Database, Status::SkippedExisting, None))
        }
        None => {}
        Some(r) => {
            r?;
            events.push(step(ProvisionStep::Database, Status::Done, None));
        }
    }
    if let Some(r) = installed {
        r?;
        events.push(step(ProvisionStep::Install, Status::Done, None));
    }

    if !pc.commands.db.is_empty() {
        run_scope(worktree, &pc.commands.db)?;
        events.push(step(ProvisionStep::Db, Status::Done, None));
    }

    if route_exists {
        events.push(step(
            ProvisionStep::ProxyRoute,
            Status::SkippedExisting,
            None,
        ));
    } else {
        match proxy::add_route(&file.proxy_domain, file.port) {
            Ok(()) => events.push(step(ProvisionStep::ProxyRoute, Status::Done, None)),
            Err(e) => events.push(step(
                ProvisionStep::ProxyRoute,
                Status::Warning,
                Some(e.to_string()),
            )),
        }
    }

    Ok(ProvisionOutcome {
        events,
        workspace: workspace_of(file),
        already_complete: false,
        env_changes,
    })
}

/// `--bare`: the project's copied files and .env files, and the install
/// scope. The .env files arrive as in the source, except `database_url` vars,
/// which are emptied: a bare workspace has no database, and the source's would
/// take its migrations and test writes. Its file has an id but no port or
/// names, so `ls`, `down` and `gc` see it, and a later `ship provision` adds
/// the rest. A provisioned workspace — bare or full — is complete; a full one
/// is never downgraded.
fn provision_bare(
    input: &ProvisionInput,
    existing: Option<WorkspaceFile>,
    workspace_of: impl Fn(WorkspaceFile) -> Workspace,
) -> Result<ProvisionOutcome> {
    let pc = input.project_config;
    let worktree = input.worktree;
    if let Some(file) = existing {
        return Ok(ProvisionOutcome {
            events: vec![],
            workspace: workspace_of(file),
            already_complete: true,
            env_changes: vec![],
        });
    }

    let mut events = Vec::new();
    let file = {
        let _lock = config::Lock::take(&config::config_dir())?;
        let live = ids_of_others(worktree)?;
        let id = WorkspaceId::generate(random_draw, 64, |id| live.contains(id))
            .ok_or(Error::NoFreeWorkspaceId)?;
        let file = WorkspaceFile {
            id,
            port: 0,
            ports: IndexMap::new(),
            db_name: None,
            proxy_domain: String::new(),
            created: today_iso(),
            bare: true,
        };
        workspace_file::write(worktree, &file)?;
        file
    };
    events.push(step(
        ProvisionStep::WorkspaceFile,
        Status::Done,
        Some(file.id.to_string()),
    ));

    if !pc.copy.is_empty() {
        let outcomes = copy::copy_paths(&pc.path, worktree, &pc.copy)?;
        events.push(step(
            ProvisionStep::Copy,
            copy_status(&outcomes),
            Some(copy_detail(&outcomes)),
        ));
    }

    let databases_only = EnvConfig {
        files: pc
            .env
            .files
            .iter()
            .map(|(file, vars)| {
                let database_vars = vars
                    .iter()
                    .filter(|(_, var)| var.var_type == EnvVarType::DatabaseUrl)
                    .map(|(key, var)| (key.clone(), var.clone()))
                    .collect();
                (file.clone(), database_vars)
            })
            .collect(),
    };
    let ctx = EnvPatchContext {
        database: DatabaseTarget::Empty,
        proxy_domain: String::new(),
        port: 0,
        ports: Default::default(),
    };
    env::patch_env_files(&pc.path, worktree, &databases_only, &ctx)?;
    events.push(step(ProvisionStep::Env, Status::Done, None));

    if !pc.commands.install.is_empty() {
        run_install(worktree, &pc.commands.install)?;
        events.push(step(ProvisionStep::Install, Status::Done, None));
    }

    Ok(ProvisionOutcome {
        events,
        workspace: workspace_of(file),
        already_complete: false,
        env_changes: vec![],
    })
}

// -- teardown (never fails; warnings as events) -------------------------------

/// The steps `teardown` will run, in order — a caller can draw the checklist
/// before the work starts. Keep in lockstep with `teardown_each`.
pub fn teardown_steps() -> Vec<TeardownStep> {
    let mut steps = vec![
        TeardownStep::ProxyRoute,
        TeardownStep::Database,
        TeardownStep::Worktree,
        TeardownStep::Branch,
        TeardownStep::RemoteBranch,
    ];
    if agent::cleanup_enabled() {
        steps.push(TeardownStep::AgentSessions);
    }
    steps
}

/// One job per workspace to tear down.
#[derive(Clone)]
pub struct TeardownJob {
    pub ws: Workspace,
    pub pc: ProjectConfig,
    pub opts: TeardownOptions,
}

/// Every job at once, one thread each, all events on one channel tagged with
/// the job's index. Steps within a job stay sequential — the parallelism is
/// across workspaces, where the waiting actually is (`git push` to delete a
/// remote branch, `dropdb` over docker).
///
/// The workspace file goes with the worktree. A step that fails leaves the
/// worktree, so the workspace stays listed and the next run retries it; one
/// that fails after the worktree is gone leaves an orphan for
/// `ship gc --orphans`.
pub fn teardown_all_stream(
    jobs: Vec<TeardownJob>,
) -> mpsc::Receiver<(usize, StepEvent<TeardownStep>)> {
    let (tx, rx) = mpsc::channel();
    for (index, job) in jobs.into_iter().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            teardown_each(&job.ws, &job.pc, &job.opts, |e| {
                let _ = tx.send((index, e));
            })
        });
    }
    rx
}

/// Deletes the branch only when that loses no commits. A kept branch is a
/// finished step, not a warning: the teardown still counts as clean.
fn delete_local_branch(
    repo: &str,
    branch: &str,
    pull_request: PullRequestBranchState,
) -> StepEvent<TeardownStep> {
    // A branch that is already gone has nothing to count; delete reports it.
    let counted = match git::branch_exists(repo, branch) {
        Ok(false) => Ok(0),
        Ok(true) => git::commits_only_on(repo, branch),
        Err(e) => Err(e),
    };
    let only_here = match counted {
        Ok(n) => n,
        Err(e) => {
            return step(
                TeardownStep::Branch,
                Status::Warning,
                Some(format!(
                    "kept \u{2014} could not check for unpushed commits: {e}"
                )),
            )
        }
    };
    match local_branch::decide(only_here, pull_request) {
        LocalBranchAction::KeepUnpushed(n) => step(
            TeardownStep::Branch,
            Status::SkippedExisting,
            Some(format!(
                "kept \u{2014} {n} unpushed commit{}",
                crate::util::plural(n)
            )),
        ),
        LocalBranchAction::Delete => match git::delete_branch(repo, branch) {
            Ok(Removal::Removed) => step(TeardownStep::Branch, Status::Done, None),
            Ok(Removal::AlreadyGone) => step(TeardownStep::Branch, Status::SkippedExisting, None),
            Err(e) => step(TeardownStep::Branch, Status::Warning, Some(e.to_string())),
        },
    }
}

fn teardown_each(
    ws: &Workspace,
    pc: &ProjectConfig,
    opts: &TeardownOptions,
    mut emit: impl FnMut(StepEvent<TeardownStep>),
) {
    let file = &ws.file;
    emit(match proxy::remove_route(&file.proxy_domain) {
        _ if file.bare => step(
            TeardownStep::ProxyRoute,
            Status::SkippedExisting,
            Some("bare".to_string()),
        ),
        Ok(Removal::Removed) => step(TeardownStep::ProxyRoute, Status::Done, None),
        Ok(Removal::AlreadyGone) => step(TeardownStep::ProxyRoute, Status::SkippedExisting, None),
        Err(e) => step(
            TeardownStep::ProxyRoute,
            Status::Warning,
            Some(e.to_string()),
        ),
    });

    emit(match (&pc.database, &file.db_name) {
        (Some(db), Some(name)) => match database::drop_db(DbTarget::from(db), name) {
            Ok(()) => step(TeardownStep::Database, Status::Done, None),
            Err(e) => step(TeardownStep::Database, Status::Warning, Some(e.to_string())),
        },
        _ => step(
            TeardownStep::Database,
            Status::SkippedExisting,
            Some("no database".to_string()),
        ),
    });

    {
        // git remove, with a filesystem force-remove fallback: if `git worktree
        // remove` refuses — e.g. uncommitted changes without --force, or corrupt
        // metadata — still clear the dir from disk so no orphan is left behind.
        emit(match git::worktree_remove(&pc.path, &ws.path, opts.force) {
            Ok(Removal::Removed) => step(TeardownStep::Worktree, Status::Done, None),
            Ok(Removal::AlreadyGone) => step(TeardownStep::Worktree, Status::SkippedExisting, None),
            Err(_) => match std::fs::remove_dir_all(&ws.path) {
                Ok(()) => step(
                    TeardownStep::Worktree,
                    Status::Done,
                    Some("removed (force)".to_string()),
                ),
                Err(e) => step(TeardownStep::Worktree, Status::Warning, Some(e.to_string())),
            },
        });

        let Some(branch) = &ws.branch else {
            let detached = || Some("detached HEAD".to_string());
            emit(step(
                TeardownStep::Branch,
                Status::SkippedExisting,
                detached(),
            ));
            emit(step(
                TeardownStep::RemoteBranch,
                Status::SkippedExisting,
                detached(),
            ));
            emit_agent_sessions(ws, &mut emit);
            return;
        };
        emit(delete_local_branch(&pc.path, branch, opts.pull_request));

        match opts.remote_branch {
            RemoteBranchAction::KeepNoPullRequest => emit(step(
                TeardownStep::RemoteBranch,
                Status::SkippedExisting,
                Some("kept \u{2014} no PR".to_string()),
            )),
            RemoteBranchAction::KeepOpenPullRequest(number) => emit(step(
                TeardownStep::RemoteBranch,
                Status::SkippedExisting,
                Some(format!("kept \u{2014} PR #{number} is open")),
            )),
            RemoteBranchAction::Delete => {
                emit(match git::delete_remote_branch(&pc.path, branch) {
                    Ok(Removal::Removed) => step(TeardownStep::RemoteBranch, Status::Done, None),
                    Ok(Removal::AlreadyGone) => {
                        step(TeardownStep::RemoteBranch, Status::SkippedExisting, None)
                    }
                    Err(e) => step(
                        TeardownStep::RemoteBranch,
                        Status::Warning,
                        Some(e.to_string()),
                    ),
                });
            }
        }

        emit_agent_sessions(ws, &mut emit);
    }
}

fn emit_agent_sessions(ws: &Workspace, emit: &mut impl FnMut(StepEvent<TeardownStep>)) {
    if agent::cleanup_enabled() {
        let removed = agent::remove_sessions_for(&ws.path);
        emit(match removed {
            0 => step(TeardownStep::AgentSessions, Status::SkippedExisting, None),
            n => step(
                TeardownStep::AgentSessions,
                Status::Done,
                Some(format!("{n} store{}", crate::util::plural(n))),
            ),
        });
    }
}

// -- reset -------------------------------------------------------------------

pub fn reset_database(ws: &Workspace, pc: &ProjectConfig) -> Result<Vec<StepEvent<ResetStep>>> {
    let mut events = Vec::new();
    let (Some(db), Some(name)) = (&pc.database, &ws.file.db_name) else {
        return Err(Error::NoDatabase {
            alias: ws.project.clone(),
        });
    };
    let target = DbTarget::from(db);

    database::drop_db(target, name)?;
    events.push(step(ResetStep::Drop, Status::Done, None));

    database::clone_db(target, &db.source, name)?;
    events.push(step(ResetStep::Clone, Status::Done, None));

    for cmd in &pc.commands.db {
        shell::exec_in_dir_checked(&ws.path, cmd, NON_INTERACTIVE_ENV)?;
        events.push(step(ResetStep::Db, Status::Done, Some(cmd.clone())));
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(path: &str, branch: &str) -> git::WorktreeEntry {
        git::WorktreeEntry {
            path: path.to_string(),
            branch: Some(branch.to_string()),
        }
    }

    #[test]
    fn uses_the_branch_checkout_made_outside_ship() {
        let worktrees = [
            wt("/code/app", "main"),
            wt("/home/.other-tool/worktrees/app/feat-x", "feat-x"),
        ];
        let dir = worktree_dir_for(&worktrees, "/code/app", "feat-x", "/code/app-feat-x".into());
        assert_eq!(dir, "/home/.other-tool/worktrees/app/feat-x");
    }

    #[test]
    fn falls_back_to_the_pattern_dir() {
        let worktrees = [wt("/code/app", "main")];
        let dir = worktree_dir_for(&worktrees, "/code/app", "feat-x", "/code/app-feat-x".into());
        assert_eq!(dir, "/code/app-feat-x");
    }

    #[test]
    fn never_uses_the_main_checkout() {
        let worktrees = [wt("/code/app", "feat-x")];
        let dir = worktree_dir_for(
            &worktrees,
            "/code/app/",
            "feat-x",
            "/code/app-feat-x".into(),
        );
        assert_eq!(dir, "/code/app-feat-x");
    }

    #[test]
    fn the_remote_branch_step_stays_visible_in_the_checklist() {
        assert!(teardown_steps().contains(&TeardownStep::RemoteBranch));
    }
}
