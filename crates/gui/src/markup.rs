//! Message text as the window draws it. The text comes from the network, so it never reaches
//! the markdown parser as markdown: every punctuation mark is escaped and only the links and
//! mentions this module finds are marked up. Text with neither is shown as plain text.

use chatcli_core::model::{Attachment, MediaKind, PersonRef};
use chatcli_core::open::web_url;
use slint::StyledText;

/// A web link in a message: its byte range in the text and the checked URL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    start: usize,
    end: usize,
    url: String,
}

/// Punctuation that ends a sentence rather than a URL.
const TRAILING: &[char] = &[
    '.', ',', ';', ':', '!', '?', '\'', '"', '\u{2026}', '*', '_',
];

/// Characters that cannot be part of a URL in running text.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '\u{201C}' | '\u{201D}')
}

fn starts_with_ci(text: &str, at: usize, scheme: &str) -> bool {
    text.get(at..at + scheme.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// Cuts trailing sentence punctuation, and a closing bracket that has no opener inside the URL
/// (`(see https://example.com/page)` keeps the page, `.../Rust_(language)` keeps its bracket).
/// Brackets are counted once and the counts follow the cuts, so a long run of `)` costs one
/// pass, not one per bracket.
fn trim_end(url: &str) -> &str {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    let open = PAIRS.map(|(o, _)| url.matches(o).count());
    let mut close = PAIRS.map(|(_, c)| url.matches(c).count());
    let mut end = url.len();
    while let Some(last) = url[..end].chars().next_back() {
        match PAIRS.iter().position(|&(_, c)| c == last) {
            Some(i) if close[i] > open[i] => close[i] -= 1,
            Some(_) => break,
            None if TRAILING.contains(&last) => {}
            None => break,
        }
        end -= last.len_utf8();
    }
    &url[..end]
}

/// Every http or https link in `text`, in order. A scheme counts only at the start of a word or
/// after punctuation, never glued to letters (`xhttps://...`).
fn find_links(text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let Some(at) = text[from..]
            .char_indices()
            .map(|(i, c)| (from + i, c))
            .find(|&(i, c)| {
                (c == 'h' || c == 'H')
                    && (starts_with_ci(text, i, "http://") || starts_with_ci(text, i, "https://"))
            })
            .map(|(i, _)| i)
        else {
            break;
        };
        let glued = text[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let raw_end = text[at..]
            .char_indices()
            .find(|&(_, c)| ends_url(c))
            .map_or(text.len(), |(i, _)| at + i);
        from = raw_end.max(at + 1);
        if glued {
            continue;
        }
        let trimmed = trim_end(&text[at..raw_end]);
        if let Some(url) = web_url(trimmed) {
            out.push(Link {
                start: at,
                end: at + trimmed.len(),
                url,
            });
        }
    }
    out
}

/// A stretch of the message with its own treatment.
enum Piece<'a> {
    Plain(&'a str),
    Link(&'a str, &'a str),
    Mention(&'a str),
}

/// Where each `@name` of `mentions` sits in `text`, in order, as byte ranges. A name that is
/// not there, sits inside a link, or runs on into more letters is skipped.
fn mention_ranges(text: &str, mentions: &[PersonRef], links: &[Link]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    for p in mentions {
        let token = format!("@{}", p.name);
        let Some(at) = text
            .get(from..)
            .and_then(|t| t.find(&token))
            .map(|i| from + i)
        else {
            continue;
        };
        let end = at + token.len();
        from = end;
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        let inside_link = links.iter().any(|l| at < l.end && end > l.start);
        // `**@name**` only reads as bold between spaces or punctuation, and not after a mark.
        let edge_ok = before.is_none_or(|c| !c.is_alphanumeric())
            && after.is_none_or(|c| !c.is_alphanumeric())
            && token.chars().next_back().is_some_and(char::is_alphanumeric);
        if !inside_link && edge_ok {
            out.push((at, end));
        }
    }
    out
}

fn pieces<'a>(text: &'a str, links: &'a [Link], mentions: &[(usize, usize)]) -> Vec<Piece<'a>> {
    let mut marks: Vec<(usize, usize, Option<&'a str>)> = links
        .iter()
        .map(|l| (l.start, l.end, Some(l.url.as_str())))
        .chain(mentions.iter().map(|&(a, b)| (a, b, None)))
        .collect();
    marks.sort_by_key(|m| m.0);
    let mut out = Vec::new();
    let mut at = 0;
    for (start, end, url) in marks {
        if start < at {
            continue;
        }
        if start > at {
            out.push(Piece::Plain(&text[at..start]));
        }
        out.push(match url {
            Some(u) => Piece::Link(&text[start..end], u),
            None => Piece::Mention(&text[start..end]),
        });
        at = end;
    }
    if at < text.len() {
        out.push(Piece::Plain(&text[at..]));
    }
    out
}

/// `text` with every punctuation mark escaped so it reads as itself. A line's leading spaces
/// become no-break spaces (four of them would start a code block) and an empty line keeps its
/// place as one.
fn escape(out: &mut String, text: &str) {
    let lines: Vec<&str> = text.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        // The first line of a piece goes on from the piece before it.
        let starts_line = i > 0 || out.is_empty() || out.ends_with('\n');
        if i > 0 {
            out.push('\n');
        }
        let mut body = *line;
        if starts_line {
            body = line.trim_start_matches([' ', '\t']);
            if body.is_empty() && i + 1 < lines.len() {
                out.push('\u{a0}');
                continue;
            }
            out.extend(std::iter::repeat_n('\u{a0}', line.len() - body.len()));
        }
        for c in body.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
    }
}

fn markdown(text: &str, parts: &[Piece]) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for part in parts {
        match part {
            Piece::Plain(t) => escape(&mut out, t),
            Piece::Link(shown, url) => {
                out.push('[');
                escape(&mut out, shown);
                out.push_str("](<");
                escape(&mut out, url);
                out.push_str(">)");
            }
            Piece::Mention(t) => {
                out.push_str("**");
                escape(&mut out, t);
                out.push_str("**");
            }
        }
    }
    out
}

/// The message body for the conversation: links clickable, the people mentioned in bold,
/// everything else exactly as sent.
pub fn body(text: &str, mentions: &[PersonRef]) -> StyledText {
    let links = find_links(text);
    let named = mention_ranges(text, mentions, &links);
    if links.is_empty() && named.is_empty() {
        return StyledText::from_plain_text(text);
    }
    let parts = pieces(text, &links, &named);
    StyledText::from_markdown(&markdown(text, &parts))
        .unwrap_or_else(|_| StyledText::from_plain_text(text))
}

/// `text` exactly as given, with the byte range `bold` in bold (the letters a search matched).
/// A range that is empty or cuts a character leaves the text plain.
pub fn with_bold(text: &str, bold: Option<(usize, usize)>) -> StyledText {
    let Some((a, b)) = bold.filter(|&(a, b)| {
        a < b && b <= text.len() && text.is_char_boundary(a) && text.is_char_boundary(b)
    }) else {
        return StyledText::from_plain_text(text);
    };
    let parts = [
        Piece::Plain(&text[..a]),
        Piece::Mention(&text[a..b]),
        Piece::Plain(&text[b..]),
    ];
    StyledText::from_markdown(&markdown(text, &parts))
        .unwrap_or_else(|_| StyledText::from_plain_text(text))
}

/// A search snippet: the matched words in bold, everything else exactly as stored.
pub fn highlighted(parts: &[(String, bool)]) -> StyledText {
    let plain: String = parts.iter().map(|(t, _)| t.as_str()).collect();
    if !parts.iter().any(|(t, hit)| *hit && !t.trim().is_empty()) {
        return StyledText::from_plain_text(&plain);
    }
    let pieces: Vec<Piece> = parts
        .iter()
        .map(|(t, hit)| {
            if *hit && !t.trim().is_empty() {
                Piece::Mention(t)
            } else {
                Piece::Plain(t)
            }
        })
        .collect();
    StyledText::from_markdown(&markdown(&plain, &pieces))
        .unwrap_or_else(|_| StyledText::from_plain_text(&plain))
}

/// The text of a message without the `[image]`, `[document: name]` ... markers the backends put
/// in it, for a message whose attachments are drawn as cards. At most `count` markers go (one
/// per attachment), so a marker the sender typed beyond that stays.
pub fn strip_markers(text: &str, count: usize) -> String {
    fn is_marker(inner: &str) -> bool {
        matches!(
            inner,
            "image"
                | "video"
                | "audio"
                | "voice message"
                | "sticker"
                | "file"
                | "attachment"
                | "document"
        ) || inner.starts_with("document: ")
    }
    let mut left = count;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut removed = false;
    while left > 0 {
        let Some(open) = rest.find('[') else { break };
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        if is_marker(&after[..close]) {
            out.push_str(&rest[..open]);
            rest = &after[close + 1..];
            left -= 1;
            removed = true;
        } else {
            out.push_str(&rest[..=open]);
            rest = after;
        }
    }
    out.push_str(rest);
    if !removed {
        return text.to_string();
    }
    out.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_string()
}

/// `12 B`, `240 KB`, `1.5 MB`, `2.0 GB` (1 KB is 1024 bytes).
pub fn human_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    match bytes {
        0..KB => format!("{bytes} B"),
        KB..MB => format!("{} KB", bytes.div_ceil(KB).min(1023)),
        MB..GB => format!("{:.1} MB", bytes as f64 / MB as f64),
        _ => format!("{:.1} GB", bytes as f64 / GB as f64),
    }
}

fn kind_word(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "Image",
        MediaKind::Sticker => "Sticker",
        MediaKind::Video => "Video",
        MediaKind::Audio => "Audio",
        MediaKind::Document | MediaKind::Other => "File",
    }
}

