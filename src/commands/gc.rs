use crate::commands::teardown as teardown_ui;
use crate::domain::orphans::{self, OrphanQuery};
use crate::domain::remote_branch::{self, RemoteBranchPolicy};
use crate::domain::workspace_id::WorkspaceId;
use crate::domain::workspace_name::{resolve_pattern, worktree_in_root};
use crate::errors::{Error, Result};
use crate::fmt::{bold, dim, green, red, yellow};
use crate::prompt::{self, Unattended};
use crate::schema::{ProjectConfig, Workspace};
use crate::services::agent::{self, SessionDir, WorktreePrefix};
use crate::services::database::{self, DbTarget};
use crate::services::github::{self, Pr};
use crate::services::workspace::{TeardownJob, TeardownOptions};
use crate::services::{config, proxy, sync, workspace_file};
use crate::ui::{Picker, Row, Table, Update};
use crate::util::{plural, resolve_path};
use indexmap::IndexMap;
use std::process::ExitCode;
use std::sync::mpsc;

// ---------------------------------------------------------------------------
// ship gc [--force] [--dry-run] [--sync] [--remote] | --orphans | --sessions
// ---------------------------------------------------------------------------

fn gc_teardown(pr: Option<&Pr>, remote: bool) -> TeardownOptions {
    let policy = if remote {
        RemoteBranchPolicy::AlwaysDelete
    } else {
        RemoteBranchPolicy::ClosedPullRequestsOnly
    };
    let state = github::pull_request_branch_state(pr);
    TeardownOptions {
        force: true,
        remote_branch: remote_branch::decide(state, policy),
        pull_request: state,
    }
}

#[derive(Clone)]
struct Checked {
    ws: Workspace,
    pr: Option<Pr>,
}

impl Checked {
    fn merged(&self) -> bool {
        self.pr.as_ref().is_some_and(Pr::is_merged)
    }

    fn pr_label(&self) -> String {
        github::pr_label(self.pr.as_ref())
    }
}

/// `<project>  <branch>  PR #42 merged 2d ago`
fn row(c: &Checked) -> Row<Checked> {
    Row::new(
        c.clone(),
        [dim(&c.ws.project), bold(c.ws.label()), c.pr_label()],
    )
    .checked(c.merged())
}

pub fn run(
    force: bool,
    dry_run: bool,
    should_sync: bool,
    sessions_only: bool,
    orphans: bool,
    remote: bool,
) -> ExitCode {
    super::finish_with(if sessions_only {
        sweep_sessions(force, dry_run).inspect(|_| println!())
    } else if orphans {
        sweep_orphans(force, dry_run).inspect(|_| println!())
    } else {
        run_inner(force, dry_run, should_sync, remote)
    })
}

/// What answers a gc picker or confirm when nobody can.
const UNATTENDED_HINT: &str = "--force or --dry-run";

