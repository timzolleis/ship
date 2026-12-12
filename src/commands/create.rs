use crate::domain::editor_launch::{self, EditorLaunch};
use crate::domain::ports as domain_ports;
use crate::errors::{Error, Result};
use crate::fmt::{blue, bold, dim, green, red, yellow};
use crate::prompt::{self, Unattended};
use crate::services::env::PatchResult;
use crate::services::workspace::{
    check_database, ensure_worktree, provision, ProvisionInput, ProvisionOutcome, ProvisionStep,
    Status, StepEvent,
};
use crate::services::{config, editor};
use crate::ui::{self, Row, Table};
use std::process::ExitCode;

// ---------------------------------------------------------------------------
// Pure rendering — turns provision events (and env changes) into console lines.
// ---------------------------------------------------------------------------

struct RenderContext {
    /// The branch, or `(id)` on a detached HEAD.
    label: String,
    id: String,
    worktree_dir: String,
    /// Workspace database and the source it clones; None without a database.
    database: Option<(String, String)>,
    proxy_domain: String,
    port: u16,
    ports: indexmap::IndexMap<String, u16>,
}

/// Shorten a URL/db value for the env-change diff column.
fn abbreviate_value(value: &str) -> String {
    if let Some(idx) = value.find("://") {
        let rest = &value[idx + 3..];
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let hostname = host_port.split(':').next().unwrap_or(host_port);
        let path_part = if path == "/" { "" } else { path };
        return format!("{hostname}{path_part}");
    }
    if let Some(idx) = value.rfind('/') {
        let tail = &value[idx + 1..];
        if !tail.is_empty() {
            return tail.to_string();
        }
    }
    if value.len() > 40 {
        format!("{}...", &value[..37])
    } else {
        value.to_string()
    }
}

fn ok_line(label: &str, detail: &str) -> String {
    format!("  {} {:<14} {}", green("✓"), label, detail)
}

fn skip_line(label: &str, detail: &str) -> String {
    format!(
        "  {} {:<14} {} {}",
        dim("•"),
        label,
        detail,
        dim("(already present)")
    )
}

fn warn_line(label: &str, detail: &str) -> String {
    format!("  {} {:<14} {}", yellow("⚠"), label, dim(detail))
}

fn render_event(e: &StepEvent<ProvisionStep>, ctx: &RenderContext) -> Vec<String> {
    match e.step {
        ProvisionStep::Probe => vec![format!("  {} Resuming partial setup...", yellow("↻"))],
        ProvisionStep::WorkspaceFile => vec![ok_line("Workspace", &bold(&ctx.id))],
        ProvisionStep::SyncBase => {
            if e.status == Status::Warning {
                return vec![warn_line("Base sync", e.detail.as_deref().unwrap_or(""))];
            }
            if e.status != Status::Done {
                return vec![];
            }
            // detail = the fetched ref the branch starts from, e.g. origin/main
            match e.detail.as_deref() {
                Some(base) if !base.is_empty() => {
                    vec![ok_line("Base", &format!("{} {}", base, dim("(fetched)")))]
                }
                _ => vec![],
            }
        }
        ProvisionStep::Worktree => {
            if e.status == Status::SkippedExisting {
                vec![
                    skip_line("Branch", &ctx.label),
                    skip_line("Worktree", &dim(&ctx.worktree_dir)),
                ]
            } else {
                vec![
                    ok_line("Branch", &bold(&ctx.label)),
                    ok_line("Worktree", &dim(&ctx.worktree_dir)),
                ]
            }
        }
        ProvisionStep::Database => {
            let Some((db_name, source)) = &ctx.database else {
                return vec![];
            };
            if e.status == Status::SkippedExisting {
                vec![skip_line("Database", &bold(db_name))]
            } else {
                vec![ok_line(
                    "Database",
                    &format!(
                        "{} {}",
                        bold(db_name),
                        dim(format!("(cloned from {source})"))
                    ),
                )]
            }
        }
        ProvisionStep::Copy => {
            let detail = e.detail.as_deref().unwrap_or("");
            match e.status {
                Status::Warning => vec![warn_line("Local files", detail)],
                Status::SkippedExisting => vec![skip_line("Local files", "")],
                Status::Done => vec![ok_line("Local files", &dim(detail))],
            }
        }
        ProvisionStep::Env if e.status == Status::Done && e.detail.is_none() => {
            vec![ok_line("Env files", "copied as is")]
        }
        ProvisionStep::Install => vec![ok_line("Dependencies", "installed")],
        ProvisionStep::Db => vec![ok_line("Database setup", "applied")],
        ProvisionStep::ProxyRoute => {
            let route = format!("https://{} → :{}", bold(&ctx.proxy_domain), blue(ctx.port));
            match e.status {
                Status::Warning => vec![warn_line("Proxy", e.detail.as_deref().unwrap_or(""))],
                Status::SkippedExisting => vec![format!(
                    "  {} {:<14} {} {}",
                    dim("•"),
                    "Proxy",
                    route,
                    dim("(already present)")
                )],
                Status::Done => vec![format!("  {} {:<14} {}", green("✓"), "Proxy", route)],
            }
            .into_iter()
            .chain(ctx.ports.iter().map(|(name, port)| {
                ok_line(&domain_ports::env_name(name), &format!(":{}", blue(port)))
            }))
            .collect()
        }
        _ => vec![],
    }
}

