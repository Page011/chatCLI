//! Text helpers every front end needs: grapheme clusters, display width (the terminal's
//! columns, also the measure toasts are cut to) and cleaning text that came from the network.
//!
//! Everything that measures or cuts text works on grapheme clusters (what a user sees as one
//! character: a flag, a family of emoji joined by ZWJ, a letter plus its accent) and takes each
//! cluster's width from the whole cluster string, so a flag is never counted as 4 columns and a
//! family is never cut in half. All helpers are pure.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The grapheme clusters of `s`, in order.
pub fn graphemes(s: &str) -> unicode_segmentation::Graphemes<'_> {
    s.graphemes(true)
}

/// Columns one cluster takes, measured on the whole cluster (emoji presentation counts as 2).
pub fn cluster_width(g: &str) -> usize {
    UnicodeWidthStr::width(g)
}

/// Display width of a string in terminal columns: the sum of its clusters' widths.
pub fn display_width(s: &str) -> usize {
    // Printable ASCII is one column a byte: skips the cluster walk for most message text.
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return s.len();
    }
    graphemes(s).map(cluster_width).sum()
}

/// Cuts `s` to at most `max` columns, ending in an ellipsis when something was removed. Never
/// cuts inside a cluster.
pub fn truncate(s: &str, max: usize) -> String {
    if display_width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for g in graphemes(s) {
        let w = cluster_width(g);
        if used + w + 1 > max {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out.push('\u{2026}');
    out
}

/// Bidi overrides and isolates: text from the network must never reorder the screen.
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// One-line text from the network: control characters become spaces (a message must never
/// be able to send terminal escape codes) and bidi overrides are dropped (they reorder
/// the screen).
pub fn clean_line(s: &str) -> String {
    s.chars()
        .filter(|c| !is_bidi_control(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Message text: like `clean_line` but keeps newlines, normalising CRLF.
pub fn clean_msg(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|c| !is_bidi_control(*c))
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect()
}
