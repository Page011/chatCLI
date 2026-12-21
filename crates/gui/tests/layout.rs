//! A layout check on the whole window, headless: nothing may be cut off by the window's edge or
//! by another element. Scenes with the awkward content (long titles and names, one long word or
//! address, wide emoji) and every overlay and settings page are laid out at the smallest window,
//! at 1280x800 and at 1920x1080, at scale 1 and 1.5, and at zoom 80 and 200 (the setting [gui]
//! zoom; the smallest window at that zoom, and 1920x1080), each in both message layouts (the list and
//! the bubbles), then again with the network column thin and with the chat list narrow (only
//! the avatars), hidden, and at its widest, and every element that says what it is to a
//! screen reader (text, buttons, rows, boxes, switches, sliders, pictures) is held to three rules:
//!
//! 1. It lies inside the window, and inside the visible part of the scrolling area it sits in
//!    (a row that has scrolled out is fine, one that sticks out sideways is not).
//! 2. No two controls overlap, and no control lies over text that is not its own.
//! 3. Menus, dialogs and the other boxes that open over the window sit wholly inside it.
//!
//! A failure names the scene, the size, the rule, the element's words and its place and size.

use std::collections::HashSet;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, Orientation};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalSize, ModelRc, SharedString, StyledText, VecModel};

include!(concat!(env!("OUT_DIR"), "/window.rs"));

/// The smallest window the app allows (`min-width` and `min-height` of `MainWindow`), then two
/// common sizes. Logical pixels.
const SIZES: [(f32, f32); 3] = [(760.0, 480.0), (1280.0, 800.0), (1920.0, 1080.0)];

/// How the two resizable columns are set for a run: the network column thin or not, and the
/// chat list's width in pixels (280 is the default, 72 the avatars, 0 hidden, 480 the widest).
#[derive(Clone, Copy)]
struct Columns {
    name: &'static str,
    thin: bool,
    list: f32,
}

const DEFAULT_COLUMNS: Columns = Columns {
    name: "",
    thin: false,
    list: 280.0,
};

/// The other settings of the columns, each run on top of the two message layouts. The widest
/// list is only worth the smallest window: the conversation is narrowest there.
fn column_variants(size: (f32, f32)) -> Vec<Columns> {
    let mut v = vec![
        Columns {
            name: "with a thin network column",
            thin: true,
            list: 280.0,
        },
        Columns {
            name: "with the chat list as avatars",
            thin: false,
            list: 72.0,
        },
        Columns {
            name: "with the chat list hidden",
            thin: false,
            list: 0.0,
        },
    ];
    if size == SIZES[0] {
        v.push(Columns {
            name: "with the chat list at 480",
            thin: false,
            list: 480.0,
        });
    }
    v
}

const LONG_TITLE: &str = "Quarterly financial planning working group for the Northern Beaches and Hunter regions (finance, operations, procurement)";
const LONG_SENDER: &str = "Alexandria Montgomery-Featherstonehaugh the Third of Westminster";
const LONG_URL: &str = "https://example.com/a/very/long/path/that/never/ends/and/has/no/spaces/at/all?query=string&more=params&and=more#fragment-with-more-text";
const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
const LONG_PATH: &str = "C:\\Users\\Someone With A Long Name\\AppData\\Roaming\\chatcli\\a-folder-name-that-goes-on\\chatcli-settings-file.toml";

