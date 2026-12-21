//! The settings pages of the window: which rows each page has, and what one change does to the
//! settings and to `settings.toml`. Pure: no window, no files. `change` returns the new settings
//! and the file edits that go with them, as the terminal app's settings screen does, with the
//! same limits and the same refusals.
//!
//! The Teams setup values (`config.json`) and the Keys and About pages are not rows of this
//! kind; the app handles them itself.

use chatcli_core::settings::{
    accent_rgb, accent_spelling, fill_spelling, switch_setting, GuiSettings, SettingEdit,
    SettingValue, Settings, CHAT_LIST_AVATARS, CHAT_LIST_MAX, CHAT_LIST_MIN, CHAT_PATTERNS,
    CHAT_SECTION_MODES, DATE_ORDERS, GUI_ACCENTS, GUI_DENSITIES, GUI_MOTIONS, GUI_RADIUS_MAX,
    GUI_THEMES, GUI_ZOOM_DEFAULT, GUI_ZOOM_MAX, GUI_ZOOM_MIN, GUI_ZOOM_STEP, LAYOUT_PRESETS,
    MESSAGE_LAYOUTS, NETWORK_COLUMNS, NOTIFY_PREVIEWS, SIDE_PANEL_MAX, SIDE_PANEL_MIN,
    SIDE_PANEL_MODES, TIME_FORMATS, TOP_BAR_MODES,
};

use crate::colours::{self, Rgb};

/// A page of the settings screen, in the order the list shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Appearance,
    Layout,
    Notifications,
    Media,
    Teams,
    WhatsApp,
    Keys,
    About,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Page::Appearance,
        Page::Layout,
        Page::Notifications,
        Page::Media,
        Page::Teams,
        Page::WhatsApp,
        Page::Keys,
        Page::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Layout => "Layout",
            Page::Notifications => "Notifications",
            Page::Media => "Media",
            Page::Teams => "Teams",
            Page::WhatsApp => "WhatsApp",
            Page::Keys => "Keys",
            Page::About => "About",
        }
    }

    pub fn from_title(title: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|p| p.title() == title)
    }
}

/// One setting the pages change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Id {
    Theme,
    Radius,
    Motion,
    Zoom,
    Accent,
    BubbleOwn,
    BubbleOther,
    ChatBackground,
    ChatPattern,
    ResetColours,
    TimeFormat,
    DateOrder,
    MessageLayout,
    NetworkColumn,
    Preset,
    ChatSections,
    SidePanel,
    TopBar,
    Density,
    NotifEnabled,
    NotifPreview,
    NotifSound,
    CacheMaxMb,
    RetentionDays,
    MaxFileMb,
    FilesRead,
    FilesWrite,
    TeamsPhotos,
    SendReadReceipts,
    SendTyping,
    DownloadImages,
    AutoPlayVoice,
}

impl Id {
    pub const ALL: [Id; 32] = [
        Id::Theme,
        Id::Radius,
        Id::Motion,
        Id::Zoom,
        Id::Accent,
        Id::BubbleOwn,
        Id::BubbleOther,
        Id::ChatBackground,
        Id::ChatPattern,
        Id::ResetColours,
        Id::TimeFormat,
        Id::DateOrder,
        Id::MessageLayout,
        Id::NetworkColumn,
        Id::Preset,
        Id::ChatSections,
        Id::SidePanel,
        Id::TopBar,
        Id::Density,
        Id::NotifEnabled,
        Id::NotifPreview,
        Id::NotifSound,
        Id::CacheMaxMb,
        Id::RetentionDays,
        Id::MaxFileMb,
        Id::FilesRead,
        Id::FilesWrite,
        Id::TeamsPhotos,
        Id::SendReadReceipts,
        Id::SendTyping,
        Id::DownloadImages,
        Id::AutoPlayVoice,
    ];

    /// The word the window sends back: `table.key` as in `settings.toml`.
    pub fn key(self) -> &'static str {
        match self {
            Id::Theme => "gui.theme",
            Id::Zoom => "gui.zoom",
            Id::Radius => "gui.radius",
            Id::Motion => "gui.motion",
            Id::Accent => "gui.accent",
            Id::BubbleOwn => "gui.bubble_own",
            Id::BubbleOther => "gui.bubble_other",
            Id::ChatBackground => "gui.chat_background",
            Id::ChatPattern => "gui.chat_pattern",
            Id::ResetColours => "gui.reset_colours",
            Id::TimeFormat => "layout.time_format",
            Id::DateOrder => "layout.date_order",
            Id::MessageLayout => "gui.message_layout",
            Id::NetworkColumn => "gui.networks",
            Id::Preset => "gui.preset",
            Id::ChatSections => "gui.chat_sections",
            Id::SidePanel => "gui.side_panel",
            Id::TopBar => "gui.top_bar",
            Id::Density => "gui.density",
            Id::NotifEnabled => "notifications.enabled",
            Id::NotifPreview => "notifications.preview",
            Id::NotifSound => "notifications.sound",
            Id::CacheMaxMb => "media.cache_max_mb",
            Id::RetentionDays => "media.retention_days",
            Id::MaxFileMb => "media.max_file_mb",
            Id::FilesRead => "teams.files_read",
            Id::FilesWrite => "teams.files_write",
            Id::TeamsPhotos => "teams.photos",
            Id::SendReadReceipts => "whatsapp.send_read_receipts",
            Id::SendTyping => "whatsapp.send_typing",
            Id::DownloadImages => "whatsapp.download_images",
            Id::AutoPlayVoice => "media.auto_play_voice",
        }
    }

    pub fn from_key(key: &str) -> Option<Id> {
        Id::ALL.into_iter().find(|i| i.key() == key)
    }

    fn table_key(self) -> (&'static str, &'static str) {
        self.key().split_once('.').unwrap_or(("", ""))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// On or off.
    Toggle,
    /// One of a few words, side by side.
    Choice,
    /// A whole number typed in a box, applied with Enter.
    Number,
    /// A whole number moved on a track.
    Slider,
    /// A colour typed as `#rrggbb` (a preset name too, where the row has presets).
    Colour,
    /// A button: pressing it sends the id with the value "press".
    Action,
    /// The zoom: a "-" button, the percent and a "+" button; the percent can be typed.
    Zoom,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Toggle => "toggle",
            Kind::Choice => "choice",
            Kind::Number => "number",
            Kind::Slider => "slider",
            Kind::Colour => "colour",
            Kind::Action => "action",
            Kind::Zoom => "zoom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: Id,
    pub name: &'static str,
    /// One line under the name.
    pub note: &'static str,
    pub kind: Kind,
    /// "on" / "off", the chosen label, or the number as text.
    pub value: String,
    /// The labels of a Choice, in the order they are shown. A Zoom row has its least and its
    /// most.
    pub options: Vec<&'static str>,
    /// The colours of a Colour row's presets, in the order of `options`.
    pub swatches: Vec<Rgb>,
}

