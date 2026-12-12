use crate::schema::Workspace;

/// The workspace a query names: an exact branch or id, then a branch ending
/// in `/{q}`, then a branch containing `q`. The workspace you are in comes
/// from its own file instead (`workspace_file::current`).
pub fn find_workspace<'a>(workspaces: &'a [Workspace], q: &str) -> Option<&'a Workspace> {
    let branch = |w: &&Workspace| w.branch.clone().unwrap_or_default();
    workspaces
        .iter()
        .find(|w| branch(w) == q || w.file.id.as_str() == q)
        .or_else(|| {
            workspaces
                .iter()
                .find(|w| branch(w).ends_with(&format!("/{q}")))
        })
        .or_else(|| workspaces.iter().find(|w| branch(w).contains(q)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::workspace_id::WorkspaceId;
    use crate::schema::WorkspaceFile;

    fn ws(branch: Option<&str>, draw: u64) -> Workspace {
        Workspace {
            project: "ep".into(),
            branch: branch.map(str::to_string),
            path: format!("/w/{draw}"),
            file: WorkspaceFile {
                id: WorkspaceId::from_draw(draw),
                port: 5174,
                ports: Default::default(),
                db_name: None,
                proxy_domain: String::new(),
                created: String::new(),
                bare: false,
            },
        }
    }

    #[test]
    fn exact_beats_suffix_beats_substring_and_ids_find_detached_heads() {
        let all = [ws(Some("tim/ep-241"), 1), ws(Some("ep-24"), 2), ws(None, 3)];
        assert_eq!(find_workspace(&all, "ep-24").unwrap().path, "/w/2");
        assert_eq!(find_workspace(&all, "ep-241").unwrap().path, "/w/1");
        assert_eq!(find_workspace(&all, "24").unwrap().path, "/w/1");
        let detached = WorkspaceId::from_draw(3);
        assert_eq!(
            find_workspace(&all, detached.as_str()).unwrap().path,
            "/w/3"
        );
        assert!(find_workspace(&all, "nope").is_none());
    }
}