fn exit_code(all_ok: bool) -> ExitCode {
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ---------------------------------------------------------------------------
// Orphaned agent sessions — transcripts under a project's worktree directory
// whose path is gone
// ---------------------------------------------------------------------------

/// Everything a worktree path for this project starts with: the dir pattern up
/// to its first placeholder, resolved against the project root.
fn worktree_prefix(alias: &str, pc: &ProjectConfig) -> WorktreePrefix {
    let pattern = resolve_pattern(&pc.worktree.dir_pattern, &[("project", alias)]);
    let head = pattern.split('{').next().unwrap_or_default();
    WorktreePrefix::new(&resolve_path(&pc.path, head))
}

/// The prefix of worktrees made under `worktreeRoot`: `<root>/<repo>/`.
fn root_prefix(root: &str, pc: &ProjectConfig) -> WorktreePrefix {
    WorktreePrefix::new(&worktree_in_root(root, &pc.path, ""))
}

fn session_row(s: &SessionDir) -> Row<SessionDir> {
    Row::new(s.clone(), [dim(s.harness), bold(&s.name)])
}

fn sweep_sessions(force: bool, dry_run: bool) -> Result<ExitCode> {
    let ship_config = config::load_config()?;
    let mut prefixes: Vec<WorktreePrefix> = ship_config
        .projects
        .iter()
        .map(|(alias, pc)| worktree_prefix(alias, pc))
        .collect();
    if let Some(root) = &ship_config.worktree_root {
        prefixes.extend(
            ship_config
                .projects
                .values()
                .map(|pc| root_prefix(root, pc)),
        );
    }
    let orphans = agent::orphans(&prefixes);

    println!();
    if orphans.is_empty() {
        println!("  {}", dim("No orphaned agent sessions."));
        return Ok(ExitCode::SUCCESS);
    }

    let count = orphans.len();
    println!(
        "  {} orphaned agent session{} \u{2014} {}.",
        count,
        plural(count),
        if count == 1 {
            "its worktree is gone"
        } else {
            "their worktrees are gone"
        }
    );
    println!();

    let rows: Vec<Row<SessionDir>> = orphans.iter().map(session_row).collect();
    if dry_run {
        let table = Table::measure(&rows);
        for r in &rows {
            println!("  {} {}", table.line(r, ""), yellow("→ would delete"));
        }
        return Ok(ExitCode::SUCCESS);
    }

    let picked: Vec<SessionDir> = if force {
        orphans
    } else {
        Picker::new("Select sessions to delete", rows)
            .multi()
            .header(&["HARNESS", "SESSION"])
            .interact(UNATTENDED_HINT)?
            .into_iter()
            .map(|r| r.value)
            .collect()
    };
    if picked.is_empty() {
        println!("  Cancelled.");
        return Ok(ExitCode::SUCCESS);
    }

    let n = picked.len();
    if !force
        && !prompt::confirm(
            &format!("Delete {} session{}?", n, plural(n)),
            false,
            Unattended::Require(UNATTENDED_HINT),
        )?
    {
        println!("  Cancelled.");
        return Ok(ExitCode::SUCCESS);
    }

    let mut deleted = 0;
    for s in &picked {
        if agent::remove(s) {
            deleted += 1;
            println!("  {} Deleted {} {}", green("✓"), s.name, dim(s.harness));
        } else {
            println!("  {} {} {}", yellow("⚠"), s.name, dim("could not delete"));
        }
    }

    println!();
    println!(
        "  {} Deleted {} of {} session{}.",
        if deleted == n {
            green("✓")
        } else {
            yellow("⚠")
        },
        deleted,
        n,
        plural(n)
    );
    Ok(exit_code(deleted == n))
}

// ---------------------------------------------------------------------------
// Orphans — a database or route that matches a project's name pattern and no
// workspace claims: what a worktree deleted outside ship left behind
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Resource {
    Database(String),
    Route { domain: String, port: u16 },
}

#[derive(Clone)]
struct Orphan {
    project: String,
    resource: Resource,
}

impl Orphan {
    fn name(&self) -> &str {
        match &self.resource {
            Resource::Database(db) => db,
            Resource::Route { domain, .. } => domain,
        }
    }

    /// Only a name ship drew is evidence ship made it; a hand-added route
    /// (`console.znb.localhost`) or a pre-id name matches the pattern too.
    fn drawn(&self) -> bool {
        WorkspaceId::names_drawn(self.name())
    }

    fn kind(&self) -> &'static str {
        match self.resource {
            Resource::Database(_) => "database",
            Resource::Route { .. } => "route",
        }
    }
}

/// Column the streamed size lands in, after project, kind and name.
const SIZE_COLUMN: usize = 3;

/// Orphans plus the projects that could not be scanned. Warnings are returned
/// rather than printed so one place decides the section's spacing.
struct Scan {
    orphans: Vec<Orphan>,
    skipped: Vec<String>,
}