fn render_env_changes(results: &[PatchResult]) -> Vec<String> {
    let mut lines = Vec::new();
    for result in results {
        if result.changes.is_empty() {
            continue;
        }
        lines.push(format!("    {}:", blue(&result.file)));
        let rows: Vec<Row<()>> = result
            .changes
            .iter()
            .map(|change| {
                let values = format!(
                    "{} → {}",
                    abbreviate_value(&change.from),
                    abbreviate_value(&change.to)
                );
                Row::new((), [dim(&change.key), values])
            })
            .collect();
        let table = Table::measure(&rows);
        lines.extend(rows.iter().map(|r| format!("      {}", table.line(r, ""))));
    }
    lines
}

// ---------------------------------------------------------------------------
// ship create [project] [branch] [--base <branch>] [--editor|--no-editor]
// ---------------------------------------------------------------------------

/// `editor` is `--editor` (Some(true)) / `--no-editor` (Some(false)).
pub fn run(
    project: Option<String>,
    branch: Option<String>,
    base: Option<String>,
    editor: Option<bool>,
    bare: bool,
) -> ExitCode {
    finish_provision(run_inner(project, branch, base, editor, bare))
}

/// `finish` with a hint for the one failure the person fixes outside ship.
pub fn finish_provision(result: Result<()>) -> ExitCode {
    match result {
        Err(e @ Error::DatabaseUnreachable { .. }) => {
            eprintln!();
            eprintln!("  {} {}", red("✗"), e);
            eprintln!("    Start it first, then run this command again.");
            eprintln!();
            ExitCode::FAILURE
        }
        result => super::finish(result),
    }
}

