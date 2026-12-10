//! Ctrl+F: the query, the hits and the chosen row of a search over both networks' stored
//! messages. The terminal app's box (`crates/tui/src/search.rs`) without the text editing: the
//! window's text box owns the letters, this keeps what the panel shows.
//!
//! The store does the work (`Store::search`: FTS5, quoted, limited, never a panic). A query
//! runs on a worker thread, one at a time, so typing never waits on the disk; an answer for a
//! text that has changed since is dropped.

use chatcli_core::model::Network;
use chatcli_core::store::{Correction, SearchHit, SearchScope, Store};

/// Hits shown at most. The store clamps to 200; a panel shows far fewer.
pub const LIMIT: u32 = 50;

/// What a query found: the hits, and, when the text as typed found none, the corrected text that
/// found these and the words swapped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub hits: Vec<SearchHit>,
    pub corrected: Option<String>,
    pub fixes: Vec<Correction>,
}

/// One query for the worker: everything it needs, so the window thread never waits on the store.
pub struct Job {
    pub id: u64,
    pub seq: u64,
    query: String,
    /// The chat the search is limited to; none searches every chat.
    chat: Option<(Network, String)>,
    store: Store,
}

impl Job {
    /// The hits for the text. When there are none, the text with its typos corrected
    /// (`Store::correct_query`) is searched instead, and `Found` says what was swapped.
    pub fn run(&self) -> Result<Found, String> {
        let scope = match &self.chat {
            Some((n, id)) => SearchScope::Chat(*n, id),
            None => SearchScope::All,
        };
        let hits = self.store.search(&self.query, scope, LIMIT)?;
        if !hits.is_empty() {
            return Ok(Found {
                hits,
                ..Found::default()
            });
        }
        // Best effort: a correction that fails is logged, and the answer is the honest
        // "nothing", not an error for a search that did run.
        let corrected = self
            .store
            .correct_query(&self.query, scope)
            .unwrap_or_else(|e| {
                chatcli_core::log::error("gui", &format!("typo correction: {e}"));
                None
            });
        let Some((text, fixes)) = corrected else {
            return Ok(Found::default());
        };
        let hits = self.store.search(&text, scope, LIMIT)?;
        // A correction that finds nothing either is not worth mentioning.
        Ok(if hits.is_empty() {
            Found::default()
        } else {
            Found {
                hits,
                corrected: Some(text),
                fixes,
            }
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Find {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub sel: usize,
    /// Why the last query failed; None when it ran.
    pub error: Option<String>,
    /// Which panel this is: an answer for a panel that closed never shows in the next one.
    pub id: u64,
    /// Moves each time the query changes: an answer for an earlier text is dropped.
    pub seq: u64,
    /// The current text waits for, or is being run by, the worker. The hits shown are still the
    /// last text's, so the list does not flash empty while typing.
    pub pending: bool,
    /// The text the hits shown are for (the corrected one when typos were swapped).
    pub shown: String,
    /// The words swapped to find the hits shown (none when the text as typed found them).
    pub fixes: Vec<Correction>,
    /// The chat open when the panel opened, with its title; none when no chat is open.
    pub chat: Option<(Network, String)>,
    pub title: String,
    /// Search only `chat` (the "This chat" side of the switch).
    pub in_chat: bool,
}

impl Find {
    /// The chat the query is limited to: the open chat while "This chat" is on.
    pub fn scope(&self) -> Option<(Network, String)> {
        self.chat.clone().filter(|_| self.in_chat)
    }

    /// Nothing to search: no letter or digit at all. The hits clear without asking the store.
    pub fn blank(&self) -> bool {
        !self.query.chars().any(char::is_alphanumeric)
    }

    /// The text changed: a new query number, and the choice goes back to the top.
    pub fn edited(&mut self) {
        self.seq += 1;
        self.sel = 0;
    }

    pub fn job(&self, store: Store) -> Job {
        Job {
            id: self.id,
            seq: self.seq,
            query: self.query.clone(),
            chat: self.scope(),
            store,
        }
    }

    /// Shows the answer for the current text.
    pub fn apply(&mut self, result: Result<Found, String>) {
        self.pending = false;
        self.sel = 0;
        match result {
            Ok(found) => {
                self.shown = found
                    .corrected
                    .unwrap_or_else(|| self.query.trim().to_string());
                self.hits = found.hits;
                self.fixes = found.fixes;
                self.error = None;
            }
            Err(e) => {
                self.shown = self.query.trim().to_string();
                self.hits.clear();
                self.fixes.clear();
                self.error = Some(e);
            }
        }
    }

    /// Runs the query here and now (no worker: the tests).
    pub fn run(&mut self, store: &Store) {
        self.edited();
        self.pending = false;
        let result = if self.blank() {
            Ok(Found::default())
        } else {
            self.job(store.clone()).run()
        };
        self.apply(result);
    }

    /// Up or down by `delta` rows, kept inside the hits.
    pub fn step(&mut self, delta: isize) {
        let last = self.hits.len().saturating_sub(1);
        self.sel = self.sel.saturating_add_signed(delta).min(last);
    }

    pub fn chosen(&self) -> Option<&SearchHit> {
        self.hits.get(self.sel)
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{ChatMessage, ChatSummary, Network};

    use super::*;

    fn store_with(texts: &[&str]) -> Store {
        let store = Store::open_in_memory().expect("a store");
        let chats: Vec<ChatSummary> = [Network::Teams, Network::WhatsApp]
            .into_iter()
            .map(|n| ChatSummary {
                id: "c".into(),
                title: format!("Chat on {}", n.label()),
                ..ChatSummary::blank(n)
            })
            .collect();
        store.upsert_chats(&chats).expect("chats");
        let msgs: Vec<ChatMessage> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| ChatMessage {
                chat_id: "c".into(),
                id: format!("m{i}"),
                ts: 1_000 + i as i64,
                text: (*t).into(),
                ..ChatMessage::blank(Network::Teams)
            })
            .collect();
        store.upsert_messages(&msgs).expect("messages");
        store
    }

    #[test]
    fn a_query_finds_newest_first_and_resets_the_choice() {
        let store = store_with(&["budget draft", "lunch", "budget final"]);
        let mut f = Find {
            query: "budget".into(),
            sel: 5,
            ..Find::default()
        };
        f.run(&store);
        let ids: Vec<&str> = f.hits.iter().map(|h| h.message_id.as_str()).collect();
        assert_eq!(ids, ["m2", "m0"]);
        assert_eq!((f.sel, f.error.clone()), (0, None));
        assert_eq!(
            f.chosen().map(|h| h.chat_title.as_str()),
            Some("Chat on Teams")
        );
        assert!(f.hits[0].snippet.iter().any(|p| p.hit));
    }

    #[test]
    fn a_blank_or_hostile_text_clears_the_hits_and_never_fails() {
        let store = store_with(&["plain words"]);
        let mut f = Find::default();
        for q in ["", "   ", "!!!", "\"", "*", "NEAR(", "a\"b", "-x", "()"] {
            f.query = q.into();
            f.run(&store);
            assert!(f.error.is_none(), "{q:?}: {:?}", f.error);
            assert!(f.hits.is_empty(), "{q:?}");
        }
        assert!(Find {
            query: "!!!".into(),
            ..Find::default()
        }
        .blank());
    }

    #[test]
    fn a_typo_finds_the_corrected_word_and_says_what_was_swapped() {
        let store = store_with(&["the quarterly budget"]);
        let mut f = Find {
            query: "budgte".into(),
            ..Find::default()
        };
        f.run(&store);
        assert_eq!(f.hits.len(), 1);
        assert!(!f.fixes.is_empty());
        assert_eq!(f.shown, "budget");
    }

    #[test]
    fn the_choice_stays_inside_the_hits() {
        let store = store_with(&["one", "one", "one"]);
        let mut f = Find {
            query: "one".into(),
            ..Find::default()
        };
        f.run(&store);
        f.step(-1);
        assert_eq!(f.sel, 0);
        f.step(100);
        assert_eq!(f.sel, 2);
        let mut none = Find::default();
        none.step(1);
        assert!(none.chosen().is_none());
    }

    #[test]
    fn an_answer_for_an_old_text_is_told_apart_by_its_number() {
        let mut f = Find::default();
        f.edited();
        let first = f.seq;
        f.edited();
        assert_ne!(first, f.seq);
        assert_eq!(f.job(Store::open_in_memory().expect("a store")).seq, f.seq);
    }
}