/// Every project's routes and database server, scanned once. A server that is
/// down is skipped — a stopped container is not evidence of an orphan.
fn collect_orphans(projects: &IndexMap<String, ProjectConfig>) -> Result<Scan> {
    let live = workspace_file::scan(projects)?;
    let claimed_dbs: Vec<String> = live.iter().filter_map(|w| w.file.db_name.clone()).collect();
    let claimed_domains: Vec<String> = live
        .iter()
        .map(|w| w.file.proxy_domain.clone())
        .chain(projects.values().filter_map(|p| p.domain.clone()))
        .collect();
    let routes = proxy::get_routes()?;

    let mut found = Vec::new();
    let mut skipped = Vec::new();
    for (alias, pc) in projects {
        let vars = [("project", alias.as_str())];
        let domain_pattern = resolve_pattern(&pc.worktree.proxy_domain_pattern, &vars);
        found.extend(
            orphans::find_routes(&domain_pattern, &claimed_domains, &routes)
                .into_iter()
                .map(|r| Orphan {
                    project: alias.clone(),
                    resource: Resource::Route {
                        domain: r.domain.clone(),
                        port: r.port,
                    },
                }),
        );

        let Some(db) = &pc.database else {
            continue;
        };
        let target = DbTarget::from(db);
        if !database::ping(target) {
            skipped.push(format!(
                "{} {}",
                bold(alias),
                dim("database unreachable — databases skipped")
            ));
            continue;
        }
        let listed = match database::list(target) {
            Ok(listed) => listed,
            Err(e) => {
                skipped.push(format!("{} {}", bold(alias), dim(e.to_string())));
                continue;
            }
        };
        let pattern = resolve_pattern(&db.name_pattern, &vars);
        let query = OrphanQuery {
            db_name_pattern: &pattern,
            source: &db.source,
            claimed: &claimed_dbs,
        };
        found.extend(
            orphans::find_databases(query, &listed)
                .into_iter()
                .map(|db| Orphan {
                    project: alias.clone(),
                    resource: Resource::Database(db),
                }),
        );
    }
    Ok(Scan {
        orphans: found,
        skipped,
    })
}

