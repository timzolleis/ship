use crate::domain::workspace_id::WorkspaceId;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::marker::PhantomData;

// The patterns in a project's config that name things: a workspace's proxy
// domain, its database, its worktree directory. Each is parsed once into
// literal and placeholder parts, so a pattern in memory only holds placeholders
// its kind fills in, holds the one that makes names unique, and has literals a
// name of its kind may contain. Resolving and matching walk the parts; nothing
// scans strings for `{` again.
//
// What a pattern alone can't know is the project alias `{project}` becomes;
// `Pattern::check` resolves it with the longest id and checks the whole name.

/// One kind of name: its placeholders and what a finished name must satisfy.
pub trait NameKind: Copy + PartialEq + fmt::Debug {
    fn parse(placeholder: &str) -> Option<Self>;
    fn as_str(self) -> &'static str;
    /// The placeholder that keeps two workspaces' names apart.
    const DISTINCT: Self;
    /// Characters allowed outside placeholders.
    fn literal_ok(c: char) -> bool;
    /// Why `name`, fully resolved, is not a valid name of this kind.
    fn name_problem(name: &str) -> Option<String>;
}

#[derive(Debug, Clone, PartialEq)]
enum Part<K> {
    Literal(String),
    Placeholder(K),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String", bound = "")]
pub struct Pattern<K: NameKind> {
    parts: Vec<Part<K>>,
    _kind: PhantomData<K>,
}

pub type DomainPattern = Pattern<DomainVar>;
pub type DbNamePattern = Pattern<DbNameVar>;
pub type DirPattern = Pattern<DirVar>;

impl<K: NameKind> Pattern<K> {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut rest = raw;
        while let Some(open) = rest.find('{') {
            let close = rest[open..]
                .find('}')
                .map(|i| open + i)
                .ok_or_else(|| format!("'{raw}' has an unclosed {{"))?;
            if open > 0 {
                parts.push(Part::Literal(rest[..open].to_string()));
            }
            let name = &rest[open + 1..close];
            let placeholder = K::parse(name)
                .ok_or_else(|| format!("'{raw}' uses {{{name}}}; allowed: {}", Self::allowed()))?;
            parts.push(Part::Placeholder(placeholder));
            rest = &rest[close + 1..];
        }
        if !rest.is_empty() {
            parts.push(Part::Literal(rest.to_string()));
        }
        let literals = parts.iter().filter_map(|p| match p {
            Part::Literal(s) => Some(s),
            Part::Placeholder(_) => None,
        });
        if let Some(c) = literals
            .flat_map(|s| s.chars())
            .find(|c| !K::literal_ok(*c))
        {
            return Err(format!("'{raw}' may not contain '{c}'"));
        }
        if !parts.contains(&Part::Placeholder(K::DISTINCT)) {
            return Err(format!(
                "'{raw}' needs {{{}}}, or every workspace gets the same name",
                K::DISTINCT.as_str()
            ));
        }
        Ok(Pattern {
            parts,
            _kind: PhantomData,
        })
    }

    fn allowed() -> String {
        // Every kind has `project` plus its DISTINCT placeholder.
        format!("{{{}}}, {{project}}", K::DISTINCT.as_str())
    }

    /// The name, each placeholder replaced by `value`.
    fn render(&self, value: impl Fn(K) -> String) -> String {
        self.parts
            .iter()
            .map(|p| match p {
                Part::Literal(s) => s.clone(),
                Part::Placeholder(k) => value(*k),
            })
            .collect()
    }

    /// A regex for the names this pattern makes: literals escaped, each
    /// placeholder replaced by the fragment `value` gives it.
    fn regex(&self, value: impl Fn(K) -> String) -> regex::Regex {
        let body: String = self
            .parts
            .iter()
            .map(|p| match p {
                Part::Literal(s) => regex::escape(s),
                Part::Placeholder(k) => value(*k),
            })
            .collect();
        regex::Regex::new(&format!("^{body}$")).expect("escaped literals and fixed words")
    }
}

// -- Proxy domain: `{id}.{project}.localhost` --------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DomainVar {
    Id,
    Project,
}