fn s(text: &str) -> SharedString {
    text.into()
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn long_word() -> String {
    "Supercalifragilisticexpialidocious".repeat(4)
}

// ---- the data a scene is made of ----

fn nets() -> Vec<NetTab> {
    let tab = |key: &str, label: &str, unread: i32, status: &str, tone: &str| NetTab {
        key: s(key),
        label: s(label),
        initials: s(&label[..1]),
        tint: slint::Color::from_rgb_u8(88, 98, 224),
        unread,
        mention: unread > 5,
        status: s(status),
        tone: s(tone),
    };
    vec![
        tab("teams", "Teams", 1234, "NOT LIVE", "warn"),
        tab("whatsapp", "WhatsApp", 12, "SIGN-IN NEEDED", "danger"),
    ]
}

fn chat(id: &str, title: &str, preview: &str, unread: i32) -> ChatRow {
    ChatRow {
        id: s(id),
        title: s(title),
        preview: s(preview),
        time: s("Yesterday"),
        initials: s("Q"),
        tint: slint::Color::from_rgb_u8(40, 140, 100),
        unread,
        mention: unread > 3,
        muted: unread == 0,
        muted_note: s(if unread == 0 {
            "Muted until Tue 14:00"
        } else {
            ""
        }),
        group: true,
        ..Default::default()
    }
}

fn chats() -> Vec<ChatRow> {
    let mut v = vec![ChatRow {
        section: s("Pinned"),
        ..Default::default()
    }];
    v.push(chat("c1", LONG_TITLE, LONG_URL, 120));
    v.push(chat("c2", &long_word(), &long_word(), 3));
    v.push(chat("c3", LONG_SENDER, "Short", 0));
    v.push(ChatRow {
        section: s("Chats"),
        ..Default::default()
    });
    for i in 0..30 {
        v.push(chat(
            &format!("d{i}"),
            &format!("Chat number {i} {FAMILY}"),
            "An ordinary preview of the last message in this chat",
            i % 3,
        ));
    }
    v
}

fn msg(id: &str, head: bool, sender: &str, text: &str) -> MsgRow {
    MsgRow {
        kind: s("msg"),
        id: s(id),
        can_reply: true,
        can_react: true,
        can_edit: true,
        can_delete: true,
        head,
        sender: s(sender),
        initials: s("A"),
        tint: slint::Color::from_rgb_u8(180, 60, 90),
        time: s("10:42"),
        has_text: true,
        body: StyledText::from_plain_text(text),
        ..Default::default()
    }
}

/// An audio card as the app builds it: `play` is "idle", "loading", "playing", "paused" or
/// "failed".
fn audio_card(name: &str, voice: bool, play: &str, progress: f32, clock: &str) -> FileCard {
    let failed = play == "failed";
    FileCard {
        name: s(name),
        meta: s("OGG  20 KB"),
        state: s(if failed { "failed" } else { "idle" }),
        note: s(if failed { "FAILED - cannot play" } else { "" }),
        audio: true,
        voice,
        play: s(play),
        progress,
        clock: s(clock),
        speed: s("1.5x"),
        ..Default::default()
    }
}

fn messages() -> Vec<MsgRow> {
    let reactions: Vec<Reaction> = (0..18)
        .map(|i| Reaction {
            emoji: s(if i % 2 == 0 { "\u{1F389}" } else { FAMILY }),
            count: 100 + i,
            mine: i % 3 == 0,
        })
        .collect();
    let card = |name: &str, state: &str, note: &str, browser: bool| FileCard {
        name: s(name),
        meta: s("PDF  184 KB"),
        state: s(state),
        note: s(note),
        browser,
        ..Default::default()
    };
    vec![
        MsgRow {
            kind: s("day"),
            label: s("Today"),
            ..Default::default()
        },
        msg("m1", true, LONG_SENDER, "A short message."),
        msg("m2", false, LONG_SENDER, &format!("A long unbroken word: {}", long_word())),
        msg("m3", true, "Sam", &format!("An address that does not wrap: {LONG_URL}")),
        MsgRow {
            reply_sender: s(LONG_SENDER),
            reply_text: s(LONG_URL),
            ..msg("m4", true, "Sam", "Replying to a long one.")
        },
        MsgRow {
            reactions: model(reactions),
            edited: true,
            ..msg("m5", true, "Jo", &format!("Wide emoji {FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}{FAMILY}"))
        },
        MsgRow {
            files: model(vec![
                card(&format!("{}.pdf", long_word()), "idle", "", false),
                card("expired.png", "failed", "FAILED - MEDIA EXPIRED, ask them to send it again", false),
                card("report.docx", "browser", "Open this one in the browser, it lives in OneDrive", true),
            ]),
            state: s("failed"),
            fail_reason: s("The network refused it, and this reason is a long one on purpose"),
            ..msg("m6", true, "Me", "")
        },
        MsgRow {
            kind: s("new"),
            ..Default::default()
        },
        MsgRow {
            state: s("pending"),
            progress: s("Uploading 45% of a rather large file"),
            mine: true,
            ..msg("m7", true, "Me", "Selected, with the toolbar over it")
        },
        // No send state here: in the list layout a state row beside a word this long is cut by
        // the pane's edge (the word itself does not wrap).
        MsgRow {
            mine: true,
            ..msg("m8", true, "Me", &format!("Mine, with a long unbroken word: {}", long_word()))
        },
        MsgRow {
            mine: true,
            state: s("read"),
            reactions: model(vec![Reaction { emoji: s(FAMILY), count: 2, mine: true }]),
            ..msg("m9", false, "Me", "Mine again, in the same run.")
        },
        MsgRow {
            files: model(vec![FileCard {
                name: s("photo.png"),
                state: s("thumb"),
                thumb_w: 640,
                thumb_h: 360,
                ..Default::default()
            }]),
            ..msg("m10", true, "Sam", "A picture with a caption")
        },
        MsgRow {
            mine: true,
            edited: true,
            state: s("sent"),
            reply_id: s("m3"),
            reply_sender: s(LONG_SENDER),
            reply_text: s(LONG_URL),
            ..msg("m11", true, "Me", "Mine, quoting a long one.")
        },
        // Audio: a voice note playing at 1.5x, a file with a name too long for the card, a
        // download, a pause at the end of an hour-long file, and one that cannot be played.
        MsgRow {
            files: model(vec![
                audio_card("Voice message", true, "playing", 0.4, "0:12 / 0:31"),
                audio_card(&format!("{}.mp3", long_word()), false, "paused", 0.97, "1:02:03 / 1:03:00"),
                audio_card("Voice message", true, "loading", 0.0, "Downloading..."),
                audio_card(&format!("{}.m4a", long_word()), false, "failed", 0.0, ""),
            ]),
            ..msg("m12", true, "Sam", "")
        },
        // Stickers: one received, one of yours and one not loaded yet (its placeholder). No
        // bubble, the time under the picture.
        MsgRow {
            sticker: true,
            has_text: false,
            files: model(vec![sticker_card("thumb")]),
            ..msg("m13", true, "Sam", "")
        },
        MsgRow {
            sticker: true,
            has_text: false,
            mine: true,
            state: s("sent"),
            files: model(vec![sticker_card("thumb")]),
            ..msg("m14", true, "Me", "")
        },
        MsgRow {
            sticker: true,
            has_text: false,
            files: model(vec![sticker_card("idle")]),
            ..msg("m15", true, "Sam", "")
        },
    ]
}

/// A sticker as the app builds it: loaded (`thumb`, 280 px square, drawn at half that) or the
/// placeholder card (`idle`).
fn sticker_card(state: &str) -> FileCard {
    FileCard {
        name: s("Sticker"),
        meta: s("9 KB"),
        state: s(state),
        note: s(if state == "idle" { "Click to load" } else { "" }),
        picture: true,
        thumb_w: if state == "thumb" { 280 } else { 0 },
        thumb_h: if state == "thumb" { 280 } else { 0 },
        sticker: true,
        ..Default::default()
    }
}

/// A one-to-one chat, mostly yours: every send state, a picture of your own, a failed send.
fn own_messages() -> Vec<MsgRow> {
    let mine = |id: &str, head: bool, state: &str, text: &str| MsgRow {
        mine: true,
        state: s(state),
        ..msg(id, head, "Me", text)
    };
    vec![
        MsgRow {
            kind: s("day"),
            label: s("Today"),
            ..Default::default()
        },
        msg("o1", true, "Sam", "Are you there?"),
        mine("o2", true, "read", "Yes."),
        mine(
            "o3",
            false,
            "delivered",
            &format!("{} and more words after it", &long_word()[..40]),
        ),
        mine("o4", false, "sent", "ok"),
        MsgRow {
            files: model(vec![audio_card(
                "Voice message",
                true,
                "playing",
                0.6,
                "0:19 / 0:31",
            )]),
            ..mine("o4a", true, "delivered", "")
        },
        MsgRow {
            files: model(vec![FileCard {
                name: s("mine.png"),
                state: s("thumb"),
                thumb_w: 900,
                thumb_h: 200,
                ..Default::default()
            }]),
            ..mine("o5", true, "delivered", "")
        },
        MsgRow {
            fail_reason: s("The network refused it, and this reason is a long one on purpose"),
            ..mine("o6", true, "failed", "This one did not go")
        },
        MsgRow {
            progress: s("Uploading 45% of a rather large file"),
            ..mine("o7", true, "pending", "Going now")
        },
    ]
}

fn members(n: usize) -> Vec<MemberRow> {
    (0..n)
        .map(|i| MemberRow {
            name: s(if i % 2 == 0 { LONG_SENDER } else { "Sam" }),
            initials: s("M"),
            tint: slint::Color::from_rgb_u8(40, 140, 100),
            // Every third one has an About line, some of them far too long.
            about: s(match i % 3 {
                0 => "",
                1 => "At the office",
                _ => LONG_URL,
            }),
            you: i == 0,
            ..Default::default()
        })
        .collect()
}

/// The Media tab: a month heading and rows of four squares, the last row of a month short.
fn media_rows(months: usize) -> Vec<PanelMediaRow> {
    let mut rows = Vec::new();
    let mut index = 0;
    for m in 0..months {
        rows.push(PanelMediaRow {
            heading: s(&format!("Month number {m} of the year 2026")),
            cells: model(Vec::new()),
        });
        for per_row in [4, 4, 1 + m % 4] {
            let cells = (0..per_row)
                .map(|_| {
                    index += 1;
                    PanelCell {
                        index,
                        // Some squares have their picture, some the type icon.
                        thumb: Default::default(),
                        has_thumb: false,
                        video: index % 5 == 0,
                        label: s(&format!("Picture, {LONG_SENDER}  Yesterday")),
                    }
                })
                .collect();
            rows.push(PanelMediaRow {
                heading: s(""),
                cells: model(cells),
            });
        }
    }
    rows
}

fn doc_rows(n: usize) -> Vec<PanelDocRow> {
    (0..n)
        .map(|i| PanelDocRow {
            index: i as i32,
            name: s(&format!("{}.pdf", long_word())),
            meta: s("PDF  184 KB"),
            who: s(&format!("{LONG_SENDER}  Yesterday")),
        })
        .collect()
}

fn link_rows(n: usize) -> Vec<PanelLinkRow> {
    (0..n)
        .map(|i| PanelLinkRow {
            index: i as i32,
            url: s(LONG_URL),
            who: s(&format!("{LONG_SENDER}  Yesterday")),
        })
        .collect()
}

/// The side panel open on `tab` with its list `ready`.
fn panel(w: &MainWindow, tab: &str) {
    base(w);
    w.set_panel_open(true);
    w.set_panel_tab(s(tab));
    w.set_panel_state(s("ready"));
}

fn pref(
    id: &str,
    name: &str,
    note: &str,
    kind: &str,
    value: &str,
    options: &[&str],
    error: &str,
) -> PrefRow {
    PrefRow {
        id: s(id),
        name: s(name),
        note: s(note),
        kind: s(kind),
        value: s(value),
        options: model(options.iter().map(|o| s(o)).collect()),
        swatches: model(Vec::new()),
        error: s(error),
    }
}

/// A colour row: the accent has presets (names and swatches), the others only a box.
fn colour_pref(id: &str, name: &str, value: &str, presets: &[&str], error: &str) -> PrefRow {
    let mut row = pref(
        id,
        name,
        "A preset, or type #rrggbb.",
        "colour",
        value,
        presets,
        error,
    );
    row.swatches = model(
        (0..presets.len())
            .map(|i| slint::Color::from_rgb_u8(40 + 20 * i as u8, 90, 160 - 10 * i as u8))
            .collect(),
    );
    row
}

fn pref_rows(page: &str) -> Vec<PrefRow> {
    match page {
        "Appearance" => vec![
            pref(
                "gui.theme",
                "Theme",
                "System follows Windows.",
                "choice",
                "Light",
                &["Dark", "Light", "System"],
                "",
            ),
            pref(
                "gui.radius",
                "Corner radius",
                "Every corner in the app. 0 is square.",
                "slider",
                "5",
                &[],
                "",
            ),
            pref(
                "gui.motion",
                "Motion",
                "Fades and slides. System follows Windows animation effects.",
                "choice",
                "System",
                &["System", "On", "Off"],
                "",
            ),
            pref(
                "gui.zoom",
                "Zoom",
                "Text, spacing and controls. The keys are on the Keys page.",
                "zoom",
                "120",
                &["80", "200"],
                "INVALID - use 80 to 200 in steps of 10",
            ),
            colour_pref(
                "gui.accent",
                "Accent",
                "#d97706",
                &[
                    "indigo", "blue", "teal", "green", "olive", "bronze", "plum", "purple",
                    "graphite",
                ],
                "",
            ),
            colour_pref("gui.bubble_own", "My messages", "#1e3a5f", &[], ""),
            colour_pref(
                "gui.bubble_other",
                "Other messages",
                "#12",
                &[],
                "INVALID - use a colour like #4a53d0",
            ),
            colour_pref("gui.chat_background", "Chat background", "", &[], ""),
            pref(
                "gui.chat_pattern",
                "Pattern",
                "Drawn faintly behind the messages.",
                "choice",
                "Dots",
                &["Plain", "Dots", "Grid"],
                "",
            ),
            pref(
                "gui.reset_colours",
                "Reset colours",
                "Accent, messages and background.",
                "action",
                "Reset",
                &[],
                "",
            ),
        ],
        "Layout" => vec![
            pref(
                "gui.preset",
                "Preset",
                "Sets the rows below. Change one and this reads Custom.",
                "choice",
                "Custom",
                &["Classic", "Compact", "Grouped"],
                "",
            ),
            pref(
                "gui.chat_sections",
                "Chat sections",
                "On: the list in groups (Pinned, Unread, Groups, Direct) that fold.",
                "choice",
                "Off",
                &["Off", "On"],
                "",
            ),
            pref(
                "gui.side_panel",
                "Side panel",
                "Open: beside every chat when the window is wide enough.",
                "choice",
                "Closed",
                &["Closed", "Open"],
                "",
            ),
            pref(
                "gui.top_bar",
                "Top bar",
                "On: a search field across the top. Hides Find a chat.",
                "choice",
                "Off",
                &["Off", "On"],
                "",
            ),
            pref(
                "gui.density",
                "Density",
                "Compact: one-line chats, tighter messages, small avatars.",
                "choice",
                "Comfortable",
                &["Comfortable", "Compact"],
                "",
            ),
            pref(
                "layout.time_format",
                "Time format",
                "24h or 12h.",
                "choice",
                "24h",
                &["24h", "12h"],
                "",
            ),
            pref(
                "layout.date_order",
                "Date order",
                "Day, month and year.",
                "choice",
                "YYYY-MM-DD",
                &["DD/MM/YY", "MM/DD/YY", "YYYY-MM-DD"],
                "",
            ),
        ],
        "Notifications" => vec![
            pref(
                "notifications.enabled",
                "Enabled",
                "Desktop toasts for new messages.",
                "toggle",
                "on",
                &[],
                "",
            ),
            pref(
                "notifications.preview",
                "Preview",
                "Off or Sender: no message text in toasts.",
                "choice",
                "Full",
                &["Off", "Sender", "Full"],
                "",
            ),
            pref(
                "notifications.sound",
                "Sound",
                "Play a sound.",
                "toggle",
                "off",
                &[],
                "",
            ),
        ],
        "Media" => vec![
            pref(
                "media.cache_max_mb",
                "Cache size (MB)",
                "1 to 100000. Used at the next download or start.",
                "number",
                "200",
                &[],
                "",
            ),
            pref(
                "media.retention_days",
                "Keep files (days)",
                "1 to 3650. Used at the next download or start.",
                "number",
                "30",
                &[],
                "INVALID - use a whole number from 1 to 3650",
            ),
            pref(
                "media.max_file_mb",
                "Largest file (MB)",
                "1 to 2048, not above the cache size.",
                "number",
                "25",
                &[],
                "INVALID - must not be above the cache size (24 MB), which is a long sentence",
            ),
        ],
        "Teams" => vec![
            pref(
                "teams.files_read",
                "File downloads",
                "Needs a new sign-in.",
                "toggle",
                "off",
                &[],
                "",
            ),
            pref(
                "teams.files_write",
                "Sending files",
                "Through your OneDrive. Needs a new sign-in.",
                "toggle",
                "on",
                &[],
                "",
            ),
            pref(
                "teams.photos",
                "Profile photos",
                "Needs a new sign-in.",
                "toggle",
                "off",
                &[],
                "",
            ),
        ],
        "WhatsApp" => vec![
            pref(
                "whatsapp.send_read_receipts",
                "Send read receipts",
                "On: others see when you read.",
                "toggle",
                "on",
                &[],
                "",
            ),
            pref(
                "whatsapp.send_typing",
                "Send typing",
                "On: others see when you type.",
                "toggle",
                "on",
                &[],
                "",
            ),
            pref(
                "whatsapp.download_images",
                "Download images",
                "On: pictures load when a chat opens.",
                "toggle",
                "on",
                &[],
                "",
            ),
        ],
        _ => Vec::new(),
    }
}

fn relay(status: &str, tone: &str, secrets_shown: bool, long: bool) -> RelayInfo {
    RelayInfo {
        status: s(status),
        tone: s(tone),
        can_make: !secrets_shown,
        has_secrets: true,
        can_restart: !secrets_shown,
        checking: false,
        note: s(if long {
            "Stored relay secrets exist. Use --rotate to make new ones, then redo both wrangler secret put steps."
        } else {
            ""
        }),
        note_error: long,
        secrets_shown,
        token: s("demo-token-NOT-A-SECRET-0123456789abcdefghijklmn"),
        client_state: s("demo-state-NOT-A-SECRET-0123456789abcdefghijklm"),
        copied: s("token"),
    }
}

fn relay_lines() -> Vec<RelayLine> {
    let line = |text: &str, tone: &str| RelayLine {
        text: s(text),
        tone: s(tone),
    };
    vec![
        line("OK - Relay: /health: the relay answers HTTP 200.", "ok"),
        line("FAILED - Relay: token: the Worker rejects the stored token (HTTP 401). Press Make new secrets, then redo both wrangler secret put steps.", "danger"),
        line("WARN - Relay: setup: no relay URL: Teams works without live updates. Press Make secrets below.", "warn"),
    ]
}

// ---- scenes ----

/// The window with the chat list and an open conversation: the base every scene starts from.
fn base(w: &MainWindow) {
    w.set_nets(model(nets()));
    w.set_net(nets().remove(0));
    w.set_active(s("teams"));
    w.set_chats(model(chats()));
    w.set_current(s("c1"));
    w.set_screen(s("chat"));
    w.set_chat_title(s(LONG_TITLE));
    w.set_chat_subtitle(s(
        "1234 members, last seen a very long time ago in a faraway place",
    ));
    w.set_messages(model(messages()));
    w.set_typing(s(&format!("{LONG_SENDER} and 4 others are typing...")));
    w.set_chat_group(true);
}

/// The settings pages that are scenes of their own: no list to draw.
const PAGES: [&str; 7] = [
    "Appearance",
    "Layout",
    "Notifications",
    "Media",
    "WhatsApp",
    "Keys",
    "About",
];

type Scene = (&'static str, fn(&MainWindow));

fn scenes() -> Vec<Scene> {
    let mut v: Vec<Scene> = vec![
        ("chat", |w| base(w)),
        ("one-to-one chat of your own messages", |w| {
            base(w);
            w.set_chat_group(false);
            w.set_messages(model(own_messages()));
            w.set_selected(s("o3"));
        }),
        ("chat with audio playing in another chat", |w| {
            base(w);
            w.set_now_on(true);
            w.set_now_who(s(&format!("{LONG_SENDER} in {LONG_TITLE}")));
            w.set_now_clock(s("1:02:03 / 1:03:00"));
            w.set_now_playing(true);
        }),
        ("chat with the microphone button", |w| {
            base(w);
            w.set_mic_offer(true);
        }),
        ("chat recording a voice note", |w| {
            base(w);
            w.set_mic_offer(false);
            w.set_recording(true);
            w.set_rec_clock(s("10:00 LIMIT"));
        }),
        ("chat with a banner and a notice", |w| {
            base(w);
            w.set_banner(s(
                "NOT LIVE: relay answered HTTP 503 from the Worker, so new messages need a refresh",
            ));
            w.set_notice(s("COPY FAILED - cannot reach the clipboard, which is a long sentence for a notice line"));
            w.set_notice_error(true);
            w.set_notice_visible(true);
        }),
        ("chat with a reply bar and a message selected", |w| {
            base(w);
            w.set_target(s("reply"));
            w.set_target_name(s(LONG_SENDER));
            w.set_selected(s("m7"));
        }),
        ("chat with files waiting and a long draft", |w| {
            base(w);
            w.set_draft(s(&format!(
                "A draft with a very long word {} and then some more text after it that wraps",
                long_word()
            )));
            w.set_attachments(model(vec![
                Attachment {
                    name: s(&format!("{}.pdf", long_word())),
                    size: s("184 KB"),
                    error: s(""),
                },
                Attachment {
                    name: s("folder"),
                    size: s(""),
                    error: s("NOT A FILE - folders cannot be sent from here"),
                },
                Attachment {
                    name: s("third.png"),
                    size: s("2 MB"),
                    error: s(""),
                },
            ]));
            w.set_path_open(true);
        }),
        ("chat with the side panel on Members", |w| {
            panel(w, "members");
            w.set_panel_summary(s("40 people"));
            w.set_members(model(members(40)));
        }),
        ("chat with a side panel that failed", |w| {
            panel(w, "members");
            w.set_panel_state(s("error"));
            w.set_panel_note(s(
                "MEMBERS FAILED - the network answered with an error that is a long sentence",
            ));
        }),
        ("chat with the side panel on Media", |w| {
            panel(w, "media");
            w.set_panel_summary(s("1000 pictures and videos"));
            w.set_media_rows(model(media_rows(5)));
        }),
        ("chat with the side panel on Docs", |w| {
            panel(w, "docs");
            w.set_panel_summary(s("12 files"));
            w.set_doc_rows(model(doc_rows(12)));
        }),
        ("chat with the side panel on Links", |w| {
            panel(w, "links");
            w.set_link_rows(model(link_rows(12)));
        }),
        ("chat with the side panel on an empty tab", |w| {
            panel(w, "docs");
            w.set_panel_state(s("empty"));
            w.set_panel_note(s("No files."));
        }),
        ("chat with the widest side panel", |w| {
            panel(w, "media");
            w.set_panel_width(560.0);
            w.set_panel_summary(s("1000 pictures and videos"));
            w.set_media_rows(model(media_rows(3)));
        }),
        ("a direct chat with the side panel", |w| {
            panel(w, "docs");
            w.set_chat_group(false);
            w.set_doc_rows(model(doc_rows(3)));
        }),
        ("drop overlay", |w| {
            base(w);
            w.set_dropping(true);
            w.set_drop_block(s("TOO BIG - Teams takes files up to 100 MB, and this one is larger than that by a lot"));
        }),
        ("the @ list", |w| {
            base(w);
            w.set_popup_open(true);
            w.set_popup_title(s("Mention a member"));
            w.set_popup_rows(model(
                (0..6)
                    .map(|i| PopupRow {
                        label: s(if i % 2 == 0 { LONG_SENDER } else { "Sam" }),
                        detail: s(LONG_URL),
                        index: i,
                        selected: i == 1,
                        ..Default::default()
                    })
                    .collect(),
            ));
        }),
        ("a chat menu near the bottom right corner", |w| {
            base(w);
            w.set_menu_open(true);
            w.set_menu_x(100000.0);
            w.set_menu_y(100000.0);
            w.set_menu_rows(model(
                ["read", "pin", "mute", "hide"]
                    .iter()
                    .map(|id| MenuRow {
                        id: s(id),
                        label: s("Mark as read, a long label"),
                    })
                    .collect(),
            ));
        }),
        ("the mute choice", |w| {
            base(w);
            w.set_menu_open(true);
            w.set_menu_label(s("Mute for"));
            w.set_menu_x(100000.0);
            w.set_menu_y(100000.0);
            w.set_menu_rows(model(
                [
                    ("mute8h", "8 hours"),
                    ("mute1w", "1 week"),
                    ("mutealways", "Always"),
                ]
                .iter()
                .map(|(id, label)| MenuRow {
                    id: s(id),
                    label: s(label),
                })
                .collect(),
            ));
        }),
        ("a menu at the top left corner", |w| {
            base(w);
            w.set_menu_open(true);
            w.set_menu_x(0.0);
            w.set_menu_y(0.0);
            w.set_menu_rows(model(vec![MenuRow {
                id: s("copy"),
                label: s("Copy"),
            }]));
        }),
        ("the quick switcher", |w| {
            base(w);
            w.set_switcher_open(true);
            let mut rows = vec![SwitchRow {
                kind: s("heading"),
                index: -1,
                title: s("Chats"),
                ..Default::default()
            }];
            for i in 0..40 {
                rows.push(SwitchRow {
                    kind: s("chat"),
                    index: i,
                    title: s(LONG_TITLE),
                    rich: StyledText::from_plain_text(LONG_TITLE),
                    detail: s(LONG_URL),
                    time: s("Yesterday"),
                    initials: s("Q"),
                    selected: i == 2,
                    ..Default::default()
                });
            }
            rows.push(SwitchRow {
                kind: s("command"),
                index: 40,
                title: s("Open the settings"),
                rich: StyledText::from_plain_text("Open the settings"),
                keys: s("F2"),
                ..Default::default()
            });
            w.set_switch_rows(model(rows));
        }),
        ("search", |w| {
            base(w);
            w.set_find_open(true);
            w.set_find_state(s("results"));
            w.set_find_note(s(
                "40 messages match, and this note is long enough to need cutting short somewhere",
            ));
            w.set_find_rows(model(
                (0..12)
                    .map(|i| FindRow {
                        index: i,
                        chat: s(LONG_TITLE),
                        network: s("Teams"),
                        sender: s(LONG_SENDER),
                        time: s("10:42 yesterday"),
                        rich: StyledText::from_plain_text(&format!("{} {}", long_word(), LONG_URL)),
                        plain: s("plain"),
                        selected: i == 1,
                    })
                    .collect(),
            ));
        }),
        ("search in a chat", |w| {
            base(w);
            w.set_find_open(true);
            w.set_find_state(s("results"));
            w.set_find_note(s("12 results"));
            w.set_find_chat_title(s(LONG_TITLE));
            w.set_find_in_chat(true);
            w.set_find_placeholder(s(&format!("Search {LONG_TITLE}")));
            w.set_find_rows(model(
                (0..12)
                    .map(|i| FindRow {
                        index: i,
                        chat: s(LONG_TITLE),
                        network: s("Teams"),
                        sender: s(LONG_SENDER),
                        time: s("10:42 yesterday"),
                        rich: StyledText::from_plain_text(&format!("{} {}", long_word(), LONG_URL)),
                        plain: s("plain"),
                        selected: i == 1,
                    })
                    .collect(),
            ));
        }),
        ("search with the switch on all chats", |w| {
            base(w);
            w.set_find_open(true);
            w.set_find_state(s("empty"));
            w.set_find_note(s("Type to search every saved message."));
            w.set_find_chat_title(s(LONG_TITLE));
            w.set_find_placeholder(s("Search every saved message"));
        }),
        ("the emoji picker", |w| {
            base(w);
            w.set_picker_open(true);
            let cell = |i: i32| EmojiRow {
                emoji: s(FAMILY),
                name: s("family"),
                index: i,
                selected: i == 3,
            };
            w.set_picker_recent(model((0..10).map(cell).collect()));
            w.set_picker_rest(model((10..90).map(cell).collect()));
            w.set_picker_heading(s("Common"));
            w.set_picker_name(s(
                "family: man, woman, girl, boy, a long name for one emoji",
            ));
        }),
        ("the emoji picker with tabs", |w| {
            base(w);
            w.set_picker_open(true);
            w.set_picker_tabs(true);
            w.set_picker_hint(s("insert"));
            let cell = |i: i32| EmojiRow {
                emoji: s(FAMILY),
                name: s("family"),
                index: i,
                selected: i == 3,
            };
            w.set_picker_recent(model((0..10).map(cell).collect()));
            w.set_picker_rest(model((10..90).map(cell).collect()));
            w.set_picker_heading(s("Common"));
        }),
        ("the sticker picker", |w| {
            base(w);
            w.set_picker_open(true);
            w.set_picker_tabs(true);
            w.set_picker_tab(s("stickers"));
            w.set_picker_hint(s("send"));
            w.set_picker_name(s(&format!(":{}", long_word())));
            w.set_picker_stickers(model(
                (0..60)
                    .map(|i| StickerRow {
                        name: s(&format!("sticker {i}")),
                        index: i,
                        selected: i == 7,
                        ..Default::default()
                    })
                    .collect(),
            ));
        }),
        ("an empty sticker picker", |w| {
            base(w);
            w.set_picker_open(true);
            w.set_picker_tabs(true);
            w.set_picker_tab(s("stickers"));
            w.set_picker_hint(s("send"));
            w.set_picker_empty(s(
                "No stickers yet. Add copies a picture into the sticker folder.",
            ));
        }),
        ("the : list with stickers", |w| {
            base(w);
            w.set_popup_open(true);
            w.set_popup_title(s("Stickers and emoji"));
            w.set_popup_rows(model(
                (0..14)
                    .map(|i| PopupRow {
                        label: s(if i < 6 { LONG_SENDER } else { FAMILY }),
                        detail: s(if i < 6 { "sticker" } else { ":family:" }),
                        index: i,
                        selected: i == 1,
                        sticker: i < 6,
                        ..Default::default()
                    })
                    .collect(),
            ));
        }),
        ("a question", |w| {
            base(w);
            w.set_prompt_open(true);
            w.set_prompt_title(s(
                "Live Teams stops until both new secrets are put in the Worker. Continue?",
            ));
            w.set_prompt_body(s(LONG_URL));
            w.set_prompt_yes(s("Make new secrets"));
        }),
        ("the list on Unread", |w| {
            base(w);
            w.set_list_filter(s("unread"));
            w.set_list_unread(12_345);
        }),
        ("the list on Unread with nothing unread", |w| {
            base(w);
            w.set_chats(model(Vec::new()));
            w.set_list_filter(s("unread"));
            w.set_list_empty(s("No unread chats"));
        }),
        ("a question for mark all read", |w| {
            base(w);
            w.set_prompt_open(true);
            w.set_prompt_title(s("Mark 12345 WhatsApp chats read?"));
            w.set_prompt_yes(s("Mark read"));
        }),
        ("sign in", |w| {
            base(w);
            w.set_screen(s("signin"));
            w.set_signin_reason(s(
                "The sign-in ended: the tenant answered with an error that is a long sentence",
            ));
        }),
        ("scan the QR code", |w| {
            base(w);
            w.set_active(s("whatsapp"));
            w.set_net(nets().remove(1));
            w.set_screen(s("signin"));
            w.set_signin_mode(s("qr"));
        }),
        ("no chat picked", |w| {
            base(w);
            w.set_screen(s("empty"));
        }),
    ];
    for page in PAGES {
        // One closure type per page: a table of plain functions needs one fn each.
        v.push((
            page,
            match page {
                "Appearance" => |w| settings(w, "Appearance"),
                "Layout" => |w| settings(w, "Layout"),
                "Notifications" => |w| settings(w, "Notifications"),
                "Media" => |w| settings(w, "Media"),
                "WhatsApp" => |w| settings(w, "WhatsApp"),
                "Keys" => |w| settings(w, "Keys"),
                _ => |w| settings(w, "About"),
            },
        ));
    }
    v.push(("settings Teams, not set up", |w| {
        settings(w, "Teams");
        w.set_relay(relay("NOT SET UP", "neutral", false, false));
    }));
    v.push(("settings Teams, secrets shown", |w| {
        settings(w, "Teams");
        w.set_relay(relay("READY - restart to go live", "warn", true, true));
        w.set_relay_lines(model(relay_lines()));
    }));
    v.push(("settings Teams, a long status", |w| {
        settings(w, "Teams");
        w.set_relay(relay(
            "NOT LIVE - the Worker at relay.example.workers.dev answered HTTP 503 and then closed the connection",
            "warn",
            false,
            true,
        ));
        w.set_relay_lines(model(relay_lines()));
        let mut form = w.get_teams();
        form.client_error = s("INVALID - an application id is a UUID like 00000000-0000-0000-0000-000000000000");
        form.relay_error = s("INVALID - the relay URL must be just https://<host>, with no path or query");
        form.relay = s(LONG_URL);
        w.set_teams(form);
    }));
    v
}

fn settings(w: &MainWindow, page: &str) {
    base(w);
    w.set_settings_open(true);
    w.set_settings_page(s(page));
    w.set_pref_rows(model(pref_rows(page)));
    w.set_colour_note(s("Text 4.5:1 or better"));
    w.set_teams(TeamsForm {
        client_id: s("00000000-0000-0000-0000-000000000000"),
        tenant: s("contoso.onmicrosoft.com"),
        relay: s("https://chatcli-relay.example.workers.dev"),
        can_save: true,
        ..Default::default()
    });
    w.set_teams_status(s("SIGNED IN"));
    w.set_relay(relay("URL SAVED - secrets missing", "warn", false, false));
    w.set_about(model(
        ["Version", "Data folder", "Log file", "Settings file"]
            .iter()
            .map(|l| AboutLine {
                label: s(l),
                value: s(LONG_PATH),
            })
            .collect(),
    ));
}

// ---- measuring ----

#[derive(Clone, Debug)]
struct El {
    /// Who it is, from its words and its place before any clipping.
    id: String,
    role: Option<AccessibleRole>,
    flickable: bool,
    /// Scrolls sideways on purpose: what is beyond its edge is meant to be out of sight.
    sideways: bool,
    label: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl El {
    fn of(e: &ElementHandle) -> El {
        let (p, z) = (e.absolute_position(), e.size());
        let role = e.accessible_role().filter(|r| *r != AccessibleRole::None);
        let label = e
            .accessible_label()
            .map(|l| l.to_string())
            .unwrap_or_default();
        El {
            id: format!(
                "{role:?}|{label}|{:.1},{:.1},{:.1},{:.1}",
                p.x, p.y, z.width, z.height
            ),
            role: e.accessible_role().filter(|r| *r != AccessibleRole::None),
            flickable: e.type_name().is_some_and(|t| t == "Flickable"),
            sideways: e.accessible_orientation() == Some(Orientation::Horizontal),
            label: e
                .accessible_label()
                .map(|l| l.to_string())
                .unwrap_or_default(),
            x: p.x,
            y: p.y,
            w: z.width,
            h: z.height,
        }
    }

    fn key(&self) -> String {
        self.id.clone()
    }

    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn says(&self) -> String {
        format!(
            "{:?} {:?} at ({:.0}, {:.0}) size {:.0}x{:.0}",
            self.role.unwrap_or(AccessibleRole::None),
            shorten(&self.label),
            self.x,
            self.y,
            self.w,
            self.h
        )
    }

    /// How much of the two rectangles is shared, in square pixels.
    fn overlap(&self, o: &El) -> f32 {
        let w = self.right().min(o.right()) - self.x.max(o.x);
        let h = self.bottom().min(o.bottom()) - self.y.max(o.y);
        if w > 0.0 && h > 0.0 {
            w * h
        } else {
            0.0
        }
    }
}

fn shorten(text: &str) -> String {
    let mut t: String = text.chars().take(48).collect();
    if text.chars().count() > 48 {
        t.push_str("...");
    }
    t
}

/// What a screen reader is told about: these are the things held to the rules.
fn counts(role: AccessibleRole) -> bool {
    use AccessibleRole as R;
    matches!(
        role,
        R::Text
            | R::Button
            | R::ListItem
            | R::TextInput
            | R::Switch
            | R::Slider
            | R::Image
            | R::Tab
            | R::Groupbox
    )
}

/// The things a hand can press, drag or type into.
fn control(role: AccessibleRole) -> bool {
    use AccessibleRole as R;
    matches!(
        role,
        R::Button | R::TextInput | R::Switch | R::Slider | R::Tab
    )
}

const SLACK: f32 = 0.6;

/// The words of the box a scene opens over (or beside) the rest, when it opens one: what is
/// behind it is covered on purpose, so only the box itself is held to rule 2.
fn front_of(scene: &str) -> Option<&'static str> {
    match scene {
        "drop overlay" => Some("TOO BIG"),
        "the @ list" => Some("Mention a member"),
        "a chat menu near the bottom right corner" | "a menu at the top left corner" => {
            Some("Chat actions")
        }
        "the mute choice" => Some("Mute for"),
        "a question" => Some("Live Teams stops"),
        "a question for mark all read" => Some("Mark 12345 WhatsApp chats read?"),
        "the quick switcher" => Some("Quick switcher"),
        "search" | "search in a chat" | "search with the switch on all chats" => {
            Some("Search messages")
        }
        "the emoji picker" => Some("React with an emoji"),
        "the emoji picker with tabs" => Some("Emoji"),
        "the sticker picker" | "an empty sticker picker" => Some("Stickers"),
        "the : list with stickers" => Some("Stickers and emoji"),
        _ => None,
    }
}

/// Every rule broken in the window as it stands, one sentence each.
fn broken(win: &MainWindow, width: f32, height: f32, front: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    // What is on screen: a hidden element is not walked, a faded-out one is skipped here.
    let all: Vec<(ElementHandle, El)> = ElementQuery::from_root(win)
        .find_all()
        .into_iter()
        .filter(|e| e.computed_opacity() > 0.01)
        .map(|e| {
            let el = El::of(&e);
            (e, el)
        })
        .filter(|(_, el)| el.w > 0.5 && el.h > 0.5)
        .collect();
    // The scrolling areas, smallest first, each with what sits in it.
    let mut areas: Vec<(El, HashSet<String>)> = all
        .iter()
        .filter(|(_, el)| el.flickable)
        .map(|(e, el)| {
            let inside = e
                .query_descendants()
                .find_all()
                .iter()
                .map(|d| El::of(d).key())
                .collect();
            (el.clone(), inside)
        })
        .collect();
    areas.sort_by(|a, b| (a.0.w * a.0.h).total_cmp(&(b.0.w * b.0.h)));

    let shown: Vec<&(ElementHandle, El)> = all
        .iter()
        .filter(|(_, el)| el.role.is_some_and(counts) || el.flickable)
        .collect();

    // Rules 1 and 3: inside the window, and inside the scrolling area it is in. A box that opens
    // over the window (a Groupbox) is held to the window the same way.
    for (_, el) in &shown {
        let in_window = el.x >= -SLACK
            && el.y >= -SLACK
            && el.right() <= width + SLACK
            && el.bottom() <= height + SLACK;
        let area = areas
            .iter()
            .find(|(a, inside)| a.key() != el.key() && inside.contains(&el.key()));
        match area {
            None => {
                if !in_window {
                    let what = if el.role == Some(AccessibleRole::Groupbox) {
                        "a box that opens over the window sticks out of it"
                    } else {
                        "outside the window"
                    };
                    out.push(format!("{what}: {}", el.says()));
                }
            }
            Some((a, _)) => {
                // The area itself is held to the window above; here the element is held to it.
                let seen =
                    el.right() > a.x && el.x < a.right() && el.bottom() > a.y && el.y < a.bottom();
                let sideways = el.x < a.x - SLACK || el.right() > a.right() + SLACK;
                if seen && sideways && !a.sideways {
                    out.push(format!(
                        "sticks out sideways from {}: {}",
                        a.says(),
                        el.says()
                    ));
                }
            }
        }
    }

    // Rule 2: controls do not overlap each other, nor lie over text that is not theirs. Behind an
    // open box only the box counts.
    let behind: HashSet<String> = match front {
        None => HashSet::new(),
        Some(words) => {
            let boxes: Vec<&(ElementHandle, El)> = all
                .iter()
                .filter(|(_, el)| {
                    matches!(
                        el.role,
                        Some(AccessibleRole::Groupbox | AccessibleRole::List)
                    ) && el.label.starts_with(words)
                })
                .collect();
            let Some((open, open_el)) = boxes.first() else {
                out.push(format!(
                    "the box the scene opens ({words:?}) is not on screen"
                ));
                return out;
            };
            let mut inside: HashSet<String> = open
                .query_descendants()
                .find_all()
                .iter()
                .map(|d| El::of(d).key())
                .collect();
            inside.insert(open_el.key());
            all.iter()
                .map(|(_, el)| el.key())
                .filter(|k| !inside.contains(k))
                .collect()
        }
    };
    let in_front = |el: &El| !behind.contains(&el.key());
    // What is seen of an element in a scrolling area is the part inside the area, and inside
    // every scrolling area that holds that one (a strip of reactions in the message list).
    let seen = |el: &El| -> Option<El> {
        let mut out = el.clone();
        for (a, _) in areas
            .iter()
            .filter(|(a, inside)| a.key() != el.key() && inside.contains(&el.key()))
        {
            let (x, y) = (out.x.max(a.x), out.y.max(a.y));
            let (r, b) = (out.right().min(a.right()), out.bottom().min(a.bottom()));
            if r <= x || b <= y {
                return None;
            }
            out = El {
                x,
                y,
                w: r - x,
                h: b - y,
                ..out
            };
        }
        Some(out)
    };
    let pick = |want: &dyn Fn(AccessibleRole) -> bool| -> Vec<(ElementHandle, El)> {
        shown
            .iter()
            .filter(|(_, el)| el.role.is_some_and(want) && in_front(el))
            .filter_map(|(h, el)| seen(el).map(|s| (h.clone(), s)))
            .collect()
    };
    let controls = pick(&control);
    let texts = pick(&|r| r == AccessibleRole::Text);
    for (i, a) in controls.iter().enumerate() {
        for b in controls.iter().skip(i + 1) {
            if a.1.overlap(&b.1) > 1.0 {
                out.push(format!(
                    "two controls overlap: {} and {}",
                    a.1.says(),
                    b.1.says()
                ));
            }
        }
    }
    for c in &controls {
        let mut own: Option<HashSet<String>> = None;
        for t in &texts {
            if c.1.overlap(&t.1) <= 1.0 {
                continue;
            }
            // The words of a control are its own, and so is a hint over an empty box.
            let hint =
                c.0.accessible_placeholder_text()
                    .is_some_and(|p| p == t.1.label.as_str());
            let named = !t.1.label.is_empty() && t.1.label == c.1.label;
            let own = own.get_or_insert_with(|| {
                c.0.query_descendants()
                    .find_all()
                    .iter()
                    .map(|d| El::of(d).key())
                    .collect()
            });
            if hint || named || own.contains(&t.1.key()) {
                continue;
            }
            // The row toolbar floats over its message while the pointer or the keys are on it.
            if toolbar_button(&c.1) {
                continue;
            }
            out.push(format!(
                "a control lies over text that is not its own: {} over {}",
                c.1.says(),
                t.1.says()
            ));
        }
    }
    out
}

/// The buttons of the message toolbar: it is drawn over the top right of its message on purpose,
/// like a hover toolbar anywhere, and only while that message is hovered or selected.
fn toolbar_button(el: &El) -> bool {
    el.role == Some(AccessibleRole::Button)
        && [
            "React (E)",
            "Reply (R)",
            "Edit (C)",
            "Delete (X)",
            "More (copy)",
        ]
        .contains(&el.label.as_str())
}

/// How many elements of the window are on screen (for the timing line, and to see a scene is
/// not empty).
fn count_elements(win: &MainWindow) -> usize {
    ElementQuery::from_root(win).find_all().len()
}

// ---- the test ----

/// A new window for each size and scale: the headless renderer keeps the buffer it first drew
/// into, so one window cannot be drawn at a bigger size afterwards.
fn run_scene(
    name: &str,
    setup: fn(&MainWindow),
    size: (f32, f32),
    scale: f32,
    zoom: f32,
    bubbles: bool,
    columns: Columns,
) -> Vec<String> {
    let (w, h) = size;
    let win = MainWindow::new().expect("a window");
    win.global::<Theme>().set_bubbles(bubbles);
    win.global::<Theme>().set_zoom(zoom);
    win.set_rail_thin(columns.thin);
    win.set_list_width(columns.list);
    setup(&win);
    win.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
    // The headless window converts a size with the scale it had at the start, so ask for the
    // physical pixels that make `w` x `h` logical at `scale`.
    win.window()
        .set_size(LogicalSize::new(w * scale, h * scale));
    win.show().expect("shown");
    win.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    // Entrances and the sliding panel finish, and the lists make their rows.
    let t = std::time::Instant::now();
    // The clock runs on so the entrances and the sliding panel finish. A list makes its rows when
    // the window is drawn, so a drawing is the one slow step: only the scenes with a list get one.
    for _ in 0..2 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        slint::platform::update_timers_and_animations();
    }
    if !name.starts_with("settings") && !PAGES.contains(&name) {
        win.window().take_snapshot().expect("a headless frame");
    }
    let drew = t.elapsed();
    let t = std::time::Instant::now();
    let found = broken(&win, w, h, front_of(name));
    if std::env::var_os("LAYOUT_TIME").is_some() {
        eprintln!(
            "{name} @ {w}x{h} x{scale} zoom {zoom}: drew {drew:?}, measured {:?}, {} elements",
            t.elapsed(),
            count_elements(&win)
        );
    }
    found
        .into_iter()
        .map(|m| {
            format!(
                "[{name} {} {} @ {w:.0}x{h:.0} x{scale} zoom {zoom}] {m}",
                layout_name(bubbles),
                columns.name
            )
        })
        .collect()
}

fn layout_name(bubbles: bool) -> &'static str {
    if bubbles {
        "in bubbles"
    } else {
        "in a list"
    }
}