fn run_inner(
    project_opt: Option<String>,
    branch_opt: Option<String>,
    base: Option<String>,
    editor_flag: Option<bool>,
    bare: bool,
) -> Result<()> {
    // 1. Resolve project (prompt if not specified).
    let project = match project_opt {
        Some(p) => p,
        None => {
            let ship_config = config::load_config()?;
            if ship_config.projects.is_empty() {
                return Err(Error::NoProjects);
            }
            let rows = ship_config
                .projects
                .iter()
                .map(|(alias, p)| Row::new(alias.clone(), [bold(alias), dim(&p.path)]))
                .collect();
            prompt::pick(
                "Select a project",
                &["PROJECT", "PATH"],
                rows,
                "<project> <branch>",
            )?
        }
    };
    let project_config = config::get_project(&project)?;

    // 2. Resolve branch.
    let branch = match branch_opt {
        Some(b) => b,
        None => prompt::input("Branch name:", None, "<branch>")?,
    };

    // 3. Worktree, then provision it. A stopped database fails here, before
    // the worktree exists, so the retry starts clean.
    if !bare {
        check_database(&project_config)?;
    }
    println!();
    let mut lead = Vec::new();
    let worktree = ensure_worktree(
        &project,
        &project_config,
        &branch,
        base.as_deref(),
        &mut lead,
    )?;
    let outcome = provision_and_print(
        &ProvisionInput {
            project_alias: &project,
            project_config: &project_config,
            worktree: &worktree,
            bare,
        },
        lead,
    )?;

    if outcome.already_complete {
        // A resumed workspace always asks; the stored preference is for new ones.
        let open = match editor_launch::decide(editor_flag, None, ui::interactive()) {
            EditorLaunch::Open => true,
            EditorLaunch::Skip => false,
            EditorLaunch::Ask => {
                prompt::confirm("Open in editor?", true, Unattended::Answer(false))?
            }
        };
        if open {
            editor::open(&outcome.workspace.path);
        }
        return Ok(());
    }

    // 4. Editor: the flag wins; otherwise only a terminal session opens it
    // (prompt once, persist the answer). Unattended runs store nothing.
    let ship_config = config::load_config()?;
    let launch =
        editor_launch::decide(editor_flag, ship_config.auto_open_editor, ui::interactive());
    let should_open = match launch {
        EditorLaunch::Open => true,
        EditorLaunch::Skip => false,
        EditorLaunch::Ask => {
            let v = prompt::confirm("Open workspace in editor?", true, Unattended::Answer(false))?;
            config::update_config(|c| c.auto_open_editor = Some(v))?;
            v
        }
    };
    if should_open {
        editor::open(&outcome.workspace.path);
    }

    print_ready();
    Ok(())
}

pub fn print_ready() {
    println!("  {}", green("Ready."));
    println!();
}

/// Provision and print each step, then either the existing workspace's
/// summary or the env changes. Both end with a blank line.
pub fn provision_and_print_workspace(input: &ProvisionInput) -> Result<ProvisionOutcome> {
    println!();
    provision_and_print(input, Vec::new())
}

/// `lead`: steps that ran before provisioning (`ship create`'s worktree), drawn
/// first.
fn provision_and_print(
    input: &ProvisionInput,
    lead: Vec<StepEvent<ProvisionStep>>,
) -> Result<ProvisionOutcome> {
    let project_config = input.project_config;
    let outcome = provision(input)?;
    let w = &outcome.workspace;

    let ctx = RenderContext {
        label: w.label(),
        id: w.file.id.to_string(),
        worktree_dir: w.path.clone(),
        database: w
            .file
            .db_name
            .clone()
            .zip(project_config.database.as_ref().map(|d| d.source.clone())),
        proxy_domain: w.file.proxy_domain.clone(),
        port: w.file.port,
        ports: w.file.ports.clone(),
    };
    for event in lead.iter().chain(&outcome.events) {
        for line in render_event(event, &ctx) {
            println!("{line}");
        }
    }

    // Already fully provisioned → short-circuit message.
    if outcome.already_complete {
        println!(
            "  Already provisioned: {} {} in {}",
            bold(w.label()),
            dim(format!("({})", w.file.id)),
            dim(&w.path)
        );
        if w.file.bare {
            println!(
                "  {}",
                dim("Bare: no database or route. Add them with: ship provision")
            );
        } else {
            println!(
                "  Proxy: {} → :{}",
                blue(format!("https://{}", w.file.proxy_domain)),
                w.file.port
            );
            for (name, port) in &w.file.ports {
                println!("  {}: :{port}", domain_ports::env_name(name));
            }
        }
        println!();
        return Ok(outcome);
    }

    // Env changes (rendered from the result).
    let env_lines = render_env_changes(&outcome.env_changes);
    if !env_lines.is_empty() {
        println!();
        println!("  Configuring environment...");
        for line in env_lines {
            println!("{line}");
        }
    }
    println!();
    Ok(outcome)
}