pub const MSG_CACHE: &str = "INVALID - use a whole number from 1 to 100000";
pub const MSG_DAYS: &str = "INVALID - use a whole number from 1 to 3650";
pub const MSG_FILE: &str = "INVALID - use a whole number from 1 to 2048";
pub const MSG_COLOUR: &str = "INVALID - use a colour like #4a53d0";
pub const MSG_ZOOM: &str = "INVALID - use 80 to 200 in steps of 10";

// Spelling in `settings.toml` and the label the window shows for it.
const THEME_LABELS: [(&str, &str); 3] =
    [("dark", "Dark"), ("light", "Light"), ("system", "System")];
const MOTION_LABELS: [(&str, &str); 3] = [("system", "System"), ("on", "On"), ("off", "Off")];
const PATTERN_LABELS: [(&str, &str); 3] = [("plain", "Plain"), ("dots", "Dots"), ("grid", "Grid")];
const LAYOUT_LABELS: [(&str, &str); 2] = [("list", "List"), ("bubbles", "Bubbles")];
const NETWORK_LABELS: [(&str, &str); 2] = [("full", "Full"), ("thin", "Thin")];
const PRESET_LABELS: [(&str, &str); 3] = [
    ("classic", "Classic"),
    ("compact", "Compact"),
    ("grouped", "Grouped"),
];
const SWITCH_LABELS: [(&str, &str); 2] = [("off", "Off"), ("on", "On")];
const PANEL_LABELS: [(&str, &str); 2] = [("closed", "Closed"), ("open", "Open")];
const DENSITY_LABELS: [(&str, &str); 2] = [("comfortable", "Comfortable"), ("compact", "Compact")];
/// What the Preset row says when the keys match none of the presets.
pub const PRESET_CUSTOM: &str = "Custom";
const TIME_LABELS: [(&str, &str); 2] = [("24h", "24h"), ("12h", "12h")];
const DATE_LABELS: [(&str, &str); 3] = [
    ("dmy", "DD/MM/YY"),
    ("mdy", "MM/DD/YY"),
    ("ymd", "YYYY-MM-DD"),
];
const PREVIEW_LABELS: [(&str, &str); 3] = [("off", "Off"), ("sender", "Sender"), ("full", "Full")];

fn labels(table: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    table.iter().map(|(_, l)| *l).collect()
}

fn label_for(table: &[(&'static str, &'static str)], spelling: &str) -> &'static str {
    table
        .iter()
        .find(|(s, _)| *s == spelling)
        .map_or("", |(_, l)| *l)
}

fn spelling_for(table: &[(&'static str, &'static str)], label: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(_, l)| l.eq_ignore_ascii_case(label.trim()))
        .map(|(s, _)| *s)
}

