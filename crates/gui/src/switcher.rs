//! What the quick switcher (Ctrl+K) lists for what was typed: chats of both networks and a few
//! commands. Pure: the app hands in its chats and the commands that apply now, the window draws
//! the result.
//!
//! The rules are the terminal app's: a chat matches when its title contains the text, ignoring
//! case (the chat filter and the command bar use the same one), and a command is ranked by its
//! name, then its aliases, then the words of its description. The terminal does not forgive
//! typos in either, so neither does this.

use chatcli_core::model::{ChatSummary, Network};

/// Most rows a switcher lists at once, headings not counted: it must fit the smallest window.
pub const ROWS_MAX: usize = 7;
/// Commands keep at least this many rows when chats would fill the list.
const COMMANDS_FIRST: usize = 3;

/// What a command row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Settings,
    SignIn(Network),
    SignOut(Network),
    SwitchTheme,
    Refresh,
    /// Show the chats you hid, or hide them again.
    ShowHidden,
    /// Show or hide the open chat's side panel.
    SidePanel,
}

/// A command the switcher may offer, with the words it is found by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cmd {
    pub action: Action,
    pub name: String,
    pub aliases: &'static [&'static str],
    pub doc: &'static str,
}

/// One row the user can pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Chat {
        network: Network,
        id: String,
        title: String,
        /// The byte range of `title` that matched what was typed (shown in bold).
        bold: Option<(usize, usize)>,
    },
    Command {
        action: Action,
        name: String,
        bold: Option<(usize, usize)>,
    },
}

/// A row of the list as drawn: a heading, or the entry at this index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Heading(&'static str),
    Entry(usize),
}

/// The rows to draw: a heading above each section that has entries.
pub fn rows(entries: &[Entry]) -> Vec<Row> {
    let mut out = Vec::new();
    let mut section = None;
    for (i, e) in entries.iter().enumerate() {
        let head = match e {
            Entry::Chat { .. } => "Chats",
            Entry::Command { .. } => "Commands",
        };
        if section != Some(head) {
            out.push(Row::Heading(head));
            section = Some(head);
        }
        out.push(Row::Entry(i));
    }
    out
}

/// The byte range of the first place `query` occurs in `text`, ignoring case. None for an empty
/// query or no match. Each character is lower-cased on its own, so the range always lands on
/// character boundaries of `text` itself.
pub fn find(text: &str, query: &str) -> Option<(usize, usize)> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() {
        return None;
    }
    let folded: Vec<(usize, char)> = text
        .char_indices()
        .flat_map(|(i, c)| c.to_lowercase().map(move |l| (i, l)))
        .collect();
    (0..folded.len())
        .find(|&s| {
            folded
                .get(s..s + q.len())
                .is_some_and(|w| w.iter().map(|(_, c)| c).eq(q.iter()))
        })
        .map(|s| {
            let last = folded[s + q.len() - 1].0;
            let width = text[last..].chars().next().map_or(0, char::len_utf8);
            (folded[s].0, last + width)
        })
}

/// True when `text` contains `query`, ignoring case. An empty query matches everything.
pub fn matches(text: &str, query: &str) -> bool {
    query.is_empty() || text.to_lowercase().contains(&query.to_lowercase())
}

/// How well a command fits: 0 its name starts with the text, 1 a word of its name or an alias
/// does, 2 its name contains it, 3 a word of its description starts with it. None: no fit.
fn command_rank(c: &Cmd, q: &str) -> Option<u8> {
    let name = c.name.to_lowercase();
    if q.is_empty() || name.starts_with(q) {
        Some(0)
    } else if name.split_whitespace().any(|w| w.starts_with(q))
        || c.aliases.iter().any(|a| a.starts_with(q))
    {
        Some(1)
    } else if name.contains(q) {
        Some(2)
    } else if c
        .doc
        .to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|w| w.starts_with(q))
    {
        Some(3)
    } else {
        None
    }
}

