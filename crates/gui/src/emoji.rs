//! What the reaction picker lists: the emoji you used lately, then a fixed common set, or, once
//! something is typed, every emoji whose name or shortcode matches. Pure: the app keeps the
//! recents (the store holds them for both front ends) and the window only draws what this
//! returns.

use emojis::{Emoji, SkinTone};

/// Recent emoji kept (the limit `Store::recent_emoji` clamps to).
pub const RECENT_MAX: usize = 30;

/// The most that one picker shows: eight columns of eight rows.
pub const SHOWN_MAX: usize = 64;

/// What people react with most, in the order they are offered after the recents.
pub const COMMON: [&str; 24] = [
    "\u{1F44D}",
    "\u{2764}\u{FE0F}",
    "\u{1F602}",
    "\u{1F62E}",
    "\u{1F622}",
    "\u{1F64F}",
    "\u{1F389}",
    "\u{1F525}",
    "\u{1F44F}",
    "\u{2705}",
    "\u{1F440}",
    "\u{1F4AF}",
    "\u{1F60A}",
    "\u{1F60D}",
    "\u{1F914}",
    "\u{1F605}",
    "\u{1F64C}",
    "\u{1F44E}",
    "\u{1F62D}",
    "\u{1F973}",
    "\u{1F680}",
    "\u{1F44C}",
    "\u{1F609}",
    "\u{1F4AA}",
];

/// One emoji in the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub emoji: String,
    /// Its name ("thumbs up"), for the tooltip line and a screen reader.
    pub name: String,
    /// It came from the recents, not from the common set or a search.
    pub recent: bool,
}

fn pick(emoji: &str, recent: bool) -> Option<Pick> {
    emojis::get(emoji).map(|e| Pick {
        emoji: e.as_str().to_string(),
        name: e.name().to_string(),
        recent,
    })
}

/// Emoji worth listing: a skin-tone variant stands for its base emoji.
fn base_emojis() -> impl Iterator<Item = &'static Emoji> {
    emojis::iter().filter(|e| e.skin_tone().is_none_or(|t| t == SkinTone::Default))
}

/// The grid for `query` (blank = recents then the common set). With a query: a search over every
/// emoji by name or shortcode, a name or shortcode that starts with it before one that merely
/// contains it, ties in the table's own order. Emoji the table does not know are left out of the
/// recents. At most `SHOWN_MAX`.
pub fn items(recents: &[String], query: &str) -> Vec<Pick> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let mut out: Vec<Pick> = recents.iter().filter_map(|r| pick(r, true)).collect();
        for c in COMMON {
            if !out.iter().any(|p| p.emoji == c) {
                out.extend(pick(c, false));
            }
        }
        out.truncate(SHOWN_MAX);
        return out;
    }
    let mut hits: Vec<(u8, &'static Emoji)> = base_emojis()
        .filter_map(|e| {
            let name = e.name().to_lowercase();
            let rank = if name.starts_with(&q) || e.shortcodes().any(|s| s.starts_with(&q)) {
                0
            } else if name.contains(&q) || e.shortcodes().any(|s| s.contains(&q)) {
                1
            } else {
                return None;
            };
            Some((rank, e))
        })
        .collect();
    hits.sort_by_key(|h| h.0);
    hits.into_iter()
        .take(SHOWN_MAX)
        .map(|(_, e)| Pick {
            emoji: e.as_str().to_string(),
            name: e.name().to_string(),
            recent: false,
        })
        .collect()
}

/// Puts `emoji` first in a recents list, drops its older copy, keeps `RECENT_MAX`.
pub fn touch_recent(recents: &mut Vec<String>, emoji: &str) {
    recents.retain(|e| e != emoji);
    recents.insert(0, emoji.to_string());
    recents.truncate(RECENT_MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emoji_of(items: &[Pick]) -> Vec<&str> {
        items.iter().map(|p| p.emoji.as_str()).collect()
    }

    #[test]
    fn every_common_emoji_is_in_the_table() {
        for c in COMMON {
            assert!(emojis::get(c).is_some(), "{c:?} is not a known emoji");
        }
        let mut seen = COMMON.to_vec();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), COMMON.len(), "no emoji twice");
    }

    #[test]
    fn a_blank_query_lists_recents_first_then_the_common_set_without_repeats() {
        let none = items(&[], "  ");
        assert_eq!(emoji_of(&none), COMMON);
        assert!(none.iter().all(|p| !p.recent));

        let recents = vec!["\u{1F525}".to_string(), "\u{1F984}".to_string()];
        let got = items(&recents, "");
        assert_eq!(got[0].emoji, "\u{1F525}");
        assert_eq!(got[1].emoji, "\u{1F984}");
        assert!(got[0].recent && got[1].recent && !got[2].recent);
        assert_eq!(got.len(), COMMON.len() + 1, "fire is not listed twice");
        assert_eq!(
            got.iter().filter(|p| p.emoji == "\u{1F525}").count(),
            1,
            "a recent that is also common shows once, in the recents"
        );
    }

    #[test]
    fn an_emoji_the_table_does_not_know_is_dropped_from_the_recents() {
        let got = items(&["not an emoji".to_string()], "");
        assert_eq!(emoji_of(&got), COMMON);
    }

    #[test]
    fn a_search_finds_by_name_or_shortcode_and_ranks_prefixes_first() {
        let got = items(&[], "thumbs");
        assert!(got.iter().any(|p| p.emoji == "\u{1F44D}"));
        assert!(got.iter().all(|p| !p.recent));
        let by_code = items(&[], "tada");
        assert_eq!(by_code[0].emoji, "\u{1F389}");
        // A name that starts with the query comes before one that only contains it.
        let heart = items(&[], "heart");
        let first_contains = heart
            .iter()
            .position(|p| !p.name.to_lowercase().starts_with("heart"))
            .unwrap_or(heart.len());
        assert!(
            heart[..first_contains]
                .iter()
                .all(|p| p.name.to_lowercase().starts_with("heart")
                    || emojis::get(&p.emoji)
                        .is_some_and(|e| e.shortcodes().any(|s| s.starts_with("heart")))),
            "prefix matches lead"
        );
        assert!(items(&[], "zzzzqqqq").is_empty());
    }

    #[test]
    fn a_search_is_capped_and_ignores_case() {
        assert!(items(&[], "a").len() <= SHOWN_MAX);
        assert_eq!(items(&[], "TADA")[0].emoji, "\u{1F389}");
        let lower: Vec<_> = emoji_of(&items(&[], "tada"))
            .iter()
            .map(|s| s.to_string())
            .collect();
        let upper: Vec<_> = emoji_of(&items(&[], "TADA"))
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(lower, upper);
    }

    #[test]
    fn touching_a_recent_moves_it_first_and_keeps_thirty() {
        let mut r: Vec<String> = (0..RECENT_MAX).map(|i| format!("e{i}")).collect();
        touch_recent(&mut r, "e5");
        assert_eq!(r[0], "e5");
        assert_eq!(r.len(), RECENT_MAX);
        assert_eq!(r.iter().filter(|e| *e == "e5").count(), 1);
        touch_recent(&mut r, "new");
        assert_eq!((r[0].as_str(), r.len()), ("new", RECENT_MAX));
        assert!(!r.contains(&"e29".to_string()), "the oldest fell off");
    }
}
