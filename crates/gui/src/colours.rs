//! The window's user colours: what the accent, the bubble fills and the chat background in
//! `[gui]` become in light and in dark, with the contrast maths (WCAG 2 relative luminance).
//!
//! The user never picks a text colour. For each fill the app takes light or dark text,
//! whichever reads better, so a picked fill keeps its colour in both modes; when neither reaches
//! 4.5:1 it steps the fill darker or lighter until one does. The accent is derived the same way: as an outline on the panes it holds 3:1, white
//! text on its solid form holds 4.5:1. Nothing here touches the window: `driver` copies the
//! results into `Theme`, which chooses the light or the dark set by its own `dark`.

use chatcli_core::settings::{accent_rgb, parse_hex, ChatPattern, GuiSettings, GUI_ACCENT_DEFAULT};

pub type Rgb = (u8, u8, u8);

pub const WHITE: Rgb = (255, 255, 255);
pub const BLACK: Rgb = (0, 0, 0);
/// Text on any fill.
pub const MIN_TEXT: f64 = 4.5;
/// An outline or a mark on a pane.
pub const MIN_EDGE: f64 = 3.0;
/// How much of the pattern's ink is in its darkest (or lightest) point, out of 255.
pub const PATTERN_ALPHA: u8 = 20;
/// The fill of an own bubble that has no colour of its own: this much accent over the pane.
const OWN_TINT: f64 = 0.12;
/// Fill steps toward black or white: 2 % each, so 50 reach the end.
const STEPS: u32 = 50;
/// Luminance where black and white text read equally well.
const MID_LUMINANCE: f64 = 0.179;

fn lin(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance, 0 (black) to 1 (white).
pub fn luminance(c: Rgb) -> f64 {
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// WCAG contrast ratio, 1 to 21, the same either way round.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `share` of `a` over the rest of `b` (as Slint's `a.mix(b, share)`).
pub fn mix(a: Rgb, b: Rgb, share: f64) -> Rgb {
    let m = |x: u8, y: u8| (f64::from(x) * share + f64::from(y) * (1.0 - share)).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

/// The surfaces and text colours of one mode: the values in `theme.slint`.
#[derive(Debug, Clone, Copy)]
pub struct Variant {
    pub dark: bool,
    pub main: Rgb,
    pub sidebar: Rgb,
    pub raised: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub faint: Rgb,
}

pub const LIGHT: Variant = Variant {
    dark: false,
    main: (0xff, 0xff, 0xff),
    sidebar: (0xf7, 0xf7, 0xf8),
    raised: (0xff, 0xff, 0xff),
    text: (0x0a, 0x0b, 0x0d),
    dim: (0x3f, 0x43, 0x4a),
    faint: (0x5f, 0x63, 0x6b),
};

pub const DARK: Variant = Variant {
    dark: true,
    main: (0x11, 0x12, 0x15),
    sidebar: (0x0d, 0x0e, 0x10),
    raised: (0x17, 0x18, 0x1c),
    text: (0xf5, 0xf6, 0xf7),
    dim: (0xb1, 0xb5, 0xbc),
    faint: (0x85, 0x8a, 0x93),
};

/// The accent colours of one mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// Outlines and marks: 3:1 on the panes.
    pub accent: Rgb,
    /// Behind white text: 4.5:1.
    pub solid: Rgb,
    /// A faint wash: the accent at `soft_alpha` out of 255.
    pub soft_alpha: u8,
    /// Links: text, 4.5:1 on the panes.
    pub link: Rgb,
    pub focus: Rgb,
    /// An accent mark read as text on the panes (the NEW label): 4.5:1.
    pub mark: Rgb,
}

/// What `theme.slint` has always had: the default accent draws exactly this.
const TODAY_LIGHT: Accent = Accent {
    accent: (0x4c, 0x56, 0xd4),
    solid: (0x4a, 0x53, 0xd0),
    soft_alpha: 0x14,
    link: (0x3f, 0x49, 0xc9),
    focus: (0x4c, 0x56, 0xd4),
    mark: (0x4c, 0x56, 0xd4),
};
const TODAY_DARK: Accent = Accent {
    accent: (0x8b, 0x93, 0xff),
    solid: (0x58, 0x62, 0xe0),
    soft_alpha: 0x1f,
    link: (0x9a, 0xa2, 0xff),
    focus: (0x8b, 0x93, 0xff),
    mark: (0x8b, 0x93, 0xff),
};

/// The colours of one surface the text sits on (a bubble, a row, the chat background).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The window uses these values. Otherwise `Theme` draws its own.
    pub set: bool,
    pub fill: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub faint: Rgb,
    pub link: Rgb,
    /// An accent mark or label on the surface: 4.5:1.
    pub mark: Rgb,
    pub hover: Rgb,
    pub selected: Rgb,
    pub edge: Rgb,
    /// A rule or outline drawn on the surface (day lines, chip and bubble edges): the theme's
    /// own border can vanish on a chosen colour (a pale fill in light mode).
    pub line: Rgb,
    /// The lowest text ratio on the surface, over text, dim, faint and link and every shade of
    /// the surface (hover, selected, the pattern).
    pub worst: f64,
}

/// The ink of the background pattern and its strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ink {
    pub colour: Rgb,
    pub alpha: u8,
}