/// One size lookup per orphaned database, merged into a single stream keyed
/// by row index. Each project has its own runtime, so the lookups cannot
/// share one call.
fn size_stream(
    orphans: &[Orphan],
    projects: &IndexMap<String, ProjectConfig>,
) -> mpsc::Receiver<(usize, String)> {
    let (tx, rx) = mpsc::channel();
    for (alias, pc) in projects {
        let Some(db) = &pc.database else {
            continue;
        };
        let rows: Vec<(usize, String)> = orphans
            .iter()
            .enumerate()
            .filter(|(_, o)| &o.project == alias)
            .filter_map(|(i, o)| match &o.resource {
                Resource::Database(db) => Some((i, db.clone())),
                Resource::Route { .. } => None,
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        let dbs = rows.iter().map(|(_, db)| db.clone()).collect();
        let inner = database::size_stream(DbTarget::from(db), dbs);
        let tx = tx.clone();
        std::thread::spawn(move || {
            for (local, size) in inner {
                let _ = tx.send((rows[local].0, size));
            }
        });
    }
    rx
}

/// A route's port is known at once; a database's size streams in.
fn orphan_row(o: &Orphan) -> Row<Orphan> {
    let cells = [dim(&o.project), dim(o.kind()), bold(o.name())];
    match &o.resource {
        Resource::Route { port, .. } => Row::new(
            o.clone(),
            cells.into_iter().chain([dim(format!(":{port}"))]),
        ),
        Resource::Database(_) => Row::new(o.clone(), cells).pending(),
    }
}

/// Checkbox picker over the orphans, the ones ship drew checked, then one
/// confirm for the whole set.
fn pick_orphans(
    orphans: &[Orphan],
    projects: &IndexMap<String, ProjectConfig>,
) -> Result<Vec<Orphan>> {
    let sizes = size_stream(orphans, projects);
    let rows = orphans
        .iter()
        .map(|o| orphan_row(o).checked(o.drawn()))
        .collect();

    let picked = Picker::new("Select orphans to remove", rows)
        .multi()
        .header(&["PROJECT", "KIND", "NAME", "SIZE"])
        .stream(sizes, |(i, size): (usize, String)| {
            Update::new(i, SIZE_COLUMN, dim(size))
        })
        .interact(UNATTENDED_HINT)?;

    Ok(picked.into_iter().map(|r| r.value).collect())
}

fn remove_orphan(o: &Orphan) -> Result<()> {
    match &o.resource {
        Resource::Route { domain, .. } => proxy::remove_route(domain).map(|_| ()),
        Resource::Database(name) => {
            config::get_project(&o.project).and_then(|pc| match &pc.database {
                Some(db) => database::drop_db(DbTarget::from(db), name),
                None => Err(Error::NoDatabase {
                    alias: o.project.clone(),
                }),
            })
        }
    }
}

/// Databases and routes left behind by a worktree removed outside ship (T3
/// Code deletes settled threads' worktrees itself), or by a teardown that
/// never finished. Its own mode because it pings every project's server,
/// which is too slow to pay for on every `ship gc`.
fn sweep_orphans(force: bool, dry_run: bool) -> Result<ExitCode> {
    let projects = config::load_config()?.projects;
    let Scan { orphans, skipped } = collect_orphans(&projects)?;

    println!();
    for warning in &skipped {
        println!("  {} {}", yellow("⚠"), warning);
    }
    if orphans.is_empty() {
        if !skipped.is_empty() {
            println!();
        }
        println!("  {}", dim("No orphans."));
        return Ok(ExitCode::SUCCESS);
    }
    if !skipped.is_empty() {
        println!();
    }

    let count = orphans.len();
    println!(
        "  {} orphan{} — no workspace claims {}.",
        count,
        plural(count),
        if count == 1 { "it" } else { "them" }
    );
    println!();

    if dry_run {
        let rows: Vec<Row<Orphan>> = orphans.iter().map(orphan_row).collect();
        let table = Table::measure(&rows);
        for (r, o) in rows.iter().zip(&orphans) {
            let verdict = if o.drawn() {
                yellow("→ would remove")
            } else {
                dim("→ keep: not a name ship drew; pick it without --force")
            };
            println!("  {} {}", table.line(r, ""), verdict);
        }
        return Ok(ExitCode::SUCCESS);
    }

    let picked = if force {
        orphans.into_iter().filter(Orphan::drawn).collect()
    } else {
        pick_orphans(&orphans, &projects)?
    };
    if picked.is_empty() {
        println!("  Cancelled.");
        return Ok(ExitCode::SUCCESS);
    }

    let n = picked.len();
    if !force
        && !prompt::confirm(
            &format!("Remove {} orphan{}?", n, plural(n)),
            false,
            Unattended::Require(UNATTENDED_HINT),
        )?
    {
        println!("  Cancelled.");
        return Ok(ExitCode::SUCCESS);
    }

    // One failure must not strand the rest.
    let mut removed = 0;
    for o in &picked {
        match remove_orphan(o) {
            Ok(()) => {
                removed += 1;
                println!("  {} Removed {} {}", green("✓"), o.name(), dim(o.kind()));
            }
            Err(e) => println!("  {} {} {}", yellow("⚠"), o.name(), dim(e.to_string())),
        }
    }

    println!();
    println!(
        "  {} Removed {} of {} orphan{}.",
        if removed == n {
            green("✓")
        } else {
            yellow("⚠")
        },
        removed,
        n,
        plural(n)
    );
    Ok(exit_code(removed == n))
}

fn run_inner(force: bool, dry_run: bool, should_sync: bool, remote: bool) -> Result<ExitCode> {
    let workspaces = workspace_file::scan_all()?;
    if workspaces.is_empty() {
        println!();
        println!("  {}", dim("No active workspaces."));
        println!();
        return Ok(ExitCode::SUCCESS);
    }
    let code = sweep_workspaces(workspaces, force, dry_run, should_sync, remote)?;
    println!();
    Ok(code)
}

/// Merged rows come up checked, everything else unchecked but still listed —
/// a workspace whose PR is still open is fair game if you say so.
fn pick_workspaces(checked: &[Checked]) -> Result<Vec<Checked>> {
    let rows: Vec<Row<Checked>> = checked.iter().map(row).collect();
    let picked = Picker::new("Select workspaces to tear down", rows)
        .multi()
        .header(&["PROJECT", "BRANCH", "PR"])
        .interact(UNATTENDED_HINT)?;
    Ok(picked.into_iter().map(|r| r.value).collect())
}

fn sweep_workspaces(
    mut workspaces: Vec<Workspace>,
    force: bool,
    dry_run: bool,
    should_sync: bool,
    remote: bool,
) -> Result<ExitCode> {
    workspaces.sort_by(Workspace::listing_order);
    println!();
    println!(
        "  Checking {} workspace{}...",
        workspaces.len(),
        plural(workspaces.len())
    );

    // The verdict is the preselection, so every PR must be known before the
    // picker opens — no streaming here, unlike `ship down`.
    let checked: Vec<Checked> = github::look_up_all(&workspaces)
        .into_iter()
        .zip(workspaces.iter().cloned())
        .map(|(looked_up, ws)| Checked {
            ws,
            pr: looked_up.pr,
        })
        .collect();

    let merged: Vec<Checked> = checked.iter().filter(|c| c.merged()).cloned().collect();

    if dry_run {
        println!();
        // The verdict is a column of its own so the PR labels above it stay padded.
        let rows: Vec<Row<()>> = checked
            .iter()
            .map(|c| {
                let verdict = if c.merged() {
                    yellow("would tear down")
                } else {
                    dim("keep")
                };
                Row::new(
                    (),
                    [
                        dim(&c.ws.project),
                        bold(c.ws.label()),
                        c.pr_label(),
                        format!("→ {verdict}"),
                    ],
                )
            })
            .collect();
        let header = Row::new((), ["PROJECT", "BRANCH", "PR"].map(dim));
        let table = Table::measure(&rows).widen(&header);
        for r in std::iter::once(&header).chain(&rows) {
            println!("  {}", table.line(r, ""));
        }
        println!();
        if merged.is_empty() {
            println!("  {}", dim("Nothing to clean up."));
        } else {
            println!(
                "  {} would clean up {} workspace{}.",
                green("✓"),
                merged.len(),
                plural(merged.len())
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    let to_clean = if force {
        if merged.is_empty() {
            println!();
            println!("  {}", dim("Nothing to clean up."));
            return Ok(ExitCode::SUCCESS);
        }
        merged
    } else {
        pick_workspaces(&checked)?
    };

    if to_clean.is_empty() {
        println!();
        println!("  {}", dim("Nothing to clean up."));
        return Ok(ExitCode::SUCCESS);
    }

    // One unreadable project must not strand the rest — report it and carry on.
    let total = to_clean.len();
    let mut failures: Vec<(String, String)> = Vec::new();
    let mut jobs = Vec::new();
    for c in &to_clean {
        match config::get_project(&c.ws.project) {
            Ok(pc) => jobs.push(TeardownJob {
                ws: c.ws.clone(),
                pc,
                opts: gc_teardown(c.pr.as_ref(), remote),
            }),
            Err(e) => failures.push((format!("{}/{}", c.ws.project, c.ws.label()), e.to_string())),
        }
    }

    println!();
    let mut broke = false;
    match teardown_ui::run_all(jobs) {
        // The tree already showed which step broke; say what it cost.
        Ok(unfinished) => failures.extend(unfinished.into_iter().map(|u| {
            let next = u.next_step("ship gc");
            (u.name, next)
        })),
        Err(e) => {
            broke = true;
            println!("  {} {}", red("✗"), dim(e.to_string()))
        }
    }

    let cleaned = total - failures.len();
    println!();
    for (name, err) in &failures {
        println!("  {} {} {}", yellow("⚠"), name, dim(err));
    }
    println!(
        "  {} Cleaned up {} of {} workspace{}.",
        if failures.is_empty() {
            green("✓")
        } else {
            yellow("⚠")
        },
        cleaned,
        total,
        plural(total)
    );

    // Sync unique projects after cleanup.
    if should_sync && cleaned > 0 {
        let mut projects: Vec<String> = Vec::new();
        for c in &to_clean {
            if !projects.contains(&c.ws.project) {
                projects.push(c.ws.project.clone());
            }
        }
        for project in projects {
            let project_config = config::get_project(&project)?;
            println!("  Syncing {}...", bold(&project));
            match sync::sync(&project_config, None) {
                Err(e) => {
                    broke = true;
                    println!("  {} Sync failed    {}", yellow("⚠"), dim(e.to_string()))
                }
                Ok(result) => {
                    if result.head_moved {
                        println!(
                            "  {} Base updated   {}",
                            green("✓"),
                            dim("main fast-forwarded")
                        );
                        if result.migrated {
                            let source = project_config.database.as_ref().map(|d| &d.source);
                            println!(
                                "  {} Base migrated  {}",
                                green("✓"),
                                dim(source.map_or("", |s| s.as_str()))
                            );
                        }
                    } else if let Some(skipped) = &result.skipped_pull {
                        println!("  {} Skipped pull   {}", yellow("⚠"), dim(skipped));
                    } else {
                        println!("  {}", dim("  · Base           already up to date"));
                    }
                }
            }
        }
    }

    Ok(exit_code(failures.is_empty() && !broke))
}
