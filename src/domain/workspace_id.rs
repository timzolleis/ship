use serde::{Deserialize, Serialize};
use std::fmt;

// A workspace's identity: two random words, `swift-otter`. Every name ship
// gives the workspace's resources (database, proxy domain) comes from it, never
// from the branch, so a branch renamed after provisioning (T3 Code names its
// branches after the first message) moves nothing.

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkspaceId(String);

impl WorkspaceId {
    /// `adjective-noun` from a uniform `draw` in `0..u64::MAX`.
    pub fn from_draw(draw: u64) -> WorkspaceId {
        let adjective = ADJECTIVES[(draw % ADJECTIVES.len() as u64) as usize];
        let noun = NOUNS[((draw / ADJECTIVES.len() as u64) % NOUNS.len() as u64) as usize];
        WorkspaceId(format!("{adjective}-{noun}"))
    }

    /// A fresh id that `taken` rejects for none of `attempts` draws, or None.
    pub fn generate(
        mut draw: impl FnMut() -> u64,
        attempts: usize,
        mut taken: impl FnMut(&WorkspaceId) -> bool,
    ) -> Option<WorkspaceId> {
        (0..attempts)
            .map(|_| WorkspaceId::from_draw(draw()))
            .find(|id| !taken(id))
    }

    /// For a migrated workspace: whatever name it had, as long as it is a
    /// valid id (lowercase letters, digits, `-`).
    pub fn parse(raw: &str) -> Option<WorkspaceId> {
        let valid = !raw.is_empty()
            && raw
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        valid.then(|| WorkspaceId(raw.to_string()))
    }

    /// True when `name` contains an adjective-noun pair ship draws, joined
    /// by `-` (a domain label) or `_` (a database name): evidence ship made
    /// it, where matching a pattern only proves shape. `console` or a legacy
    /// branch slug is not.
    pub fn names_drawn(name: &str) -> bool {
        name.split(['.', '_', '-'])
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| ADJECTIVES.contains(&w[0]) && NOUNS.contains(&w[1]))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id where `-` is not allowed: database names. `swift_otter`.
    pub fn safe(&self) -> String {
        self.0.replace('-', "_")
    }
}

impl fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A random u64 without a dependency: std seeds every `RandomState` from the
/// OS, so hashing nothing with a fresh one is a fresh random number.
pub fn random_draw() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

const ADJECTIVES: [&str; 64] = [
    "amber", "ample", "azure", "bold", "brave", "brisk", "calm", "clever", "cosy", "crisp",
    "dapper", "eager", "early", "fancy", "fleet", "fond", "frank", "fresh", "gentle", "glad",
    "golden", "grand", "happy", "hardy", "hazel", "honest", "humble", "jolly", "keen", "kind",
    "lively", "loyal", "lucky", "mellow", "merry", "mighty", "misty", "modest", "nimble", "noble",
    "patient", "plucky", "polite", "proud", "quick", "quiet", "rapid", "ready", "rosy", "rustic",
    "shiny", "silent", "silver", "sleek", "smart", "snowy", "steady", "sunny", "swift", "tidy",
    "vivid", "warm", "wise", "zesty",
];

const NOUNS: [&str; 64] = [
    "badger", "beaver", "bison", "condor", "crane", "cricket", "dolphin", "eagle", "falcon",
    "ferret", "finch", "fox", "gecko", "gibbon", "goose", "hare", "hawk", "heron", "ibis",
    "jackal", "jaguar", "koala", "lark", "lemur", "lion", "lizard", "llama", "lynx", "magpie",
    "marmot", "marten", "mole", "moose", "newt", "ocelot", "orca", "osprey", "otter", "owl",
    "panda", "parrot", "pelican", "penguin", "puffin", "quail", "rabbit", "raven", "robin",
    "salmon", "seal", "shrike", "sparrow", "stork", "swan", "tapir", "tiger", "toucan", "trout",
    "turtle", "walrus", "weasel", "whale", "wombat", "wren",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_names_are_told_from_hand_made_ones() {
        let id = WorkspaceId::from_draw(7);
        assert!(WorkspaceId::names_drawn(&format!("{id}.znb.localhost")));
        assert!(WorkspaceId::names_drawn(&format!("znb_{}", id.safe())));
        assert!(!WorkspaceId::names_drawn("console.znb.localhost"));
        assert!(!WorkspaceId::names_drawn(
            "feat-web-models.statistics.localhost"
        ));
    }

    #[test]
    fn draws_two_words_joined_by_a_dash() {
        assert_eq!(WorkspaceId::from_draw(0).as_str(), "amber-badger");
        assert_eq!(WorkspaceId::from_draw(64 * 37 + 58).as_str(), "swift-otter");
    }

    #[test]
    fn safe_form_fits_a_database_name() {
        assert_eq!(WorkspaceId::from_draw(64 * 37 + 58).safe(), "swift_otter");
    }

    #[test]
    fn generate_skips_taken_ids() {
        let mut draws = [0u64, 0, 1].into_iter();
        let first = WorkspaceId::from_draw(0);
        let id = WorkspaceId::generate(|| draws.next().unwrap(), 3, |id| *id == first);
        assert_eq!(id, Some(WorkspaceId::from_draw(1)));
    }

    #[test]
    fn generate_gives_up_after_its_attempts() {
        assert_eq!(WorkspaceId::generate(|| 0, 5, |_| true), None);
    }

    #[test]
    fn every_word_is_lowercase_ascii() {
        for word in ADJECTIVES.iter().chain(NOUNS.iter()) {
            assert!(word.chars().all(|c| c.is_ascii_lowercase()), "{word}");
        }
        let mut all: Vec<_> = ADJECTIVES.iter().chain(NOUNS.iter()).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), ADJECTIVES.len() + NOUNS.len(), "no duplicates");
    }

    #[test]
    fn parse_takes_legacy_names_and_rejects_the_rest() {
        assert!(WorkspaceId::parse("feat-web-models").is_some());
        assert!(WorkspaceId::parse("Feat").is_none());
        assert!(WorkspaceId::parse("a/b").is_none());
        assert!(WorkspaceId::parse("").is_none());
    }
}