/// Everything one mode needs.
#[derive(Debug, Clone, Copy)]
pub struct Set {
    pub accent: Accent,
    pub own: Look,
    pub other: Look,
    pub back: Look,
    /// None for the plain pattern.
    pub pattern: Option<Ink>,
}

#[derive(Debug, Clone, Copy)]
pub struct Colours {
    pub light: Set,
    pub dark: Set,
}

impl Colours {
    /// The lowest text ratio of any surface in either mode.
    pub fn worst(&self) -> f64 {
        [self.light, self.dark]
            .iter()
            .flat_map(|s| [s.own.worst, s.other.worst, s.back.worst])
            .fold(f64::MAX, f64::min)
    }
}

/// The pattern's ink over `fill`, and the lightest or darkest point it makes: what the text on
/// top of the pattern is held against.
pub fn pattern_ink(fill: Rgb) -> (Ink, Rgb) {
    let colour = if luminance(fill) >= MID_LUMINANCE {
        BLACK
    } else {
        WHITE
    };
    let point = mix(colour, fill, f64::from(PATTERN_ALPHA) / 255.0);
    (
        Ink {
            colour,
            alpha: PATTERN_ALPHA,
        },
        point,
    )
}

/// Side of the pattern's repeating square, in pixels.
pub const TILE: u32 = 24;

/// One repeat of the pattern as RGBA bytes (width, height, pixels): a 2 px dot in the middle, or
/// a 1 px line along the top and the left edge. None for the plain pattern.
pub fn tile(pattern: ChatPattern, ink: Ink) -> Option<(u32, u32, Vec<u8>)> {
    let on = |x: u32, y: u32| match pattern {
        ChatPattern::Plain => false,
        ChatPattern::Dots => (11..13).contains(&x) && (11..13).contains(&y),
        ChatPattern::Grid => x == 0 || y == 0,
    };
    if pattern == ChatPattern::Plain {
        return None;
    }
    let mut px = Vec::with_capacity((TILE * TILE * 4) as usize);
    for y in 0..TILE {
        for x in 0..TILE {
            let a = if on(x, y) { ink.alpha } else { 0 };
            px.extend_from_slice(&[ink.colour.0, ink.colour.1, ink.colour.2, a]);
        }
    }
    Some((TILE, TILE, px))
}

/// The first colour on the way from `start` toward `first`, then toward the other end, for
/// which `ok` holds.
fn adjust(start: Rgb, first: Rgb, ok: &dyn Fn(Rgb) -> bool) -> Option<Rgb> {
    let second = if first == BLACK { WHITE } else { BLACK };
    [first, second].into_iter().find_map(|end| {
        (0..=STEPS)
            .map(|k| mix(end, start, f64::from(k) * 0.02))
            .find(|c| ok(*c))
    })
}