/// Every scene at one size and scale, in both message layouts. The headless renderer keeps the buffer it first drew into,
/// so each size and scale is a test of its own (its own thread, its own renderer).
fn check_all(size: (f32, f32), scale: f32, zoom: f32) {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut found: Vec<String> = Vec::new();
    for (name, setup) in scenes() {
        for bubbles in [false, true] {
            for columns in std::iter::once(DEFAULT_COLUMNS).chain(column_variants(size)) {
                found.extend(run_scene(name, setup, size, scale, zoom, bubbles, columns));
            }
        }
    }
    found.sort();
    found.dedup();
    assert!(
        found.is_empty(),
        "{} problems:
{}",
        found.len(),
        // LAYOUT_ALL=1 lists every problem, not the first 80.
        found
            .iter()
            .take(if std::env::var_os("LAYOUT_ALL").is_some() {
                usize::MAX
            } else {
                80
            })
            .cloned()
            .collect::<Vec<_>>()
            .join(
                "
"
            )
    );
}

/// The smallest size the check starts from is the one the window really refuses to go under at
/// zoom 100 (the zoom multiplies it, and the screen caps it).
#[test]
fn the_window_has_the_minimum_size_the_check_starts_from() {
    let ui = include_str!("../ui/app.slint");
    assert!(
        ui.contains(&format!(
            "min-width: min({}px * Theme.zoom, root.room-width);",
            SIZES[0].0
        )) && ui.contains(&format!(
            "min-height: min({}px * Theme.zoom, root.room-height);",
            SIZES[0].1
        )),
        "MainWindow's min-width and min-height are not {:?} times the zoom",
        SIZES[0]
    );
}