fn spelling_of(modes: &[(&'static str, bool)], on: bool) -> &'static str {
    modes.iter().find(|(_, v)| *v == on).map_or("", |(n, _)| n)
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_string()
}

fn toggle(id: Id, name: &'static str, note: &'static str, on: bool) -> Row {
    Row {
        id,
        name,
        note,
        kind: Kind::Toggle,
        value: on_off(on),
        options: Vec::new(),
        swatches: Vec::new(),
    }
}

fn number(id: Id, name: &'static str, note: &'static str, value: String) -> Row {
    Row {
        id,
        name,
        note,
        kind: Kind::Number,
        value,
        options: Vec::new(),
        swatches: Vec::new(),
    }
}

fn choice(
    id: Id,
    name: &'static str,
    note: &'static str,
    table: &[(&'static str, &'static str)],
    current: &str,
) -> Row {
    Row {
        id,
        name,
        note,
        kind: Kind::Choice,
        value: label_for(table, current).to_string(),
        options: labels(table),
        swatches: Vec::new(),
    }
}

fn colour(id: Id, name: &'static str, note: &'static str, value: &str) -> Row {
    Row {
        id,
        name,
        note,
        kind: Kind::Colour,
        value: value.to_string(),
        options: Vec::new(),
        swatches: Vec::new(),
    }
}

/// The rows of `page`. Teams has only its toggles here: the three setup values are the app's.
/// Keys and About have no rows.
pub fn rows(page: Page, s: &Settings) -> Vec<Row> {
    match page {
        Page::Appearance => vec![
            choice(
                Id::Theme,
                "Theme",
                "System follows Windows.",
                &THEME_LABELS,
                GUI_THEMES
                    .iter()
                    .find(|(_, t)| *t == s.gui.theme)
                    .map_or("system", |(n, _)| n),
            ),
            Row {
                id: Id::Radius,
                name: "Corner radius",
                note: "Every corner in the app. 0 is square.",
                kind: Kind::Slider,
                value: s.gui.radius.to_string(),
                options: Vec::new(),
                swatches: Vec::new(),
            },
            choice(
                Id::Motion,
                "Motion",
                "Fades and slides. System follows Windows animation effects.",
                &MOTION_LABELS,
                GUI_MOTIONS
                    .iter()
                    .find(|(_, m)| *m == s.gui.motion)
                    .map_or("system", |(n, _)| n),
            ),
            Row {
                id: Id::Zoom,
                name: "Zoom",
                note: "Text, spacing and controls. The keys are on the Keys page.",
                kind: Kind::Zoom,
                value: s.gui.zoom.to_string(),
                options: vec!["80", "200"],
                swatches: Vec::new(),
            },
            Row {
                id: Id::Accent,
                name: "Accent",
                note: "A preset, or type #rrggbb.",
                kind: Kind::Colour,
                value: s.gui.accent.clone(),
                options: GUI_ACCENTS.iter().map(|(n, _)| *n).collect(),
                swatches: GUI_ACCENTS
                    .iter()
                    .filter_map(|(_, hex)| accent_rgb(hex))
                    .collect(),
            },
            colour(
                Id::BubbleOwn,
                "My messages",
                "Empty: from the accent.",
                &s.gui.bubble_own,
            ),
            colour(
                Id::BubbleOther,
                "Other messages",
                "Empty: the usual grey.",
                &s.gui.bubble_other,
            ),
            colour(
                Id::ChatBackground,
                "Chat background",
                "Empty: the pane colour.",
                &s.gui.chat_background,
            ),
            choice(
                Id::ChatPattern,
                "Pattern",
                "Drawn faintly behind the messages.",
                &PATTERN_LABELS,
                CHAT_PATTERNS
                    .iter()
                    .find(|(_, p)| *p == s.gui.chat_pattern)
                    .map_or("plain", |(n, _)| n),
            ),
            Row {
                id: Id::ResetColours,
                name: "Reset colours",
                note: "Accent, messages and background.",
                kind: Kind::Action,
                value: "Reset".to_string(),
                options: Vec::new(),
                swatches: Vec::new(),
            },
        ],
        Page::Layout => vec![
            Row {
                value: s
                    .gui
                    .preset()
                    .map_or(PRESET_CUSTOM, |p| {
                        LAYOUT_PRESETS
                            .iter()
                            .find(|(_, q)| *q == p)
                            .map_or("", |(n, _)| label_for(&PRESET_LABELS, n))
                    })
                    .to_string(),
                ..choice(
                    Id::Preset,
                    "Preset",
                    "Sets the rows below. Change one and this reads Custom.",
                    &PRESET_LABELS,
                    "",
                )
            },
            choice(
                Id::TimeFormat,
                "Time format",
                "24h or 12h.",
                &TIME_LABELS,
                TIME_FORMATS
                    .iter()
                    .find(|(_, t)| *t == s.layout.time_format)
                    .map_or("24h", |(n, _)| n),
            ),
            choice(
                Id::DateOrder,
                "Date order",
                "Day, month and year.",
                &DATE_LABELS,
                DATE_ORDERS
                    .iter()
                    .find(|(_, d)| *d == s.layout.date_order)
                    .map_or("dmy", |(n, _)| n),
            ),
            choice(
                Id::MessageLayout,
                "Message layout",
                "Bubbles: yours on the right, theirs on the left.",
                &LAYOUT_LABELS,
                MESSAGE_LAYOUTS
                    .iter()
                    .find(|(_, l)| *l == s.gui.message_layout)
                    .map_or("", |(n, _)| n),
            ),
            choice(
                Id::NetworkColumn,
                "Network column",
                "Thin: a slim strip with a bar for each network.",
                &NETWORK_LABELS,
                NETWORK_COLUMNS
                    .iter()
                    .find(|(_, c)| *c == s.gui.networks)
                    .map_or("", |(n, _)| n),
            ),
            choice(
                Id::ChatSections,
                "Chat sections",
                "On: the list in groups (Pinned, Unread, Groups, Direct) that fold.",
                &SWITCH_LABELS,
                spelling_of(&CHAT_SECTION_MODES, s.gui.chat_sections),
            ),
            choice(
                Id::SidePanel,
                "Side panel",
                "Open: beside every chat when the window is wide enough.",
                &PANEL_LABELS,
                spelling_of(&SIDE_PANEL_MODES, s.gui.side_panel_kept),
            ),
            choice(
                Id::TopBar,
                "Top bar",
                "On: a search field across the top. Hides Find a chat.",
                &SWITCH_LABELS,
                spelling_of(&TOP_BAR_MODES, s.gui.top_bar),
            ),
            choice(
                Id::Density,
                "Density",
                "Compact: one-line chats, tighter messages, small avatars.",
                &DENSITY_LABELS,
                GUI_DENSITIES
                    .iter()
                    .find(|(_, d)| *d == s.gui.density)
                    .map_or("comfortable", |(n, _)| n),
            ),
        ],
        Page::Notifications => vec![
            toggle(
                Id::NotifEnabled,
                "Enabled",
                "Desktop toasts for new messages.",
                s.notifications.enabled,
            ),
            choice(
                Id::NotifPreview,
                "Preview",
                "Off or Sender: no message text in toasts.",
                &PREVIEW_LABELS,
                NOTIFY_PREVIEWS
                    .iter()
                    .find(|(_, p)| *p == s.notifications.preview)
                    .map_or("full", |(n, _)| n),
            ),
            toggle(
                Id::NotifSound,
                "Sound",
                "Play a sound.",
                s.notifications.sound,
            ),
        ],
        Page::Media => vec![
            number(
                Id::CacheMaxMb,
                "Cache size (MB)",
                "1 to 100000. Used at the next download or start.",
                s.media.cache_max_mb.to_string(),
            ),
            number(
                Id::RetentionDays,
                "Keep files (days)",
                "1 to 3650. Used at the next download or start.",
                s.media.retention_days.to_string(),
            ),
            number(
                Id::MaxFileMb,
                "Largest file (MB)",
                "1 to 2048, not above the cache size.",
                s.media.max_file_mb.to_string(),
            ),
            toggle(
                Id::AutoPlayVoice,
                "Play next voice note automatically",
                "When a voice note ends, the next one in the chat starts.",
                s.media.auto_play_voice,
            ),
        ],
        Page::Teams => vec![
            toggle(
                Id::FilesRead,
                "File downloads",
                "Needs a new sign-in.",
                s.teams.files_read,
            ),
            toggle(
                Id::FilesWrite,
                "Sending files",
                "Through your OneDrive. Needs a new sign-in.",
                s.teams.files_write,
            ),
            toggle(
                Id::TeamsPhotos,
                "Profile photos",
                "Needs a new sign-in.",
                s.teams.photos,
            ),
        ],
        Page::WhatsApp => vec![
            toggle(
                Id::SendReadReceipts,
                "Send read receipts",
                "On: others see when you read.",
                s.whatsapp.send_read_receipts,
            ),
            toggle(
                Id::SendTyping,
                "Send typing",
                "On: others see when you type.",
                s.whatsapp.send_typing,
            ),
            toggle(
                Id::DownloadImages,
                "Download images",
                "On: pictures load when a chat opens.",
                s.whatsapp.download_images,
            ),
        ],
        Page::Keys | Page::About => Vec::new(),
    }
}

/// The page that holds a setting, for the tests and for opening the right one.
#[cfg(test)]
pub fn page_of(id: Id) -> Page {
    Page::ALL
        .into_iter()
        .find(|p| rows(*p, &Settings::default()).iter().any(|r| r.id == id))
        .unwrap_or(Page::About)
}

type Done = Result<(Settings, Vec<SettingEdit>), String>;

/// A pointer this close to the list's left edge (or closer) hides the list.
const HIDE_WITHIN: f32 = 36.0;

/// The width the chat list takes when its right edge is dragged to `wanted` pixels from the
/// list's left edge: the full list from `CHAT_LIST_MIN` up (not past `CHAT_LIST_MAX`), the
/// avatars width below that, and nothing at all within `HIDE_WITHIN` of the edge.
pub fn chat_list_width_for(wanted: f32) -> u16 {
    if wanted <= HIDE_WITHIN {
        0
    } else if wanted < f32::from(CHAT_LIST_MIN) {
        CHAT_LIST_AVATARS
    } else {
        wanted.min(f32::from(CHAT_LIST_MAX)) as u16
    }
}

/// The chat list was dragged (or double-clicked) to `px`: the new settings and the file edit.
pub fn change_chat_list_width(s: &Settings, px: u16) -> (Settings, Vec<SettingEdit>) {
    let mut n = s.clone();
    n.gui.chat_list_width = chat_list_width_for(f32::from(px));
    let edits = edit(
        "gui",
        "chat_list_width",
        SettingValue::Int(i64::from(n.gui.chat_list_width)),
    );
    (n, edits)
}

/// The width the side panel takes when its left edge is dragged to `wanted` pixels from its
/// right edge (at zoom 100): never under `SIDE_PANEL_MIN` or over `SIDE_PANEL_MAX`.
pub fn side_panel_width_for(wanted: f32) -> u16 {
    wanted.clamp(f32::from(SIDE_PANEL_MIN), f32::from(SIDE_PANEL_MAX)) as u16
}

/// The side panel was dragged (or double-clicked) to `px`: the new settings and the file edit.
pub fn change_side_panel_width(s: &Settings, px: u16) -> (Settings, Vec<SettingEdit>) {
    let mut n = s.clone();
    n.gui.side_panel_width = side_panel_width_for(f32::from(px));
    let edits = edit(
        "gui",
        "side_panel_width",
        SettingValue::Int(i64::from(n.gui.side_panel_width)),
    );
    (n, edits)
}

/// The side panel was opened or closed.
pub fn change_side_panel_open(s: &Settings, open: bool) -> (Settings, Vec<SettingEdit>) {
    let mut n = s.clone();
    n.gui.side_panel_open = open;
    let edits = edit("gui", "side_panel_open", SettingValue::Bool(open));
    (n, edits)
}

/// A section was folded or opened: the new settings and the file edit.
pub fn change_folded_sections(s: &Settings, folded: Vec<String>) -> (Settings, Vec<SettingEdit>) {
    let mut n = s.clone();
    n.gui.folded_sections = folded.clone();
    let edits = if folded.is_empty() {
        vec![SettingEdit::remove("gui", "folded_sections")]
    } else {
        edit("gui", "folded_sections", SettingValue::List(folded))
    };
    (n, edits)
}

fn on(value: &str) -> Result<bool, String> {
    match value.trim() {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        other => Err(format!("INVALID - '{other}' is not on or off")),
    }
}

fn whole(value: &str, low: u64, high: u64, message: &str) -> Result<u64, String> {
    value
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|n| (low..=high).contains(n))
        .ok_or_else(|| message.to_string())
}

/// The zoom after `value` from `now`: "+" and "-" are a step (not past the ends), "reset" is the
/// default, anything else is a percent as typed (a trailing % is fine) that must be on a step.
pub fn zoom_after(now: u16, value: &str) -> Result<u16, String> {
    let v = value.trim();
    let wanted = match v {
        "+" => now.saturating_add(GUI_ZOOM_STEP),
        "-" => now.saturating_sub(GUI_ZOOM_STEP),
        "reset" => GUI_ZOOM_DEFAULT,
        _ => v
            .trim_end_matches('%')
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|z| {
                (GUI_ZOOM_MIN..=GUI_ZOOM_MAX).contains(z) && z.is_multiple_of(GUI_ZOOM_STEP)
            })
            .ok_or(MSG_ZOOM)?,
    };
    Ok(wanted.clamp(GUI_ZOOM_MIN, GUI_ZOOM_MAX))
}

fn edit(table: &str, key: &str, v: SettingValue) -> Vec<SettingEdit> {
    vec![SettingEdit::set(table, key, v)]
}

/// Applies one change to `s`: the new settings plus the file edit, or the sentence to show under
/// the control. `value` is "on" or "off", a choice's label, or a number as typed.
pub fn change(s: &Settings, id: Id, value: &str) -> Done {
    let mut n = s.clone();
    let (table, key) = id.table_key();
    let spelled = |labels: &[(&'static str, &'static str)]| {
        spelling_for(labels, value)
            .ok_or_else(|| format!("INVALID - '{}' is not a choice", value.trim()))
    };
    let edits = match id {
        Id::Theme => {
            let sp = spelled(&THEME_LABELS)?;
            let (_, theme) = GUI_THEMES
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such theme")?;
            n.gui.theme = theme;
            edit(table, key, theme.to_setting())
        }
        Id::Zoom => {
            let z = zoom_after(s.gui.zoom, value)?;
            n.gui.zoom = z;
            edit(table, key, SettingValue::Int(i64::from(z)))
        }
        Id::Radius => {
            let r = whole(
                value,
                0,
                u64::from(GUI_RADIUS_MAX),
                "INVALID - use a whole number from 0 to 10",
            )?;
            n.gui.radius = r as u8;
            edit(table, key, SettingValue::Int(r as i64))
        }
        Id::Motion => {
            let sp = spelled(&MOTION_LABELS)?;
            let (_, motion) = GUI_MOTIONS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such motion setting")?;
            n.gui.motion = motion;
            edit(table, key, motion.to_setting())
        }
        Id::Accent => {
            let sp = accent_spelling(value).ok_or(MSG_COLOUR)?;
            n.gui.accent = sp.clone();
            edit(table, key, SettingValue::Str(sp))
        }
        Id::BubbleOwn | Id::BubbleOther | Id::ChatBackground => {
            let sp = fill_spelling(value).ok_or(MSG_COLOUR)?;
            let slot = match id {
                Id::BubbleOwn => &mut n.gui.bubble_own,
                Id::BubbleOther => &mut n.gui.bubble_other,
                _ => &mut n.gui.chat_background,
            };
            slot.clone_from(&sp);
            if sp.is_empty() {
                vec![SettingEdit::remove(table, key)]
            } else {
                edit(table, key, SettingValue::Str(sp))
            }
        }
        Id::ChatPattern => {
            let sp = spelled(&PATTERN_LABELS)?;
            let (_, v) = CHAT_PATTERNS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such pattern")?;
            n.gui.chat_pattern = v;
            edit(table, key, v.to_setting())
        }
        Id::ResetColours => {
            let d = GuiSettings::default();
            n.gui.accent = d.accent;
            n.gui.bubble_own = d.bubble_own;
            n.gui.bubble_other = d.bubble_other;
            n.gui.chat_background = d.chat_background;
            n.gui.chat_pattern = d.chat_pattern;
            [
                "accent",
                "bubble_own",
                "bubble_other",
                "chat_background",
                "chat_pattern",
            ]
            .iter()
            .map(|k| SettingEdit::remove(table, k))
            .collect()
        }
        Id::TimeFormat => {
            let sp = spelled(&TIME_LABELS)?;
            let (_, v) = TIME_FORMATS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such format")?;
            n.layout.time_format = v;
            edit(table, key, v.to_setting())
        }
        Id::DateOrder => {
            let sp = spelled(&DATE_LABELS)?;
            let (_, v) = DATE_ORDERS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such order")?;
            n.layout.date_order = v;
            edit(table, key, v.to_setting())
        }
        Id::MessageLayout => {
            let sp = spelled(&LAYOUT_LABELS)?;
            let (_, v) = MESSAGE_LAYOUTS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such layout")?;
            n.gui.message_layout = v;
            edit(table, key, v.to_setting())
        }
        Id::NetworkColumn => {
            let sp = spelled(&NETWORK_LABELS)?;
            let (_, v) = NETWORK_COLUMNS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such column")?;
            n.gui.networks = v;
            edit(table, key, v.to_setting())
        }
        Id::Preset => {
            let sp = spelled(&PRESET_LABELS)?;
            let (_, preset) = LAYOUT_PRESETS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such preset")?;
            let names_layout = preset.apply(&mut n.gui);
            let mut e = vec![
                SettingEdit::set(table, "networks", n.gui.networks.to_setting()),
                SettingEdit::set(
                    table,
                    "chat_sections",
                    switch_setting(&CHAT_SECTION_MODES, n.gui.chat_sections),
                ),
                SettingEdit::set(
                    table,
                    "side_panel",
                    switch_setting(&SIDE_PANEL_MODES, n.gui.side_panel_kept),
                ),
                SettingEdit::set(
                    table,
                    "side_panel_open",
                    SettingValue::Bool(n.gui.side_panel_open),
                ),
                SettingEdit::set(
                    table,
                    "top_bar",
                    switch_setting(&TOP_BAR_MODES, n.gui.top_bar),
                ),
                SettingEdit::set(table, "density", n.gui.density.to_setting()),
            ];
            if names_layout {
                e.push(SettingEdit::set(
                    table,
                    "message_layout",
                    n.gui.message_layout.to_setting(),
                ));
            }
            e
        }
        Id::ChatSections => {
            let sp = spelled(&SWITCH_LABELS)?;
            n.gui.chat_sections = sp == "on";
            edit(
                table,
                key,
                switch_setting(&CHAT_SECTION_MODES, n.gui.chat_sections),
            )
        }
        Id::SidePanel => {
            let sp = spelled(&PANEL_LABELS)?;
            n.gui.side_panel_kept = sp == "open";
            let mut e = edit(
                table,
                key,
                switch_setting(&SIDE_PANEL_MODES, n.gui.side_panel_kept),
            );
            // Open shows at once: the panel's own state follows (closing it is the header
            // button's job, so Closed leaves it as it is).
            if n.gui.side_panel_kept && !n.gui.side_panel_open {
                n.gui.side_panel_open = true;
                e.push(SettingEdit::set(
                    table,
                    "side_panel_open",
                    SettingValue::Bool(true),
                ));
            }
            e
        }
        Id::TopBar => {
            let sp = spelled(&SWITCH_LABELS)?;
            n.gui.top_bar = sp == "on";
            edit(table, key, switch_setting(&TOP_BAR_MODES, n.gui.top_bar))
        }
        Id::Density => {
            let sp = spelled(&DENSITY_LABELS)?;
            let (_, v) = GUI_DENSITIES
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such density")?;
            n.gui.density = v;
            edit(table, key, v.to_setting())
        }
        Id::NotifPreview => {
            let sp = spelled(&PREVIEW_LABELS)?;
            let (_, v) = NOTIFY_PREVIEWS
                .iter()
                .find(|(name, _)| *name == sp)
                .copied()
                .ok_or("INVALID - no such preview")?;
            n.notifications.preview = v;
            edit(table, key, v.to_setting())
        }
        Id::NotifEnabled => {
            n.notifications.enabled = on(value)?;
            edit(table, key, SettingValue::Bool(n.notifications.enabled))
        }
        Id::NotifSound => {
            n.notifications.sound = on(value)?;
            edit(table, key, SettingValue::Bool(n.notifications.sound))
        }
        Id::CacheMaxMb => {
            let v = whole(value, 1, 100_000, MSG_CACHE)?;
            if v < s.media.max_file_mb {
                return Err(format!(
                    "INVALID - must not be below the largest file ({} MB)",
                    s.media.max_file_mb
                ));
            }
            n.media.cache_max_mb = v;
            edit(table, key, SettingValue::Int(v as i64))
        }
        Id::RetentionDays => {
            let v = whole(value, 1, 3650, MSG_DAYS)?;
            n.media.retention_days = v as u32;
            edit(table, key, SettingValue::Int(v as i64))
        }
        Id::MaxFileMb => {
            let v = whole(value, 1, 2048, MSG_FILE)?;
            if v > s.media.cache_max_mb {
                return Err(format!(
                    "INVALID - must not be above the cache size ({} MB)",
                    s.media.cache_max_mb
                ));
            }
            n.media.max_file_mb = v;
            edit(table, key, SettingValue::Int(v as i64))
        }
        Id::AutoPlayVoice => {
            n.media.auto_play_voice = on(value)?;
            edit(table, key, SettingValue::Bool(n.media.auto_play_voice))
        }
        Id::FilesRead => {
            n.teams.files_read = on(value)?;
            edit(table, key, SettingValue::Bool(n.teams.files_read))
        }
        Id::FilesWrite => {
            n.teams.files_write = on(value)?;
            edit(table, key, SettingValue::Bool(n.teams.files_write))
        }
        Id::TeamsPhotos => {
            n.teams.photos = on(value)?;
            edit(table, key, SettingValue::Bool(n.teams.photos))
        }
        Id::SendReadReceipts => {
            n.whatsapp.send_read_receipts = on(value)?;
            edit(
                table,
                key,
                SettingValue::Bool(n.whatsapp.send_read_receipts),
            )
        }
        Id::SendTyping => {
            n.whatsapp.send_typing = on(value)?;
            edit(table, key, SettingValue::Bool(n.whatsapp.send_typing))
        }
        Id::DownloadImages => {
            n.whatsapp.download_images = on(value)?;
            edit(table, key, SettingValue::Bool(n.whatsapp.download_images))
        }
    };
    if n.gui != s.gui && colours::derive(&n.gui).is_none() {
        return Err(colours::UNREADABLE.to_string());
    }
    Ok((n, edits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chatcli_core::settings::{
        ChatPattern, DateOrder, GuiMotion, GuiTheme, MessageLayout, NetworkColumn, NotifyPreview,
        TimeFormat,
    };

    fn run(s: &Settings, id: Id, v: &str) -> (Settings, Vec<SettingEdit>) {
        change(s, id, v).expect("change ok")
    }

    fn err(s: &Settings, id: Id, v: &str) -> String {
        change(s, id, v).expect_err("change refused")
    }

    #[test]
    fn every_setting_is_on_exactly_one_page_and_its_key_round_trips() {
        for id in Id::ALL {
            assert_eq!(Id::from_key(id.key()), Some(id));
            let pages: Vec<Page> = Page::ALL
                .into_iter()
                .filter(|p| rows(*p, &Settings::default()).iter().any(|r| r.id == id))
                .collect();
            assert_eq!(pages.len(), 1, "{id:?}");
        }
        assert_eq!(Id::from_key("nope"), None);
        for p in Page::ALL {
            assert_eq!(Page::from_title(p.title()), Some(p));
        }
        assert_eq!(page_of(Id::SendTyping), Page::WhatsApp);
    }

    #[test]
    fn the_rows_read_the_settings_they_show() {
        let mut s = Settings::default();
        s.gui.theme = GuiTheme::Light;
        s.gui.radius = 7;
        s.layout.time_format = TimeFormat::H12;
        s.layout.date_order = DateOrder::Ymd;
        s.notifications.preview = NotifyPreview::Sender;
        s.notifications.sound = false;
        s.media.cache_max_mb = 500;
        s.teams.photos = true;
        s.whatsapp.send_typing = false;
        let value = |p: Page, id: Id| {
            rows(p, &s)
                .into_iter()
                .find(|r| r.id == id)
                .map(|r| r.value)
                .unwrap()
        };
        assert_eq!(value(Page::Appearance, Id::Theme), "Light");
        assert_eq!(value(Page::Appearance, Id::Radius), "7");
        assert_eq!(value(Page::Layout, Id::TimeFormat), "12h");
        assert_eq!(value(Page::Layout, Id::DateOrder), "YYYY-MM-DD");
        assert_eq!(value(Page::Notifications, Id::NotifPreview), "Sender");
        assert_eq!(value(Page::Notifications, Id::NotifSound), "off");
        assert_eq!(value(Page::Media, Id::CacheMaxMb), "500");
        assert_eq!(value(Page::Teams, Id::TeamsPhotos), "on");
        assert_eq!(value(Page::WhatsApp, Id::SendTyping), "off");
        let theme = &rows(Page::Appearance, &s)[0];
        assert_eq!(
            (theme.kind, theme.options.clone()),
            (Kind::Choice, vec!["Dark", "Light", "System"])
        );
        assert!(rows(Page::Keys, &s).is_empty() && rows(Page::About, &s).is_empty());
    }

    #[test]
    fn choices_are_set_by_label_and_written_as_the_file_spells_them() {
        let s = Settings::default();
        let (n, e) = run(&s, Id::Theme, "Dark");
        assert_eq!(n.gui.theme, GuiTheme::Dark);
        assert_eq!(
            e,
            vec![SettingEdit::set("gui", "theme", SettingValue::str("dark"))]
        );
        let (n, e) = run(&s, Id::DateOrder, "YYYY-MM-DD");
        assert_eq!(n.layout.date_order, DateOrder::Ymd);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "layout",
                "date_order",
                SettingValue::str("ymd")
            )]
        );
        let (n, _) = run(&s, Id::TimeFormat, "12h");
        assert_eq!(n.layout.time_format, TimeFormat::H12);
        let (n, e) = run(&s, Id::NotifPreview, "sender");
        assert_eq!(n.notifications.preview, NotifyPreview::Sender);
        assert_eq!(e[0].table, "notifications");
        assert!(err(&s, Id::Theme, "Purple").starts_with("INVALID"));
    }

    #[test]
    fn motion_is_a_choice_that_writes_its_spelling() {
        let s = Settings::default();
        let row = &rows(Page::Appearance, &s)[2];
        assert_eq!(
            (row.id, row.value.as_str(), row.options.clone()),
            (Id::Motion, "System", vec!["System", "On", "Off"])
        );
        let (n, e) = run(&s, Id::Motion, "Off");
        assert_eq!(n.gui.motion, GuiMotion::Off);
        assert_eq!(
            e,
            vec![SettingEdit::set("gui", "motion", SettingValue::str("off"))]
        );
        assert_eq!(run(&n, Id::Motion, "on").0.gui.motion, GuiMotion::On);
        assert!(err(&s, Id::Motion, "Slow").starts_with("INVALID"));
    }

    #[test]
    fn the_message_layout_is_a_choice_on_the_layout_page_that_writes_its_spelling() {
        let mut s = Settings::default();
        s.gui.message_layout = MessageLayout::List;
        let row = rows(Page::Layout, &s)
            .into_iter()
            .find(|r| r.id == Id::MessageLayout)
            .expect("a row on the Layout page");
        assert_eq!(
            (row.kind, row.value.as_str(), row.options.clone()),
            (Kind::Choice, "List", vec!["List", "Bubbles"])
        );
        let (n, e) = run(&s, Id::MessageLayout, "Bubbles");
        assert_eq!(n.gui.message_layout, MessageLayout::Bubbles);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "message_layout",
                SettingValue::str("bubbles")
            )]
        );
        let shown = rows(Page::Layout, &n);
        let row = shown.iter().find(|r| r.id == Id::MessageLayout).unwrap();
        assert_eq!(row.value, "Bubbles");
        assert_eq!(
            run(&n, Id::MessageLayout, "list").0.gui.message_layout,
            MessageLayout::List
        );
        assert!(err(&s, Id::MessageLayout, "Tiles").starts_with("INVALID"));
    }

    #[test]
    fn the_network_column_is_a_choice_on_the_layout_page_that_writes_its_spelling() {
        let s = Settings::default();
        let row = rows(Page::Layout, &s)
            .into_iter()
            .find(|r| r.id == Id::NetworkColumn)
            .expect("a row on the Layout page");
        assert_eq!(
            (row.kind, row.value.as_str(), row.options.clone()),
            (Kind::Choice, "Full", vec!["Full", "Thin"])
        );
        let (n, e) = run(&s, Id::NetworkColumn, "Thin");
        assert_eq!(n.gui.networks, NetworkColumn::Thin);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "networks",
                SettingValue::str("thin")
            )]
        );
        assert!(err(&s, Id::NetworkColumn, "Wide").starts_with("INVALID"));
    }

    #[test]
    fn a_dragged_width_becomes_full_avatars_or_hidden() {
        for (wanted, shown) in [
            (600.0, 480),
            (481.0, 480),
            (480.0, 480),
            (300.5, 300),
            (220.0, 220),
            (219.0, 72),
            (100.0, 72),
            (72.0, 72),
            (37.0, 72),
            (36.0, 0),
            (0.0, 0),
            (-20.0, 0),
        ] {
            assert_eq!(chat_list_width_for(wanted), shown, "{wanted}");
        }
        let s = Settings::default();
        let (n, e) = change_chat_list_width(&s, 350);
        assert_eq!(n.gui.chat_list_width, 350);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "chat_list_width",
                SettingValue::Int(350)
            )]
        );
        assert_eq!(change_chat_list_width(&n, 12).0.gui.chat_list_width, 0);
    }

    #[test]
    fn the_side_panel_width_stays_in_range_and_each_change_writes_its_key() {
        for (wanted, shown) in [
            (900.0, 560),
            (560.0, 560),
            (333.7, 333),
            (240.0, 240),
            (10.0, 240),
        ] {
            assert_eq!(side_panel_width_for(wanted), shown, "{wanted}");
        }
        let s = Settings::default();
        let (n, e) = change_side_panel_width(&s, 400);
        assert_eq!(n.gui.side_panel_width, 400);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "side_panel_width",
                SettingValue::Int(400)
            )]
        );
        let (n, e) = change_side_panel_open(&n, true);
        assert!(n.gui.side_panel_open && n.gui.side_panel_width == 400);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "side_panel_open",
                SettingValue::Bool(true)
            )]
        );
    }

    #[test]
    fn toggles_and_the_radius_write_their_own_key() {
        let s = Settings::default();
        let (n, e) = run(&s, Id::SendTyping, "off");
        assert!(!n.whatsapp.send_typing);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "whatsapp",
                "send_typing",
                SettingValue::Bool(false)
            )]
        );
        let (n, _) = run(&n, Id::SendTyping, "on");
        assert!(n.whatsapp.send_typing);
        let (n, e) = run(&s, Id::Radius, "10");
        assert_eq!(n.gui.radius, 10);
        assert_eq!(
            e,
            vec![SettingEdit::set("gui", "radius", SettingValue::Int(10))]
        );
        assert_eq!(run(&s, Id::Radius, "0").0.gui.radius, 0);
        for bad in ["11", "-1", "x", "", "2.5"] {
            assert!(err(&s, Id::Radius, bad).starts_with("INVALID"), "{bad}");
        }
        assert!(err(&s, Id::NotifSound, "maybe").starts_with("INVALID"));
    }

    #[test]
    fn media_numbers_keep_the_terminals_ranges_and_the_cache_rule() {
        let s = Settings::default();
        let (n, e) = run(&s, Id::CacheMaxMb, " 500 ");
        assert_eq!(n.media.cache_max_mb, 500);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "media",
                "cache_max_mb",
                SettingValue::Int(500)
            )]
        );
        assert_eq!(err(&s, Id::CacheMaxMb, "0"), MSG_CACHE);
        assert_eq!(err(&s, Id::CacheMaxMb, "100001"), MSG_CACHE);
        assert_eq!(err(&s, Id::CacheMaxMb, "12x"), MSG_CACHE);
        assert_eq!(err(&s, Id::CacheMaxMb, ""), MSG_CACHE);
        assert_eq!(err(&s, Id::RetentionDays, "3651"), MSG_DAYS);
        assert_eq!(
            run(&s, Id::RetentionDays, "3650").0.media.retention_days,
            3650
        );
        assert_eq!(err(&s, Id::MaxFileMb, "2049"), MSG_FILE);
        // The largest file never goes above the cache, nor the cache below it.
        assert!(err(&s, Id::MaxFileMb, "201").contains("cache size (200 MB)"));
        assert!(err(&s, Id::CacheMaxMb, "24").contains("largest file (25 MB)"));
        assert_eq!(run(&s, Id::MaxFileMb, "200").0.media.max_file_mb, 200);
    }

    #[test]
    fn every_setting_takes_a_valid_value_and_writes_exactly_one_edit() {
        let s = Settings::default();
        for id in Id::ALL {
            let r = rows(page_of(id), &s)
                .into_iter()
                .find(|r| r.id == id)
                .unwrap();
            let value = match r.kind {
                Kind::Toggle => "off".to_string(),
                Kind::Choice => r.options[0].to_string(),
                Kind::Number | Kind::Slider => r.value.clone(),
                Kind::Colour if !r.options.is_empty() => r.options[1].to_string(),
                Kind::Colour => "#102030".to_string(),
                Kind::Zoom => "150".to_string(),
                // Reset writes one edit for each colour key (tested on its own).
                Kind::Action => continue,
            };
            // A preset writes every key it names (tested on its own).
            if id == Id::Preset {
                continue;
            }
            let (_, edits) = run(&s, id, &value);
            assert_eq!(edits.len(), 1, "{id:?}");
            let (table, key) = id.key().split_once('.').unwrap();
            assert_eq!(
                (edits[0].table.as_str(), edits[0].key.as_str()),
                (table, key)
            );
        }
    }

    fn zoom_row(s: &Settings) -> Row {
        rows(Page::Appearance, s)
            .into_iter()
            .find(|r| r.id == Id::Zoom)
            .unwrap()
    }

    #[test]
    fn the_zoom_row_shows_the_percent_and_its_ends_on_the_appearance_page() {
        let mut s = Settings::default();
        let r = zoom_row(&s);
        assert_eq!((r.kind, r.value.as_str()), (Kind::Zoom, "100"));
        assert_eq!(r.options, vec!["80", "200"]);
        assert_eq!(r.kind.word(), "zoom");
        assert_eq!(page_of(Id::Zoom), Page::Appearance);
        s.gui.zoom = 130;
        assert_eq!(zoom_row(&s).value, "130");
    }

    #[test]
    fn the_minus_and_plus_buttons_step_by_ten_and_stop_at_the_ends() {
        let mut s = Settings::default();
        let (n, edits) = run(&s, Id::Zoom, "+");
        assert_eq!(n.gui.zoom, 110);
        assert_eq!(
            edits,
            vec![SettingEdit::set("gui", "zoom", SettingValue::Int(110))]
        );
        assert_eq!(run(&s, Id::Zoom, "-").0.gui.zoom, 90);
        s.gui.zoom = 200;
        assert_eq!(run(&s, Id::Zoom, "+").0, s, "nothing past 200");
        s.gui.zoom = 80;
        assert_eq!(run(&s, Id::Zoom, "-").0, s, "nothing under 80");
        assert_eq!(run(&s, Id::Zoom, "+").0.gui.zoom, 90);
    }

    #[test]
    fn a_typed_zoom_is_taken_when_it_is_a_step_from_80_to_200() {
        let s = Settings::default();
        for (typed, want) in [
            ("150", 150),
            (" 150 ", 150),
            ("150%", 150),
            ("80", 80),
            ("200", 200),
            ("100", 100),
        ] {
            assert_eq!(run(&s, Id::Zoom, typed).0.gui.zoom, want, "{typed:?}");
        }
        assert_eq!(
            run(&s, Id::Zoom, "170").1,
            vec![SettingEdit::set("gui", "zoom", SettingValue::Int(170))]
        );
    }

    #[test]
    fn a_zoom_that_is_out_of_range_or_not_a_number_is_refused_and_the_old_one_stays() {
        let mut s = Settings::default();
        s.gui.zoom = 120;
        for bad in [
            "70", "210", "0", "-100", "85", "12.5", "abc", "", "%", "1e2", "99999999",
        ] {
            assert_eq!(err(&s, Id::Zoom, bad), MSG_ZOOM, "{bad:?}");
        }
        assert_eq!(MSG_ZOOM, "INVALID - use 80 to 200 in steps of 10");
        assert_eq!(s.gui.zoom, 120);
    }

    #[test]
    fn reset_is_a_hundred() {
        let mut s = Settings::default();
        s.gui.zoom = 170;
        assert_eq!(run(&s, Id::Zoom, "reset").0.gui.zoom, 100);
        assert_eq!(zoom_after(170, "reset"), Ok(100));
        assert_eq!(zoom_after(80, "-"), Ok(80));
    }

    #[test]
    fn a_colour_is_saved_in_its_lower_case_form_or_refused_with_the_sentence() {
        let s = Settings::default();
        let (n, edits) = run(&s, Id::Accent, " #AABBCC ");
        assert_eq!(n.gui.accent, "#aabbcc");
        assert_eq!(edits[0].value, Some(SettingValue::str("#aabbcc")));
        assert_eq!(run(&s, Id::Accent, "Teal").0.gui.accent, "teal");
        assert_eq!(
            run(&s, Id::ChatBackground, "#101820").0.gui.chat_background,
            "#101820"
        );
        for bad in ["#12345", "teal2", "#gggggg", "4a53d0", ""] {
            assert_eq!(err(&s, Id::Accent, bad), MSG_COLOUR, "{bad:?}");
        }
        assert_eq!(MSG_COLOUR, "INVALID - use a colour like #4a53d0");
        for id in [Id::BubbleOwn, Id::BubbleOther, Id::ChatBackground] {
            assert_eq!(err(&s, id, "red"), MSG_COLOUR);
            assert_eq!(err(&s, id, "#12"), MSG_COLOUR);
        }
        assert_eq!(
            err(&s, Id::ChatPattern, "stripes"),
            "INVALID - 'stripes' is not a choice"
        );
        assert_eq!(
            run(&s, Id::ChatPattern, "Dots").0.gui.chat_pattern,
            ChatPattern::Dots
        );
    }

    #[test]
    fn an_empty_fill_clears_it_and_reset_clears_every_colour() {
        let mut s = Settings::default();
        s.gui.bubble_own = "#112233".to_string();
        let (n, edits) = run(&s, Id::BubbleOwn, "");
        assert_eq!(n.gui.bubble_own, "");
        assert_eq!(edits, vec![SettingEdit::remove("gui", "bubble_own")]);
        s.gui.accent = "teal".to_string();
        s.gui.bubble_other = "#445566".to_string();
        s.gui.chat_background = "#000000".to_string();
        s.gui.chat_pattern = ChatPattern::Grid;
        s.gui.radius = 5;
        let (n, edits) = run(&s, Id::ResetColours, "press");
        assert_eq!(
            n.gui,
            GuiSettings {
                radius: 5,
                ..GuiSettings::default()
            }
        );
        assert_eq!(edits.len(), 5);
        assert!(edits.iter().all(|e| e.value.is_none() && e.table == "gui"));
    }

    #[test]
    fn the_accent_row_offers_the_presets_with_their_colours() {
        let r = rows(Page::Appearance, &Settings::default())
            .into_iter()
            .find(|r| r.id == Id::Accent)
            .unwrap();
        assert_eq!((r.kind, r.value.as_str()), (Kind::Colour, "indigo"));
        assert_eq!(r.options.len(), GUI_ACCENTS.len());
        assert_eq!(r.swatches.len(), GUI_ACCENTS.len());
        assert_eq!(r.swatches[0], (0x4a, 0x53, 0xd0));
    }

    #[test]
    fn the_layout_page_has_the_preset_and_the_four_choices_and_each_writes_its_key() {
        use chatcli_core::settings::GuiDensity;
        let s = Settings::default();
        let page = rows(Page::Layout, &s);
        let ids: Vec<Id> = page.iter().map(|r| r.id).collect();
        assert_eq!(
            ids[..1],
            [Id::Preset],
            "the preset comes first, the rows it sets follow"
        );
        for id in [Id::ChatSections, Id::SidePanel, Id::TopBar, Id::Density] {
            assert!(ids.contains(&id), "{id:?}");
        }
        let row = |id| page.iter().find(|r| r.id == id).cloned().unwrap();
        assert_eq!(row(Id::Preset).value, "Classic");
        assert_eq!(row(Id::Preset).options, ["Classic", "Compact", "Grouped"]);
        assert_eq!(row(Id::ChatSections).value, "Off");
        assert_eq!(row(Id::SidePanel).value, "Closed");
        assert_eq!(row(Id::TopBar).value, "Off");
        assert_eq!(row(Id::Density).value, "Comfortable");

        let (n, e) = run(&s, Id::ChatSections, "On");
        assert!(n.gui.chat_sections);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "chat_sections",
                SettingValue::str("on")
            )]
        );
        let (n, e) = run(&s, Id::TopBar, "On");
        assert!(n.gui.top_bar);
        assert_eq!(e[0].key, "top_bar");
        let (n, e) = run(&s, Id::Density, "Compact");
        assert_eq!(n.gui.density, GuiDensity::Compact);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "density",
                SettingValue::str("compact")
            )]
        );
        // Open shows the panel at once, so the panel's own state is written with it.
        let (n, e) = run(&s, Id::SidePanel, "Open");
        assert!(n.gui.side_panel_kept && n.gui.side_panel_open);
        assert_eq!(
            e,
            vec![
                SettingEdit::set("gui", "side_panel", SettingValue::str("open")),
                SettingEdit::set("gui", "side_panel_open", SettingValue::Bool(true)),
            ]
        );
        for (id, bad) in [
            (Id::ChatSections, "Maybe"),
            (Id::SidePanel, "On"),
            (Id::TopBar, "Open"),
            (Id::Density, "Cozy"),
            (Id::Preset, "Custom"),
        ] {
            assert!(err(&s, id, bad).starts_with("INVALID"), "{id:?} {bad}");
        }
    }

    #[test]
    fn a_preset_writes_only_the_keys_it_names_and_the_row_then_reads_custom() {
        use chatcli_core::settings::MessageLayout;
        let s = Settings::default();
        let (n, e) = run(&s, Id::Preset, "Grouped");
        let keys: Vec<&str> = e.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "networks",
                "chat_sections",
                "side_panel",
                "side_panel_open",
                "top_bar",
                "density",
                "message_layout"
            ]
        );
        let value = |s: &Settings| {
            rows(Page::Layout, s)
                .into_iter()
                .find(|r| r.id == Id::Preset)
                .unwrap()
                .value
        };
        assert_eq!(value(&n), "Grouped");
        let (c, e) = run(&n, Id::Preset, "Compact");
        assert!(
            e.iter().all(|x| x.key != "message_layout"),
            "Compact names no message layout"
        );
        assert_eq!(
            c.gui.message_layout,
            MessageLayout::Bubbles,
            "left as it was"
        );
        assert_eq!(value(&c), "Compact");
        let (custom, _) = run(&c, Id::TopBar, "Off");
        assert_eq!(value(&custom), PRESET_CUSTOM);
        let (classic, _) = run(&custom, Id::Preset, "Classic");
        assert_eq!(classic.gui, GuiSettings::default());
        assert_eq!(value(&classic), "Classic");
    }

    #[test]
    fn folding_a_section_writes_the_list_and_opening_the_last_one_removes_the_key() {
        let s = Settings::default();
        let (n, e) = change_folded_sections(&s, vec!["groups".into()]);
        assert_eq!(n.gui.folded_sections, ["groups"]);
        assert_eq!(
            e,
            vec![SettingEdit::set(
                "gui",
                "folded_sections",
                SettingValue::List(vec!["groups".into()])
            )]
        );
        let (n, e) = change_folded_sections(&n, Vec::new());
        assert!(n.gui.folded_sections.is_empty());
        assert_eq!(e, vec![SettingEdit::remove("gui", "folded_sections")]);
    }
}