impl NameKind for DomainVar {
    fn parse(placeholder: &str) -> Option<Self> {
        match placeholder {
            "id" => Some(DomainVar::Id),
            "project" => Some(DomainVar::Project),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            DomainVar::Id => "id",
            DomainVar::Project => "project",
        }
    }
    const DISTINCT: Self = DomainVar::Id;
    fn literal_ok(c: char) -> bool {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.'
    }
    /// RFC 1035 limits; lowercase only, so a name is spelled one way.
    fn name_problem(name: &str) -> Option<String> {
        if let Some(c) = name.chars().find(|c| !Self::literal_ok(*c)) {
            return Some(format!("domain '{name}' may not contain '{c}'"));
        }
        if name.len() > 253 {
            return Some(format!("domain '{name}' is longer than 253"));
        }
        name.split('.')
            .find(|l| l.is_empty() || l.len() > 63 || l.starts_with('-') || l.ends_with('-'))
            .map(|l| format!("domain '{name}' has an invalid label '{l}'"))
    }
}

impl DomainPattern {
    pub fn resolve(&self, project: &str, id: &WorkspaceId) -> String {
        self.render(|v| match v {
            DomainVar::Id => id.to_string(),
            DomainVar::Project => project.to_string(),
        })
    }

    /// Exactly the domains this pattern gives some drawn id in `project`. A
    /// match proves ship could have made the name, not which workspace did.
    pub fn matcher(&self, project: &str) -> regex::Regex {
        self.regex(|v| match v {
            DomainVar::Id => WorkspaceId::regex("-"),
            DomainVar::Project => regex::escape(project),
        })
    }

    /// Why this pattern can't name `project`'s workspaces, checked against
    /// the longest id.
    pub fn check(&self, project: &str) -> Option<String> {
        DomainVar::name_problem(&self.resolve(project, &WorkspaceId::longest()))
    }
}

// -- Database name: `{project}_{id_safe}` ------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DbNameVar {
    IdSafe,
    Project,
}

impl NameKind for DbNameVar {
    fn parse(placeholder: &str) -> Option<Self> {
        match placeholder {
            "id_safe" => Some(DbNameVar::IdSafe),
            "project" => Some(DbNameVar::Project),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            DbNameVar::IdSafe => "id_safe",
            DbNameVar::Project => "project",
        }
    }
    const DISTINCT: Self = DbNameVar::IdSafe;
    fn literal_ok(c: char) -> bool {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
    }
    /// An unquoted Postgres identifier, so `psql` and ORMs take it as is.
    /// Postgres cuts names at 63 bytes without an error, which would give two
    /// long ids the same database.
    fn name_problem(name: &str) -> Option<String> {
        if let Some(c) = name.chars().find(|c| !Self::literal_ok(*c)) {
            return Some(format!("database '{name}' may not contain '{c}'"));
        }
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            return Some(format!("database '{name}' may not start with a digit"));
        }
        (name.len() > 63).then(|| format!("database '{name}' is longer than 63"))
    }
}

impl DbNamePattern {
    pub fn resolve(&self, project: &str, id: &WorkspaceId) -> String {
        self.render(|v| match v {
            DbNameVar::IdSafe => id.safe(),
            DbNameVar::Project => project.to_string(),
        })
    }

    /// Exactly the database names this pattern gives some drawn id in `project`.
    pub fn matcher(&self, project: &str) -> regex::Regex {
        self.regex(|v| match v {
            DbNameVar::IdSafe => WorkspaceId::regex("_"),
            DbNameVar::Project => regex::escape(project),
        })
    }

    pub fn check(&self, project: &str) -> Option<String> {
        DbNameVar::name_problem(&self.resolve(project, &WorkspaceId::longest()))
    }
}

// -- Worktree directory: `../{project}-{branch_slug}/` -----------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DirVar {
    BranchSlug,
    Project,
}

impl NameKind for DirVar {
    fn parse(placeholder: &str) -> Option<Self> {
        match placeholder {
            "branch_slug" => Some(DirVar::BranchSlug),
            "project" => Some(DirVar::Project),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            DirVar::BranchSlug => "branch_slug",
            DirVar::Project => "project",
        }
    }
    const DISTINCT: Self = DirVar::BranchSlug;
    /// A path: anything but the braces that mark placeholders.
    fn literal_ok(c: char) -> bool {
        c != '{' && c != '}'
    }
    fn name_problem(_: &str) -> Option<String> {
        None
    }
}

impl DirPattern {
    /// The directory is the one name that follows the branch: it is only a
    /// location, and nothing derives from it.
    pub fn resolve(&self, project: &str, branch: &str) -> String {
        self.render(|v| match v {
            DirVar::BranchSlug => branch_slug(branch),
            DirVar::Project => project.to_string(),
        })
    }

    /// What every worktree path starts with: the pattern up to the branch.
    pub fn head(&self, project: &str) -> String {
        self.parts
            .iter()
            .take_while(|p| **p != Part::Placeholder(DirVar::BranchSlug))
            .map(|p| match p {
                Part::Literal(s) => s.clone(),
                Part::Placeholder(_) => project.to_string(),
            })
            .collect()
    }
}