/// A shade of the fill: `share` of the ink in it.
fn shade(fill: Rgb, ink: Rgb, share: f64) -> Rgb {
    mix(ink, fill, share)
}

/// The fill and the shades of it that text can sit on.
fn surfaces(fill: Rgb, ink: Rgb, extra: &dyn Fn(Rgb) -> Vec<Rgb>) -> Vec<Rgb> {
    let mut all = vec![fill, shade(fill, ink, 0.07), shade(fill, ink, 0.14)];
    all.extend(extra(fill));
    all
}

fn worst_on(ink: Rgb, on: &[Rgb]) -> f64 {
    on.iter()
        .map(|s| contrast(ink, *s))
        .fold(f64::MAX, f64::min)
}

/// A text colour for `fill`: the mode's `text` or the other ink, the fill stepped when neither
/// reads.
/// `link_from` and `mark_from` are the accent's link and outline of the mode.
fn look_for(
    fill_in: Rgb,
    v: &Variant,
    extra: &dyn Fn(Rgb) -> Vec<Rgb>,
    link_from: Rgb,
    mark_from: Rgb,
    set: bool,
) -> Option<Look> {
    let toward = if luminance(fill_in) > MID_LUMINANCE {
        WHITE
    } else {
        BLACK
    };
    // The other ink: white in the light mode, the light mode's dark text in the dark mode, so a
    // pale fill keeps its colour in the dark mode and gets dark text.
    let other = if v.dark { LIGHT.text } else { WHITE };
    // One step at a time toward the nearer end, then the same step toward the other, for the
    // few middling fills neither ink reads on.
    let away = if toward == WHITE { BLACK } else { WHITE };
    let (fill, ink) = (0..=STEPS).find_map(|k| {
        [toward, away].into_iter().find_map(|end| {
            let fill = mix(end, fill_in, f64::from(k) * 0.02);
            let (a, b) = (
                worst_on(v.text, &surfaces(fill, v.text, extra)),
                worst_on(other, &surfaces(fill, other, extra)),
            );
            let (ink, best) = if a >= b { (v.text, a) } else { (other, b) };
            (best >= MIN_TEXT).then_some((fill, ink))
        })
    })?;
    let on = surfaces(fill, ink, extra);
    let ok = |c: Rgb| worst_on(c, &on) >= MIN_TEXT;
    // The mode's own dim and faint text when they read here, else the ink faded toward the fill.
    let faded = |from: Rgb, start: f64| {
        std::iter::once(from)
            .filter(|_| ink == v.text)
            .chain((0..=25).map(|k| mix(ink, fill, (start + f64::from(k) * 0.01).min(1.0))))
            .find(|c| ok(*c))
            .unwrap_or(ink)
    };
    let dim = faded(v.dim, 0.80);
    let faint = faded(v.faint, 0.62);
    let link = [link_from, ink].into_iter().find(|c| ok(*c)).unwrap_or(ink);
    let mark = adjust(mark_from, ink, &ok).unwrap_or(ink);
    let worst = [ink, dim, faint, link]
        .iter()
        .map(|c| worst_on(*c, &on))
        .fold(f64::MAX, f64::min);
    Some(Look {
        set,
        fill,
        text: ink,
        dim,
        faint,
        link,
        mark,
        hover: shade(fill, ink, 0.07),
        selected: shade(fill, ink, 0.14),
        edge: dim,
        line: shade(fill, ink, 0.22),
        worst,
    })
}

