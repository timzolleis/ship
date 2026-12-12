use crate::domain::workspace_id::WorkspaceId;
use crate::schema::{DatabaseConfig, WorktreeConfig};

// Single source of truth for slugging + pattern resolution.
//   branch_slug:  "/" → "-"            (worktree directories only)
//   id:           the workspace id     (proxy domain)
//   id_safe:      id with "-" → "_"    (database name)
//   resolve_pattern: replace every `{key}` occurrence with the var's value.
//
// Resource names come from the id, never the branch: a branch renamed after
// provisioning must not move the database or the route.

/// The names of a workspace's resources.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceNames {
    /// Absent when the project has no database.
    pub db_name: Option<String>,
    pub proxy_domain: String,
}

fn to_branch_slug(branch: &str) -> String {
    branch.replace('/', "-")
}

/// Replace every `{key}` occurrence with its value. Unknown placeholders are
/// left untouched.
pub fn resolve_pattern(pattern: &str, vars: &[(&str, &str)]) -> String {
    let mut result = pattern.to_string();
    for (key, value) in vars {
        result = result.replace(&format!("{{{key}}}"), value);
    }
    result
}

/// True when `candidate` could have been produced by `pattern`.
///
/// The reverse of `resolve_pattern`: `{id}` / `{id_safe}` become exactly the
/// word pairs ship draws, literals are escaped. So a hand-added route like
/// `console.znb.localhost` never matches `{id}.znb.localhost`. It still proves
/// only that ship could have made the name, never which workspace did.
/// Resolve `{project}` before calling; an unknown placeholder never matches.
pub fn pattern_matches(pattern: &str, candidate: &str) -> bool {
    let mut re = String::from("^");
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|i| open + i) else {
            break;
        };
        re.push_str(&regex::escape(&rest[..open]));
        match &rest[open + 1..close] {
            "id" => re.push_str(&WorkspaceId::regex("-")),
            "id_safe" => re.push_str(&WorkspaceId::regex("_")),
            _ => return false,
        }
        rest = &rest[close + 1..];
    }
    re.push_str(&regex::escape(rest));
    re.push('$');
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(candidate))
}

/// Why `pattern` can't name a workspace's database or domain, if it can't:
/// it may only use what `resource_names` fills in, and must hold the id, or
/// every workspace gets the same name. A pre-id `{branch_slug}` would otherwise
/// land in the domain literally.
pub fn name_pattern_problem(pattern: &str) -> Option<String> {
    let placeholders: Vec<&str> = pattern
        .split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
        .collect();
    if let Some(bad) = placeholders
        .iter()
        .find(|p| !matches!(**p, "id" | "id_safe" | "project"))
    {
        return Some(format!(
            "'{pattern}' uses {{{bad}}}; names use {{id}} / {{id_safe}}"
        ));
    }
    if !placeholders.iter().any(|p| matches!(*p, "id" | "id_safe")) {
        return Some(format!("'{pattern}' has no {{id}} / {{id_safe}}"));
    }
    None
}

/// The database name and proxy domain for workspace `id`.
pub fn resource_names(
    wt: &WorktreeConfig,
    database: Option<&DatabaseConfig>,
    project: &str,
    id: &WorkspaceId,
) -> ResourceNames {
    let id_safe = id.safe();
    let vars: &[(&str, &str)] = &[
        ("id", id.as_str()),
        ("id_safe", &id_safe),
        ("project", project),
    ];
    ResourceNames {
        db_name: database.map(|db| resolve_pattern(&db.name_pattern, vars)),
        proxy_domain: resolve_pattern(&wt.proxy_domain_pattern, vars).to_ascii_lowercase(),
    }
}

/// Where `ship create` puts a branch's worktree, relative to the project's
/// repo path. The directory is the one name that follows the branch: it is only
/// a location, and nothing derives from it.
pub fn worktree_dir_relative(wt: &WorktreeConfig, project: &str, branch: &str) -> String {
    let branch_slug = to_branch_slug(branch);
    resolve_pattern(
        &wt.dir_pattern,
        &[("branch_slug", &branch_slug), ("project", project)],
    )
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
        to_branch_slug(branch)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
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
            dir_pattern: "../app-{branch_slug}/".to_string(),
            proxy_domain_pattern: "{id}.app.localhost".to_string(),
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
    fn the_worktree_dir_follows_the_branch() {
        assert_eq!(
            worktree_dir_relative(&worktree(), "app", "EP-743/x"),
            "../app-EP-743-x/"
        );
    }

    #[test]
    fn names_with_a_database_resolve_its_pattern() {
        let db = DatabaseConfig {
            runtime: ExecutionRuntime::Local,
            user: "postgres".to_string(),
            source: "app".to_string(),
            host: "localhost".to_string(),
            port: 5432,
            name_pattern: "{project}_{id_safe}".to_string(),
        };
        let names = resource_names(&worktree(), Some(&db), "app", &id());
        assert_eq!(names.db_name.as_deref(), Some("app_swift_otter"));
    }

    #[test]
    fn matches_only_its_own_shape() {
        let p = "znb_{id_safe}";
        assert!(pattern_matches(p, "znb_swift_otter"));
        assert!(
            !pattern_matches(p, "znb_tim_feature"),
            "a branch-made name is not a drawn id"
        );
        assert!(!pattern_matches(p, "acme_swift_otter"));
        assert!(!pattern_matches(p, "znb_swift-otter"), "safe form uses _");
        assert!(
            !pattern_matches(p, "xznb_swift_otter"),
            "anchored at the start"
        );
        assert!(
            !pattern_matches(p, "znb_swift_otters"),
            "anchored at the end"
        );
    }

    #[test]
    fn a_domain_id_is_one_label() {
        let p = "{id}.znb.localhost";
        assert!(pattern_matches(p, "swift-otter.znb.localhost"));
        assert!(
            !pattern_matches(p, "console.znb.localhost"),
            "hand-added route"
        );
        assert!(!pattern_matches(p, "a.swift-otter.znb.localhost"));
        assert!(!pattern_matches(p, "znb.localhost"));
    }

    #[test]
    fn a_name_pattern_needs_the_id_and_nothing_else() {
        assert_eq!(name_pattern_problem("{id}.{project}.localhost"), None);
        assert_eq!(name_pattern_problem("{project}_{id_safe}"), None);
        assert!(name_pattern_problem("{branch_slug}.app.localhost").is_some());
        assert!(name_pattern_problem("app.localhost").is_some());
    }

    #[test]
    fn rejects_unknown_placeholders() {
        assert!(!pattern_matches("znb_{nope}", "znb_anything"));
    }

    #[test]
    fn escapes_pattern_literals() {
        assert!(!pattern_matches("zn.b_{id_safe}", "znxb_swift_otter"));
    }
}
