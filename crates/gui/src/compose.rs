//! The two lists that open above the message box while you type: `@name` (members of a group)
//! and `:shortcode` (emoji). The terminal app's rules (`crates/tui/src/app/msg.rs`,
//! `emoji.rs`) as plain functions: what opens a list, which rows it holds, and which chosen
//! mentions still stand in the text when it is sent. No window, no network.

use chatcli_core::model::PersonRef;

use crate::emoji;
use crate::stickers::Sticker;

/// Most members the mention list shows.
pub const MENTION_ITEMS: usize = 8;
/// A mention query longer than this is ordinary text that happens to follow an `@`.
const MENTION_QUERY_MAX: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mention,
    Emoji,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Mention => "Mention",
            Kind::Emoji => "Emoji",
        }
    }
}

/// One line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Shown first: the member's name, or the emoji itself.
    pub label: String,
    /// Shown after it, dimmed: the emoji's shortcode.
    pub detail: String,
    /// What replaces the typed token when the line is chosen.
    pub insert: String,
    /// Set for a mention: the person the inserted `@name` stands for.
    pub person: Option<PersonRef>,
    /// Set for a sticker of the library: choosing it sends it and removes the typed name.
    pub sticker: Option<Sticker>,
}

/// An open list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    pub kind: Kind,
    pub items: Vec<Item>,
    pub sel: usize,
    /// The text after the trigger that opened it: the same text keeps the choice, new text
    /// starts at the top.
    pub query: String,
    /// Bytes before the cursor that choosing replaces, the trigger included.
    pub replace: usize,
}

impl Popup {
    /// Up or down one line, wrapping at both ends.
    pub fn step(&mut self, delta: isize) {
        let len = self.items.len();
        if len > 0 {
            self.sel = (self.sel as isize + delta).rem_euclid(len as isize) as usize;
        }
    }
}

/// The text typed after an `@` that starts a word, when the cursor is inside such a mention:
/// `Some("")` right after the `@`, `Some("Alex E")` further on. `None` for an `@` inside a word
/// (an email address), a query that ends in a space (the mention is finished) or one too long
/// to be a name.
pub fn mention_query(before_cursor: &str) -> Option<&str> {
    let line = before_cursor.rsplit('\n').next().unwrap_or(before_cursor);
    let at = line.rfind('@')?;
    let head = &line[..at];
    if !head.is_empty() && !head.ends_with(char::is_whitespace) {
        return None;
    }
    let query = &line[at + 1..];
    if query.starts_with(char::is_whitespace)
        || query.ends_with(char::is_whitespace)
        || query.chars().count() > MENTION_QUERY_MAX
    {
        return None;
    }
    Some(query)
}

/// Members whose name starts with the query or has a word that does ("ex" finds "Alex Example"
/// through "Example"), name-start matches first. At most `limit`.
pub fn suggest_members(members: &[PersonRef], query: &str, limit: usize) -> Vec<Item> {
    let q = query.to_lowercase();
    let mut hits: Vec<(u8, String, &PersonRef)> = members
        .iter()
        .filter_map(|p| {
            let name = p.name.to_lowercase();
            let rank = if name.starts_with(&q) {
                0
            } else if name
                .char_indices()
                .any(|(i, _)| name[..i].ends_with(char::is_whitespace) && name[i..].starts_with(&q))
            {
                1
            } else {
                return None;
            };
            Some((rank, name, p))
        })
        .collect();
    hits.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    hits.into_iter()
        .take(limit)
        .map(|(_, _, p)| Item {
            label: p.name.clone(),
            detail: String::new(),
            // The trailing space ends the mention, so the list does not open again on it.
            insert: format!("@{} ", p.name),
            person: Some(p.clone()),
            sticker: None,
        })
        .collect()
}

/// The emoji whose shortcode matches `query` (typed after a colon).
pub fn emoji_items(query: &str) -> Vec<Item> {
    emoji::suggest(query, emoji::SUGGESTIONS)
        .into_iter()
        .map(|s| Item {
            label: s.emoji.to_string(),
            detail: format!(":{}:", s.shortcode),
            insert: s.emoji.to_string(),
            person: None,
            sticker: None,
        })
        .collect()
}

/// A line for a sticker of the library: its name, and the word that says what it is.
pub fn sticker_item(s: &Sticker) -> Item {
    Item {
        label: s.name.clone(),
        detail: "sticker".to_string(),
        insert: String::new(),
        person: None,
        sticker: Some(s.clone()),
    }
}