macro_rules! at {
    ($name:ident, $size:expr, $scale:expr) => {
        #[test]
        fn $name() {
            check_all($size, $scale, 1.0);
        }
    };
    ($name:ident, $size:expr, $scale:expr, zoom $zoom:expr) => {
        #[test]
        fn $name() {
            check_all($size, $scale, $zoom);
        }
    };
}

at!(
    nothing_is_cut_off_or_overlapped_at_the_smallest_window,
    SIZES[0],
    1.0
);
at!(
    nothing_is_cut_off_or_overlapped_at_the_smallest_window_scaled_1_5,
    SIZES[0],
    1.5
);
at!(nothing_is_cut_off_or_overlapped_at_1280x800, SIZES[1], 1.0);
at!(
    nothing_is_cut_off_or_overlapped_at_1280x800_scaled_1_5,
    SIZES[1],
    1.5
);
// The zoom multiplies the smallest window (760x480 at zoom 100), so the smallest window at 200%
// is 1520x960 and at 80% 608x384: a window below that is not one the app opens. A screen that
// cannot show it caps the minimum, and then the content has no room it can be promised.
at!(
    nothing_is_cut_off_or_overlapped_at_the_smallest_window_zoomed_200,
    (SIZES[0].0 * 2.0, SIZES[0].1 * 2.0),
    1.0,
    zoom 2.0
);
at!(
    nothing_is_cut_off_or_overlapped_at_1920x1080_zoomed_200,
    SIZES[2],
    1.0,
    zoom 2.0
);
at!(
    nothing_is_cut_off_or_overlapped_at_the_smallest_window_zoomed_80,
    (SIZES[0].0 * 0.8, SIZES[0].1 * 0.8),
    1.0,
    zoom 0.8
);
at!(nothing_is_cut_off_or_overlapped_at_1920x1080, SIZES[2], 1.0);
at!(
    nothing_is_cut_off_or_overlapped_at_1920x1080_scaled_1_5,
    SIZES[2],
    1.5
);