/// `/` → `-`, so a branch is one path segment.
pub fn branch_slug(branch: &str) -> String {
    branch.replace('/', "-")
}

impl<K: NameKind> TryFrom<String> for Pattern<K> {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, String> {
        Pattern::parse(&raw)
    }
}

impl<K: NameKind> From<Pattern<K>> for String {
    fn from(p: Pattern<K>) -> String {
        p.to_string()
    }
}

impl<K: NameKind> fmt::Display for Pattern<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(|k| format!("{{{}}}", k.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn otter() -> WorkspaceId {
        WorkspaceId::from_draw(64 * 37 + 58)
    }

    #[test]
    fn a_pattern_round_trips_through_its_string() {
        for raw in ["{id}.{project}.localhost", "x-{id}.app.localhost"] {
            assert_eq!(DomainPattern::parse(raw).unwrap().to_string(), raw);
        }
        let json = serde_json::to_string(&DbNamePattern::parse("{project}_{id_safe}").unwrap());
        assert_eq!(json.unwrap(), r#""{project}_{id_safe}""#);
    }

    #[test]
    fn a_pattern_holds_only_its_own_placeholders() {
        assert!(DomainPattern::parse("{branch_slug}.app.localhost").is_err());
        assert!(DomainPattern::parse("{id_safe}.app.localhost").is_err());
        assert!(
            DbNamePattern::parse("app_{id}").is_err(),
            "- breaks a db name"
        );
        assert!(DirPattern::parse("../app-{id}/").is_err());
        assert!(DomainPattern::parse("{id.app.localhost").is_err());
    }

    #[test]
    fn a_pattern_needs_what_keeps_workspaces_apart() {
        assert!(DomainPattern::parse("{project}.localhost").is_err());
        assert!(DbNamePattern::parse("app").is_err());
        assert!(DirPattern::parse("../app/").is_err());
    }

    #[test]
    fn literals_must_fit_the_kind() {
        assert!(
            DomainPattern::parse("{id}.App.localhost").is_err(),
            "lowercase"
        );
        assert!(DomainPattern::parse("{id}_app.localhost").is_err());
        assert!(DbNamePattern::parse("app-{id_safe}").is_err());
        assert!(DirPattern::parse("../My App-{branch_slug}/").is_ok());
    }

    #[test]
    fn resolves_from_the_id_and_the_branch() {
        let domain = DomainPattern::parse("{id}.{project}.localhost").unwrap();
        assert_eq!(domain.resolve("ep", &otter()), "swift-otter.ep.localhost");
        let db = DbNamePattern::parse("{project}_{id_safe}").unwrap();
        assert_eq!(db.resolve("ep", &otter()), "ep_swift_otter");
        let dir = DirPattern::parse("../{project}-{branch_slug}/").unwrap();
        assert_eq!(dir.resolve("ep", "EP-743/x"), "../ep-EP-743-x/");
        assert_eq!(dir.head("ep"), "../ep-");
    }

    #[test]
    fn check_catches_what_the_alias_breaks() {
        let db = DbNamePattern::parse("{project}_{id_safe}").unwrap();
        assert_eq!(db.check("ep"), None);
        assert!(db.check("my-app").is_some(), "- in the alias");
        assert!(db.check(&"a".repeat(50)).is_some(), "Postgres would cut it");
        assert!(db.check("1app").is_some());
        let domain = DomainPattern::parse("{id}.{project}.localhost").unwrap();
        assert_eq!(domain.check("my-app"), None);
        assert!(domain.check("My App").is_some());
    }

    #[test]
    fn matches_exactly_the_names_of_drawn_ids() {
        let domain = DomainPattern::parse("{id}.{project}.localhost")
            .unwrap()
            .matcher("znb");
        assert!(domain.is_match("swift-otter.znb.localhost"));
        assert!(
            !domain.is_match("console.znb.localhost"),
            "hand-added route"
        );
        assert!(!domain.is_match("a.swift-otter.znb.localhost"));
        assert!(
            !domain.is_match("swift-otterXznbXlocalhost"),
            ". is literal"
        );
        let db = DbNamePattern::parse("{project}_{id_safe}")
            .unwrap()
            .matcher("znb");
        assert!(db.is_match("znb_swift_otter"));
        assert!(!db.is_match("znb_tim_feature"), "branch-made name");
        assert!(!db.is_match("acme_swift_otter"));
        assert!(!db.is_match("znb_swift_otters"));
    }
}
