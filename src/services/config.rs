use crate::errors::{Error, Result};
use crate::schema::{ProjectConfig, ShipConfig};
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

pub fn home_dir() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| "~".to_string())
}

pub fn config_dir() -> PathBuf {
    Path::new(&home_dir()).join(".config").join("ship")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

/// Raw config text, for reporting on-disk line numbers. Reading the file (not
/// re-serializing) keeps the numbers true after a hand edit.
pub fn read_config_raw() -> Result<Option<String>> {
    read_raw(&config_path())
}

pub fn read_raw(path: &Path) -> Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read_to_string(path)
        .map(Some)
        .map_err(|e| Error::ReadFile {
            path: path.display().to_string(),
            detail: e.to_string(),
        })
}

/// Writes `content` so a reader (or a crash) never sees half a file: a temp
/// file in the same directory, synced, then renamed over `path`. A plain
/// `fs::write` truncates first, and two writers of different lengths left
/// trailing bytes of the longer document.
pub fn write_atomic(path: &Path, content: &str) -> Result<()> {
    let fail = |e: std::io::Error| Error::WriteFile {
        path: path.display().to_string(),
        detail: e.to_string(),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::CreateDirectory {
            path: dir.display().to_string(),
            detail: e.to_string(),
        })?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let written = fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(content.as_bytes())?;
        f.sync_all()
    });
    written
        .and_then(|()| fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
        .map_err(fail)
}

pub fn write_json<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let json = serde_json::to_string_pretty(data).map_err(|e| Error::EncodeConfig {
        detail: e.to_string(),
    })?;
    write_atomic(path, &(json + "\n"))
}

/// Exclusive lock on `<dir>/.lock`, released when dropped (or the process
/// dies, so a crash never strands it). In the config dir it covers
/// `config.json` and handing out workspace ids and ports: a writer holds it
/// from load to save, so concurrent `ship provision`s queue instead of picking
/// the same port. Not reentrant: take it once, in the function that does the
/// load-modify-save.
pub struct Lock {
    _held: fs::File,
}

impl Lock {
    pub fn take(dir: &Path) -> Result<Lock> {
        let path = dir.join(".lock");
        let fail = |e: std::io::Error| Error::WriteFile {
            path: path.display().to_string(),
            detail: e.to_string(),
        };
        fs::create_dir_all(dir).map_err(fail)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(fail)?;
        // SAFETY: the fd is open for the life of `file`.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(fail(std::io::Error::last_os_error()));
        }
        Ok(Lock { _held: file })
    }
}

/// Why `alias` can't name this project's resources: its patterns parse on
/// their own, but only the alias decides whether `{project}` makes a valid
/// database name or domain.
pub fn project_names_problem(alias: &str, project: &ProjectConfig) -> Option<String> {
    project
        .worktree
        .proxy_domain_pattern
        .check(alias)
        .or_else(|| {
            project
                .database
                .as_ref()
                .and_then(|db| db.name_pattern.check(alias))
        })
}

/// Load the ship config. A parse failure means the file predates the current
/// schema, or a pattern holds a placeholder its name can't use (a pre-id
/// `{branch_slug}`): `ConfigOutdated` links MIGRATING.md rather than raw serde
/// noise.
pub fn load_config() -> Result<ShipConfig> {
    let Some(raw) = read_raw(&config_path())? else {
        return Ok(ShipConfig::default());
    };
    let config: ShipConfig = serde_json::from_str(&raw).map_err(|e| Error::ConfigOutdated {
        detail: e.to_string(),
    })?;
    for (alias, project) in &config.projects {
        if let Some(problem) = project_names_problem(alias, project) {
            return Err(Error::ConfigOutdated {
                detail: format!("{alias}: {problem}"),
            });
        }
    }
    Ok(config)
}

pub fn delete_config() -> Result<()> {
    let path = config_path();
    if !path.exists() {
        return Ok(());
    }
    fs::remove_file(&path).map_err(|e| Error::WriteFile {
        path: path.display().to_string(),
        detail: e.to_string(),
    })
}

pub fn save_config(config: &ShipConfig) -> Result<()> {
    write_json(&config_path(), config)
}

pub fn get_project(alias: &str) -> Result<ProjectConfig> {
    load_config()?
        .projects
        .get(alias)
        .cloned()
        .ok_or_else(|| Error::ProjectNotFound {
            alias: alias.to_string(),
        })
}

/// Load, change, save `config.json` under the lock.
pub fn update_config(change: impl FnOnce(&mut ShipConfig)) -> Result<()> {
    let _lock = Lock::take(&config_dir())?;
    let mut config = load_config()?;
    change(&mut config);
    save_config(&config)
}

pub fn add_project(alias: &str, project: ProjectConfig) -> Result<()> {
    update_config(|c| {
        c.projects.insert(alias.to_string(), project);
    })
}
