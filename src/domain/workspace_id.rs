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

    /// A regex matching exactly the ids ship draws, words joined by `sep`
    /// (`-` in a domain, `_` in a database name). Unanchored, for embedding
    /// in a name pattern.
    pub fn regex(sep: &str) -> String {
        format!(
            "(?:{})(?:{})(?:{})",
            ADJECTIVES.join("|"),
            regex::escape(sep),
            NOUNS.join("|")
        )
    }

    /// The longest id ship can draw: what a name pattern is checked with.
    pub fn longest() -> WorkspaceId {
        let longest = |words: &[&'static str]| *words.iter().max_by_key(|w| w.len()).unwrap();
        WorkspaceId(format!("{}-{}", longest(&ADJECTIVES), longest(&NOUNS)))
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
}