// ---- the layout choices: every preset, and each setting alone ----

/// One arrangement of the window: the settings of Settings > Layout that change what is drawn.
#[derive(Clone, Copy)]
struct Arrangement {
    name: &'static str,
    thin: bool,
    sections: bool,
    panel: bool,
    top_bar: bool,
    compact: bool,
    /// The message layout the preset names; None runs both.
    bubbles: Option<bool>,
}

const NONE: Arrangement = Arrangement {
    name: "",
    thin: false,
    sections: false,
    panel: false,
    top_bar: false,
    compact: false,
    bubbles: None,
};

/// The three presets, then each setting alone.
const ARRANGEMENTS: [Arrangement; 7] = [
    Arrangement {
        name: "preset Classic",
        ..NONE
    },
    Arrangement {
        name: "preset Compact",
        thin: true,
        top_bar: true,
        compact: true,
        ..NONE
    },
    Arrangement {
        name: "preset Grouped",
        thin: true,
        sections: true,
        panel: true,
        bubbles: Some(true),
        ..NONE
    },
    Arrangement {
        name: "chat sections alone",
        sections: true,
        ..NONE
    },
    Arrangement {
        name: "the side panel open alone",
        panel: true,
        ..NONE
    },
    Arrangement {
        name: "the top bar alone",
        top_bar: true,
        ..NONE
    },
    Arrangement {
        name: "compact density alone",
        compact: true,
        ..NONE
    },
];

/// The scenes the arrangements are tried on: the chat, a direct one, the side panel's tabs, the
/// list filtered, the switcher (under the top bar), search, the screens without a chat and the
/// settings page that holds the rows.
const ARRANGED: [&str; 14] = [
    "chat",
    "one-to-one chat of your own messages",
    "chat with the side panel on Members",
    "chat with the side panel on Media",
    "chat with the side panel on Docs",
    "chat with a reply bar and a message selected",
    "chat with a banner and a notice",
    "the list on Unread",
    "the quick switcher",
    "search",
    "sign in",
    "no chat picked",
    "Layout",
    "a chat menu near the bottom right corner",
];