/// The accent of one mode from the picked colour. The outline and the link hold on the panes.
/// What sits on a chosen background or bubble gets its own link and mark colours (`Look`): one
/// colour could not read on both white and a dark blue.
fn accent_for(pick: Rgb, v: &Variant) -> Option<Accent> {
    let darker = if v.dark { WHITE } else { BLACK };
    let outline = [v.main, v.sidebar];
    let accent = adjust(pick, darker, &|c| worst_on(c, &outline) >= MIN_EDGE)?;
    let solid = adjust(pick, BLACK, &|c| contrast(WHITE, c) >= MIN_TEXT)?;
    // The accent as text: 4.5:1 on every pane it can be read on, and on the tint of an own bubble.
    let tint = mix(accent, v.main, OWN_TINT);
    let texts = [v.main, v.sidebar, v.raised, tint];
    let link = adjust(accent, darker, &|c| worst_on(c, &texts) >= MIN_TEXT)?;
    Some(Accent {
        accent,
        solid,
        soft_alpha: if v.dark { 0x1f } else { 0x14 },
        link,
        focus: accent,
        // As text on a pane the outline's 3:1 is not enough; the link colour holds 4.5:1.
        mark: link,
    })
}

fn set_for(g: &GuiSettings, v: &Variant) -> Option<Set> {
    let today = if v.dark { TODAY_DARK } else { TODAY_LIGHT };
    let custom_back = parse_hex(&g.chat_background);
    let back_fill = custom_back.unwrap_or(v.main);
    let patterned = g.chat_pattern != ChatPattern::Plain;
    let extra = |fill: Rgb| -> Vec<Rgb> {
        if patterned {
            vec![pattern_ink(fill).1]
        } else {
            Vec::new()
        }
    };
    let default_accent = g.accent == GUI_ACCENT_DEFAULT;
    let back_set = custom_back.is_some() || patterned;
    let accent = if default_accent {
        today
    } else {
        accent_for(accent_rgb(&g.accent)?, v)?
    };
    let back = look_for(back_fill, v, &extra, accent.link, accent.accent, back_set)?;
    let none = |_: Rgb| Vec::new();
    let own_explicit = parse_hex(&g.bubble_own);
    let own_fill = own_explicit.unwrap_or_else(|| mix(accent.accent, v.main, OWN_TINT));
    let own = look_for(
        own_fill,
        v,
        &none,
        accent.link,
        accent.accent,
        own_explicit.is_some() || !default_accent,
    )?;
    let other_explicit = parse_hex(&g.bubble_other);
    let other = look_for(
        other_explicit.unwrap_or(v.raised),
        v,
        &none,
        accent.link,
        accent.accent,
        other_explicit.is_some(),
    )?;
    Some(Set {
        accent,
        own,
        other,
        back,
        pattern: patterned.then(|| pattern_ink(back.fill).0),
    })
}

/// The colours of the settings in both modes, or None when a pick cannot be made readable.
pub fn derive(g: &GuiSettings) -> Option<Colours> {
    Some(Colours {
        light: set_for(g, &LIGHT)?,
        dark: set_for(g, &DARK)?,
    })
}

/// The sentence for a pick that cannot be made readable.
pub const UNREADABLE: &str = "UNREADABLE - pick a colour that is lighter or darker";