/// The chosen mentions that still stand in `text`: a person is kept once per `@name` token left
/// in it, in the order they were chosen. The backend replaces each token in list order, so a
/// name edited after choosing it (or deleted) is no longer a mention.
pub fn mentions_in(chosen: &[PersonRef], text: &str) -> Vec<PersonRef> {
    let mut used: Vec<(String, usize)> = Vec::new();
    let mut out = Vec::new();
    for p in chosen {
        let token = format!("@{}", p.name);
        let seen = match used.iter_mut().find(|(t, _)| *t == token) {
            Some(e) => {
                e.1 += 1;
                e.1
            }
            None => {
                used.push((token.clone(), 1));
                1
            }
        };
        if text.matches(&token).count() >= seen {
            out.push(p.clone());
        }
    }
    out
}

/// Backspace at byte `cursor`: the bytes of a chosen mention to delete as one piece, so a half
/// name is never left in the text. The cursor is just after the `@Name` or after the space that
/// follows it, or inside the name. The longest name wins where one name starts another. None
/// where Backspace is an ordinary one.
pub fn mention_span_at(text: &str, cursor: usize, chosen: &[PersonRef]) -> Option<(usize, usize)> {
    let mut names: Vec<&str> = chosen.iter().map(|p| p.name.as_str()).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    names.dedup();
    for name in names {
        let token = format!("@{name}");
        for (start, _) in text.match_indices(&token) {
            let starts_a_word = text[..start]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
            if !starts_a_word {
                continue;
            }
            let name_end = start + token.len();
            // The space `popup_accept` puts after the name goes with it.
            let end = if text[name_end..].starts_with(' ') {
                name_end + 1
            } else {
                name_end
            };
            if cursor > start && cursor <= end {
                return Some((start, end));
            }
        }
    }
    None
}