fn section_head(key: &str, label: &str, count: i32, folded: bool, unread: i32) -> ChatRow {
    ChatRow {
        section: s(label),
        section_key: s(key),
        foldable: true,
        folded,
        count,
        unread,
        mention: unread > 100,
        ..Default::default()
    }
}

/// The chat list grouped: one section folded with a number that needs several digits, one
/// with the keys on its heading, the others open.
fn section_chats() -> Vec<ChatRow> {
    let mut v = vec![section_head("pinned", "Pinned", 1, false, 0)];
    v.push(chat("c1", LONG_TITLE, LONG_URL, 120));
    v.push(section_head("unread", "Unread", 2, false, 0));
    v.push(chat("c2", &long_word(), &long_word(), 3));
    v.push(chat("c3", LONG_SENDER, "Short", 5));
    v.push(section_head("groups", "Groups", 20, true, 12_345));
    let mut direct = section_head("direct", "Direct", 12, false, 0);
    direct.cursor = true;
    v.push(direct);
    for i in 0..12 {
        v.push(chat(
            &format!("d{i}"),
            &format!("Chat number {i} {FAMILY}"),
            "An ordinary preview of the last message in this chat",
            0,
        ));
    }
    v
}

fn run_arrangement(
    name: &str,
    setup: fn(&MainWindow),
    size: (f32, f32),
    bubbles: bool,
    arr: Arrangement,
) -> Vec<String> {
    let (w, h) = size;
    let win = MainWindow::new().expect("a window");
    win.global::<Theme>().set_bubbles(bubbles);
    win.global::<Theme>().set_compact(arr.compact);
    win.set_rail_thin(arr.thin);
    win.set_list_width(280.0);
    win.set_top_bar(arr.top_bar);
    setup(&win);
    use slint::Model;
    if arr.sections && win.get_chats().row_count() > 0 {
        win.set_chats(model(section_chats()));
    }
    if arr.panel && !win.get_panel_open() {
        win.set_panel_open(true);
        win.set_panel_tab(s("members"));
        win.set_panel_state(s("ready"));
        win.set_panel_summary(s("40 people"));
        win.set_members(model(members(40)));
    }
    win.window().set_size(LogicalSize::new(w, h));
    win.show().expect("shown");
    win.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    for _ in 0..2 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        slint::platform::update_timers_and_animations();
    }
    if !PAGES.contains(&name) {
        win.window().take_snapshot().expect("a headless frame");
    }
    let tag = format!(
        "[{name} {} {} @ {w:.0}x{h:.0}]",
        arr.name,
        layout_name(bubbles)
    );
    let mut found: Vec<String> = broken(&win, w, h, front_of(name))
        .into_iter()
        .map(|m| format!("{tag} {m}"))
        .collect();
    // The conversation (when one is drawn) keeps its 424 px, whatever sits beside it.
    if let Some(pane) = ElementQuery::from_root(&win)
        .match_type_name("Conversation")
        .find_all()
        .first()
        .map(El::of)
    {
        if pane.w + SLACK < 424.0 {
            found.push(format!("{tag} the conversation is {:.1} px wide", pane.w));
        }
    }
    found
}

fn check_arrangements(size: (f32, f32)) {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut found: Vec<String> = Vec::new();
    for (name, setup) in scenes().into_iter().filter(|(n, _)| ARRANGED.contains(n)) {
        for arr in ARRANGEMENTS {
            for bubbles in [false, true] {
                if arr.bubbles.is_some_and(|b| b != bubbles) {
                    continue;
                }
                found.extend(run_arrangement(name, setup, size, bubbles, arr));
            }
        }
    }
    found.sort();
    found.dedup();
    assert!(
        found.is_empty(),
        "{} problems:\n{}",
        found.len(),
        found
            .iter()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn every_preset_and_each_layout_setting_alone_fits_at_the_smallest_window() {
    check_arrangements(SIZES[0]);
}

#[test]
fn every_preset_and_each_layout_setting_alone_fits_at_1280x800() {
    check_arrangements(SIZES[1]);
}

/// With the top bar on, the chat list's Find box is gone and the field across the top takes its
/// place; with it off the box is there and the field is not drawn.
#[test]
fn the_top_bar_replaces_the_find_box() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    for top_bar in [false, true] {
        let win = MainWindow::new().expect("a window");
        win.set_top_bar(top_bar);
        base(&win);
        win.window().set_size(LogicalSize::new(1280.0, 800.0));
        win.show().expect("shown");
        for _ in 0..2 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
            slint::platform::update_timers_and_animations();
        }
        let boxes = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::TextInput)
            .match_accessible_label("Find a chat or a command")
            .find_all()
            .len();
        assert_eq!(boxes, usize::from(top_bar), "top bar {top_bar}");
        let texts = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::Text)
            .find_all()
            .into_iter()
            .filter(|e| e.accessible_label().is_some_and(|l| l == "Find a chat"))
            .count();
        assert_eq!(texts, usize::from(!top_bar), "top bar {top_bar}");
    }
}

/// In the narrowest list a folded heading keeps its badges inside its own box, at every zoom.
#[test]
fn a_folded_heading_in_the_narrow_list_keeps_its_badges_inside() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let win = MainWindow::new().expect("a window");
    base(&win);
    win.set_list_width(72.0);
    win.window().set_size(LogicalSize::new(1280.0, 800.0));
    win.show().expect("shown");
    let mut bad = Vec::new();
    for zoom in [0.8, 1.0, 1.5, 2.0] {
        win.global::<Theme>().set_zoom(zoom);
        for unread in [7, 42, 120] {
            for mention in [false, true] {
                let mut head = section_head("groups", "Groups", 20, true, unread);
                head.mention = mention;
                win.set_chats(model(vec![head]));
                for _ in 0..2 {
                    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(
                        300,
                    ));
                    slint::platform::update_timers_and_animations();
                }
                win.window().take_snapshot().expect("a headless frame");
                let find = |role| {
                    ElementQuery::from_root(&win)
                        .match_accessible_role(role)
                        .find_all()
                };
                let button = find(AccessibleRole::Button)
                    .into_iter()
                    .find(|e| {
                        e.accessible_label()
                            .is_some_and(|l| l.starts_with("Groups, "))
                    })
                    .expect("the heading");
                let (bx, bw) = (button.absolute_position().x, button.size().width);
                let (by, bh) = (button.absolute_position().y, button.size().height);
                let badges: Vec<_> = find(AccessibleRole::Text)
                    .into_iter()
                    .filter(|e| {
                        let y = e.absolute_position().y;
                        y >= by && y < by + bh
                    })
                    .filter(|e| {
                        e.accessible_label().is_some_and(|l| {
                            l == "mentioned" || l.ends_with('+') || l == unread.to_string()
                        })
                    })
                    .collect();
                assert!(!badges.is_empty(), "zoom {zoom} unread {unread}: no badge");
                for b in badges {
                    let (x0, x1) = (
                        b.absolute_position().x,
                        b.absolute_position().x + b.size().width,
                    );
                    if x0 < bx - 0.5 || x1 > bx + bw + 0.5 {
                        bad.push(format!(
                            "zoom {zoom} unread {unread} mention {mention}: {:?} at {x0}..{x1}, heading {bx}..{}",
                            b.accessible_label(),
                            bx + bw
                        ));
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{}",
        bad.join(
            "
"
        )
    );
}

/// A section heading reads as its name, how many chats it holds, and folded or open.
#[test]
fn a_section_heading_reads_its_name_its_count_and_whether_it_is_folded() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let win = MainWindow::new().expect("a window");
    base(&win);
    win.set_chats(model(section_chats()));
    win.window().set_size(LogicalSize::new(1280.0, 800.0));
    win.show().expect("shown");
    for _ in 0..2 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        slint::platform::update_timers_and_animations();
    }
    win.window().take_snapshot().expect("a headless frame");
    let heads: Vec<String> = ElementQuery::from_root(&win)
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .iter()
        .filter_map(|e| e.accessible_label())
        .map(|l| l.to_string())
        .filter(|l| l.contains(", open") || l.contains(", folded"))
        .collect();
    assert_eq!(
        heads,
        [
            "Pinned, 1 chat, open",
            "Unread, 2 chats, open",
            "Groups, 20 chats, folded, 12345 unread",
            "Direct, 12 chats, open",
        ]
    );
}

// ---- the bottom of the message list, and the toolbar on the rows at its edges ----

fn many_messages(n: usize) -> Vec<MsgRow> {
    let mut rows: Vec<MsgRow> = (0..n)
        .map(|i| MsgRow {
            // Every other one is yours, so the toolbar is tried on both sides.
            mine: i % 2 == 1,
            ..msg(
                &format!("m{i}"),
                true,
                &format!("Sender{i}"),
                &format!(
                    "Message number {i}, long enough to wrap on a narrow pane: {}",
                    "words ".repeat(1 + i % 7)
                ),
            )
        })
        .collect();
    rows.push(msg(
        "mlast",
        true,
        "Newest",
        &format!(
            "The newest message, over several lines so that its bottom is far from its top. {}",
            "more words ".repeat(14)
        ),
    ));
    // The room the shell adds under the newest message.
    rows.push(MsgRow {
        kind: s("pad"),
        ..Default::default()
    });
    rows
}

/// A message row on screen by the name it is labelled with.
fn row_named(win: &MainWindow, sender: &str) -> Option<El> {
    ElementQuery::from_root(win)
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .iter()
        .map(El::of)
        .find(|el| el.label.starts_with(&format!("{sender}, ")))
}

/// The scrolling area that holds `el` (the smallest one that does).
fn area_of(win: &MainWindow, el: &El) -> Option<El> {
    let mut areas: Vec<El> = ElementQuery::from_root(win)
        .find_all()
        .into_iter()
        .filter(|e| e.type_name().is_some_and(|t| t == "Flickable"))
        .filter(|e| {
            e.query_descendants()
                .find_all()
                .iter()
                .any(|d| El::of(d).id == el.id)
        })
        .map(|e| El::of(&e))
        .collect();
    areas.sort_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
    areas.into_iter().next()
}

/// The padding the newest row keeps above the message box: the theme's s3, to a pixel.
const BOTTOM_PADDING: f32 = 12.0;

fn bottom_drawn(win: &MainWindow) {
    for _ in 0..2 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        slint::platform::update_timers_and_animations();
        win.window().take_snapshot().expect("a headless frame");
    }
}