/// The note under the sample: the lowest text ratio, rounded down to one decimal.
pub fn ratio_note(c: &Colours) -> String {
    let w = (c.worst() * 10.0).floor() / 10.0;
    format!("Text {w:.1}:1 or better")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(accent: &str, own: &str, other: &str, back: &str, p: ChatPattern) -> GuiSettings {
        GuiSettings {
            accent: accent.to_string(),
            bubble_own: own.to_string(),
            bubble_other: other.to_string(),
            chat_background: back.to_string(),
            chat_pattern: p,
            ..GuiSettings::default()
        }
    }

    #[test]
    fn contrast_matches_the_wcag_figures() {
        assert!((contrast(BLACK, WHITE) - 21.0).abs() < 1e-9);
        assert!((contrast(WHITE, WHITE) - 1.0).abs() < 1e-9);
        // #767676 on white is the usual 4.54:1 example.
        assert!((contrast((0x76, 0x76, 0x76), WHITE) - 4.54).abs() < 0.01);
    }

    const ACCENTS: [&str; 9] = [
        "#f8f8f8", "#050505", "#ffff00", "#0000ff", "#808080", "#ff0000", "#00ff00", "#4a53d0",
        "#7a5c1e",
    ];
    const FILLS: [&str; 7] = [
        "", "#ffffff", "#000000", "#808080", "#ffff00", "#0000ff", "#7a7a7a",
    ];

    fn check_set(v: &Variant, s: &Set, what: &str) {
        // The accent is an outline on the panes.
        for pane in [v.main, v.sidebar] {
            assert!(
                contrast(s.accent.accent, pane) >= MIN_EDGE,
                "{what}: accent on a pane"
            );
        }
        assert!(
            contrast(WHITE, s.accent.solid) >= MIN_TEXT,
            "{what}: white on solid"
        );
        for pane in [v.main, v.sidebar, v.raised] {
            assert!(
                contrast(s.accent.link, pane) >= MIN_TEXT,
                "{what}: link on a pane"
            );
            assert!(
                contrast(s.accent.mark, pane) >= MIN_TEXT,
                "{what}: mark on a pane"
            );
        }
        for (name, look) in [("own", s.own), ("other", s.other), ("back", s.back)] {
            for (c, word) in [
                (look.text, "text"),
                (look.dim, "dim"),
                (look.faint, "faint"),
            ] {
                for on in [look.fill, look.hover, look.selected] {
                    assert!(
                        contrast(c, on) >= MIN_TEXT,
                        "{what}: {name} {word} on a shade"
                    );
                }
            }
            assert!(
                contrast(look.link, look.fill) >= MIN_TEXT,
                "{what}: {name} link"
            );
            // A reaction of yours sits on the selected shade.
            for on in [look.fill, look.selected] {
                assert!(contrast(look.mark, on) >= MIN_TEXT, "{what}: {name} mark");
            }
            assert!(look.worst >= MIN_TEXT, "{what}: {name} worst");
            let other = if v.dark { LIGHT.text } else { WHITE };
            assert!(
                [v.text, other].contains(&look.text),
                "{what}: {name} text is one of the two inks"
            );
        }
    }

    #[test]
    fn a_pale_fill_keeps_its_colour_in_the_dark_mode() {
        for fill in ["#ece6d4", "#dfe9e0", "#ffffff"] {
            let g = settings(GUI_ACCENT_DEFAULT, fill, fill, fill, ChatPattern::Plain);
            let c = derive(&g).unwrap();
            let picked = parse_hex(fill).unwrap();
            for look in [c.dark.own, c.dark.other, c.dark.back] {
                assert_eq!(look.fill, picked, "{fill} in the dark mode");
                assert_eq!(look.text, LIGHT.text, "{fill} gets dark text");
            }
        }
    }

    #[test]
    fn day_lines_and_edges_show_on_a_pale_background_in_both_modes() {
        // The light theme's own border is a pale grey: on a pale chosen background it vanished.
        for fill in ["#dfe9e0", "#ece6d4", "#f5f5f5", "#ffffff", "#1e3a5f"] {
            let g = settings(GUI_ACCENT_DEFAULT, fill, fill, fill, ChatPattern::Dots);
            let c = derive(&g).unwrap();
            for (mode, back) in [("light", c.light.back), ("dark", c.dark.back)] {
                let r = contrast(back.line, back.fill);
                assert!(r >= 1.4, "{fill} {mode}: line {r:.2}:1 on its background");
            }
        }
    }

    #[test]
    fn every_accent_and_fill_reads_in_light_and_dark() {
        for accent in ACCENTS {
            for fill in FILLS {
                for pattern in [ChatPattern::Plain, ChatPattern::Dots] {
                    let g = settings(accent, fill, fill, fill, pattern);
                    let what = format!("accent {accent} fill {fill:?} {pattern:?}");
                    let c = derive(&g).unwrap_or_else(|| panic!("{what}: refused"));
                    check_set(&LIGHT, &c.light, &what);
                    check_set(&DARK, &c.dark, &what);
                }
            }
        }
    }

    #[test]
    fn the_marks_hold_on_any_chosen_background() {
        for accent in ACCENTS {
            for fill in ["#ffffff", "#000000", "#808080", "#123456", "#0000ff"] {
                let g = settings(accent, "", "", fill, ChatPattern::Plain);
                let c = derive(&g).unwrap();
                for s in [c.light, c.dark] {
                    assert!(
                        contrast(s.back.mark, s.back.fill) >= MIN_TEXT,
                        "accent {accent} on {fill}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_pick_that_reads_is_left_alone() {
        let g = settings("#7a5c1e", "#ffffff", "", "#ffffff", ChatPattern::Plain);
        let c = derive(&g).unwrap();
        assert_eq!(c.light.own.fill, (255, 255, 255));
        assert_eq!(c.light.own.text, LIGHT.text);
        assert_eq!(c.light.own.dim, LIGHT.dim);
    }

    #[test]
    fn white_text_is_chosen_on_a_dark_fill_and_a_middling_fill_is_stepped() {
        let g = settings("indigo", "#101820", "", "", ChatPattern::Plain);
        let c = derive(&g).unwrap();
        assert_eq!(c.light.own.text, WHITE);
        let g = settings("indigo", "#808080", "", "", ChatPattern::Plain);
        let c = derive(&g).unwrap();
        assert_ne!(c.light.own.fill, (0x80, 0x80, 0x80), "stepped");
        assert!(c.light.own.worst >= MIN_TEXT);
    }

    #[test]
    fn the_pattern_keeps_text_readable_at_its_darkest_and_lightest_point() {
        for fill in [
            "", "#ffffff", "#000000", "#808080", "#ffff00", "#0000ff", "#334455",
        ] {
            for pattern in [ChatPattern::Dots, ChatPattern::Grid] {
                let c = derive(&settings("indigo", "", "", fill, pattern)).unwrap();
                for s in [&c.light, &c.dark] {
                    let ink = s.pattern.expect("a pattern");
                    let point = mix(ink.colour, s.back.fill, f64::from(ink.alpha) / 255.0);
                    for text in [s.back.text, s.back.dim, s.back.faint, s.back.link] {
                        assert!(contrast(text, s.back.fill) >= MIN_TEXT);
                        assert!(contrast(text, point) >= MIN_TEXT, "fill {fill:?}");
                    }
                    assert!(s.back.set, "a pattern marks the background as set");
                }
            }
        }
        assert!(derive(&GuiSettings::default())
            .unwrap()
            .light
            .pattern
            .is_none());
    }

    #[test]
    fn the_default_accent_is_what_the_window_had() {
        let c = derive(&GuiSettings::default()).unwrap();
        assert_eq!(c.light.accent, TODAY_LIGHT);
        assert_eq!(c.dark.accent, TODAY_DARK);
        for s in [c.light, c.dark] {
            assert!(!s.own.set && !s.other.set && !s.back.set);
        }
        // Every look of the plain window already holds.
        assert!(c.worst() >= MIN_TEXT);
        // A custom accent moves the own bubble, a bubble fill that is typed marks it chosen.
        let c = derive(&settings("teal", "", "", "", ChatPattern::Plain)).unwrap();
        assert!(c.light.own.set && !c.light.other.set && !c.light.back.set);
    }

    #[test]
    fn a_tile_has_the_ink_only_where_the_pattern_is() {
        let ink = Ink {
            colour: BLACK,
            alpha: PATTERN_ALPHA,
        };
        assert!(tile(ChatPattern::Plain, ink).is_none());
        for (p, drawn) in [(ChatPattern::Dots, 4), (ChatPattern::Grid, 47)] {
            let (w, h, px) = tile(p, ink).unwrap();
            assert_eq!(px.len() as u32, w * h * 4);
            let inked = px.chunks(4).filter(|c| c[3] != 0).count();
            assert_eq!(inked, drawn, "{p:?}");
            assert!(px.chunks(4).all(|c| c[3] == 0 || c[3] == PATTERN_ALPHA));
        }
    }

    #[test]
    fn the_note_rounds_down() {
        let c = derive(&GuiSettings::default()).unwrap();
        let note = ratio_note(&c);
        assert!(
            note.starts_with("Text ") && note.ends_with(":1 or better"),
            "{note}"
        );
    }
}