/// The rows for `query`. With nothing typed: the chats opened most recently (`recents`, newest
/// first), filled up with the newest chats of either network, then the commands. With text:
/// the chats whose title contains it, newest first, then the commands that fit, best first.
/// Chats and commands share `ROWS_MAX` rows; commands keep a few of them when chats are many.
pub fn search(
    query: &str,
    chats: &[&ChatSummary],
    recents: &[(Network, String)],
    cmds: &[Cmd],
) -> Vec<Entry> {
    let q = query.trim().to_lowercase();
    let mut found: Vec<&ChatSummary> = if q.is_empty() {
        let mut out: Vec<&ChatSummary> = recents
            .iter()
            .filter_map(|(n, id)| {
                chats
                    .iter()
                    .copied()
                    .find(|c| c.network == *n && c.id == *id)
            })
            .collect();
        let mut rest: Vec<&ChatSummary> = chats
            .iter()
            .copied()
            .filter(|c| !out.iter().any(|o| o.network == c.network && o.id == c.id))
            .collect();
        rest.sort_by_key(|c| std::cmp::Reverse(c.last_ts));
        out.extend(rest);
        out
    } else {
        let mut hits: Vec<&ChatSummary> = chats
            .iter()
            .copied()
            .filter(|c| matches(&c.title, &q))
            .collect();
        hits.sort_by_key(|c| std::cmp::Reverse(c.last_ts));
        hits
    };
    let mut ranked: Vec<(u8, &Cmd)> = cmds
        .iter()
        .filter_map(|c| command_rank(c, &q).map(|r| (r, c)))
        .collect();
    // Stable: the order the app listed them in, inside a rank.
    ranked.sort_by_key(|r| r.0);
    let want_cmds = ranked.len().min(COMMANDS_FIRST);
    found.truncate(ROWS_MAX - want_cmds);
    ranked.truncate(ROWS_MAX - found.len());
    found
        .into_iter()
        .map(|c| Entry::Chat {
            network: c.network,
            id: c.id.clone(),
            title: c.title.clone(),
            bold: find(&c.title, &q),
        })
        .chain(ranked.into_iter().map(|(_, c)| Entry::Command {
            action: c.action,
            name: c.name.clone(),
            bold: find(&c.name, &q),
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(network: Network, id: &str, title: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: id.into(),
            title: title.into(),
            last_ts: Some(ts),
            ..ChatSummary::blank(network)
        }
    }

    fn cmd(action: Action, name: &str, aliases: &'static [&'static str], doc: &'static str) -> Cmd {
        Cmd {
            action,
            name: name.into(),
            aliases,
            doc,
        }
    }

    fn cmds() -> Vec<Cmd> {
        vec![
            cmd(
                Action::Settings,
                "Open settings",
                &["prefs", "options"],
                "theme, layout and more",
            ),
            cmd(
                Action::SignIn(Network::Teams),
                "Sign in to Teams",
                &["login"],
                "sign in",
            ),
            cmd(
                Action::SignOut(Network::Teams),
                "Sign out of Teams",
                &["logout"],
                "sign out",
            ),
            cmd(
                Action::SwitchTheme,
                "Switch theme",
                &["colours", "dark", "light"],
                "dark or light",
            ),
            cmd(
                Action::Refresh,
                "Refresh chats",
                &["reload"],
                "reload the chat list",
            ),
        ]
    }

    fn titles(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Chat { title, .. } => title.clone(),
                Entry::Command { name, .. } => name.clone(),
            })
            .collect()
    }

    #[test]
    fn find_gives_the_first_match_ignoring_case_on_character_boundaries() {
        assert_eq!(find("Alex Example", "ex"), Some((2, 4)));
        assert_eq!(find("Alex Example", "EX E"), Some((2, 6)));
        assert_eq!(find("Alex", ""), None);
        assert_eq!(find("Alex", "zz"), None);
        // Multi-byte text: the range is in bytes of the original and cuts no character.
        assert_eq!(
            find("\u{7530}\u{4E2D}\u{592A}\u{90CE}", "\u{592A}"),
            Some((6, 9))
        );
        let t = "Stra\u{DF}e Caf\u{E9}";
        let (a, b) = find(t, "caf\u{E9}").unwrap();
        assert_eq!(&t[a..b], "Caf\u{E9}");
        assert!(matches("Alex Example", "ex ex"));
        assert!(matches("anything", ""));
        assert!(!matches("Sam Sample", "alex"));
    }

    #[test]
    fn typed_text_finds_chats_on_both_networks_newest_first_with_the_match_marked() {
        let a = chat(Network::Teams, "t1", "Alex Example", 100);
        let b = chat(Network::WhatsApp, "w1", "Max Mustermann", 300);
        let c = chat(Network::Teams, "t2", "Sam Sample", 200);
        let got = search("ex", &[&a, &b, &c], &[], &[]);
        assert_eq!(titles(&got), ["Alex Example"]);
        let got = search("am", &[&a, &b, &c], &[], &[]);
        assert_eq!(titles(&got), ["Sam Sample", "Alex Example"]);
        match &got[0] {
            Entry::Chat {
                bold, id, network, ..
            } => {
                assert_eq!(*bold, Some((1, 3)));
                assert_eq!((id.as_str(), *network), ("t2", Network::Teams));
            }
            other => panic!("a chat row: {other:?}"),
        }
        let got = search("x", &[&a, &b, &c], &[], &[]);
        assert_eq!(titles(&got), ["Max Mustermann", "Alex Example"]);
        match &got[0] {
            Entry::Chat { network, .. } => assert_eq!(*network, Network::WhatsApp),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nothing_typed_lists_recently_opened_chats_first_then_the_newest() {
        let a = chat(Network::Teams, "t1", "Alpha", 100);
        let b = chat(Network::WhatsApp, "w1", "Bravo", 300);
        let c = chat(Network::Teams, "t2", "Charlie", 200);
        let got = search("", &[&a, &b, &c], &[(Network::Teams, "t1".into())], &[]);
        assert_eq!(titles(&got), ["Alpha", "Bravo", "Charlie"]);
        // A recent chat that is gone is skipped.
        let got = search("  ", &[&a, &b], &[(Network::Teams, "gone".into())], &[]);
        assert_eq!(titles(&got), ["Bravo", "Alpha"]);
        // The same id on another network is another chat.
        let got = search("", &[&a, &b], &[(Network::WhatsApp, "t1".into())], &[]);
        assert_eq!(titles(&got), ["Bravo", "Alpha"]);
    }

    #[test]
    fn commands_are_ranked_by_name_then_alias_then_description() {
        let list = cmds();
        let by = |q: &str| titles(&search(q, &[], &[], &list));
        assert_eq!(by("sw"), ["Switch theme"]);
        assert_eq!(by("settings"), ["Open settings"], "a word of the name");
        assert_eq!(by("prefs"), ["Open settings"], "an alias");
        assert_eq!(
            by("log"),
            ["Sign in to Teams", "Sign out of Teams"],
            "aliases"
        );
        assert_eq!(by("sign"), ["Sign in to Teams", "Sign out of Teams"]);
        assert_eq!(by("reload"), ["Refresh chats"]);
        assert_eq!(by("layout"), ["Open settings"], "the description");
        assert_eq!(by("zzz"), Vec::<String>::new());
        // A name-start fit comes before an alias fit.
        let both = vec![
            cmd(Action::Refresh, "Refresh chats", &["theme"], ""),
            cmd(Action::SwitchTheme, "Theme", &[], ""),
        ];
        assert_eq!(
            titles(&search("theme", &[], &[], &both)),
            ["Theme", "Refresh chats"]
        );
    }

    #[test]
    fn chats_come_before_commands_and_the_two_share_seven_rows() {
        let many: Vec<ChatSummary> = (0..10)
            .map(|i| chat(Network::Teams, &format!("t{i}"), &format!("Team {i}"), i))
            .collect();
        let refs: Vec<&ChatSummary> = many.iter().collect();
        let list = cmds();
        // Nothing typed: every command fits (5), so chats give way, but commands keep only 3.
        let got = search("", &refs, &[], &list);
        assert_eq!(got.len(), ROWS_MAX);
        let chats_in = got
            .iter()
            .filter(|e| matches!(e, Entry::Chat { .. }))
            .count();
        assert_eq!(chats_in, ROWS_MAX - COMMANDS_FIRST);
        assert!(matches!(got[0], Entry::Chat { .. }));
        assert!(matches!(got.last(), Some(Entry::Command { .. })));
        // Few chats: the commands take the rows chats leave.
        let got = search("", &refs[..2], &[], &list);
        assert_eq!(got.len(), 2 + 5);
        // Only commands match: all of them show, up to the cap.
        let got = search("s", &[], &[], &list);
        assert!(got.len() <= ROWS_MAX && !got.is_empty());
    }

    #[test]
    fn headings_sit_above_each_section_that_has_rows() {
        let a = chat(Network::Teams, "t1", "Alpha", 1);
        let got = search("", &[&a], &[], &cmds());
        assert_eq!(
            rows(&got)[..4],
            [
                Row::Heading("Chats"),
                Row::Entry(0),
                Row::Heading("Commands"),
                Row::Entry(1)
            ]
        );
        assert!(rows(&[]).is_empty());
        let only = search("reload", &[], &[], &cmds());
        assert_eq!(rows(&only), [Row::Heading("Commands"), Row::Entry(0)]);
    }
}