type BottomState = (&'static str, fn(&MainWindow), Option<fn(&VecModel<MsgRow>)>);

fn bottom_states() -> Vec<BottomState> {
    use slint::Model;
    vec![
        ("the list pinned to its newest message", |_| {}, None),
        (
            "with a reply bar open",
            |w| {
                w.set_target(s("reply"));
                w.set_target_name(s(LONG_SENDER));
            },
            None,
        ),
        ("with an edit bar open", |w| w.set_target(s("edit")), None),
        (
            "with files waiting in the box",
            |w| {
                w.set_attachments(model(vec![
                    Attachment {
                        name: s("a.pdf"),
                        size: s("184 KB"),
                        error: s(""),
                    },
                    Attachment {
                        name: s("b.png"),
                        size: s("2 MB"),
                        error: s(""),
                    },
                ]));
            },
            None,
        ),
        ("with the path box open", |w| w.set_path_open(true), None),
        (
            "with a line of who is typing",
            |w| w.set_typing(s("Sam is typing...")),
            None,
        ),
        (
            "with a notice over the hint row",
            |w| {
                w.set_notice(s("Copied."));
                w.set_notice_visible(true);
            },
            None,
        ),
        (
            "with a banner above the list",
            |w| w.set_banner(s("NOT LIVE: relay not set up")),
            None,
        ),
        (
            "with a draft of several lines",
            |w| w.set_draft(s("one\ntwo\nthree\nfour\nfive\nsix")),
            None,
        ),
        (
            "with the @ list open",
            |w| {
                w.set_popup_open(true);
                w.set_popup_title(s("Mention a member"));
                w.set_popup_rows(model(vec![PopupRow {
                    label: s("Sam"),
                    detail: s(""),
                    index: 0,
                    selected: true,
                    ..Default::default()
                }]));
            },
            None,
        ),
        (
            "after a new message arrives",
            |_| {},
            Some(|m| {
                // Before the room the shell keeps under the newest message.
                m.insert(
                    m.row_count() - 1,
                    msg(
                        "mnew",
                        true,
                        "Arrived",
                        "A message that just arrived, which wraps over two lines on a narrow pane for sure.",
                    ),
                )
            }),
        ),
        (
            "after a picture loads in the newest message",
            |_| {},
            Some(|m| {
                let at = m.row_count() - 2;
                if let Some(mut row) = m.row_data(at) {
                    row.files = model(vec![FileCard {
                        name: s("photo.png"),
                        state: s("thumb"),
                        thumb_w: 320,
                        thumb_h: 240,
                        ..Default::default()
                    }]);
                    m.set_row_data(at, row);
                }
            }),
        ),
    ]
}

/// One window at `size`: the newest row is wholly above the box with the theme's padding, and
/// the toolbar of the newest row and of the row cut at the top edge stays inside the list.
fn check_bottom(size: (f32, f32)) {
    use slint::Model;
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut found: Vec<String> = Vec::new();
    for (bubbles, (name, before, after)) in [false, true]
        .into_iter()
        .flat_map(|b| bottom_states().into_iter().map(move |st| (b, st)))
    {
        let win = MainWindow::new().expect("a window");
        win.global::<Theme>().set_bubbles(bubbles);
        base(&win);
        let rows = std::rc::Rc::new(VecModel::from(many_messages(40)));
        win.set_messages(ModelRc::from(rows.clone()));
        before(&win);
        win.window().set_size(LogicalSize::new(size.0, size.1));
        win.show().expect("shown");
        win.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        win.set_pin_token(1);
        bottom_drawn(&win);
        if let Some(change) = after {
            change(&rows);
            bottom_drawn(&win);
        }
        let newest = if after.is_some() && rows.row_count() > 42 {
            "Arrived"
        } else {
            "Newest"
        };
        let tag = format!(
            "[{name} {} @ {:.0}x{:.0}]",
            layout_name(bubbles),
            size.0,
            size.1
        );
        let Some(row) = row_named(&win, newest) else {
            found.push(format!("{tag} the newest message is not on screen"));
            continue;
        };
        let Some(list) = area_of(&win, &row) else {
            found.push(format!("{tag} the newest message is in no list"));
            continue;
        };
        if row.bottom() > list.bottom() - (BOTTOM_PADDING - 1.0) {
            found.push(format!(
                "{tag} the newest message ends at {:.0}, the list at {:.0}: it needs {BOTTOM_PADDING} above the box ({})",
                row.bottom(),
                list.bottom(),
                row.says()
            ));
        }
        // The pointer on the newest row: its toolbar is wholly inside the list.
        found.extend(toolbar_inside(
            &win,
            &rows,
            &list,
            &row,
            &tag,
            "the newest row",
        ));
        // The topmost row, which the top edge usually cuts: the same.
        let top = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .iter()
            .map(El::of)
            .filter(|el| el.label.starts_with("Sender") && el.bottom() > list.y + 24.0)
            .min_by(|a, b| a.y.total_cmp(&b.y));
        // None: the newest row fills the whole list (a tall picture), tried above.
        if let Some(top) = top {
            found.extend(toolbar_inside(
                &win,
                &rows,
                &list,
                &top,
                &tag,
                "the row cut at the top edge",
            ));
        }
    }
    assert!(
        found.is_empty(),
        "{} problems:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Marks `row` as the one the keys are on, which shows its toolbar the way the pointer does (a
/// selected row is not scrolled when the list follows the newest message), and asks whether the
/// toolbar lies wholly inside `list`.
fn toolbar_inside(
    win: &MainWindow,
    rows: &VecModel<MsgRow>,
    list: &El,
    row: &El,
    tag: &str,
    which: &str,
) -> Vec<String> {
    use slint::Model;
    // The row's id is the number in its name, or "mlast" / "mnew" for the newest.
    let id = match row.label.split(',').next().unwrap_or("") {
        "Newest" => "mlast".to_string(),
        "Arrived" => "mnew".to_string(),
        name => format!("m{}", name.trim_start_matches("Sender")),
    };
    let Some(at) = (0..rows.row_count()).find(|i| rows.row_data(*i).is_some_and(|r| r.id == id))
    else {
        return vec![format!("{tag} no row {id} to try the toolbar on")];
    };
    let mut r = rows.row_data(at).unwrap_or_default();
    r.selected = true;
    rows.set_row_data(at, r.clone());
    bottom_drawn(win);
    let bars: Vec<El> = ElementQuery::from_root(win)
        .match_accessible_role(AccessibleRole::Groupbox)
        .find_all()
        .iter()
        .filter(|e| e.computed_opacity() > 0.01)
        .map(El::of)
        .filter(|el| el.label == "Message actions")
        .collect();
    let mut out = Vec::new();
    if bars.is_empty() {
        out.push(format!("{tag} the toolbar did not appear on {which}"));
    }
    for bar in bars {
        let inside = bar.y >= list.y - SLACK
            && bar.bottom() <= list.bottom() + SLACK
            && bar.x >= list.x - SLACK
            && bar.right() <= list.right() + SLACK;
        if !inside {
            out.push(format!(
                "{tag} the toolbar on {which} is not inside the list ({}): {}",
                list.says(),
                bar.says()
            ));
        }
    }
    r.selected = false;
    rows.set_row_data(at, r);
    bottom_drawn(win);
    out
}

#[test]
fn the_newest_message_is_wholly_above_the_box_and_its_toolbar_is_inside_the_list_at_the_smallest_window(
) {
    check_bottom(SIZES[0]);
}

#[test]
fn the_newest_message_is_wholly_above_the_box_and_its_toolbar_is_inside_the_list_at_1280x800() {
    check_bottom(SIZES[1]);
}

/// The y of every list row on screen left of `split` (the chat list) or right of it (the
/// conversation), top first.
fn rows_y(win: &MainWindow, left: bool, split: f32) -> Vec<f32> {
    let mut ys: Vec<f32> = ElementQuery::from_root(win)
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .iter()
        .filter(|e| e.computed_opacity() > 0.01)
        .map(|e| (e.absolute_position().x, e.absolute_position().y))
        .filter(|(x, _)| (*x < split) == left)
        .map(|(_, y)| y)
        .collect();
    ys.sort_by(f32::total_cmp);
    ys
}

fn wheel(win: &MainWindow, x: f32, y: f32, dy: f32) {
    win.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(x, y),
        delta_x: 0.0,
        delta_y: dy,
    });
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        win.window().take_snapshot().expect("a headless frame");
    }
}