/// What a file card calls the file: the sender's name for it, or its kind.
pub fn file_name(a: &Attachment) -> String {
    match a.name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(name) => name.to_string(),
        None => kind_word(a.kind).to_string(),
    }
}

/// The web links of `text`, in order, each checked as the link question checks them.
pub fn urls(text: &str) -> Vec<String> {
    find_links(text).into_iter().map(|l| l.url).collect()
}

/// What a file card shows under the name: the file type and the size, `PDF  184 KB`.
pub fn file_meta(a: &Attachment) -> String {
    let kind = a
        .name
        .as_deref()
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, ext)| ext)
        .filter(|ext| !ext.is_empty() && ext.len() <= 5 && ext.chars().all(char::is_alphanumeric))
        .map_or_else(|| kind_word(a.kind).to_string(), str::to_uppercase);
    match a.size {
        Some(size) => format!("{kind}  {}", human_size(size)),
        None => kind,
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::FetchRef;

    use super::*;

    fn urls(text: &str) -> Vec<String> {
        find_links(text).into_iter().map(|l| l.url).collect()
    }

    fn person(name: &str) -> PersonRef {
        PersonRef {
            id: "id".into(),
            name: name.into(),
        }
    }

    /// The shown text of a styled text, as the debug form prints it.
    fn shown(t: &StyledText) -> String {
        format!("{t:?}")
    }

    #[test]
    fn links_lose_trailing_punctuation_and_keep_balanced_brackets() {
        for (text, want) in [
            ("go to https://example.com.", "https://example.com"),
            ("(see https://example.com/page)", "https://example.com/page"),
            ("really? https://example.com/a?", "https://example.com/a"),
            (
                "read https://example.com/wiki/Rust_(language).",
                "https://example.com/wiki/Rust_(language)",
            ),
        ] {
            assert_eq!(urls(text), vec![want.to_string()], "{text}");
        }
    }

    #[test]
    fn a_url_followed_by_a_huge_run_of_brackets_is_trimmed_in_one_pass() {
        let text = format!("https://example.com/a{}", ")".repeat(200_000));
        let started = std::time::Instant::now();
        assert_eq!(urls(&text), vec!["https://example.com/a".to_string()]);
        let mixed = format!(
            "https://e.com/a({}{}",
            ")".repeat(100_000),
            "]".repeat(100_000)
        );
        assert_eq!(urls(&mixed), vec!["https://e.com/a()".to_string()]);
        assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
    }

    #[test]
    fn a_search_snippet_bolds_its_matched_words_and_nothing_else() {
        let parts = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|(t, h)| ((*t).to_string(), *h)).collect()
        };
        let plain = |t: &str| StyledText::from_plain_text(t);
        assert_eq!(
            highlighted(&parts(&[("no match here", false)])),
            plain("no match here")
        );
        assert_eq!(highlighted(&[]), plain(""));
        let bold = highlighted(&parts(&[
            ("see the ", false),
            ("budget", true),
            (" *draft* (v2)", false),
        ]));
        assert_eq!(
            bold,
            StyledText::from_markdown("see the **budget** \\*draft\\* \\(v2\\)").expect("markdown"),
            "markup in the text stays text"
        );
        // A match that is only spaces is not bold.
        assert_eq!(
            highlighted(&parts(&[("a", false), (" ", true), ("b", false)])),
            plain("a b")
        );
    }

    #[test]
    fn the_matched_letters_of_a_title_are_bold_and_a_bad_range_leaves_it_plain() {
        let plain = |t: &str| StyledText::from_plain_text(t);
        assert_ne!(
            with_bold("Alex Example", Some((2, 4))),
            plain("Alex Example")
        );
        let md = markdown("ab", &[Piece::Plain("a"), Piece::Mention("b")]);
        assert_eq!(md, "a**b**");
        assert_eq!(with_bold("Alex", None), plain("Alex"));
        assert_eq!(with_bold("Alex", Some((3, 3))), plain("Alex"));
        assert_eq!(with_bold("Alex", Some((0, 99))), plain("Alex"));
        let accented = "\u{e9}x";
        assert_eq!(
            with_bold(accented, Some((1, 2))),
            plain(accented),
            "cuts no character"
        );
    }

    #[test]
    fn only_web_links_are_found() {
        for text in [
            "javascript:alert(1)",
            "file:///C:/Windows/System32/calc.exe",
            "ftp://example.com/x",
            "xhttps://example.com",
            "https://",
        ] {
            assert!(find_links(text).is_empty(), "{text}");
        }
        assert_eq!(
            urls("javascript:alert(1) https://example.com/ok file:///x"),
            vec!["https://example.com/ok"]
        );
    }

    #[test]
    fn plain_text_stays_plain_and_keeps_its_marks() {
        let text = "*not bold* _nor this_ # no heading\n1. no list\n    no code [x](y)";
        let t = body(text, &[]);
        assert_eq!(t, StyledText::from_plain_text(text));
    }

    #[test]
    fn markdown_marks_around_a_link_are_text() {
        let text = "**see** https://example.com/a_b_c now *really*";
        let t = body(text, &[]);
        let dbg = shown(&t);
        assert!(dbg.contains("**see** "), "{dbg}");
        assert!(dbg.contains("https://example.com/a_b_c"), "{dbg}");
        assert!(dbg.contains(" now *really*"), "{dbg}");
        assert_ne!(
            t,
            StyledText::from_plain_text(text),
            "the link is marked up"
        );
    }

    #[test]
    fn an_entity_or_html_in_a_message_around_a_link_is_not_decoded() {
        let t = body("&amp; <b>x</b> https://example.com/?a=1&amp;b=2", &[]);
        let dbg = shown(&t);
        assert!(dbg.contains("&amp; <b>x</b> "), "{dbg}");
        assert!(dbg.contains("https://example.com/?a=1&amp;b=2"), "{dbg}");
    }

    #[test]
    fn lines_and_blank_lines_survive_the_markup() {
        let t = body("one\n\n   two https://example.com/x\nthree", &[]);
        let dbg = shown(&t);
        for want in ["one", "two ", "three"] {
            assert!(dbg.contains(want), "{want} in {dbg}");
        }
        // Three lines and the blank one between: four paragraphs.
        assert_eq!(dbg.matches("StyledTextParagraph").count(), 4, "{dbg}");
    }

    #[test]
    fn a_mention_is_found_between_spaces_and_not_inside_a_word() {
        let alex = [person("Alex Example")];
        assert_eq!(
            mention_ranges("hi @Alex Example, ok", &alex, &[]),
            vec![(3, 16)]
        );
        assert!(mention_ranges("hi x@Alex Example", &alex, &[]).is_empty());
        assert!(mention_ranges("hi @Alex Examples", &alex, &[]).is_empty());
        assert!(mention_ranges("nothing here", &alex, &[]).is_empty());
        let t = body("hi @Alex Example, ok", &alex);
        assert_ne!(t, StyledText::from_plain_text("hi @Alex Example, ok"));
    }

    #[test]
    fn a_mention_inside_a_link_is_left_alone() {
        let text = "https://example.com/@Alex";
        let links = find_links(text);
        assert!(mention_ranges(text, &[person("Alex")], &links).is_empty());
    }

    #[test]
    fn markers_go_once_per_attachment() {
        assert_eq!(strip_markers("[image] sunset", 1), "sunset");
        assert_eq!(strip_markers("[document: notes.txt] meeting", 1), "meeting");
        assert_eq!(strip_markers("[image] [image] [image]", 2), "[image]");
        assert_eq!(strip_markers("a [note] b", 1), "a [note] b");
        assert_eq!(strip_markers("[image]", 1), "");
    }

    #[test]
    fn sizes_and_file_cards() {
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(1_200), "2 KB");
        assert_eq!(human_size(88_000), "86 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        let mut a = Attachment {
            kind: MediaKind::Document,
            name: Some("report.docx".into()),
            mime: None,
            size: Some(88_000),
            fetch_ref: FetchRef::default(),
            open_url: None,
        };
        assert_eq!(file_meta(&a), "DOCX  86 KB");
        a.name = Some("noext".into());
        a.size = None;
        assert_eq!(file_meta(&a), "File");
        a.kind = MediaKind::Image;
        assert_eq!(file_meta(&a), "Image");
    }
}
