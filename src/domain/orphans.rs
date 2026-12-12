// Which databases and routes belong to a project but to no workspace: what a
// worktree deleted behind ship's back left behind.
//
// The inverse of provisioning: `workspace::provision` turns an id into a db
// name, this turns a server's db list back into the ones nothing claims.
// A name can only ever prove shape, so callers must confirm before dropping.

/// Postgres' own databases. Never candidates, whatever the pattern says.
const SYSTEM_DBS: [&str; 3] = ["postgres", "template0", "template1"];

pub struct OrphanQuery<'a> {
    /// The names the project's pattern gives drawn ids (`DbNamePattern::matcher`).
    pub db_names: &'a regex::Regex,
    /// The project's template database, cloned from on every create.
    pub source: &'a str,
    /// Every live workspace's `db_name`, across all projects — two projects
    /// can share one server, and a neighbour's database is not an orphan.
    pub claimed: &'a [String],
}

/// Names in `listed` that match the pattern and nothing claims.
/// Order follows `listed`, so output tracks the server's own ordering.
pub fn find_databases(q: OrphanQuery, listed: &[String]) -> Vec<String> {
    listed
        .iter()
        .filter(|db| {
            !SYSTEM_DBS.contains(&db.as_str())
                && *db != q.source
                && !q.claimed.contains(db)
                && q.db_names.is_match(db)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::name_pattern::DbNamePattern;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn znb_dbs() -> regex::Regex {
        DbNamePattern::parse("{project}_{id_safe}")
            .unwrap()
            .matcher("znb")
    }

    fn query<'a>(claimed: &'a [String], db_names: &'a regex::Regex) -> OrphanQuery<'a> {
        OrphanQuery {
            db_names,
            source: "znb_dev",
            claimed,
        }
    }

    #[test]
    fn finds_unclaimed_matches() {
        let claimed = names(&["znb_swift_otter"]);
        let listed = names(&["znb_swift_otter", "znb_bold_badger", "znb_calm_crane"]);
        assert_eq!(
            find_databases(query(&claimed, &znb_dbs()), &listed),
            names(&["znb_bold_badger", "znb_calm_crane"])
        );
    }

    #[test]
    fn keeps_source_and_system_dbs() {
        let listed = names(&[
            "postgres",
            "template0",
            "template1",
            "znb_dev",
            "znb_bold_badger",
        ]);
        assert_eq!(
            find_databases(query(&[], &znb_dbs()), &listed),
            names(&["znb_bold_badger"])
        );
    }

    #[test]
    fn ignores_other_projects() {
        let listed = names(&["acme_bold_badger", "znb_bold_badger", "znb_hand_made"]);
        assert_eq!(
            find_databases(query(&[], &znb_dbs()), &listed),
            names(&["znb_bold_badger"])
        );
    }

    /// A neighbouring project's workspace shares the server. Its database is
    /// registered, so it must survive even if the patterns overlap.
    #[test]
    fn respects_claims_from_other_projects() {
        let claimed = names(&["znb_swift_otter"]);
        let listed = names(&["znb_swift_otter", "znb_bold_badger"]);
        assert_eq!(
            find_databases(query(&claimed, &znb_dbs()), &listed),
            names(&["znb_bold_badger"])
        );
    }
}

/// Routes whose domain matches a project's pattern and no live workspace
/// serves. `claimed` holds every live workspace's domain, across projects.
pub fn find_routes<'a>(
    domains: &regex::Regex,
    claimed: &[String],
    routes: &'a [crate::domain::caddyfile::Route],
) -> Vec<&'a crate::domain::caddyfile::Route> {
    routes
        .iter()
        .filter(|r| !claimed.iter().any(|c| r.serves(c)) && domains.is_match(&r.domain))
        .collect()
}

#[cfg(test)]
mod route_tests {
    use super::*;
    use crate::domain::caddyfile::Route;
    use crate::domain::name_pattern::DomainPattern;

    fn route(domain: &str) -> Route {
        Route {
            domain: domain.into(),
            port: 5174,
        }
    }

    #[test]
    fn an_unserved_workspace_route_is_an_orphan_and_the_root_is_not() {
        let routes = [
            route("znb.localhost"),
            route("swift-otter.znb.localhost"),
            route("bold-badger.znb.localhost"),
            route("bold-badger.acme.localhost"),
        ];
        let claimed = vec!["swift-otter.znb.localhost".to_string()];
        let domains = DomainPattern::parse("{id}.znb.localhost")
            .unwrap()
            .matcher("znb");
        let found: Vec<&str> = find_routes(&domains, &claimed, &routes)
            .into_iter()
            .map(|r| r.domain.as_str())
            .collect();
        assert_eq!(found, ["bold-badger.znb.localhost"]);
    }
}
