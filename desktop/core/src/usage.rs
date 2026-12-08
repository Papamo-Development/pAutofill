//! Which authenticator entry was last used where, so the picker can put it first.
//!
//! A context is an app identifier in the desktop app (a macOS bundle id such as
//! `net.tunnelblick.tunnelblick`, a Windows executable name, a Linux app id or window class) and
//! a page origin in the extension, which keeps the same JSON shape:
//! `{"<context>": {"<entry id>": <ms since epoch>}}`. It holds no secrets and is not synced.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
};

use serde::{Deserialize, Serialize};

use crate::totp::Entry;

/// At most this many contexts are remembered.
pub const MAX_CONTEXTS: usize = 200;
/// At most this many entries are remembered per context.
pub const MAX_IDS_PER_CONTEXT: usize = 20;

/// Last use per context and entry id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Usage(pub BTreeMap<String, BTreeMap<String, u64>>);

/// Keeps the `limit` most recent keys of `map` by the value `last` gives them.
fn keep_newest<V>(map: &mut BTreeMap<String, V>, limit: usize, last: impl Fn(&V) -> u64) {
    if map.len() <= limit {
        return;
    }
    let mut by_age: Vec<(u64, String)> = map.iter().map(|(k, v)| (last(v), k.clone())).collect();
    // Oldest first; ties drop the larger key so the result does not depend on hash order.
    by_age.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (_, key) in by_age.into_iter().take(map.len() - limit) {
        map.remove(&key);
    }
}

impl Usage {
    /// Notes that entry `id` was used in `context` at `now_ms`, then drops the oldest ids of the
    /// context beyond [`MAX_IDS_PER_CONTEXT`] and the least recently used contexts beyond
    /// [`MAX_CONTEXTS`].
    pub fn record(&mut self, context: &str, id: &str, now_ms: u64) {
        let ids = self.0.entry(context.to_owned()).or_default();
        ids.insert(id.to_owned(), now_ms);
        keep_newest(ids, MAX_IDS_PER_CONTEXT, |t| *t);
        keep_newest(&mut self.0, MAX_CONTEXTS, |ids| {
            ids.values().copied().max().unwrap_or(0)
        });
    }

    /// Forgets ids that are no longer entries, and contexts left empty.
    pub fn forget_missing<S: AsRef<str>>(&mut self, live_ids: &[S]) {
        let live: HashSet<&str> = live_ids.iter().map(AsRef::as_ref).collect();
        for ids in self.0.values_mut() {
            ids.retain(|id, _| live.contains(id.as_str()));
        }
        self.0.retain(|_, ids| !ids.is_empty());
    }

    /// The last use of `id` in `context`.
    pub fn last_in(&self, context: &str, id: &str) -> Option<u64> {
        self.0.get(context)?.get(id).copied()
    }

    /// The last use of `id` in any context.
    pub fn last_anywhere(&self, id: &str) -> Option<u64> {
        self.0.values().filter_map(|ids| ids.get(id).copied()).max()
    }

    /// Orders entries for `context`: those used here, most recent first; then those linked to
    /// it (`linked` holds their ids); then the rest by most recent use anywhere; then by name,
    /// ignoring case. Equal entries keep their order.
    pub fn order<'a>(
        &self,
        context: &str,
        entries: &'a [Entry],
        linked: &HashSet<String>,
    ) -> Vec<&'a Entry> {
        let mut sorted: Vec<&Entry> = entries.iter().collect();
        // The same comparison as the extension's `orderEntries`: last use here, then linked,
        // then last use anywhere, then name.
        sorted.sort_by_cached_key(|e| {
            (
                Reverse(self.last_in(context, &e.id).unwrap_or(0)),
                !linked.contains(&e.id),
                Reverse(self.last_anywhere(&e.id).unwrap_or(0)),
                e.name.to_lowercase(),
            )
        });
        sorted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::totp::Algorithm;
    use zeroize::Zeroizing;

    fn entry(id: &str, name: &str) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            digits: 6,
            period: 30,
            algorithm: Algorithm::Sha1,
            secret: Zeroizing::new(vec![0; 10]),
            sites: Vec::new(),
        }
    }

    fn ids(list: &[&Entry]) -> Vec<String> {
        list.iter().map(|e| e.id.clone()).collect()
    }

    #[test]
    fn orders_by_context_then_links_then_any_use_then_name() {
        let entries = [
            entry("a", "zeta"),
            entry("b", "Alpha"),
            entry("c", "beta"),
            entry("d", "Gamma"),
            entry("e", "delta"),
            entry("f", "alpha"),
        ];
        let mut usage = Usage::default();
        usage.record("vpn", "d", 100);
        usage.record("vpn", "c", 200);
        usage.record("mail", "a", 300);
        usage.record("mail", "d", 999);
        let linked: HashSet<String> = ["e".to_owned()].into();
        // c and d were used in vpn (c later); e is linked; a was used elsewhere; then names,
        // with "Alpha" before "alpha" because the sort is stable.
        assert_eq!(
            ids(&usage.order("vpn", &entries, &linked)),
            ["c", "d", "e", "a", "b", "f"]
        );
        // In a new context: linked first, then last use anywhere (d at 999, a at 300, c at 200).
        assert_eq!(
            ids(&usage.order("new", &entries, &linked)),
            ["e", "d", "a", "c", "b", "f"]
        );
        assert_eq!(
            ids(&usage.order("new", &entries, &HashSet::new())),
            ["d", "a", "c", "b", "f", "e"]
        );
    }

    #[test]
    fn prunes_ids_and_contexts() {
        let mut usage = Usage::default();
        for i in 0..25u64 {
            usage.record("app", &format!("id{i}"), i);
        }
        let app = &usage.0["app"];
        assert_eq!(app.len(), MAX_IDS_PER_CONTEXT);
        assert!(!app.contains_key("id4") && app.contains_key("id5") && app.contains_key("id24"));

        let mut usage = Usage::default();
        for i in 0..205u64 {
            usage.record(&format!("ctx{i}"), "x", 1000 + i);
        }
        // Using an old context again keeps it.
        usage.record("ctx0", "y", 5000);
        assert_eq!(usage.0.len(), MAX_CONTEXTS);
        assert!(usage.0.contains_key("ctx0"));
        assert!(!usage.0.contains_key("ctx1") && !usage.0.contains_key("ctx5"));
        assert!(usage.0.contains_key("ctx6") && usage.0.contains_key("ctx204"));
    }

    #[test]
    fn forgets_removed_entries_and_round_trips_json() {
        let mut usage = Usage::default();
        usage.record("https://example.com", "a", 1);
        usage.record("https://example.com", "b", 2);
        usage.record("net.tunnelblick.tunnelblick", "b", 3);
        usage.forget_missing(&["a"]);
        assert_eq!(
            serde_json::to_string(&usage).unwrap(),
            r#"{"https://example.com":{"a":1}}"#
        );
        let back: Usage = serde_json::from_str(r#"{"x":{"a":5}}"#).unwrap();
        assert_eq!(back.last_anywhere("a"), Some(5));
    }
}