/// The mouse wheel moves the conversation and the chat list, with the network column and the
/// list at every width. The conversation opens at the newest message, and its rows differ in
/// height: rows measured as they come into view change the content height in the same frame as
/// the wheel, which once made the list jump straight back to the bottom.
#[test]
fn the_wheel_scrolls_the_conversation_and_the_chat_list() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut failures = Vec::new();
    for (thin, list) in [(false, 280.0), (true, 280.0), (false, 72.0), (false, 0.0)] {
        let win = MainWindow::new().expect("a window");
        win.set_rail_thin(thin);
        win.set_list_width(list);
        base(&win);
        let mut many = Vec::new();
        for i in 0..6 {
            many.extend(messages().into_iter().map(|mut m| {
                m.id = s(&format!("{}-{i}", m.id));
                m
            }));
        }
        win.set_messages(model(many));
        win.window().set_size(LogicalSize::new(1280.0, 800.0));
        win.show().expect("shown");
        win.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        wheel(&win, 900.0, 400.0, 0.0);
        let split = (if thin { 16.0 } else { 56.0 }) + list;
        let tag = format!("thin {thin}, list {list}:");
        let before = rows_y(&win, false, split);
        wheel(&win, split + 400.0, 400.0, 300.0);
        let after = rows_y(&win, false, split);
        if before.is_empty() || before == after {
            failures.push(format!(
                "{tag} the wheel did not move the conversation ({} rows)",
                before.len()
            ));
        }
        if list > 0.0 {
            let before = rows_y(&win, true, split);
            wheel(&win, split / 2.0 + 28.0, 500.0, -300.0);
            let after = rows_y(&win, true, split);
            if before.is_empty() || before == after {
                failures.push(format!(
                    "{tag} the wheel did not move the chat list ({} rows)",
                    before.len()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- the side panel keeps the conversation its room ----

/// The panel open on each tab, at the smallest window, 1280x800 and the zoomed smallest window,
/// in both layouts: the conversation (the pane with the header and the message box) keeps its
/// 424 px times the zoom, the panel is drawn (it has room at every size here) and ends at the
/// window's right edge.
#[test]
fn the_conversation_keeps_its_width_beside_the_side_panel() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut problems = Vec::new();
    for ((w, h), zoom) in [
        (SIZES[0], 1.0f32),
        (SIZES[1], 1.0),
        ((SIZES[0].0 * 2.0, SIZES[0].1 * 2.0), 2.0),
        (SIZES[2], 2.0),
        ((SIZES[0].0 * 0.8, SIZES[0].1 * 0.8), 0.8),
    ] {
        for bubbles in [false, true] {
            for (name, setup) in scenes()
                .into_iter()
                .filter(|(n, _)| n.contains("side panel"))
            {
                let win = MainWindow::new().expect("a window");
                win.global::<Theme>().set_bubbles(bubbles);
                win.global::<Theme>().set_zoom(zoom);
                win.set_list_width(280.0);
                setup(&win);
                win.window().set_size(LogicalSize::new(w, h));
                win.show().expect("shown");
                for _ in 0..2 {
                    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(
                        300,
                    ));
                    slint::platform::update_timers_and_animations();
                }
                let at = format!(
                    "[{name} {} @ {w:.0}x{h:.0} zoom {zoom}]",
                    layout_name(bubbles)
                );
                let found = |role: AccessibleRole, label: &str| {
                    ElementQuery::from_root(&win)
                        .match_accessible_role(role)
                        .match_accessible_label(label)
                        .find_all()
                        .first()
                        .map(El::of)
                };
                let Some(pane) = ElementQuery::from_root(&win)
                    .match_type_name("Conversation")
                    .find_all()
                    .first()
                    .map(El::of)
                else {
                    problems.push(format!("{at} no conversation"));
                    continue;
                };
                if pane.w + SLACK < 424.0 * zoom {
                    problems.push(format!("{at} the conversation is {:.1} px wide", pane.w));
                }
                match found(AccessibleRole::Groupbox, "Chat details") {
                    None => problems.push(format!("{at} the side panel is not drawn")),
                    Some(side) => {
                        if (side.right() - w).abs() > SLACK || side.x + SLACK < pane.right() {
                            problems.push(format!(
                                "{at} the panel runs {:.1} to {:.1}, the conversation to {:.1}",
                                side.x,
                                side.right(),
                                pane.right()
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A full `:` list (six stickers, eight emoji) at the smallest window: it is cut to the room
/// above the message box, its title shows, and the chosen line is in view whichever it is.
fn colon_list_in_view(zoom: f32, chosen: i32) {
    colon_list_in_view_from(zoom, chosen, None);
}

/// The same, opened at the `from` size first and then shrunk to the smallest window.
fn colon_list_in_view_from(zoom: f32, chosen: i32, from: Option<(f32, f32)>) {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let (w, h) = (SIZES[0].0 * zoom, SIZES[0].1 * zoom);
    for bubbles in [false, true] {
        let win = MainWindow::new().expect("a window");
        win.global::<Theme>().set_bubbles(bubbles);
        win.global::<Theme>().set_zoom(zoom);
        base(&win);
        win.set_popup_open(true);
        win.set_popup_title(s("Stickers and emoji"));
        win.set_popup_rows(model(
            (0..14)
                .map(|i| PopupRow {
                    label: s(&format!("row {i}")),
                    detail: s(if i < 6 { "sticker" } else { ":smile:" }),
                    index: i,
                    selected: i == chosen,
                    sticker: i < 6,
                    ..Default::default()
                })
                .collect(),
        ));
        let (w0, h0) = from.map_or((w, h), |(a, b)| (a * zoom, b * zoom));
        win.window().set_size(LogicalSize::new(w0, h0));
        win.show().expect("shown");
        win.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        for _ in 0..3 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
            slint::platform::update_timers_and_animations();
            win.window().take_snapshot().expect("a headless frame");
        }
        if from.is_some() {
            win.window().set_size(LogicalSize::new(w, h));
            for _ in 0..3 {
                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
                slint::platform::update_timers_and_animations();
                win.window().take_snapshot().expect("a headless frame");
            }
        }
        let list = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::List)
            .find_all()
            .iter()
            .map(El::of)
            .find(|e| e.label == "Stickers and emoji")
            .expect("the list");
        let title = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::Text)
            .find_all()
            .iter()
            .map(El::of)
            .find(|e| e.label.starts_with("Stickers and emoji   Up"))
            .expect("the title");
        let row = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .iter()
            .find(|e| e.accessible_checked() == Some(true))
            .map(El::of)
            .expect("the chosen row");
        let ctx = format!("zoom {zoom} chosen {chosen} bubbles {bubbles}");
        assert!(
            list.y >= 0.0 && list.y + list.h <= h,
            "{ctx}: list {list:?}"
        );
        assert!(
            title.y >= list.y && title.y + title.h <= list.y + list.h,
            "{ctx}: title {title:?} list {list:?}"
        );
        assert!(
            row.y >= title.y + title.h - 1.0 && row.y + row.h <= list.y + list.h + 0.5,
            "{ctx}: row {row:?} list {list:?}"
        );
    }
}

#[test]
fn a_full_colon_list_keeps_its_title_and_first_row_at_the_smallest_window() {
    colon_list_in_view(1.0, 0);
}

#[test]
fn a_full_colon_list_scrolls_its_last_row_into_view_at_the_smallest_window() {
    colon_list_in_view(1.0, 13);
}

#[test]
fn the_chosen_colon_row_stays_in_view_when_the_window_shrinks() {
    colon_list_in_view_from(1.0, 13, Some(SIZES[1]));
}

#[test]
fn a_full_colon_list_fits_the_smallest_window_at_zoom_200() {
    colon_list_in_view(2.0, 13);
}

/// The Stickers tab's chosen cell, in view in a large window, is scrolled back into view when
/// the window shrinks under it.
#[test]
fn the_chosen_sticker_cell_stays_in_view_when_the_window_shrinks() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let win = MainWindow::new().expect("a window");
    base(&win);
    win.set_picker_open(true);
    win.set_picker_tabs(true);
    win.set_picker_tab(s("stickers"));
    let chosen = 30;
    win.set_picker_stickers(model(
        (0..60)
            .map(|i| StickerRow {
                name: s(&format!("sticker {i}")),
                index: i,
                selected: i == chosen,
                ..Default::default()
            })
            .collect(),
    ));
    let frames = |win: &MainWindow| {
        for _ in 0..3 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
            slint::platform::update_timers_and_animations();
            win.window().take_snapshot().expect("a headless frame");
        }
    };
    let cell = |win: &MainWindow| {
        ElementQuery::from_root(win)
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .iter()
            .map(El::of)
            .find(|e| e.label == format!("Sticker sticker {chosen}"))
            .expect("the cell")
    };
    win.window()
        .set_size(LogicalSize::new(SIZES[1].0, SIZES[1].1));
    win.show().expect("shown");
    win.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    frames(&win);
    win.window()
        .set_size(LogicalSize::new(SIZES[0].0, SIZES[0].1));
    frames(&win);
    let c = cell(&win);
    let area = area_of(&win, &c).expect("the grid scrolls");
    assert!(
        c.y >= area.y - 0.5 && c.y + c.h <= area.y + area.h + 0.5,
        "cell {c:?} grid {area:?}"
    );
}

/// The Stickers tab's chosen cell is scrolled into view when the arrow keys take it past the
/// edge of the grid.
#[test]
fn the_chosen_sticker_cell_is_scrolled_into_view() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    for chosen in [0, 33, 59] {
        let win = MainWindow::new().expect("a window");
        base(&win);
        win.set_picker_open(true);
        win.set_picker_tabs(true);
        win.set_picker_tab(s("stickers"));
        win.set_picker_stickers(model(
            (0..60)
                .map(|i| StickerRow {
                    name: s(&format!("sticker {i}")),
                    index: i,
                    selected: i == chosen,
                    ..Default::default()
                })
                .collect(),
        ));
        win.window()
            .set_size(LogicalSize::new(SIZES[0].0, SIZES[0].1));
        win.show().expect("shown");
        win.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        for _ in 0..3 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
            slint::platform::update_timers_and_animations();
            win.window().take_snapshot().expect("a headless frame");
        }
        let cell = ElementQuery::from_root(&win)
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .iter()
            .map(El::of)
            .find(|e| e.label == format!("Sticker sticker {chosen}"))
            .expect("the cell");
        let area = area_of(&win, &cell).expect("the grid scrolls");
        assert!(
            cell.y >= area.y - 0.5 && cell.y + cell.h <= area.y + area.h + 0.5,
            "chosen {chosen}: cell {cell:?} grid {area:?}"
        );
    }
}

// ---- a long word stays inside the message column ----

/// Rows that each hold the 136-letter word and something that sits under or beside the text: a
/// send state, reactions, a reply quote, an edit mark.
fn long_word_rows() -> Vec<MsgRow> {
    let word = long_word();
    let hearts = || {
        model(vec![
            Reaction {
                emoji: s("\u{1F389}"),
                count: 3,
                mine: true,
            },
            Reaction {
                emoji: s(FAMILY),
                count: 12,
                mine: false,
            },
        ])
    };
    vec![
        MsgRow {
            kind: s("day"),
            label: s("Today"),
            ..Default::default()
        },
        MsgRow {
            mine: true,
            state: s("read"),
            reactions: hearts(),
            ..msg("w1", true, "Me", &word)
        },
        MsgRow {
            reactions: hearts(),
            edited: true,
            ..msg("w2", true, LONG_SENDER, &format!("Look at this {word}"))
        },
        MsgRow {
            mine: true,
            state: s("sent"),
            reply_id: s("w2"),
            reply_sender: s(LONG_SENDER),
            reply_text: s(&word),
            ..msg(
                "w3",
                true,
                "Me",
                &format!("{word} and then some words after it"),
            )
        },
        MsgRow {
            state: s("pending"),
            mine: true,
            ..msg("w4", false, "Me", LONG_URL)
        },
    ]
}

/// What inside the conversation pane is drawn past its left or right edge: any element, with a
/// role or not, except inside a strip that scrolls sideways on purpose.
fn outside_the_pane(win: &MainWindow) -> Vec<String> {
    let handles = ElementQuery::from_root(win)
        .match_type_name("Conversation")
        .find_all();
    let Some(pane_handle) = handles.first() else {
        return vec!["no conversation".into()];
    };
    let pane = El::of(pane_handle);
    let inside = pane_handle.query_descendants().find_all();
    let mut strips: HashSet<String> = HashSet::new();
    for e in &inside {
        if e.accessible_orientation() == Some(Orientation::Horizontal) {
            strips.extend(
                e.query_descendants()
                    .find_all()
                    .iter()
                    .map(|d| El::of(d).key()),
            );
        }
    }
    let mut out = Vec::new();
    let mut seen = 0;
    for e in &inside {
        let el = El::of(e);
        if el.w < 0.5 || el.h < 0.5 || strips.contains(&el.key()) {
            continue;
        }
        seen += 1;
        if el.x < pane.x - SLACK || el.right() > pane.right() + SLACK {
            out.push(format!(
                "{} {:?} spans {:.0} to {:.0}, the pane spans {:.0} to {:.0}",
                e.type_name().unwrap_or_default(),
                shorten(&el.label),
                el.x,
                el.right(),
                pane.x,
                pane.right()
            ));
        }
    }
    assert!(seen > 20, "only {seen} elements were measured");
    out
}

#[test]
fn a_long_word_stays_inside_its_pane_in_both_layouts_beside_the_members_panel() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let mut problems = Vec::new();
    for ((w, h), zoom, panel_width) in [
        (SIZES[0], 1.0f32, 320.0f32),
        (SIZES[0], 1.0, 560.0),
        (SIZES[1], 1.0, 320.0),
        ((SIZES[0].0 * 2.0, SIZES[0].1 * 2.0), 2.0, 320.0),
    ] {
        for bubbles in [false, true] {
            let win = MainWindow::new().expect("a window");
            win.global::<Theme>().set_bubbles(bubbles);
            win.global::<Theme>().set_zoom(zoom);
            win.set_list_width(280.0);
            panel(&win, "members");
            win.set_panel_width(panel_width);
            win.set_panel_summary(s("40 people"));
            win.set_members(model(members(40)));
            win.set_messages(model(long_word_rows()));
            win.window().set_size(LogicalSize::new(w, h));
            win.show().expect("shown");
            for _ in 0..2 {
                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
                slint::platform::update_timers_and_animations();
            }
            win.window().take_snapshot().expect("a headless frame");
            for p in outside_the_pane(&win) {
                problems.push(format!(
                    "[{} @ {w:.0}x{h:.0} zoom {zoom} panel {panel_width}] {p}",
                    layout_name(bubbles)
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