/// `text` with `insert` in place of the `replace` bytes before byte `at`, and where the cursor
/// goes after it. `at` is moved back to a character edge when it is not on one.
pub fn replace_before(text: &str, at: usize, replace: usize, insert: &str) -> (String, usize) {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let from = at.saturating_sub(replace);
    let from = (0..=from)
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0);
    let mut out = String::with_capacity(text.len() + insert.len());
    out.push_str(&text[..from]);
    out.push_str(insert);
    out.push_str(&text[at..]);
    (out, from + insert.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: &str, name: &str) -> PersonRef {
        PersonRef {
            id: id.into(),
            name: name.into(),
        }
    }

    fn people() -> Vec<PersonRef> {
        vec![
            person("1", "Sam Sample"),
            person("2", "Alex Example"),
            person("3", "Taylor Testcase"),
            person("4", "Alexandra Ex"),
        ]
    }

    fn labels(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn an_at_that_starts_a_word_opens_a_mention_and_an_address_does_not() {
        assert_eq!(mention_query("@"), Some(""));
        assert_eq!(mention_query("hi @al"), Some("al"));
        assert_eq!(mention_query("hi @Alex E"), Some("Alex E"));
        assert_eq!(mention_query("one\n@sa"), Some("sa"));
        for text in [
            "mail@name",
            "hi @Alex Example ",
            "@ x",
            "plain",
            "",
            &format!("@{}", "x".repeat(41)),
        ] {
            assert_eq!(mention_query(text), None, "{text:?}");
        }
    }

    #[test]
    fn members_match_by_name_start_then_by_a_later_word_and_at_most_eight() {
        // "ex" starts no name here: it finds both through a later word.
        assert_eq!(
            labels(&suggest_members(&people(), "ex", 8)),
            ["Alex Example", "Alexandra Ex"]
        );
        // A name that starts with the query comes before one that only has a word that does.
        let mut mixed = people();
        mixed.push(person("5", "Exa Person"));
        assert_eq!(
            labels(&suggest_members(&mixed, "ex", 8)),
            ["Exa Person", "Alex Example", "Alexandra Ex"]
        );
        assert_eq!(
            labels(&suggest_members(&people(), "ALEX", 8)),
            ["Alex Example", "Alexandra Ex"],
            "case does not matter"
        );
        let got = suggest_members(&people(), "sa", 8);
        assert_eq!(labels(&got), ["Sam Sample"]);
        assert_eq!(got[0].insert, "@Sam Sample ");
        assert_eq!(got[0].person, Some(person("1", "Sam Sample")));
        assert!(suggest_members(&people(), "zz", 8).is_empty());
        let many: Vec<PersonRef> = (0..20).map(|i| person(&i.to_string(), "Al")).collect();
        assert_eq!(
            suggest_members(&many, "a", MENTION_ITEMS).len(),
            MENTION_ITEMS
        );
    }

    #[test]
    fn an_edited_or_removed_name_is_no_longer_a_mention() {
        let chosen = vec![person("2", "Alex Example"), person("1", "Sam Sample")];
        assert_eq!(mentions_in(&chosen, "@Alex Example @Sam Sample hi"), chosen);
        assert_eq!(
            mentions_in(&chosen, "@Alex Exampl @Sam Sample hi"),
            vec![person("1", "Sam Sample")],
            "the edited token is dropped"
        );
        assert!(mentions_in(&chosen, "nobody here").is_empty());
        // The same person chosen twice counts once per token left in the text.
        let twice = vec![person("2", "Alex Example"), person("2", "Alex Example")];
        assert_eq!(mentions_in(&twice, "@Alex Example hi").len(), 1);
        assert_eq!(mentions_in(&twice, "@Alex Example @Alex Example").len(), 2);
    }

    #[test]
    fn backspace_takes_a_whole_picked_mention_and_a_plain_one_is_left_alone() {
        let chosen = vec![person("2", "Alex Example"), person("5", "Alex")];
        let text = "hi @Alex Example there";
        // Right after the name, right after its space, and inside it.
        for cursor in [3 + 13, 3 + 14, 3 + 5, 4] {
            assert_eq!(
                mention_span_at(text, cursor, &chosen),
                Some((3, 17)),
                "cursor {cursor}"
            );
        }
        // Before the @, or after the text that follows, it is an ordinary Backspace.
        assert_eq!(mention_span_at(text, 3, &chosen), None);
        assert_eq!(mention_span_at(text, 18, &chosen), None);
        // A name nobody picked, an address and an edited name are never taken whole.
        assert_eq!(mention_span_at("hi @Sam ", 8, &chosen), None);
        assert_eq!(mention_span_at("mail@Alex ", 10, &chosen), None);
        // The short name is its own mention where the long one is not in the text.
        assert_eq!(mention_span_at("@Alex x", 6, &chosen), Some((0, 6)));
        // The mention at the end of the text, with no space after it.
        assert_eq!(mention_span_at("hi @Alex", 8, &chosen), Some((3, 8)));
        // A name with letters outside ASCII keeps its edges on characters.
        let accent = vec![person("9", "Zo\u{eb} Lee")];
        let t = "@Zo\u{eb} Lee ok";
        assert_eq!(mention_span_at(t, 10, &accent), Some((0, 10)));
    }

    #[test]
    fn choosing_replaces_the_typed_token_before_the_cursor_only() {
        let (t, c) = replace_before("hi @al there", 6, 3, "@Alex Example ");
        assert_eq!(t, "hi @Alex Example  there");
        assert_eq!(c, 3 + "@Alex Example ".len());
        assert_eq!(replace_before(":sm", 3, 3, "\u{1F604}").0, "\u{1F604}");
        // A cursor inside a character, or a replace longer than the text, never panics.
        let _ = replace_before("\u{1F604}x", 2, 9, "a");
        assert_eq!(replace_before("ab", 2, 9, "c").0, "c");
    }

    #[test]
    fn the_list_choice_wraps() {
        let mut p = Popup {
            kind: Kind::Emoji,
            items: emoji_items("sm"),
            sel: 0,
            query: "sm".into(),
            replace: 3,
        };
        assert!(p.items.len() > 2);
        p.step(-1);
        assert_eq!(p.sel, p.items.len() - 1);
        p.step(1);
        assert_eq!(p.sel, 0);
        let mut none = Popup {
            items: Vec::new(),
            ..p
        };
        none.step(1);
        assert_eq!(none.sel, 0);
    }

    #[test]
    fn an_emoji_line_shows_the_emoji_and_its_shortcode() {
        let items = emoji_items("thu");
        assert_eq!(items[0].label, "\u{1F44D}");
        assert_eq!(items[0].detail, ":thumbsup:");
        assert_eq!(items[0].insert, items[0].label);
        assert!(items[0].person.is_none());
    }
}
