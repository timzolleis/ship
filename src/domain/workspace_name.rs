use crate::domain::name_pattern::branch_slug;
use crate::domain::workspace_id::WorkspaceId;
use crate::schema::{DatabaseConfig, WorktreeConfig};

// Resource names come from the id, never the branch: a branch renamed after
// provisioning must not move the database or the route. The patterns
// themselves live in `name_pattern`.

/// The names of a workspace's resources.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceNames {
    /// Absent when the project has no database.
    pub db_name: Option<String>,
    pub proxy_domain: String,
}

/// The database name and proxy domain for workspace `id`.
pub fn resource_names(
    wt: &WorktreeConfig,
    database: Option<&DatabaseConfig>,
    project: &str,
    id: &WorkspaceId,
) -> ResourceNames {
    ResourceNames {
        db_name: database.map(|db| db.name_pattern.resolve(project, id)),
        proxy_domain: wt.proxy_domain_pattern.resolve(project, id),
    }
}

/// Where a branch's worktree goes when the global `worktreeRoot` is set:
/// `<root>/<repo>/<branch_slug>`, `repo` being the main checkout's directory name.
pub fn worktree_in_root(root: &str, repo_path: &str, branch: &str) -> String {
    let repo = repo_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    format!(
        "{}/{repo}/{}",
        root.trim_end_matches('/'),
        branch_slug(branch)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::name_pattern::{DbNamePattern, DirPattern, DomainPattern};
    use crate::schema::ExecutionRuntime;

    #[test]
    fn root_puts_worktrees_under_repo_name() {
        assert_eq!(
            worktree_in_root("/h/wt/", "/code/prostats", "feat/x"),
            "/h/wt/prostats/feat-x"
        );
    }

    fn worktree() -> WorktreeConfig {
        WorktreeConfig {
            dir_pattern: DirPattern::parse("../app-{branch_slug}/").unwrap(),
            proxy_domain_pattern: DomainPattern::parse("{id}.app.localhost").unwrap(),
        }
    }

    fn id() -> WorkspaceId {
        WorkspaceId::from_draw(64 * 37 + 58)
    }

    #[test]
    fn names_without_a_database_have_no_db_name() {
        let names = resource_names(&worktree(), None, "app", &id());
        assert_eq!(names.db_name, None);
        assert_eq!(names.proxy_domain, "swift-otter.app.localhost");
    }

    #[test]
    fn names_with_a_database_resolve_its_pattern() {
        let db = DatabaseConfig {
            runtime: ExecutionRuntime::Local,
            user: "postgres".to_string(),
            source: "app".to_string(),
            host: "localhost".to_string(),
            port: 5432,
            name_pattern: DbNamePattern::parse("{project}_{id_safe}").unwrap(),
        };
        let names = resource_names(&worktree(), Some(&db), "app", &id());
        assert_eq!(names.db_name.as_deref(), Some("app_swift_otter"));
    }
}
