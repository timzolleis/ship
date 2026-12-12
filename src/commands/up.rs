use super::create::provision_and_print_workspace;
use crate::domain::ports as domain_ports;
use crate::errors::{Error, Result};
use crate::fmt::{blue, bold, dim, green};
use crate::services::workspace::ProvisionInput;
use crate::services::workspace_file::{self, Checkout};
use crate::services::{config, ports, proxy, shell};
use crate::util::cwd_string;
use indexmap::IndexMap;
use std::process::ExitCode;

// ---------------------------------------------------------------------------
// ship up [--open]
//
// In a worktree: provision it first — a no-op when it already is — so `ship
// up` in a fresh T3 Code worktree just works. In the main checkout: its root
// route. Ensure the proxy is running and the route exists, then run the dev
// command with PORT, one <NAME>_PORT per named port, and `{port}` /
// `{port:<name>}` substituted.
// ---------------------------------------------------------------------------

struct UpTarget {
    project: String,
    domain: String,
    port: u16,
    /// The project's named ports, with this checkout's values.
    ports: IndexMap<String, u16>,
    path: String,
}

pub fn run(open: bool) -> ExitCode {
    super::finish(run_inner(&cwd_string(), open))
}

fn run_inner(cwd: &str, open: bool) -> Result<()> {
    let target = match workspace_file::checkout_of(cwd).map_err(|_| Error::NotInProject)? {
        Checkout::Worktree {
            alias,
            project,
            root,
        } => {
            let ready = workspace_file::read(&root)?.is_some_and(|f| !f.bare);
            let outcome = if ready {
                crate::services::workspace::provision(&ProvisionInput {
                    project_alias: &alias,
                    project_config: &project,
                    worktree: &root,
                    bare: false,
                })?
            } else {
                provision_and_print_workspace(&ProvisionInput {
                    project_alias: &alias,
                    project_config: &project,
                    worktree: &root,
                    bare: false,
                })?
            };
            let file = outcome.workspace.file;
            UpTarget {
                project: alias,
                domain: file.proxy_domain,
                port: file.port,
                ports: file.ports,
                path: root,
            }
        }
        Checkout::Main {
            alias,
            project: root,
        } => {
            let domain = root
                .domain
                .clone()
                .unwrap_or_else(|| format!("{alias}.localhost"));
            let port = match root.port {
                Some(p) => p,
                None => {
                    // Project registered before root routes existed — allocate and persist.
                    let p = ports::next_free()?;
                    let mut updated = root.clone();
                    updated.domain = Some(domain.clone());
                    updated.port = Some(p);
                    config::add_project(&alias, updated)?;
                    p
                }
            };
            ports::check(&root)?;
            UpTarget {
                project: alias,
                domain,
                port,
                ports: root.ports.clone(),
                path: root.path.clone(),
            }
        }
    };

    let project_config = config::get_project(&target.project)?;

    // Ensure proxy is running.
    if !proxy::is_running() {
        proxy::start()?;
        println!("  {} Proxy started.", green("●"));
    }

    // Ensure route exists.
    match proxy::add_route(&target.domain, target.port) {
        Ok(()) | Err(Error::RouteExists { .. }) => {}
        Err(e) => return Err(e),
    }

    println!(
        "  {} {} {} localhost:{}",
        green("●"),
        bold(&target.domain),
        dim("→"),
        blue(target.port)
    );
    for (name, port) in &target.ports {
        println!(
            "  {} {} {} localhost:{}",
            green("●"),
            bold(domain_ports::env_name(name)),
            dim("→"),
            blue(port)
        );
    }

    // Resolve dev command sequence.
    let dev = project_config.commands.dev.clone();
    let Some((last, rest)) = dev.split_last() else {
        println!(
            "  {}",
            dim("No dev command configured. Proxy route is active.")
        );
        return Ok(());
    };
    let resolved_last = ports::substitute(last, target.port, &target.ports)?;
    // Most dev servers read PORT, so a plain `pnpm run dev` lands on the routed
    // port; `{port}` covers the ones that don't (vite --port {port}). Named
    // ports reach the processes as <NAME>_PORT and `{port:<name>}`.
    let vars = domain_ports::env_vars(target.port, &target.ports);
    let env: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let env = env.as_slice();

    // Open browser after a short delay, in the background.
    if open {
        let url = format!("https://{}", target.domain);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let _ = std::process::Command::new("open").arg(&url).output();
        });
    }

    // Run any preparatory dev commands to completion, in order.
    for cmd in rest {
        let resolved = ports::substitute(cmd, target.port, &target.ports)?;
        println!("  {}", dim(format!("Running: {resolved}")));
        shell::exec_in_dir(&target.path, &resolved, env)?;
    }

    println!("  {}", dim(format!("Running: {resolved_last}")));
    println!();

    // Run the final dev command (blocks until it exits — the dev server).
    shell::exec_in_dir(&target.path, &resolved_last, env)?;
    Ok(())
}
