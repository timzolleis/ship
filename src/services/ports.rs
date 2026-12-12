use crate::domain::ports::{self, PortProblem, BASE_PORT};
use crate::errors::{Error, Result};
use crate::schema::ProjectConfig;
use crate::services::{config, proxy, workspace_file};
use indexmap::IndexMap;
use std::collections::HashSet;

/// Every port ship has handed out: routes (an orphaned workspace's route
/// keeps its port until `ship gc --orphans`), root checkouts' ports and named
/// ports, and each workspace's. A file that can't be read fails: a made-up
/// port could collide.
pub fn used() -> Result<HashSet<u16>> {
    let mut used: HashSet<u16> = proxy::get_routes()?.iter().map(|r| r.port).collect();
    let projects = config::load_config()?.projects;
    for project in projects.values() {
        used.extend(project.port);
        used.extend(project.ports.values());
    }
    for ws in workspace_file::scan(&projects)? {
        if !ws.file.bare {
            used.insert(ws.file.port);
        }
        used.extend(ws.file.ports.values());
    }
    Ok(used)
}

/// The next port in the shared pool that nothing claims and nothing listens
/// on — a dev server left running by a deleted worktree still holds its port.
/// Marks it used.
pub fn allocate(used: &mut HashSet<u16>) -> u16 {
    loop {
        let port = ports::next_free(used, BASE_PORT);
        used.insert(port);
        if !is_listening(port) {
            return port;
        }
    }
}

fn is_listening(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// The next free port in the shared pool.
pub fn next_free() -> Result<u16> {
    Ok(allocate(&mut used()?))
}

/// Fails before anything runs when the project's ports can't work.
pub fn check(pc: &ProjectConfig) -> Result<()> {
    match ports::check(&pc.ports, &pc.env) {
        None => Ok(()),
        Some(PortProblem::InvalidName(name)) => Err(Error::InvalidPortName { name }),
        Some(PortProblem::UnknownName { file, var, name }) => Err(Error::UnknownPort {
            name,
            place: format!("{var} in {file}"),
        }),
    }
}

/// A command with its placeholders filled in.
pub fn substitute(command: &str, port: u16, named: &IndexMap<String, u16>) -> Result<String> {
    ports::substitute(command, port, named).map_err(|name| Error::UnknownPort {
        name,
        place: format!("the command '{command}'"),
    })
}
