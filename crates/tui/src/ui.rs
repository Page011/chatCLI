//! Drawing. `draw` reads `App` and never changes it. Colours are the ANSI 16 named ones only,
//! so the terminal's own light or dark theme decides how they look; every colour also has a
//! text or shape signal (status words, reverse video, double border on the focused pane).

use chatcli_core::model::{ChatMessage, MessageState, Network, Status};
use chatcli_core::settings::{Avatars, PickerPlace, SidebarWidth};
use qrcode::{Color as QrColor, EcLevel, QrCode};
use ratatui::layout::{Alignment, Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::msg::Target;
use crate::app::{App, Focus, NetState, Prompt, NARROW};
use crate::chats;
use crate::composer::{self, Composer};
use crate::emoji::{Picker, PickerFor, CATEGORIES};
use crate::keymap::{Action, Context, Keymap};
use crate::links::find_links;
use crate::media_view::{
    human_size, kind_label, percent, strip_markers, Fetch, MediaKey, MediaState, View,
};
use crate::older::Older;
use crate::overlay;
use crate::settings_view::RowId;
use crate::text::{clean_line, fit, sw, truncate, wrap, wrap_pieces, Clock, Fmt, Piece};
use crate::theme::{Outline, Panel, Theme};
use chatcli_client::state::Receipts;
use std::path::PathBuf;

const MIN_W: u16 = 30;
const MIN_H: u16 = 8;
const BRAND: &str = " chatcli ";
const SENDER_MAX: usize = 14;

/// Avatar size in cells: 4 by 2 is about square in a terminal font.
const AVATAR_W: usize = 4;
/// Columns between the avatar and the name and text.
const AVATAR_GAP: usize = 2;
/// Columns between the sidebar and the text in chats without avatars.
const NAME_ROW_PAD: usize = 2;
/// Messages from the same person this close together share one name row and avatar.
const GROUP_MS: i64 = 5 * 60 * 1000;
/// Narrower than this, the avatar layout leaves too little room for text.
const AVATAR_MIN_WIDTH: usize = 24;
const QR_HELP: &str = "Linked devices (Android: menu, iPhone: Settings) > Link a device";
/// Modules of white border around the QR code (the QR standard asks for 4).
const QUIET: usize = 4;
/// Longest a status or notice may get in the footer: two rows, then it is cut.
const FOOTER_WRAP_LINES: usize = 2;
/// Columns before a chat's name in the list: the unread count (3), the mention mark and a gap.
const ROW_PREFIX: usize = 5;

pub(crate) fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

/// What the drawing code needs besides the app: styles, the clock and the time format.
pub(crate) struct Look<'a> {
    pub theme: &'a Theme,
    pub clock: &'a Clock,
    pub fmt: Fmt,
    /// Where messages get an avatar and a name row (`[layout] avatars`).
    pub avatars: Avatars,
}

/// Smallest terminal height whose body is `body` rows tall: header, the key-hint row and one
/// row of status or notice around it.
fn height_for_body(body: usize) -> usize {
    body + 3
}

/// Footer height from what it shows. Tall terminals (20+ rows) give a status or notice up to
/// two wrapped rows, so the action half of "what failed: what to do" is not cut off; mid-size
/// ones share one row; short ones show the key hints or the problem, never both.
pub(crate) fn footer_height(app: &App, area: Rect) -> u16 {
    match area.height {
        20.. => 1 + problem_lines(app, area.width as usize).len() as u16,
        14..=19 => 1 + u16::from(status_part(app).is_some() || notice_part(app).is_some()),
        _ => 1,
    }
}

pub(crate) struct Layout {
    pub header: Rect,
    pub footer: Rect,
    pub body: Rect,
    pub filter_row: Option<Rect>,
    pub list: Rect,
    pub sidebar: Rect,
    pub convo: Rect,
    pub messages: Rect,
    pub composer: Rect,
    /// Rows between the conversation and the message box for the `box` emoji picker while it is
    /// open; empty otherwise.
    pub picker_dock: Rect,
}

/// Columns the draft can use in a message box `width` wide: the border and the `> ` prompt take 4.
pub(crate) fn composer_text_width(width: u16) -> usize {
    (width as usize).saturating_sub(4)
}

/// Width of the chat list. The default is 30% clamped to 28..=40: 28 keeps about 12 columns of
/// title once the unread count and the date are drawn. `[layout] sidebar_width` replaces that,
/// clamped so the message pane keeps `MIN_PANE` columns (this is only called from `NARROW` up,
/// where there is room for both).
pub(crate) fn sidebar_cols(width: u16, setting: Option<SidebarWidth>) -> u16 {
    const MIN_LIST: u16 = 16;
    const MIN_PANE: u16 = 30;
    let wanted = match setting {
        None => return (width * 30 / 100).clamp(28, 40),
        Some(SidebarWidth::Columns(c)) => c,
        Some(SidebarWidth::Percent(p)) => (u32::from(width) * u32::from(p) / 100) as u16,
    };
    wanted.clamp(MIN_LIST, width.saturating_sub(MIN_PANE).max(MIN_LIST))
}

/// Screen regions for a terminal of `area`. Under `NARROW` columns only one pane shows:
/// the conversation when `show_convo`, else the chat list. A hidden pane is an empty rect,
/// so mouse hit tests against it never match. `dock` makes room for the `box` emoji picker
/// between the conversation and the message box.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout(
    area: Rect,
    footer_h: u16,
    show_convo: bool,
    filter_row: bool,
    draft: &str,
    extra_rows: u16,
    sidebar_width: Option<SidebarWidth>,
    dock: bool,
) -> Layout {
    let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
    let footer_h = footer_h.min(area.height.saturating_sub(1));
    let footer = Rect::new(
        area.x,
        area.y + area.height - footer_h,
        area.width,
        footer_h,
    );
    let body = Rect::new(
        area.x,
        area.y + header.height,
        area.width,
        area.height.saturating_sub(header.height + footer_h),
    );
    let (sidebar, main) = if area.width < NARROW {
        if show_convo {
            (Rect::default(), body)
        } else {
            (body, Rect::default())
        }
    } else {
        let w = sidebar_cols(area.width, sidebar_width);
        (
            Rect::new(body.x, body.y, w, body.height),
            Rect::new(body.x + w, body.y, area.width - w, body.height),
        )
    };
    // The message box is 3 rows (one line of text) and grows with the draft up to 6 text rows,
    // always leaving the conversation 4 rows. `extra_rows` is the reply or edit line above the
    // text.
    let wanted =
        composer::rows_needed(draft, composer_text_width(main.width)) as u16 + 2 + extra_rows;
    let composer_h = wanted
        .min(main.height.saturating_sub(4))
        .max(main.height.min(3));
    // The `box` picker takes rows from the conversation's bottom, at most `PICKER_BOX_ROWS` grid
    // rows and always leaving it 4 rows, so the newest messages stay in view above it. No room
    // for one grid row: no dock.
    let above = main.height - composer_h;
    let dock_h = if dock {
        match above.saturating_sub(4 + PICKER_FIXED_ROWS) {
            0 => 0,
            rows => rows.min(PICKER_BOX_ROWS) + PICKER_FIXED_ROWS,
        }
    } else {
        0
    };
    let convo = Rect::new(main.x, main.y, main.width, above - dock_h);
    let picker_dock = Rect::new(main.x, main.y + convo.height, main.width, dock_h);
    let composer = Rect::new(main.x, main.y + above, main.width, composer_h);
    let inner = sidebar.inner(Margin::new(1, 1));
    let (filter_row, list) = if filter_row && inner.height > 0 {
        (
            Some(Rect::new(inner.x, inner.y, inner.width, 1)),
            Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1),
        )
    } else {
        (None, inner)
    };
    Layout {
        header,
        footer,
        body,
        filter_row,
        list,
        sidebar,
        convo,
        messages: convo.inner(Margin::new(1, 1)),
        composer,
        picker_dock,
    }
}

// ---- header ----

pub(crate) struct Tab {
    pub net: Network,
    pub x: u16,
    pub w: u16,
    pub spans: Vec<Span<'static>>,
}

fn chip(status: &Status, short: bool, t: &Theme) -> (&'static str, Style) {
    match status {
        Status::Starting | Status::Connecting => {
            (if short { "CONN…" } else { "CONNECTING" }, t.hint)
        }
        // The short forms read as states, not commands, and never look alike.
        Status::NeedsLogin { .. } => (
            if short { "NO LOGIN" } else { "SIGN-IN NEEDED" },
            t.chip_attention,
        ),
        Status::LoggingIn => (if short { "SIGNING" } else { "SIGNING IN" }, t.accent),
        Status::Qr { .. } => (if short { "QR" } else { "SCAN QR" }, t.accent),
        Status::Online { live: true, .. } => ("LIVE", t.chip_live),
        Status::Online { live: false, .. } => ("NOT LIVE", t.chip_attention),
        Status::Error { .. } => ("ERROR", t.error),
    }
}

/// Tab cells with their screen position. Shared by drawing and mouse hit testing.
pub(crate) fn tabs(app: &App, width: u16) -> Vec<Tab> {
    let t = app.theme();
    let short = width < NARROW;
    let mut x = if short { 0 } else { BRAND.len() as u16 };
    let mut out = Vec::new();
    for net in app.tab_order() {
        let ns = app.ns(net);
        let active = net == app.active().data.network;
        let unread = ns.data.unread();
        let label = if unread > 0 {
            format!("{} {}", net.label(), unread)
        } else {
            net.label().to_string()
        };
        let (text, chip_style) = chip(&ns.data.status, short, t);
        let base = if active { t.selected } else { Style::new() };
        // The network's own colour, except on the reversed active tab, where it would tint the
        // block instead of the name.
        let name_style = match (active, net) {
            (true, _) => Style::new(),
            (false, Network::Teams) => t.network_teams,
            (false, Network::WhatsApp) => t.network_whatsapp,
        };
        let spans = vec![
            Span::styled(" ", base),
            Span::styled(label, base.patch(bold()).patch(name_style)),
            Span::styled(" ", base),
            Span::styled(
                text,
                if active {
                    base
                } else {
                    chip_style.patch(bold())
                },
            ),
            Span::styled(" ", base),
        ];
        let w = spans.iter().map(|s| s.width() as u16).sum();
        out.push(Tab { net, x, w, spans });
        x += w + 1;
    }
    out
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let t = app.theme();
    if area.height == 0 {
        return;
    }
    bar_background(f, t, Panel::Header, area);
    if area.width >= NARROW {
        f.render_widget(Paragraph::new(Span::styled(BRAND, bold())), area);
    }
    let mut end = 0;
    for t in tabs(app, area.width) {
        let r = Rect::new(area.x + t.x, area.y, t.w, 1).intersection(area);
        f.render_widget(Paragraph::new(Line::from(t.spans)), r);
        end = t.x + t.w;
    }
    // The key that quits from where the focus is now: the one that works everywhere if it
    // reaches this context, else one of the context's own.
    let here = app.keys().keys_for(app.context(), Action::Quit);
    let everywhere = app.keys().keys_for(Context::Common, Action::Quit);
    let Some(key) = everywhere
        .iter()
        .find(|k| here.contains(k))
        .or(here.first())
    else {
        return;
    };
    let quit = format!("{key} quit");
    if area.width >= end + 2 + quit.chars().count() as u16 {
        f.render_widget(
            Paragraph::new(Span::styled(quit, t.hint)).alignment(Alignment::Right),
            area,
        );
    }
}

// ---- footer ----

/// Why the active network is not healthy: the ERROR message, or why it is NOT LIVE.
fn status_part(app: &App) -> Option<Span<'static>> {
    let t = app.theme();
    match &app.active().data.status {
        Status::Error { message } => Some(Span::styled(
            format!("ERROR: {message}"),
            t.error.patch(bold()),
        )),
        Status::Online {
            live: false,
            detail: Some(d),
        } => Some(Span::styled(format!("NOT LIVE: {d}"), t.warn)),
        _ => progress_part(app),
    }
}

/// An upload in flight (a file being sent): how far it is, or just that it is going.
fn progress_part(app: &App) -> Option<Span<'static>> {
    let ns = app.active();
    // Several at once are rare; the oldest client id is a stable pick.
    let (_, &(done, total)) = ns.data.progress.iter().min_by_key(|(id, _)| id.as_str())?;
    let text = match percent(done, total) {
        Some(p) => format!(
            "SENDING {p}% ({} of {})",
            human_size(done.min(total)),
            human_size(total)
        ),
        None => "SENDING...".to_string(),
    };
    Some(Span::styled(text, app.theme().ok))
}

/// The newest fresh notice, red when it is an error. A notice about the tab on screen needs no
/// network name; one about the other network names it after its key word.
fn notice_part(app: &App) -> Option<Span<'static>> {
    let t = app.theme();
    app.current_notice().map(|n| {
        let style = if n.is_error { t.error } else { t.text };
        let text = if n.global || n.network == app.active().data.network {
            n.text.clone()
        } else {
            tag_network(&n.text, n.network.label())
        };
        Span::styled(text, style)
    })
}

/// `BLOCKED: executable` becomes `BLOCKED (Teams): executable`: the uppercase key word stays
/// first. A notice without one starts with the network instead.
fn tag_network(text: &str, label: &str) -> String {
    match text.split_once(':') {
        Some((head, rest))
            if head.chars().any(|c| c.is_ascii_uppercase())
                && !head.chars().any(|c| c.is_lowercase()) =>
        {
            format!("{head} ({label}):{rest}")
        }
        _ => format!("{label}: {text}"),
    }
}

/// Footer hints: (actions, label). The key shown is the first key each action has in the
/// active keymap, so rebinding changes the footer. Several actions read `Up/Down`; an empty
/// action list is literal text; an action with no key is left out.
type Hint<'a> = (&'a [Action], &'a str);

/// One footer item: (text, applies, the action a click on it runs). Only a hint for exactly one
/// action can be clicked; `Up/Down choose` and literal text have none.
type HintItem = (String, bool, Option<Action>);

/// The one action a click on a hint runs.
fn click_action(actions: &[Action]) -> Option<Action> {
    match actions {
        [a] => Some(*a),
        _ => None,
    }
}

/// The footer as whole items, most important first: when the line is too short the least
/// important ones are dropped, never cut in half.
fn join_hints(keys: &Keymap, ctx: Context, items: &[Hint]) -> Vec<HintItem> {
    items
        .iter()
        .filter_map(|(actions, label)| {
            if actions.is_empty() {
                Some(((*label).to_string(), true, None))
            } else {
                keys.hint(ctx, actions)
                    .map(|k| (format!("{k} {label}"), true, click_action(actions)))
            }
        })
        .collect()
}

fn hints(app: &App) -> Vec<HintItem> {
    use Action::*;
    let ns = app.active();
    let keys = app.keys();
    let ctx = app.context();
    if let Some(tour) = app.tour_bar() {
        return vec![(tour.hint.to_string(), true, None)];
    }
    if app.help_open().is_some() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[Back], "close"),
                (&[Up, Down], "scroll"),
                (&[PageUp, PageDown], "page"),
            ],
        );
    }
    if let Some(prompt) = app.prompt() {
        return vec![(link_line(prompt, keys, ctx), true, None)];
    }
    if app.palette().is_some() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[Up, Down], "choose"),
                (&[Back], "close"),
                (&[Accept], "run"),
                (&[], "Type to filter"),
            ],
        );
    }
    if let Some(page) = app.settings_page() {
        if let Some(line) = crate::settings_view::capture_line(page.edit.as_ref()) {
            return vec![(line, true, None)];
        }
        if page.filtering {
            return vec![
                (format!("/{}", page.filter.text()), true, None),
                ("Up/Down move".to_string(), true, None),
                ("Enter keep".to_string(), true, None),
                ("Esc clear".to_string(), true, None),
            ];
        }
        let row = app.current_row().map(|r| r.id);
        let items: &[&str] = if page.edit.is_some() {
            &["Enter save", "Esc cancel", "Type a value"]
        } else if page.in_rows && matches!(row, Some(RowId::KeyAction(..))) {
            &[
                "Up/Down move",
                "Esc close",
                "Enter replace",
                "a add",
                "d delete",
                "r reset",
                "/ filter",
                "Tab sections",
            ]
        } else if page.in_rows && row == Some(RowId::ResetAllKeys) {
            &[
                "Up/Down move",
                "Esc close",
                "Enter reset all",
                "Tab sections",
            ]
        } else if page.in_rows {
            &[
                "Up/Down move",
                "Esc close",
                "Left/Right change",
                "Enter edit",
                "r reset",
                "Tab sections",
            ]
        } else {
            &["Up/Down section", "Esc close", "Enter open", "F1 help"]
        };
        return items.iter().map(|i| (i.to_string(), true, None)).collect();
    }
    if app.search().is_some() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[], "Type to search"),
                (&[Up, Down], "choose"),
                (&[Accept], "go to message"),
                (&[Back], "close"),
            ],
        );
    }
    if app.attach_prompt().is_some() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[], "Type a path"),
                (&[], "Tab complete"),
                (&[Up, Down], "choose"),
                (&[Accept], "attach"),
                (&[Back], "cancel"),
            ],
        );
    }
    if app.picker().is_some() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[], "Type to search"),
                (&[Accept], "choose"),
                (&[PageUp, PageDown], "category"),
                (&[Back], "close"),
            ],
        );
    }
    if let Some(p) = app.popup() {
        // The commands list runs the chosen command; the emoji and mention lists insert.
        let accept = if p.chosen().is_some_and(|i| i.command.is_some()) {
            "run"
        } else {
            "insert"
        };
        return join_hints(
            keys,
            Context::Popup,
            &[
                (&[Accept], accept),
                (&[Up, Down], "choose"),
                (&[Back], "close"),
            ],
        );
    }
    // Enter goes into the chat (its newest message selected); the compose key goes straight to
    // its message box. "type", not "reply": reply is the quote-reply key in selection.
    let verb = "open";
    let chat: &[Action] = &[Up, Down];
    if !ns.data.panel() && ns.focus == Focus::List && !ns.filter.is_empty() {
        return join_hints(
            keys,
            ctx,
            &[
                (&[Back], "clear filter"),
                (&[NextNetwork], "network"),
                (chat, "chat"),
                (&[Accept], verb),
                (&[Compose], "type"),
                (&[FilterStart], "filter"),
                (&[Quit], "quit"),
            ],
        );
    }
    if ns.data.panel() {
        return if matches!(ns.data.status, Status::NeedsLogin { .. }) {
            join_hints(
                keys,
                ctx,
                &[
                    (&[Accept], "sign in"),
                    (&[CommandBar], "commands"),
                    (&[Help], "help"),
                    (&[NextNetwork], "network"),
                    (&[Quit], "quit"),
                ],
            )
        } else {
            join_hints(
                keys,
                ctx,
                &[
                    (&[CommandBar], "commands"),
                    (&[Help], "help"),
                    (&[NextNetwork], "network"),
                    (&[Quit], "quit"),
                ],
            )
        };
    }
    match ns.focus {
        Focus::List => join_hints(
            keys,
            ctx,
            &[
                (chat, "chat"),
                (&[Accept], verb),
                (&[Compose], "type"),
                (&[FilterStart], "filter"),
                (&[CommandBar], "commands"),
                (&[Help], "help"),
                (&[NextNetwork], "network"),
                (&[Refresh], "refresh"),
                (&[Quit], "quit"),
            ],
        ),
        Focus::Filter => join_hints(
            keys,
            ctx,
            &[
                (&[], "Type to filter"),
                (chat, "chat"),
                (&[Accept], "keep filter"),
                (&[Back], "clear"),
            ],
        ),
        Focus::Select => select_items(app),
        Focus::Composer => {
            let mut items = join_hints(
                keys,
                ctx,
                &[
                    (&[Send], "send"),
                    (&[], ": commands"),
                    (&[Help], "help"),
                    (
                        &[Back],
                        match (ns.target(), ns.attachment()) {
                            (Some(Target::Reply(_)), _) => "cancel reply",
                            (Some(Target::Edit { .. }), _) => "cancel edit",
                            (None, Some(_)) => "remove file",
                            (None, None) => "back",
                        },
                    ),
                    (&[SelectMessages], "select"),
                    (&[InsertNewline], "newline"),
                    (&[EmojiPicker], "emoji"),
                    (&[Attach], "attach"),
                    (&[PageUp, PageDown], "scroll"),
                    (&[NextNetwork], "network"),
                ],
            );
            // The pointer is for an empty box: once you type, the keys matter more.
            if !ns.draft().is_empty() {
                items.retain(|(t, ..)| t != ": commands");
            }
            // The literal ": commands" hint opens the command bar.
            for it in items.iter_mut().filter(|it| it.0 == ": commands") {
                it.2 = Some(CommandBar);
            }
            items
        }
    }
}

/// The footer while a message is selected: (text, applies). What does not apply to the selected
/// message (edit on someone else's, an action the backend cannot do) is drawn dimmed.
fn select_items(app: &App) -> Vec<HintItem> {
    use Action::*;
    let ns = app.active();
    let keys = app.keys();
    let m = app.selected_message(ns.data.network);
    let own = m.is_some_and(|m| m.from_me);
    let has_link = m.is_some_and(|m| !crate::links::urls(&m.text).is_empty());
    // Open and view only exist for a message that carries a file; they are dimmed when the
    // backend cannot fetch it (a Teams file with only a browser address can still be opened).
    let atts = m.map_or(&[][..], |m| m.attachments.as_slice());
    let can_open = ns.data.caps.fetch_media
        || ns.data.caps.fetch_files
        || atts.iter().any(|a| a.open_url.is_some());
    let can_view =
        ns.data.caps.fetch_media && app.inline_images() && atts.iter().any(|a| a.kind.is_picture());
    let head: [(&[Action], &str, bool); 4] = [
        (&[Up, Down], "move", true),
        (&[Reply], "reply", ns.data.caps.reply),
        (&[React], "react", ns.data.caps.react),
        (&[OpenLink], "link", has_link),
    ];
    let mut items = head.to_vec();
    if m.is_some_and(|m| m.reply_to.as_ref().is_some_and(|q| !q.id.is_empty())) {
        items.push((&[JumpToQuoted], "quoted", true));
    }
    if !atts.is_empty() {
        items.push((&[OpenMedia], "open", can_open));
        items.push((&[ViewImage], "view", can_view));
    }
    items.extend([
        (&[Edit][..], "edit", ns.data.caps.edit && own),
        (&[Delete][..], "delete", ns.data.caps.delete && own),
        (&[Back][..], "back", true),
        (&[CommandBar][..], "commands", true),
        (&[SearchChat][..], "search", true),
        (&[Compose][..], "type", true),
        (&[Help][..], "help", true),
        (&[Copy][..], "copy", true),
    ]);
    items
        .iter()
        .filter_map(|(actions, label, applies)| {
            keys.hint(Context::Select, actions)
                .map(|k| (format!("{k} {label}"), *applies, click_action(actions)))
        })
        .collect()
}

/// The footer hints as spans, as many whole items as fit in `room`. Normal intensity, except
/// while selecting a message, where the actions that apply are bold and the rest stay dim (in
/// every theme: the high-contrast theme has no dim, so the weight is the signal). A y/n question
/// is bold and never dim: the keyboard is modal while it shows.
fn hint_spans_of(app: &App, room: usize) -> Vec<Span<'static>> {
    let t = app.theme();
    if let Some(prompt) = app.prompt() {
        let line = link_line(prompt, app.keys(), app.context());
        return clip_spans(prompt_spans(&line, t), room).spans;
    }
    // A key being captured, or a swap asked: the question is bold, like a y/n.
    if let Some(line) = app
        .settings_page()
        .and_then(|p| crate::settings_view::capture_line(p.edit.as_ref()))
    {
        return clip_spans(prompt_spans(&line, t), room).spans;
    }
    hint_cells(app, room).into_iter().map(|c| c.0).collect()
}

/// The key-hint items as spans, each with the action a click on it runs (the separators and
/// the items without one have none). Drawing and `footer_hit_at` both read this, so a click
/// lands on what is drawn.
fn hint_cells(app: &App, room: usize) -> Vec<(Span<'static>, Option<Action>)> {
    let t = app.theme();
    let selecting = app.active().focus == Focus::Select
        && !app.active().data.panel()
        && !app.overlay_open()
        && app.popup().is_none();
    let strong = t.text.patch(bold());
    let items = hints(app);
    let mut cells = Vec::new();
    let mut used = 0;
    for (i, (text, applies, action)) in items.iter().enumerate() {
        let w = sw(text) + if i > 0 { 2 } else { 0 };
        if used + w > room {
            // Even the first item is cut when nothing else fits; later ones are dropped whole.
            if i == 0 {
                cells.push((Span::styled(truncate(text, room), t.hint), *action));
            }
            break;
        }
        if i > 0 {
            cells.push((Span::styled("  ", t.hint), None));
        }
        let style = match (selecting, applies) {
            (true, true) => strong,
            _ => t.hint,
        };
        cells.push((Span::styled(text.clone(), style), *action));
        used += w;
    }
    cells
}

/// What a click on the footer's key-hint row hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterHit {
    /// A hint: run its action as its key would.
    Hint(Action),
    /// The yes key of a y/n question.
    Yes,
    /// The no key of a y/n question.
    No,
}

/// The key-hint row is the last row of the footer; a short terminal shows a problem there
/// instead while no question waits.
fn hint_row(app: &App, area: Rect, screen_height: u16) -> Option<u16> {
    let problem = screen_height < 14
        && app.prompt().is_none()
        && (status_part(app).is_some() || notice_part(app).is_some());
    (area.height > 0 && !problem).then(|| area.y + area.height - 1)
}

/// What is under `pos` on the footer drawn in `area` on a screen `screen_height` rows tall.
/// Only text drawn whole counts: a y/n cut by a narrow terminal answers nothing.
pub(crate) fn footer_hit_at(
    app: &App,
    area: Rect,
    screen_height: u16,
    pos: Position,
) -> Option<FooterHit> {
    if hint_row(app, area, screen_height)? != pos.y || pos.x < area.x {
        return None;
    }
    let mode_w: usize = mode_spans(app).iter().map(Span::width).sum();
    let col = (pos.x - area.x) as usize;
    let room = (area.width as usize).saturating_sub(mode_w);
    let col = col.checked_sub(mode_w).filter(|c| *c < room)?;
    if let Some(prompt) = app.prompt() {
        return yes_no_hit(prompt, app, room, col);
    }
    if app
        .settings_page()
        .is_some_and(|p| crate::settings_view::capture_line(p.edit.as_ref()).is_some())
    {
        return None;
    }
    let mut x = 0;
    for (span, action) in hint_cells(app, room) {
        let w = sw(&span.content);
        if (x..x + w).contains(&col) {
            return action.map(FooterHit::Hint);
        }
        x += w;
    }
    None
}

/// The `y` and the `n` of a question line, where they are drawn: the question ends with the
/// keys (`y/n`) except for the file and link-pick questions, which answer no click.
fn yes_no_hit(prompt: &Prompt, app: &App, room: usize, col: usize) -> Option<FooterHit> {
    let ctx = app.context();
    if matches!(prompt, Prompt::Pick(_) | Prompt::MuteFor { .. }) {
        return None;
    }
    let line = link_line(prompt, app.keys(), ctx);
    let yes = app.keys().hint(ctx, &[Action::ConfirmYes])?;
    let no = app.keys().hint(ctx, &[Action::ConfirmNo])?;
    let both = format!("{yes}/{no}");
    // Only a question that ends in its keys: the send-file question puts them last too.
    let at = line.strip_suffix(both.as_str())?.len();
    let start = sw(&line[..at]);
    let (yes_w, no_w) = (sw(&yes), sw(&no));
    if start + yes_w + 1 + no_w > room {
        return None;
    }
    let rel = col.checked_sub(start)?;
    if rel < yes_w {
        Some(FooterHit::Yes)
    } else if (yes_w + 1..yes_w + 1 + no_w).contains(&rel) {
        Some(FooterHit::No)
    } else {
        None
    }
}

/// A y/n question in bold. The uppercase danger word (EXECUTABLE) and "Delete" are red.
fn prompt_spans(line: &str, t: &Theme) -> Vec<Span<'static>> {
    let strong = t.text.patch(bold());
    line.split_inclusive(' ')
        .map(|word| {
            let danger = matches!(word.trim_end(), "EXECUTABLE" | "Delete");
            Span::styled(
                word.to_string(),
                if danger {
                    t.error.patch(bold())
                } else {
                    strong
                },
            )
        })
        .collect()
}

/// The footer line while a link waits: the host it really goes to, so a lookalike shows, and
/// the keys. A host with non-ASCII letters is flagged, since those can imitate a known site.
/// Also the delete question for one of your messages.
fn link_line(prompt: &Prompt, keys: &Keymap, ctx: Context) -> String {
    let host_of = |url: &str| {
        let host = chatcli_core::open::url_host(url).unwrap_or_else(|| "this link".to_string());
        if host.is_ascii() {
            host
        } else {
            format!("{host} (NON-ASCII NAME)")
        }
    };
    match prompt {
        Prompt::Confirm(url) => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            format!("Open {}? {yn}", host_of(url))
        }
        Prompt::Delete { .. } => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            format!("Delete for everyone? {yn}")
        }
        Prompt::MarkAllRead { count } => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            let what = if *count == 1 { "chat" } else { "chats" };
            format!("Mark {count} {what} read? {yn}")
        }
        Prompt::SignOut(net) => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            format!("Sign out of {}? {yn}", net.label())
        }
        Prompt::ResetKeys => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            format!("Reset every key to its default? {yn}")
        }
        Prompt::TeamsSetup { .. } => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            format!("Saving signs you out of Teams. Continue? {yn}")
        }
        Prompt::SendFile {
            name,
            executable,
            onedrive,
            ..
        } => {
            let yn = keys
                .hint(ctx, &[Action::ConfirmYes, Action::ConfirmNo])
                .unwrap_or_else(|| "y/n".to_string());
            let name = truncate(&clean_line(name), 24);
            match (executable, onedrive) {
                (true, true) => format!("Upload EXECUTABLE {name} to your OneDrive? {yn}"),
                (true, false) => format!("Send EXECUTABLE {name}? {yn}"),
                _ => format!("Upload {name} to your OneDrive? The chat may not have access. {yn}"),
            }
        }
        Prompt::MuteFor { lengths, .. } => {
            let list: Vec<String> = lengths
                .iter()
                .enumerate()
                .map(|(i, l)| format!("{} {}", i + 1, l.label()))
                .collect();
            let no = keys
                .hint(ctx, &[Action::ConfirmNo])
                .unwrap_or_else(|| "Esc".to_string());
            format!("Mute for? {}  {no} cancel", list.join("  "))
        }
        Prompt::Pick(urls) => {
            let list: Vec<String> = urls
                .iter()
                .enumerate()
                .map(|(i, u)| format!("{} {}", i + 1, host_of(u)))
                .collect();
            let no = keys
                .hint(ctx, &[Action::ConfirmNo])
                .unwrap_or_else(|| "Esc".to_string());
            format!("Open which link? {}  {no} cancel", list.join("  "))
        }
    }
}

/// The first key of a two-key sequence while it waits for the second, at the left of the
/// footer: text, never colour alone.
fn mode_spans(app: &App) -> Vec<Span<'static>> {
    match app.pending_text() {
        Some(held) => vec![Span::styled(held, bold()), Span::raw("  ")],
        None => Vec::new(),
    }
}

fn clip_spans(spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let mut left = width;
    let mut out = Vec::new();
    for s in spans {
        if left == 0 {
            break;
        }
        let text = truncate(&s.content, left);
        left = left.saturating_sub(sw(&text));
        out.push(Span::styled(text, s.style));
    }
    Line::from(out)
}

/// Status and notice as footer rows, each wrapped to at most `FOOTER_WRAP_LINES`.
fn problem_lines(app: &App, w: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for part in [status_part(app), notice_part(app)].into_iter().flatten() {
        let mut lines = wrap(&part.content, w);
        let cut = lines.len() > FOOTER_WRAP_LINES;
        lines.truncate(FOOTER_WRAP_LINES);
        if cut {
            if let Some(last) = lines.last_mut() {
                *last = truncate(&format!("{last} ..."), w);
            }
        }
        out.extend(
            lines
                .into_iter()
                .map(|l| Line::from(Span::styled(l, part.style))),
        );
    }
    out
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect, screen_height: u16) {
    let t = app.theme();
    if area.height == 0 {
        return;
    }
    bar_background(f, t, Panel::Footer, area);
    let w = area.width as usize;
    let mode = mode_spans(app);
    let mode_w: usize = mode.iter().map(Span::width).sum();
    let mut hint_spans = mode.clone();
    hint_spans.extend(hint_spans_of(app, w.saturating_sub(mode_w)));
    let hint_line = Line::from(hint_spans);
    let rows: Vec<Line<'static>> = match screen_height {
        20.. => {
            let mut rows = problem_lines(app, w);
            rows.push(hint_line);
            rows
        }
        14..=19 => {
            let (status, notice) = (status_part(app), notice_part(app));
            let mut both: Vec<Span<'static>> = status.into_iter().collect();
            if !both.is_empty() && notice.is_some() {
                both.push(Span::styled("  |  ", t.hint));
            }
            both.extend(notice);
            if both.is_empty() {
                vec![hint_line]
            } else {
                vec![clip_spans(both, w), hint_line]
            }
        }
        // One row: a problem outranks the key hints, which return once it is gone.
        // A held sequence key stays: it is the one thing that must always be visible.
        // A link waiting for y/n outranks the problem: it is modal and its keys must be visible.
        _ => match status_part(app)
            .or(notice_part(app))
            .filter(|_| app.prompt().is_none())
        {
            Some(s) => {
                let mut spans = mode;
                spans.push(s);
                vec![clip_spans(spans, w)]
            }
            None => vec![hint_line],
        },
    };
    f.render_widget(Paragraph::new(rows), area);
}

// ---- help overlay ----

/// Smallest screen that fits the overlay: a header, a few rows of keys and a status row.
const HELP_MIN_W: u16 = 34;
const HELP_MIN_BODY_H: u16 = 8;
const HELP_MAX_W: u16 = 100;
/// Width of the key column at most; longer key lists are cut with an ellipsis.
const HELP_KEYS_MAX: usize = 30;
/// Every section's key column is at least this wide (the width the longest key of the first
/// sections needs), so the short sections line up the same as before the long ones existed.
const HELP_KEYS_MIN: usize = 9;
/// On a narrow box the key column stays this wide so the action names keep their room.
const HELP_KEYS_NARROW: usize = 12;
const HELP_NARROW_W: usize = 50;
const HELP_NAME_W: usize = 16;
/// The one-line doc is shown from this inner width on.
const HELP_DOC_MIN_W: usize = 64;

pub(crate) enum HelpRow {
    Title(String),
    Entry {
        keys: String,
        name: String,
        doc: &'static str,
    },
    Blank,
}

/// Every line of the help text, read from the active keymap (never a fixed list).
pub(crate) fn help_rows(app: &App) -> Vec<HelpRow> {
    // Commands first: they are what a new user can type without knowing any key.
    let mut rows = vec![HelpRow::Title("Commands".to_string())];
    for c in crate::commands::COMMANDS {
        let action = match c.id {
            crate::commands::CmdId::Help => Some(Action::Help),
            crate::commands::CmdId::Settings => Some(Action::Settings),
            _ => None,
        };
        rows.push(HelpRow::Entry {
            keys: format!(":{}", c.name),
            name: action
                .and_then(|a| app.keys().keys_for(Context::Common, a).into_iter().next())
                .unwrap_or_default(),
            doc: c.doc,
        });
    }
    for (ctx, entries) in app.keys().help_sections() {
        rows.push(HelpRow::Blank);
        rows.push(HelpRow::Title(ctx.title().to_string()));
        for (action, keys) in entries {
            rows.push(HelpRow::Entry {
                keys: keys.join(", "),
                name: action.label(),
                doc: action.doc(),
            });
        }
    }
    rows
}

pub(crate) fn help_fits(area: Rect, body: Rect) -> bool {
    area.width >= HELP_MIN_W && body.height >= HELP_MIN_BODY_H
}

/// The overlay fills the body (between header and footer), at most `HELP_MAX_W` wide and
/// centred. The body is cleared first, so nothing of the panes behind shows at its edges.
pub(crate) fn help_box(body: Rect) -> Rect {
    let w = body.width.min(HELP_MAX_W);
    Rect::new(body.x + (body.width - w) / 2, body.y, w, body.height)
}

/// Rows of help text visible at once on a screen of `size` (at least 1).
pub(crate) fn help_view_rows(app: &App, size: Rect) -> usize {
    // Box border (2), header row and status row.
    (app.layout_in(size).body.height as usize)
        .saturating_sub(4)
        .max(1)
}

fn draw_help(f: &mut Frame, app: &App, area: Rect, body: Rect) {
    let t = app.theme();
    let Some(top) = app.help_open() else { return };
    if !help_fits(area, body) {
        return overlay::too_small(f, t, body, "help");
    }
    let inner = overlay::page(f, t, body, help_box(body), "Help");
    let w = inner.width as usize;
    let user = app.keys().user_bindings();
    let header = if user == 0 {
        "No user bindings".to_string()
    } else {
        format!("{user} user bindings")
    };
    f.render_widget(
        Paragraph::new(Span::styled(truncate(&header, w), t.hint)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let rows = help_rows(app);
    let view = help_view_rows(app, area);
    // A notice expiring can make the body taller since the last key: show a full page.
    let top = top.min(rows.len().saturating_sub(view));
    // Each section sizes its own key column, so one long key list (Alt+Enter, Shift+Enter) does
    // not push every action name in the other sections to the right.
    let cap = if w < HELP_NARROW_W {
        HELP_KEYS_NARROW
    } else {
        HELP_KEYS_MAX
    };
    let mut key_ws = vec![HELP_KEYS_MIN; rows.len()];
    let mut start = 0;
    for i in 0..=rows.len() {
        if i == rows.len() || matches!(rows[i], HelpRow::Blank) {
            let widest = rows[start..i]
                .iter()
                .filter_map(|r| match r {
                    HelpRow::Entry { keys, .. } => Some(sw(keys)),
                    _ => None,
                })
                .max()
                .unwrap_or(HELP_KEYS_MIN)
                .clamp(HELP_KEYS_MIN, cap);
            key_ws[start..i].fill(widest);
            start = i + 1;
        }
    }
    let lines: Vec<Line<'static>> = rows
        .iter()
        .enumerate()
        .skip(top)
        .take(view)
        .map(|(i, r)| match r {
            HelpRow::Title(t) => Line::from(Span::styled(t.clone(), bold())),
            HelpRow::Blank => Line::from(""),
            HelpRow::Entry { keys, name, doc } => {
                let mut spans = vec![
                    Span::styled(fit(keys, key_ws[i]), bold()),
                    Span::raw(" "),
                    Span::raw(fit(name, HELP_NAME_W)),
                ];
                if w >= HELP_DOC_MIN_W {
                    spans.push(Span::styled(format!("  {doc}"), t.dim));
                }
                clip_spans(spans, w)
            }
        })
        .collect();
    f.render_widget(
        Paragraph::new(lines),
        Rect::new(inner.x, inner.y + 1, inner.width, view as u16).intersection(inner),
    );
    let last = (top + view).min(rows.len());
    f.render_widget(
        Paragraph::new(Span::styled(
            truncate(
                &format!("lines {}-{} of {}", (top + 1).min(last), last, rows.len()),
                w,
            ),
            t.hint,
        )),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

// ---- panes ----

/// A framed panel in the palette's look. Every outline keeps the one-cell frame, so the text
/// inside sits in the same place whatever the palette.
pub(crate) fn pane(t: &Theme, panel: Panel, title: &str, focused: bool) -> Block<'static> {
    let look = t.panel(panel);
    let (outline, bg) = if focused {
        (look.focus_outline, look.focus_bg)
    } else {
        (look.outline, look.bg)
    };
    let mut b = Block::bordered()
        .border_set(outline.set())
        .title(Span::styled(
            format!(" {title} "),
            if focused { bold() } else { Style::new() },
        ));
    if let Some(c) = bg {
        b = b.style(Style::new().bg(c));
    }
    match outline {
        Outline::Rule if !focused => b.border_style(t.dim),
        _ if focused && look.focus_tint => b.border_style(t.accent),
        _ => b,
    }
}

/// Fills a one-line bar (top bar, footer) with its palette background, if it has one.
fn bar_background(f: &mut Frame, t: &Theme, panel: Panel, area: Rect) {
    if let Some(c) = t.panel(panel).bg {
        f.render_widget(Block::new().style(Style::new().bg(c)), area);
    }
}

pub(crate) fn centered_note(f: &mut Frame, area: Rect, text: &str, t: &Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let r = Rect::new(
        area.x,
        area.y + area.height / 3,
        area.width,
        area.height - area.height / 3,
    );
    f.render_widget(
        Paragraph::new(text.to_string())
            .style(t.hint)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        r,
    );
}

/// The prompt in front of a box opened by `action`: its key when that is one character (`:` for
/// the command bar, `/` for the filter, or whatever they are bound to), else `fallback`.
fn prompt_for(app: &App, action: Action, fallback: &'static str) -> String {
    app.keys()
        .keys_for(Context::Common, action)
        .into_iter()
        .chain(app.keys().keys_for(Context::List, action))
        .find(|k| k.chars().count() == 1)
        .unwrap_or_else(|| fallback.to_string())
}

fn draw_sidebar(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let look = app.look();
    let ns = app.active();
    let focused = matches!(ns.focus, Focus::List | Focus::Filter);
    // Reverse video marks the chat only while the list has the keys (see the row drawing).
    let list_has_keys = !matches!(ns.focus, Focus::Composer | Focus::Select);
    let title = if ns.show_hidden {
        "Chats (hidden shown)"
    } else {
        "Chats"
    };
    f.render_widget(
        pane(app.theme(), Panel::Sidebar, title, focused),
        lay.sidebar,
    );
    if let Some(r) = lay.filter_row {
        let (shown, col) = ns.filter.view(r.width.saturating_sub(1) as usize);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(prompt_for(app, Action::FilterStart, "/"), bold()),
                Span::raw(shown),
            ])),
            r,
        );
        if ns.focus == Focus::Filter && app.help_open().is_none() {
            f.set_cursor_position((r.x + 1 + col as u16, r.y));
        }
    }
    let list = lay.list;
    let vis = ns.visible();
    if vis.is_empty() {
        let note = if !ns.data.chats.is_empty() {
            if ns.filter.is_empty() {
                let key = app
                    .keys()
                    .hint(app.context(), &[Action::ShowHidden])
                    .unwrap_or_else(|| "the show_hidden key".to_string());
                format!("Every chat is hidden: press {key} to see them")
            } else {
                format!("No chats match \"{}\"", ns.filter)
            }
        } else {
            match ns.data.status {
                Status::Starting | Status::Connecting => "Loading chats...".to_string(),
                Status::Error { .. } => "No chats loaded. See the line below.".to_string(),
                _ => "No chats yet".to_string(),
            }
        };
        centered_note(f, list, &note, t);
        return;
    }
    let w = list.width as usize;
    let row_h = app.row_h() as usize;
    let now = look.clock.now_ms;
    for (k, &ci) in vis
        .iter()
        .skip(ns.list_top)
        .take(list.height as usize / row_h)
        .enumerate()
    {
        let c = &ns.data.chats[ci];
        let selected = ns.selected.as_ref() == Some(&c.id);
        let muted = chats::is_muted(c, now);
        let (num_style, title_style, sub_style) = if selected {
            (Style::new(), Style::new(), Style::new())
        } else if muted {
            // Muted: the count is dimmed and the title never bold.
            (t.dim, t.text, t.dim)
        } else {
            (
                t.unread,
                if c.unread > 0 { t.unread } else { t.text },
                t.dim,
            )
        };
        let num = match c.unread {
            0 => String::new(),
            1..=99 => c.unread.to_string(),
            _ => "99+".to_string(),
        };
        let time = c
            .last_ts
            .map(|ts| look.clock.list_time_f(ts, look.fmt))
            .unwrap_or_default();
        let time_w = if time.is_empty() { 0 } else { sw(&time) + 1 };
        // Someone typing here: the preview line says so; a one-row chat gets the word instead.
        let typing = ns.data.typing.get(&c.id).and_then(|ty| ty.text());
        let mut marks = chats::marks(c, now);
        if typing.is_some() && row_h == 1 {
            marks = format!("typing {marks}").trim().to_string();
        }
        let marks_w = if marks.is_empty() { 0 } else { sw(&marks) + 1 };
        let title = fit(&c.title, w.saturating_sub(ROW_PREFIX + time_w + marks_w));
        let mut row1 = vec![
            Span::styled(format!("{num:>3}"), num_style),
            // A bold `@` after the count: some of the unread messages mention you. A space
            // follows, so it never reads as the start of the chat's name.
            Span::styled(
                if c.mentions > 0 { "@" } else { " " },
                num_style.patch(bold()),
            ),
            Span::raw(" "),
            Span::styled(title, title_style),
        ];
        if !marks.is_empty() {
            row1.push(Span::styled(format!(" {marks}"), sub_style));
        }
        row1.push(Span::styled(
            if time.is_empty() {
                String::new()
            } else {
                format!(" {time}")
            },
            sub_style,
        ));
        let mut rows = vec![Line::from(row1)];
        if row_h > 1 {
            rows.push(match typing {
                Some(text) => Line::from(Span::styled(
                    format!(
                        "{:ROW_PREFIX$}{}",
                        "",
                        truncate(&text, w.saturating_sub(ROW_PREFIX))
                    ),
                    if selected { Style::new() } else { t.accent },
                )),
                None => Line::from(Span::styled(
                    format!(
                        "{:ROW_PREFIX$}{}",
                        "",
                        truncate(&c.last_preview, w.saturating_sub(ROW_PREFIX))
                    ),
                    sub_style,
                )),
            });
        }
        let r = Rect::new(
            list.x,
            list.y + (row_h * k) as u16,
            list.width,
            row_h as u16,
        )
        .intersection(list);
        // The highlighted chat is reverse video while the list has the keys. Once the keys are in
        // the message pane that block belongs to the message, so the chat is only bold and
        // underlined: one reverse block shows where the keys go.
        let (base, rows) = if selected && !list_has_keys {
            let marked = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            let rows = rows
                .into_iter()
                .map(|l| {
                    Line::from(
                        l.spans
                            .into_iter()
                            .map(|s| Span::styled(s.content, s.style.patch(marked)))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            (Style::new(), rows)
        } else if selected {
            (t.selected, rows)
        } else {
            (Style::new(), rows)
        };
        f.render_widget(Paragraph::new(rows).style(base), r);
    }
}

/// The line under the last message of a window a jump far back loaded (`NetData::gaps`).
pub(crate) const GAP_NOTE: &str = "newer messages load as you go down";

/// Where one message sits in the wrapped conversation: lines `start..end` (its quote, body, tags
/// and reactions, not the day separator above it).
pub(crate) struct MsgSpan {
    pub id: String,
    pub start: usize,
    pub end: usize,
    /// Thumbnails drawn under this message, for the terminal graphics overlay.
    pub images: Vec<ImageSlot>,
    /// The initials avatar beside the name row, where a profile photo can be drawn over it.
    pub avatar: Option<AvatarSlot>,
    /// Links and attachment chips, where the mouse can hit them.
    pub hits: Vec<Hit>,
}

/// What a click on a spot of a message means besides selecting it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HitKind {
    Link(String),
    Chip(usize),
}

/// A clickable part of one conversation line: columns `x0..x1` of the message area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub line: usize,
    pub x0: usize,
    pub x1: usize,
    pub kind: HitKind,
}

/// An avatar box (`AVATAR_W` x 2 at column 0) whose top row is conversation line `line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AvatarSlot {
    pub person: String,
    pub line: usize,
}

/// Where a thumbnail sits in the conversation lines: `rows` lines from `line`, `cols` wide,
/// starting `indent` columns in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImageSlot {
    pub key: MediaKey,
    pub line: usize,
    pub cols: usize,
    pub rows: usize,
    pub indent: usize,
}

/// Longest file name in a chip.
const CHIP_NAME_MAX: usize = 30;

/// `[image sunset.png 240 KB]`: what the attachment is, never its content.
fn chip_label(a: &chatcli_core::model::Attachment) -> String {
    // A sticker has no name and its size says nothing: just the word.
    if a.kind == chatcli_core::model::MediaKind::Sticker {
        return "[sticker]".to_string();
    }
    let mut parts = vec![kind_label(a.kind).to_string()];
    if let Some(name) = a.name.as_deref().filter(|n| !n.trim().is_empty()) {
        parts.push(truncate(name, CHIP_NAME_MAX));
    }
    if let Some(size) = a.size {
        parts.push(human_size(size));
    }
    format!("[{}]", parts.join(" "))
}

/// Every line of the open conversation, wrapped to `width`, oldest first.
pub(crate) fn message_lines(ns: &NetState, look: &Look, width: usize) -> Vec<Line<'static>> {
    message_layout(ns, look, width).0
}

/// Adds a short dim tag (` [sending 40%]`, ` (edited)`) after the last row, or on a row of its own
/// when it does not fit.
fn push_tag(
    rows: &mut Vec<Vec<Span<'static>>>,
    tag: &str,
    width: usize,
    indent_w: usize,
    t: &Theme,
) {
    let fits = rows
        .last()
        .is_some_and(|r| r.iter().map(Span::width).sum::<usize>() + sw(tag) <= width);
    if fits {
        if let Some(last) = rows.last_mut() {
            last.push(Span::styled(tag.to_string(), t.dim));
        }
    } else {
        rows.push(vec![
            Span::raw(" ".repeat(indent_w)),
            Span::styled(tag.trim_start().to_string(), t.dim),
        ]);
    }
}

/// Where one of your messages has got, as the status column shows it (the marks are the
/// theme's: `Theme::marks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    Sending,
    Sent,
    Delivered,
    Read,
}

/// What a message of yours shows in the status column: `Sending` while the network has not
/// taken it (any network); then, from WhatsApp receipts, `Read` on your newest message
/// everyone has read (`read_mark`), and after it `Delivered` once it reached everyone, or
/// `Sent` while it has not. Older history, and messages from before tracking started
/// (`since`), show nothing.
fn status_of(m: &ChatMessage, r: Receipts, read_mark: Option<&str>) -> Option<Progress> {
    if m.from_me && m.state == MessageState::Pending {
        return Some(Progress::Sending);
    }
    if !sent_by_me(m) {
        return None;
    }
    if read_mark == Some(m.id.as_str()) {
        return Some(Progress::Read);
    }
    let in_progress = !r.read.is_some_and(|read| m.ts <= read) && r.since.is_some_and(|s| m.ts > s);
    match r.delivered {
        Some(d) if in_progress && m.ts <= d => Some(Progress::Delivered),
        Some(_) if in_progress => Some(Progress::Sent),
        _ => None,
    }
}

/// Puts `mark` in the status column of `row`: the last two columns of its indent (the mark,
/// then the space before the text). Every layout's indent ends in a run of at least two spaces
/// (name-row padding, the gap after an avatar, the gap after the sender); a row that does not is
/// left alone.
fn put_status(row: &mut Vec<Span<'static>>, indent_w: usize, mark: char, style: Style) {
    let mut x = 0;
    for i in 0..row.len() {
        let w = row[i].width();
        if x + w == indent_w {
            if w >= 2 && row[i].content.chars().all(|c| c == ' ') {
                row[i] = Span::raw(" ".repeat(w - 2));
                row.insert(i + 1, Span::styled(mark.to_string(), style));
                row.insert(i + 2, Span::raw(" "));
            }
            return;
        }
        x += w;
        if x > indent_w {
            return;
        }
    }
}

/// Yours and confirmed by the network (not pending, failed or deleted).
fn sent_by_me(m: &ChatMessage) -> bool {
    m.from_me && m.state == MessageState::Sent
}

/// The conversation lines and where each message sits in them. A message you have selected
/// is drawn in reverse video over its text, row by row (never a stripe on one edge).
pub(crate) fn message_layout(
    ns: &NetState,
    look: &Look,
    width: usize,
) -> (Vec<Line<'static>>, Vec<MsgSpan>) {
    let (t, clock, fmt) = (look.theme, look.clock, look.fmt);
    let Some(msgs) = ns.open.as_ref().and_then(|id| ns.data.messages.get(id)) else {
        return (Vec::new(), Vec::new());
    };
    let label = |m: &ChatMessage| {
        if m.from_me {
            "You".to_string()
        } else {
            m.sender.clone()
        }
    };
    // Name rows: the name and time on a row of their own with the text underneath (every chat
    // unless `avatars = "off"`, which keeps the one-line layout). Avatars beside them: group
    // chats, or every chat with `all`, when there is room.
    let name_rows = look.avatars != Avatars::Off;
    let avatars = width >= AVATAR_MIN_WIDTH
        && match look.avatars {
            Avatars::All => true,
            Avatars::Groups => ns.open_is_group(),
            Avatars::Off => false,
        };
    let sender_w = msgs
        .iter()
        .map(|m| sw(&label(m)))
        .max()
        .unwrap_or(0)
        .min(SENDER_MAX)
        .min(width.saturating_sub(fmt.time_width() + 10));
    let indent_w = if avatars {
        AVATAR_W + AVATAR_GAP
    } else if name_rows {
        NAME_ROW_PAD
    } else {
        fmt.time_width() + 1 + sender_w + 2
    };
    let text_w = width.saturating_sub(indent_w).max(1);
    let chat_id = ns.open.as_deref();
    let selected = if ns.focus == Focus::Select {
        ns.sel_msg.as_deref()
    } else {
        None
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    // At the very top: the history is being loaded, or there is no more of it.
    let top_note = match chat_id
        .and_then(|c| ns.data.older.get(c))
        .copied()
        .unwrap_or_default()
    {
        Older::Loading => Some("loading older..."),
        Older::AtStart => Some("start of conversation"),
        Older::Idle => None,
    };
    if let Some(note) = top_note {
        lines.push(Line::from(Span::styled(note, t.hint)).alignment(Alignment::Center));
    }
    // WhatsApp receipts, drawn in the status column (`status_mark`). Pending, failed and deleted
    // messages carry none: they have their own tags.
    let receipts = chat_id
        .and_then(|c| ns.data.receipts.get(c))
        .copied()
        .unwrap_or_default();
    let read_mark = receipts
        .read
        .and_then(|up_to| msgs.iter().rev().find(|m| sent_by_me(m) && m.ts <= up_to))
        .map(|m| m.id.as_str());
    let gap = chat_id
        .and_then(|c| ns.data.gaps.get(c))
        .map(|(_, id)| id.as_str());
    let mut spans: Vec<MsgSpan> = Vec::new();
    let mut last_day = None;
    let mut prev: Option<&ChatMessage> = None;
    for m in msgs {
        let day = clock.day(m.ts);
        let new_day = day != last_day || spans.is_empty();
        if new_day {
            last_day = day;
            // Room above the day line, as between people.
            if name_rows && !spans.is_empty() {
                lines.push(Line::default());
            }
            let sep = format!("---- {} ----", clock.day_label_f(m.ts, fmt));
            lines.push(Line::from(Span::styled(sep, t.dim)).alignment(Alignment::Center));
        }
        // Avatar layout: a run of messages from one person shares one name row and avatar, and
        // a blank row sets each run apart. A reply starts a run, so its quote sits under a name.
        let starts_run = name_rows
            && (new_day
                || m.reply_to.is_some()
                || prev.is_none_or(|p| person_key(p) != person_key(m) || m.ts - p.ts > GROUP_MS));
        if starts_run && !new_day {
            lines.push(Line::default());
        }
        prev = Some(m);
        let first_line = lines.len();
        let deleted = matches!(m.state, MessageState::Deleted);
        // Attachments are drawn as chips, so the backends' `[image]` markers leave the text.
        let shown = if m.attachments.is_empty() {
            m.text.clone()
        } else {
            strip_markers(&m.text, m.attachments.len())
        };
        let (body, body_style) = match &m.state {
            MessageState::Deleted => ("[message deleted]".to_string(), t.dim),
            MessageState::Failed(_) => (shown, t.error),
            // A message that mentions you stands out in bold.
            _ if m.mentions_me => (shown, t.text.patch(bold())),
            _ => (shown, t.text),
        };
        let who_style = if m.from_me { t.own_name } else { bold() };
        let mut rows: Vec<Vec<Span<'static>>> = Vec::new();
        // Avatar layout: name (in the person's colour) and time on a row of their own, the
        // avatar's top half beside them and its bottom half beside the first row of text.
        let name_style = if m.from_me {
            t.own_name
        } else {
            t.person(&person_key(m))
        };
        let (av_top, av_bottom) = avatar_cells(&label(m), name_style);
        let mut av_pending = starts_run && avatars;
        if starts_run {
            let time = clock.hm_f(m.ts, fmt);
            let name_w = text_w.saturating_sub(sw(&time) + 1).max(1);
            let mut row = if avatars {
                vec![av_top, Span::raw(" ".repeat(AVATAR_GAP))]
            } else {
                vec![Span::raw(" ".repeat(indent_w))]
            };
            row.extend([
                Span::styled(truncate(&label(m), name_w), name_style),
                Span::raw(" "),
                Span::styled(time, t.dim),
            ]);
            rows.push(row);
        }
        // Time and sender go on the first row of the message, whatever that row is.
        let mut need_lead = !name_rows;
        let lead = |need: &mut bool, av: &mut bool| -> Vec<Span<'static>> {
            if std::mem::take(av) {
                vec![av_bottom.clone(), Span::raw(" ".repeat(AVATAR_GAP))]
            } else if std::mem::take(need) {
                vec![
                    Span::styled(clock.hm_f(m.ts, fmt), t.dim),
                    Span::raw(" "),
                    Span::styled(fit(&label(m), sender_w), who_style),
                    Span::raw("  "),
                ]
            } else {
                vec![Span::raw(" ".repeat(indent_w))]
            }
        };
        // A reply shows what it quotes, dimmed, on one line above the body.
        if let Some(q) = &m.reply_to {
            let who = if q.sender.is_empty() {
                "message"
            } else {
                &q.sender
            };
            let what = if q.preview.is_empty() {
                "[original message not available]"
            } else {
                &q.preview
            };
            let mut row = lead(&mut need_lead, &mut av_pending);
            row.push(Span::styled(
                truncate(&format!("> {who}: {what}"), text_w),
                t.dim,
            ));
            rows.push(row);
        }
        // Marks come from the stored text, not the wrapped lines, so a link that wraps is
        // underlined on every line it covers. Mentions are bold.
        let mut marks: Vec<(usize, usize, Modifier)> = Vec::new();
        let mut hits: Vec<Hit> = Vec::new();
        let found = if deleted {
            Vec::new()
        } else {
            find_links(&body)
        };
        if !deleted {
            marks.extend(found.iter().map(|l| (l.start, l.end, Modifier::UNDERLINED)));
            let mut from = 0;
            for p in &m.mentions {
                let token = format!("@{}", p.name);
                if let Some(at) = body[from..].find(&token) {
                    let (a, b) = (from + at, from + at + token.len());
                    marks.push((a, b, Modifier::BOLD));
                    from = b;
                }
            }
        }
        // A message that is only attachments has no body line: the chips carry the time and name.
        if !(body.trim().is_empty() && !m.attachments.is_empty()) {
            for pieces in wrap_pieces(&body, text_w) {
                let mut row = lead(&mut need_lead, &mut av_pending);
                // Columns of each link part on this row (pieces are joined by one space).
                let mut x = row.iter().map(Span::width).sum::<usize>();
                for p in &pieces {
                    let end = p.start + p.text.len();
                    for l in &found {
                        let (a, b) = (l.start.max(p.start), l.end.min(end));
                        if a >= b {
                            continue;
                        }
                        if let (Some(pre), Some(part)) = (
                            p.text.get(..a - p.start),
                            p.text.get(a - p.start..b - p.start),
                        ) {
                            hits.push(Hit {
                                line: first_line + rows.len(),
                                x0: x + sw(pre),
                                x1: x + sw(pre) + sw(part),
                                kind: HitKind::Link(l.url.clone()),
                            });
                        }
                    }
                    x += sw(&p.text) + 1;
                }
                row.extend(piece_spans(&pieces, &marks, body_style));
                rows.push(row);
            }
        }
        // One chip per attachment, with what happened to it; a thumbnail under it when shown.
        let mut thumb_rows: Vec<std::ops::Range<usize>> = Vec::new();
        let mut slots: Vec<ImageSlot> = Vec::new();
        for (idx, a) in m.attachments.iter().enumerate() {
            let item = chat_id.and_then(|c| ns.media.get(c, &m.id, idx as u32));
            let label = chip_label(a);
            let mut row = lead(&mut need_lead, &mut av_pending);
            let lead_w = row.iter().map(Span::width).sum::<usize>();
            hits.push(Hit {
                line: first_line + rows.len(),
                x0: lead_w,
                x1: lead_w + sw(&label).min(text_w),
                kind: HitKind::Chip(idx),
            });
            match item.and_then(MediaState::status_text) {
                // The state shares the chip's row when it fits, else it gets rows of its own: a
                // reason cut off ("FAILED: MEDIA EXP...") is no reason.
                Some((text, is_error)) if sw(&label) + 2 + sw(&text) <= text_w => {
                    row.push(Span::styled(label, bold()));
                    row.push(Span::raw("  "));
                    row.push(Span::styled(text, if is_error { t.error } else { t.dim }));
                    rows.push(row);
                }
                Some((text, is_error)) => {
                    row.extend(clip_spans(vec![Span::styled(label, bold())], text_w).spans);
                    rows.push(row);
                    for line in wrap(&text, text_w) {
                        rows.push(vec![
                            Span::raw(" ".repeat(indent_w)),
                            Span::styled(line, if is_error { t.error } else { t.dim }),
                        ]);
                    }
                }
                None => {
                    row.extend(clip_spans(vec![Span::styled(label, bold())], text_w).spans);
                    rows.push(row);
                }
            }
            if let Some(View::Shown(t)) = item.map(|i| &i.view) {
                let (cols, n_rows) = t.cells(text_w);
                let start = rows.len();
                for line in t.lines(text_w) {
                    let mut row = vec![Span::raw(" ".repeat(indent_w))];
                    row.extend(line);
                    rows.push(row);
                }
                thumb_rows.push(start..rows.len());
                if let (Some(c), Some(Fetch::Ready(_))) = (chat_id, item.map(|i| &i.fetch)) {
                    slots.push(ImageSlot {
                        key: MediaKey {
                            chat: c.to_string(),
                            msg: m.id.clone(),
                            idx: idx as u32,
                        },
                        line: first_line + start,
                        cols,
                        rows: n_rows,
                        indent: indent_w,
                    });
                }
            }
        }
        match &m.state {
            MessageState::Pending => {
                // The status column's sending mark says it is on its way; a file in flight also
                // says how far, when the backend reported any.
                if let Some(p) = ns
                    .data
                    .progress
                    .get(&m.id)
                    .and_then(|&(d, t)| percent(d, t))
                {
                    push_tag(&mut rows, &format!(" [sending {p}%]"), width, indent_w, t);
                }
            }
            MessageState::Failed(reason) => {
                for row in wrap(&format!("NOT SENT - {reason}"), text_w) {
                    rows.push(vec![
                        Span::raw(" ".repeat(indent_w)),
                        Span::styled(row, t.error.patch(bold())),
                    ]);
                }
            }
            _ => {}
        }
        if m.edited && !deleted {
            push_tag(&mut rows, " (edited)", width, indent_w, t);
        }
        // The mark sits on the message's first row under its name row.
        if let Some(status) = status_of(m, receipts, read_mark) {
            let (mark, style) = match status {
                Progress::Sending => (t.marks.sending, t.dim),
                Progress::Sent => (t.marks.sent, t.dim),
                Progress::Delivered => (t.marks.delivered, t.dim),
                Progress::Read => (t.marks.read, t.accent),
            };
            if let Some(row) = rows.get_mut(usize::from(starts_run)) {
                put_status(row, indent_w, mark, style);
            }
        }
        // Reaction counts under the message, your own in bold.
        let mut row: Vec<Span<'static>> = Vec::new();
        let mut used = indent_w;
        for r in &m.reactions {
            let text = format!("{} {}", r.emoji, r.count);
            let w = sw(&text);
            if used > indent_w && used + 2 + w > indent_w + text_w {
                rows.push(std::mem::take(&mut row));
                used = indent_w;
            }
            if used == indent_w {
                row = vec![Span::raw(" ".repeat(indent_w))];
            } else {
                row.push(Span::raw("  "));
                used += 2;
            }
            row.push(Span::styled(
                text,
                if r.mine { t.text.patch(bold()) } else { t.text },
            ));
            used += w;
        }
        if used > indent_w {
            rows.push(row);
        }
        let style = if selected == Some(m.id.as_str()) {
            t.selected
        } else {
            Style::new()
        };
        // The highlight is reverse video: a thumbnail drawn in it would turn upside down.
        lines.extend(rows.into_iter().enumerate().map(|(i, r)| {
            let plain = thumb_rows.iter().any(|t| t.contains(&i));
            Line::from(r).style(if plain { Style::new() } else { style })
        }));
        spans.push(MsgSpan {
            id: m.id.clone(),
            start: first_line,
            end: lines.len(),
            images: slots,
            hits,
            // Only when both halves were placed (a message with no body row has no bottom half).
            avatar: (starts_run && avatars && !av_pending && !m.sender_id.is_empty()).then(|| {
                AvatarSlot {
                    person: m.sender_id.clone(),
                    line: first_line,
                }
            }),
        });
        // A jump far back left the newer messages after this one out: they load on the way down.
        if gap == Some(m.id.as_str()) {
            lines.push(Line::from(Span::styled(GAP_NOTE, t.hint)).alignment(Alignment::Center));
        }
    }
    (lines, spans)
}

/// Who sent a message, for grouping and name colours: their network id when known. `:me` can
/// not clash with a real id (Teams ids are GUIDs, WhatsApp ids have an `@`).
fn person_key(m: &ChatMessage) -> String {
    if m.from_me {
        ":me".to_string()
    } else if m.sender_id.is_empty() {
        m.sender.clone()
    } else {
        m.sender_id.clone()
    }
}

/// A person's initials (`Alex Example` -> `AE`, a phone number -> `#`), at most two.
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = |w: &str| w.chars().next();
    let picked: Vec<char> = match words.as_slice() {
        [] => Vec::new(),
        [w] => first(w).into_iter().collect(),
        [a, .., b] => first(a).into_iter().chain(first(b)).collect(),
    };
    if picked.first().is_some_and(|c| !c.is_alphabetic()) {
        return "#".to_string();
    }
    picked.into_iter().flat_map(char::to_uppercase).collect()
}

/// The two rows of an initials avatar: a block in the person's colour (reverse video when there
/// is no colour), the initials centred on the top row.
fn avatar_cells(name: &str, person: Style) -> (Span<'static>, Span<'static>) {
    let style = match person.fg {
        Some(c) => Style::new()
            .bg(c)
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD),
        None => Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD),
    };
    let ini = initials(name);
    let ini = if sw(&ini) > AVATAR_W {
        String::new()
    } else {
        ini
    };
    let left = (AVATAR_W - sw(&ini)) / 2;
    let top = format!(
        "{}{ini}{}",
        " ".repeat(left),
        " ".repeat(AVATAR_W - sw(&ini) - left)
    );
    (
        Span::styled(top, style),
        Span::styled(" ".repeat(AVATAR_W), style),
    )
}

/// The spans of one wrapped line: words joined by one space, the parts that lie inside a mark
/// (`marks` are byte ranges in the wrapped text) drawn with the mark's modifier.
fn piece_spans(
    pieces: &[Piece],
    marks: &[(usize, usize, Modifier)],
    base: Style,
) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (k, p) in pieces.iter().enumerate() {
        if k > 0 {
            out.push(Span::styled(" ", base));
        }
        let end = p.start + p.text.len();
        // Cut points inside this piece, as offsets into `p.text`.
        let mut cuts = vec![0, p.text.len()];
        for &(a, b, _) in marks {
            for edge in [a, b] {
                if edge > p.start && edge < end {
                    cuts.push(edge - p.start);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let style = marks
                .iter()
                .filter(|&&(x, y, _)| p.start + a >= x && p.start + b <= y)
                .fold(base, |s, &(_, _, m)| s.add_modifier(m));
            if let Some(text) = p.text.get(a..b) {
                out.push(Span::styled(text.to_string(), style));
            }
        }
    }
    out
}

fn draw_convo(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let ns = app.active();
    let Some(open) = ns.open.as_ref() else {
        f.render_widget(
            pane(app.theme(), Panel::Messages, "Conversation", false),
            lay.convo,
        );
        centered_note(
            f,
            lay.messages,
            &format!(
                "Select a chat and press Enter to open it.\n{}",
                crate::commands::COMMANDS_HINT
            ),
            t,
        );
        return;
    };
    let name = ns
        .data
        .chats
        .iter()
        .find(|c| &c.id == open)
        .map_or("Chat", |c| c.title.as_str());
    let mut title = truncate(name, (lay.convo.width as usize).saturating_sub(6));
    if ns.scroll > 0 {
        title = truncate(
            &format!("{title} - scrolled, PgDn for newer"),
            (lay.convo.width as usize).saturating_sub(4),
        );
    }
    f.render_widget(
        pane(
            app.theme(),
            Panel::Messages,
            &title,
            ns.focus == Focus::Select,
        ),
        lay.convo,
    );
    if !ns.data.messages.contains_key(open) {
        centered_note(f, lay.messages, "Loading messages...", t);
        return;
    }
    let lines = message_lines(ns, &app.look(), lay.messages.width as usize);
    if lines.is_empty() {
        centered_note(f, lay.messages, "No messages in this chat yet.", t);
        return;
    }
    let (start, end, area) = convo_view(app, lay, lines.len(), ns.scroll);
    f.render_widget(Paragraph::new(lines[start..end].to_vec()), area);
}

/// The lines `start..end` of `total` that show in the message area at `scroll`, and where they
/// are drawn. Shared by drawing and the mouse.
fn convo_view(app: &App, lay: &Layout, total: usize, scroll: usize) -> (usize, usize, Rect) {
    let mut msgs = lay.messages;
    // An open completion list covers the bottom of the pane: lay the lines out above it.
    if let Some(g) = popup_geometry(app, lay) {
        msgs.height = g.outer.y.saturating_sub(msgs.y).min(msgs.height);
    }
    let height = msgs.height as usize;
    let end = total - scroll.min(total.saturating_sub(height));
    let start = end.saturating_sub(height);
    (start, end, bottom_anchored(msgs, end - start))
}

/// What is under `pos` in the conversation: the message and, on a link or attachment chip,
/// which. None for the day separators, blank rows and anything outside the message area.
pub(crate) fn convo_hit(
    app: &App,
    lay: &Layout,
    pos: Position,
) -> Option<(String, Option<HitKind>)> {
    let ns = app.active();
    if ns.data.panel() || ns.open.is_none() || lay.messages.width == 0 {
        return None;
    }
    let (lines, spans) = message_layout(ns, &app.look(), lay.messages.width as usize);
    let (start, _, area) = convo_view(app, lay, lines.len(), ns.scroll);
    if !area.contains(pos) {
        return None;
    }
    let line = start + (pos.y - area.y) as usize;
    let x = (pos.x - area.x) as usize;
    let sp = spans
        .into_iter()
        .find(|s| (s.start..s.end).contains(&line))?;
    let kind = sp
        .hits
        .into_iter()
        .find(|h| h.line == line && (h.x0..h.x1).contains(&x))
        .map(|h| h.kind);
    Some((sp.id, kind))
}

/// The bottom `rows` rows of the message area: a short conversation sits next to the message
/// box, as in other chat apps, instead of under the title.
fn bottom_anchored(area: Rect, rows: usize) -> Rect {
    let rows = (rows as u16).min(area.height);
    Rect::new(area.x, area.y + area.height - rows, area.width, rows)
}

/// A thumbnail on screen: the cached file it comes from, the box it fills, and the part of that
/// box on screen. The terminal graphics overlay (Sixel, Kitty, iTerm2) draws these over the
/// half-block thumbnail; one cut by the top or bottom edge is drawn cut, never left blurry.
pub(crate) struct VisibleImage {
    pub path: PathBuf,
    /// The rows on screen.
    pub rect: Rect,
    /// The whole thumbnail's height in rows (`rect` may hold only part of it).
    pub rows: u16,
    /// Rows above the screen's top edge.
    pub skip: u16,
}

/// What the overlay draws, and the people whose avatars are fully on screen (newest first), whose
/// photos the TUI may ask for.
#[derive(Default)]
pub(crate) struct Visible {
    pub images: Vec<VisibleImage>,
    pub people: Vec<String>,
}

pub(crate) fn visible_images(app: &App, lay: &Layout) -> Visible {
    let ns = app.active();
    // Something drawn over the conversation (help, a list, a question) must stay on top.
    if ns.data.panel() || ns.open.is_none() || app.overlay_open() || app.popup().is_some() {
        return Visible::default();
    }
    // A terminal too small to draw the conversation, or one that hides it (narrow list).
    let drawn_height = lay.header.height + lay.body.height + lay.footer.height;
    if lay.header.width < MIN_W || drawn_height < MIN_H || lay.messages.width == 0 {
        return Visible::default();
    }
    let (lines, spans) = message_layout(ns, &app.look(), lay.messages.width as usize);
    let (start, end, area) = convo_view(app, lay, lines.len(), ns.scroll);
    let mut out = Visible::default();
    // A partly visible avatar keeps its initials.
    if app.photos() {
        for slot in spans.iter().rev().filter_map(|s| s.avatar.as_ref()) {
            if slot.line < start || slot.line + 2 > end {
                continue;
            }
            if !out.people.contains(&slot.person) {
                out.people.push(slot.person.clone());
            }
            if let Some(Some(path)) = ns.data.avatars.get(&slot.person) {
                out.images.push(VisibleImage {
                    path: path.clone(),
                    rect: Rect::new(
                        area.x,
                        area.y + (slot.line - start) as u16,
                        AVATAR_W as u16,
                        2,
                    )
                    .intersection(lay.messages),
                    rows: 2,
                    skip: 0,
                });
            }
        }
    }
    for slot in spans.iter().flat_map(|s| &s.images) {
        let (top, bottom) = (slot.line.max(start), (slot.line + slot.rows).min(end));
        // Off screen, or cut at both edges: ratatui-image 11 draws a Sixel cut at both edges
        // too tall, over the message box, so that one keeps its half-blocks.
        if top >= bottom || slot.cols == 0 || (top > slot.line && bottom < slot.line + slot.rows) {
            continue;
        }
        let Some(Fetch::Ready(path)) = ns.media.items.get(&slot.key).map(|i| i.fetch.clone())
        else {
            continue;
        };
        out.images.push(VisibleImage {
            path,
            rect: Rect::new(
                area.x + slot.indent as u16,
                area.y + (top - start) as u16,
                slot.cols as u16,
                (bottom - top) as u16,
            )
            .intersection(lay.messages),
            rows: slot.rows as u16,
            skip: (top - slot.line) as u16,
        });
    }
    out
}

/// The reply or edit line, and the file chip, above the text in the message box.
fn composer_extras(app: &App, ns: &NetState, width: usize) -> Vec<Line<'static>> {
    let t = app.theme();
    let mut out = Vec::new();
    if let Some(target) = ns.target() {
        let esc = app
            .keys()
            .hint(app.context(), &[Action::Back, Action::CancelReply])
            .unwrap_or_else(|| "Esc".to_string());
        let tail = format!("  {esc} cancel");
        let room = width.saturating_sub(sw(&tail));
        let head = match target {
            Target::Reply(q) => {
                let who = if q.sender.is_empty() {
                    "message"
                } else {
                    &q.sender
                };
                let what = if q.preview.is_empty() {
                    "[original message not available]"
                } else {
                    &q.preview
                };
                format!("Replying to {who}: {what}")
            }
            Target::Edit { original, .. } => format!(
                "Editing: {}",
                original.split_whitespace().collect::<Vec<_>>().join(" ")
            ),
        };
        out.push(Line::from(vec![
            Span::styled(truncate(&head, room), t.dim),
            Span::styled(tail, t.hint),
        ]));
    }
    if let Some(p) = ns.attachment() {
        let esc = app
            .keys()
            .hint(app.context(), &[Action::Back])
            .unwrap_or_else(|| "Esc".to_string());
        let tail = format!("  {esc} remove");
        let room = width.saturating_sub(sw(&tail));
        out.push(Line::from(vec![
            Span::styled(truncate(&p.chip(), room), bold()),
            Span::styled(tail, t.hint),
        ]));
    }
    out
}

/// The box of folder entries above the path prompt and the entries it shows, for `cands`
/// candidates. None when the screen is too small. Shared with the mouse.
pub(crate) fn attach_list(lay: &Layout, cands: usize) -> Option<(Rect, usize)> {
    if lay.composer.width < 12 {
        return None;
    }
    let room = (lay.convo.height as usize).saturating_sub(4);
    let n = cands.clamp(1, 10).min(room);
    if n == 0 {
        return None;
    }
    let h = n as u16 + 2;
    let list = Rect::new(
        lay.composer.x + 1,
        lay.composer.y.saturating_sub(1 + h),
        lay.composer.width - 2,
        h,
    );
    Some((list, n))
}

/// First entry shown: the window follows the highlighted one.
pub(crate) fn attach_top(sel: usize, shown: usize) -> usize {
    (sel + 1).saturating_sub(shown)
}

/// The path prompt: the message box becomes its input line, the matching folder entries list
/// above it like the `:shortcode` suggestions.
fn draw_attach(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let Some(a) = app.attach_prompt() else { return };
    let r = lay.composer;
    f.render_widget(Clear, r);
    f.render_widget(pane(app.theme(), Panel::Composer, "Attach file", true), r);
    let inner = r.inner(Margin::new(1, 1));
    if inner.height == 0 {
        return;
    }
    let w = inner.width as usize;
    let (shown, col) = a.input.view(w.saturating_sub(2));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("> ", bold()),
            Span::raw(shown),
        ])),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    f.set_cursor_position((inner.x + 2 + col as u16, inner.y));
    let Some((list, n)) = attach_list(lay, a.cands.len()) else {
        return;
    };
    let rows = overlay::anchored(f, t, list, lay.messages, "Files", false);
    if a.cands.is_empty() {
        return overlay::note(f, t, rows, "No match: Enter says FILE NOT FOUND");
    }
    // Keep the highlighted entry in the window.
    let top = attach_top(a.sel, n);
    for (k, c) in a.cands.iter().skip(top).take(n).enumerate() {
        let mark = if c.dir { "/" } else { "" };
        let text = truncate(
            &format!("{}{mark}", clean_line(&c.name)),
            rows.width as usize,
        );
        let style = if c.dir { bold() } else { Style::new() };
        overlay::row(
            f,
            t,
            Rect::new(rows.x, rows.y + k as u16, rows.width, 1),
            Line::from(Span::styled(text, style)),
            top + k == a.sel,
        );
    }
}

/// Inside the message box's border, less the inline emoji strip's row while it is open.
fn composer_inner(app: &App, lay: &Layout) -> Rect {
    let inner = lay.composer.inner(Margin::new(1, 1));
    let strip = picker_geom(app, lay).is_some_and(|g| g.inline);
    Rect {
        height: inner.height - u16::from(strip),
        ..inner
    }
}

/// The rows of the message box that hold the draft: inside the border, under the reply or edit
/// line and the file chip, above the inline emoji strip. Shared by drawing and the mouse.
pub(crate) fn composer_text_area(app: &App, lay: &Layout) -> Rect {
    let inner = composer_inner(app, lay);
    let extras = composer_extras(app, app.active(), inner.width as usize).len();
    let take = (extras as u16).min(inner.height.saturating_sub(1));
    Rect::new(inner.x, inner.y + take, inner.width, inner.height - take)
}

fn draw_composer(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let ns = app.active();
    let focused = ns.focus == Focus::Composer;
    let mut block = pane(app.theme(), Panel::Composer, "Message", focused);
    // Someone is typing in this chat: on the box's top edge, right-aligned (WhatsApp only).
    if let Some(text) = ns
        .open
        .as_ref()
        .and_then(|id| ns.data.typing.get(id))
        .and_then(|ty| ty.text())
    {
        let room = (lay.composer.width as usize).saturating_sub(14);
        block = block.title(
            Line::from(Span::styled(
                format!(" {} ", truncate(&text, room)),
                t.accent,
            ))
            .right_aligned(),
        );
    }
    f.render_widget(block, lay.composer);
    let inner = composer_inner(app, lay);
    if inner.height == 0 {
        return;
    }
    // The reply or edit line and the file chip take the first rows, while one row is left
    // for the text.
    let extras = composer_extras(app, ns, inner.width as usize);
    let take = extras.len().min(inner.height.saturating_sub(1) as usize);
    for (i, line) in extras.into_iter().take(take).enumerate() {
        f.render_widget(
            Paragraph::new(line),
            Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
        );
    }
    let inner = composer_text_area(app, lay);
    if ns.open.is_none() {
        f.render_widget(
            Paragraph::new(Span::styled("Open a chat to type", t.hint)),
            inner,
        );
        return;
    }
    let draft = ns.draft();
    if draft.is_empty() && !focused {
        // Focus is on the list or a message: letters are commands there, so the placeholder
        // names the key that comes here.
        let ctx = if ns.focus == Focus::Select {
            Context::Select
        } else {
            Context::List
        };
        let note = match app.keys().hint(ctx, &[Action::Compose]) {
            Some(key) => format!("{key} to type"),
            None => "Bind compose to type".to_string(),
        };
        f.render_widget(Paragraph::new(Span::styled(note, t.hint)), inner);
        return;
    }
    let empty = Composer::default();
    let comp = ns.composer().unwrap_or(&empty);
    let (rows, crow, ccol) = comp.layout(composer_text_width(lay.composer.width));
    // Show the rows around the cursor when the draft is taller than the box.
    let visible = inner.height as usize;
    let top = composer::top_row(crow, visible);
    let lines: Vec<Line<'static>> = rows
        .iter()
        .enumerate()
        .skip(top)
        .take(visible)
        .map(|(i, r)| {
            Line::from(vec![
                Span::styled(if i == 0 { "> " } else { "  " }, bold()),
                Span::raw(r.text.clone()),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    // Rows above the window: the draft starts higher than it shows, so say how many.
    if top > 0 && lay.composer.width > 8 {
        let cue = truncate(
            &format!(" ^ {top} more "),
            (lay.composer.width as usize).saturating_sub(4),
        );
        let r = Rect::new(
            lay.composer.x + 2,
            lay.composer.y + lay.composer.height.saturating_sub(1),
            sw(&cue) as u16,
            1,
        );
        f.render_widget(Paragraph::new(Span::styled(cue, t.hint)), r);
    }
    if focused && !app.overlay_open() {
        let x = (2 + ccol).min(inner.width.saturating_sub(1) as usize) as u16;
        f.set_cursor_position((inner.x + x, inner.y + (crow - top) as u16));
    }
}

/// Where the completion list is: its box, the item rows inside it, and the first item shown.
/// Shared by drawing and the mouse.
pub(crate) struct PopupGeom {
    pub outer: Rect,
    pub rows: Rect,
    pub start: usize,
    pub n: usize,
}

pub(crate) fn popup_geometry(app: &App, lay: &Layout) -> Option<PopupGeom> {
    let p = app.popup()?;
    if app.overlay_open() || lay.composer.width < 18 {
        return None;
    }
    // Inside the conversation pane, above its bottom border: its inner rows minus the list's own
    // two border rows.
    let room = (lay.convo.height as usize).saturating_sub(4);
    let n = p.items.len().min(room);
    if n == 0 {
        return None;
    }
    // The full width of the conversation pane, so no half of a wide character of the messages
    // underneath is left at the list's edges.
    let h = n as u16 + 2;
    let outer = Rect::new(
        lay.composer.x + 1,
        lay.composer.y - 1 - h,
        lay.composer.width - 2,
        h,
    );
    Some(PopupGeom {
        outer,
        rows: outer.inner(Margin::new(1, 1)),
        // A list longer than the box scrolls to keep the chosen row in view.
        start: (p.selected + 1).saturating_sub(n),
        n,
    })
}

/// The `:shortcode` list, drawn just above the message box and over the conversation.
fn draw_popup(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let (Some(p), Some(g)) = (app.popup(), popup_geometry(app, lay)) else {
        return;
    };
    let (inner, start, n) = (g.rows, g.start, g.n);
    overlay::anchored(f, t, g.outer, lay.messages, p.title, false);
    for (k, item) in p.items.iter().skip(start).take(n).enumerate() {
        let selected = start + k == p.selected;
        let detail = if selected { Style::new() } else { t.dim };
        let line = Line::from(vec![
            Span::raw(item.label.clone()),
            Span::raw("  "),
            Span::styled(
                truncate(
                    &item.detail,
                    (inner.width as usize).saturating_sub(sw(&item.label) + 2),
                ),
                detail,
            ),
        ]);
        let row = Rect::new(inner.x, inner.y + k as u16, inner.width, 1);
        overlay::row(f, t, row, line, selected);
    }
}

// ---- emoji picker ----

/// Columns one emoji cell takes: the emoji (2) and a gap. A fixed stride keeps the grid
/// aligned however the terminal draws one glyph.
pub(crate) const PICKER_CELL: usize = 3;
const PICKER_COLS: usize = 10;
const PICKER_MAX_ROWS: usize = 8;

/// Rows of the boxed picker besides the grid: two borders, the category row, the search row and
/// the status row.
const PICKER_FIXED_ROWS: u16 = 5;
/// Grid rows of the `box` picker at most: it is as wide as the message box, so 5 rows show as
/// many emoji as the middle's 8, and the conversation keeps more of its rows.
const PICKER_BOX_ROWS: u16 = 5;
/// Columns the inline strip's search takes at most, and at least.
const STRIP_SEARCH_MAX: u16 = 16;
const STRIP_SEARCH_MIN: u16 = 8;

/// Where the parts of the picker are. Shared by drawing, the keys (scroll maths) and the mouse,
/// so what is drawn is what is clicked.
pub(crate) struct PickerGeom {
    pub outer: Rect,
    pub cats: Rect,
    pub search: Rect,
    pub grid: Rect,
    pub status: Rect,
    pub cols: usize,
    pub rows: usize,
    /// The one-row strip in the message box: no border, no category row, no status row.
    pub inline: bool,
    /// What clearing around the box may reach: one more column each side, inside this.
    pub clip: Rect,
}

/// A bordered picker in `outer`: a category row, a search row, `rows` rows of `cols` cells and a
/// status row.
fn boxed_picker(outer: Rect, cols: usize, rows: usize, clip: Rect) -> PickerGeom {
    let inner = outer.inner(Margin::new(1, 1));
    PickerGeom {
        outer,
        cats: Rect::new(inner.x, inner.y, inner.width, 1),
        search: Rect::new(inner.x, inner.y + 1, inner.width, 1),
        grid: Rect::new(inner.x, inner.y + 2, inner.width, rows as u16),
        status: Rect::new(inner.x, inner.y + 2 + rows as u16, inner.width, 1),
        cols,
        rows,
        inline: false,
        clip,
    }
}

/// Width and grid size of a bordered picker given `width` x `height` of room: up to `max_cols`
/// cells across and `PICKER_MAX_ROWS` rows. None when not even 3 columns and 1 row fit.
fn boxed_size(width: u16, height: u16, max_cols: usize) -> Option<(u16, usize, usize)> {
    if (width as usize) < 2 + 3 * PICKER_CELL || height < PICKER_FIXED_ROWS + 1 {
        return None;
    }
    let w = (width as usize).min(max_cols.saturating_mul(PICKER_CELL).saturating_add(2)) as u16;
    let cols = (w as usize - 2) / PICKER_CELL;
    let rows = ((height - PICKER_FIXED_ROWS) as usize).min(PICKER_MAX_ROWS);
    Some((w, cols, rows))
}

/// `popup`: the picker centred in the body.
pub(crate) fn picker_geometry(body: Rect) -> Option<PickerGeom> {
    let (w, cols, rows) = boxed_size(body.width, body.height, PICKER_COLS)?;
    let h = rows as u16 + PICKER_FIXED_ROWS;
    let outer = Rect::new(
        body.x + (body.width - w) / 2,
        body.y + (body.height - h) / 2,
        w,
        h,
    );
    Some(boxed_picker(outer, cols, rows, body))
}

/// `box`: the picker in the dock the layout made between the conversation and the message box,
/// as wide as the message box, with as many cells across as fit. It covers neither, and the
/// newest messages stay in view above it.
fn box_picker_geometry(lay: &Layout) -> Option<PickerGeom> {
    let dock = lay.picker_dock;
    let (w, cols, rows) = boxed_size(dock.width, dock.height, usize::MAX)?;
    let outer = Rect::new(dock.x, dock.y, w, rows as u16 + PICKER_FIXED_ROWS);
    Some(boxed_picker(outer, cols, rows, dock))
}

/// `inline`: one row at the bottom of the message box, under the draft. The search on the left,
/// one column for `<`, the emoji, and the last column for `>`. The layout gives the box this
/// row while the strip is open. None when the box has no row to spare or fewer than 3 emoji fit.
fn inline_picker_geometry(lay: &Layout) -> Option<PickerGeom> {
    let inner = lay.composer.inner(Margin::new(1, 1));
    if inner.height < 2 {
        return None;
    }
    let strip = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let search_w = (strip.width / 3).clamp(STRIP_SEARCH_MIN, STRIP_SEARCH_MAX);
    let grid_w = strip.width.saturating_sub(search_w + 2);
    let cols = grid_w as usize / PICKER_CELL;
    if cols < 3 {
        return None;
    }
    Some(PickerGeom {
        outer: strip,
        cats: Rect::default(),
        search: Rect::new(strip.x, strip.y, search_w, 1),
        grid: Rect::new(strip.x + search_w + 1, strip.y, grid_w, 1),
        status: Rect::default(),
        cols,
        rows: 1,
        inline: true,
        clip: strip,
    })
}

/// The open picker's geometry: its place (`App::picker_place`), or the middle when that place
/// does not fit. None when no picker is open or not even the middle fits.
pub(crate) fn picker_geom(app: &App, lay: &Layout) -> Option<PickerGeom> {
    let placed = match app.picker_place()? {
        PickerPlace::Popup => None,
        PickerPlace::Box => box_picker_geometry(lay),
        PickerPlace::Inline => inline_picker_geometry(lay),
    };
    placed.or_else(|| picker_geometry(lay.body))
}

/// The category row: every name when they fit, else the current one between arrows.
fn category_spans(cat: usize, searching: bool, width: usize, t: &Theme) -> Vec<Span<'static>> {
    if searching {
        return vec![Span::styled("Search results", t.hint)];
    }
    let all: usize = CATEGORIES.iter().map(|c| sw(c) + 1).sum::<usize>() - 1;
    if all <= width {
        let mut spans = Vec::new();
        for (i, name) in CATEGORIES.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
            }
            let style = if i == cat { t.selected } else { Style::new() };
            spans.push(Span::styled(*name, style));
        }
        return spans;
    }
    vec![Span::styled(
        truncate(
            &format!("< {} {}/{} >", CATEGORIES[cat], cat + 1, CATEGORIES.len()),
            width,
        ),
        bold(),
    )]
}

fn draw_picker(f: &mut Frame, app: &App, lay: &Layout) {
    let t = app.theme();
    let Some(p) = app.picker() else { return };
    let Some(g) = picker_geom(app, lay) else {
        return overlay::too_small(f, t, lay.body, "the emoji picker");
    };
    let items = p.items(app.recents());
    if g.inline {
        // Part of the message box, not a popup over it: only its own row is cleared.
        f.render_widget(Clear, g.outer);
        return draw_picker_strip(f, app, p, &g, &items);
    }
    let title = match p.purpose {
        PickerFor::Compose => "Emoji",
        PickerFor::React { .. } => "React",
    };
    overlay::anchored(f, t, g.outer, g.clip, title, true);
    f.render_widget(
        Paragraph::new(Line::from(category_spans(
            p.cat,
            !p.query.text().trim().is_empty(),
            g.cats.width as usize,
            t,
        ))),
        g.cats,
    );
    overlay::query(f, t, g.search, "/", &p.query, "type to search");
    if items.is_empty() {
        overlay::note(f, t, g.grid, empty_grid_note(p));
    }
    draw_picker_cells(f, p, &g, &items, t);
    let status = items.get(p.sel).map_or_else(
        || "Esc close".to_string(),
        |e| match e.shortcode() {
            Some(sc) => format!("{} :{}:", e.name(), sc),
            None => e.name().to_string(),
        },
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            truncate(&status, g.status.width as usize),
            t.hint,
        )),
        g.status,
    );
}

/// What an empty grid says.
fn empty_grid_note(p: &Picker) -> &'static str {
    if p.query.text().trim().is_empty() {
        "No recent emoji yet"
    } else {
        "No emoji match"
    }
}

/// The visible cells of the grid, the selected one highlighted.
fn draw_picker_cells(
    f: &mut Frame,
    p: &Picker,
    g: &PickerGeom,
    items: &[&'static emojis::Emoji],
    t: &Theme,
) {
    let buf = f.buffer_mut();
    for (cell, e) in items
        .iter()
        .enumerate()
        .skip(p.top * g.cols)
        .take(g.rows * g.cols)
    {
        let (row, col) = (cell / g.cols - p.top, cell % g.cols);
        let x = g.grid.x + (col * PICKER_CELL) as u16;
        let y = g.grid.y + row as u16;
        let style = if cell == p.sel {
            t.selected
        } else {
            Style::new()
        };
        // Highlight the two columns an emoji takes, then draw it: one write per cell, so a
        // glyph a terminal draws narrower cannot shift the rest of the row.
        buf.set_style(Rect::new(x, y, 2, 1), style);
        buf.set_stringn(x, y, e.as_str(), 2, style);
    }
}

/// The inline strip: `/` and the search (the category's name while it is empty, as there is no
/// category row), then one row of emoji, with `<` / `>` when more lie either side. The search is
/// dim so it never reads as part of the draft above it. No border, no status row: the footer
/// has the keys.
fn draw_picker_strip(
    f: &mut Frame,
    app: &App,
    p: &Picker,
    g: &PickerGeom,
    items: &[&'static emojis::Emoji],
) {
    let t = app.theme();
    let (shown, col) = p.query.view(g.search.width.saturating_sub(1) as usize);
    let text = if p.query.is_empty() {
        truncate(CATEGORIES[p.cat], g.search.width.saturating_sub(1) as usize)
    } else {
        shown
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("/", t.hint),
            Span::styled(text, t.hint),
        ])),
        g.search,
    );
    let total_rows = items.len().div_ceil(g.cols.max(1));
    if p.top > 0 {
        f.buffer_mut()
            .set_string(g.grid.x - 1, g.grid.y, "<", t.hint);
    }
    if p.top + 1 < total_rows {
        let last = g.outer.x + g.outer.width - 1;
        f.buffer_mut().set_string(last, g.grid.y, ">", t.hint);
    }
    if items.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                truncate(empty_grid_note(p), g.grid.width as usize),
                t.hint,
            )),
            g.grid,
        );
    }
    draw_picker_cells(f, p, g, items, t);
    f.set_cursor_position((g.search.x + 1 + col as u16, g.search.y));
}

// ---- sign-in panel and QR ----

/// QR modules (true = dark) including the quiet zone, and the side length.
pub(crate) fn qr_modules(code: &str) -> Option<(Vec<bool>, usize)> {
    let qr = QrCode::with_error_correction_level(code.as_bytes(), EcLevel::L).ok()?;
    let n = qr.width();
    let side = n + 2 * QUIET;
    let mut grid = vec![false; side * side];
    for (i, c) in qr.to_colors().into_iter().enumerate() {
        grid[(i / n + QUIET) * side + i % n + QUIET] = c == QrColor::Dark;
    }
    Some((grid, side))
}

/// Two module rows per text row with half blocks. Fixed black on white so any theme scans.
fn qr_lines(grid: &[bool], side: usize) -> Vec<Line<'static>> {
    let style = Style::new().fg(Color::Black).bg(Color::White);
    (0..side)
        .step_by(2)
        .map(|r| {
            let row: String = (0..side)
                .map(|c| {
                    let top = grid[r * side + c];
                    let bottom = r + 1 < side && grid[(r + 1) * side + c];
                    match (top, bottom) {
                        (true, true) => '\u{2588}',
                        (true, false) => '\u{2580}',
                        (false, true) => '\u{2584}',
                        (false, false) => ' ',
                    }
                })
                .collect();
            Line::from(Span::styled(row, style))
        })
        .collect()
}

fn draw_qr(f: &mut Frame, net: Network, code: &str, area: Rect) {
    let heading = Line::from(Span::styled(
        format!("{}: SCAN QR", net.label().to_uppercase()),
        bold(),
    ));
    let help: Vec<Line<'static>> = wrap(QR_HELP, area.width as usize)
        .into_iter()
        .map(Line::from)
        .collect();
    let mut lines = vec![heading];
    match qr_modules(code) {
        None => lines.push(Line::from(
            "The QR code could not be drawn. Restart chatcli to get a new one.",
        )),
        Some((grid, side)) => {
            let qr = qr_lines(&grid, side);
            // Body rows needed: heading + QR rows + help lines; the terminal adds header and footer.
            let need_h = 1 + qr.len() + help.len();
            if (area.width as usize) < side || (area.height as usize) < need_h {
                // The help text wraps to the width the user will have after enlarging.
                let want_w = side.max(MIN_W as usize);
                let want_body = 1 + qr.len() + wrap(QR_HELP, want_w).len();
                lines.push(Line::from(format!(
                    "Make the window larger to show the QR code (needs {want_w} x {})",
                    height_for_body(want_body)
                )));
            } else {
                lines.extend(qr);
                lines.extend(help);
            }
        }
    }
    let top = (area.height as usize).saturating_sub(lines.len()) / 2;
    let r = Rect::new(
        area.x,
        area.y + top as u16,
        area.width,
        area.height - top as u16,
    );
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: false }),
        r,
    );
}

fn draw_panel(f: &mut Frame, app: &App, area: Rect) {
    let (ns, t) = (app.active(), app.theme());
    let net = ns.data.network;
    let name = net.label();
    if let Status::Qr { code } = &ns.data.status {
        return draw_qr(f, net, code, area);
    }
    let (heading, action) = match (&ns.data.status, net) {
        (Status::LoggingIn, Network::Teams) => (
            "SIGNING IN".to_string(),
            if app.demo() {
                "Signing in (demo: no browser)"
            } else {
                "Finish signing in in the browser window that opened."
            },
        ),
        (Status::LoggingIn, Network::WhatsApp) => (
            "LINKING".to_string(),
            "Waiting for the QR code from WhatsApp...",
        ),
        (_, Network::Teams) => (
            format!("{} SIGN-IN NEEDED", name.to_uppercase()),
            if app.demo() {
                "Enter to sign in (demo: no browser)"
            } else {
                "Enter to sign in (opens browser)"
            },
        ),
        (_, Network::WhatsApp) => (
            format!("{} SIGN-IN NEEDED", name.to_uppercase()),
            "Enter to link",
        ),
    };
    let w = area.width.min(64);
    let inner_w = (w as usize).saturating_sub(4).max(1);
    let mut lines = vec![Line::from(Span::styled(heading, bold()))];
    if let Status::NeedsLogin { reason: Some(r) } = &ns.data.status {
        lines.extend(
            wrap(r, inner_w)
                .into_iter()
                .take(3)
                .map(|l| Line::from(Span::styled(l, t.error))),
        );
    }
    lines.push(Line::from(""));
    lines.extend(wrap(action, inner_w).into_iter().map(Line::from));
    lines.push(Line::from(Span::styled("Tab switches network", t.hint)));
    lines.push(Line::from(Span::styled(
        crate::commands::COMMANDS_HINT,
        t.hint,
    )));
    let h = (lines.len() as u16 + 2).min(area.height);
    let r = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    let inner = overlay::anchored(f, t, r, area, name, true);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
}

// ---- entry point ----

/// Smaller than this, `draw` shows only a notice: nothing else may be clicked.
pub(crate) fn too_small(area: Rect) -> bool {
    area.width < MIN_W || area.height < MIN_H
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    if too_small(area) {
        f.render_widget(
            Paragraph::new(format!(
                "Terminal too small: needs at least {MIN_W} x {MIN_H}"
            ))
            .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    draw_tour_bar(f, app, area);
    let lay = app.layout_in(area);
    draw_header(f, app, lay.header);
    if app.settings_page().is_some() {
        crate::settings_ui::draw(f, app, lay.body);
    } else if app.active().data.panel() {
        draw_panel(f, app, lay.body);
    } else {
        draw_sidebar(f, app, &lay);
        draw_convo(f, app, &lay);
        draw_composer(f, app, &lay);
        draw_popup(f, app, &lay);
        draw_attach(f, app, &lay);
        draw_picker(f, app, &lay);
    }
    draw_search(f, app, lay.body);
    draw_palette(f, app, lay.body);
    draw_footer(f, app, lay.footer, area.height);
    draw_help(f, app, area, lay.body);
}

// ---- tour caption ----

/// Row 0 while the tour plays: `TOUR 3/26 - caption`, and the keys right-aligned when they fit.
/// Bold accent text only: no fill, no edge bar.
fn draw_tour_bar(f: &mut Frame, app: &App, area: Rect) {
    let Some(bar) = app.tour_bar() else { return };
    let t = app.theme();
    let row = Rect::new(area.x, area.y, area.width, 1);
    let width = usize::from(area.width);
    let hint_w = bar.hint.chars().count() + 2;
    let text_w = bar.text.chars().count();
    let text = crate::text::truncate(&bar.text, width);
    f.render_widget(
        Paragraph::new(Span::styled(text, t.accent.add_modifier(Modifier::BOLD))),
        row,
    );
    if width >= text_w + hint_w + 2 {
        f.render_widget(
            Paragraph::new(Span::styled(bar.hint, t.hint)).alignment(Alignment::Right),
            row,
        );
    }
}

// ---- command bar ----

const PALETTE_MAX_W: u16 = 80;
const PALETTE_MIN_W: u16 = 30;
/// Rows the box needs besides the list: border (2) and the query row.
const PALETTE_FIXED_ROWS: u16 = 3;
/// Width of the `/name` column.
const PALETTE_NAME_W: usize = 16;

/// Where the parts of the command bar are: shared by drawing and the key handling (scroll maths).
pub(crate) struct PaletteGeom {
    pub outer: Rect,
    pub query: Rect,
    pub list: Rect,
    pub rows: usize,
}

/// The box fills the body, at most `PALETTE_MAX_W` wide and centred. None when it cannot show
/// even one row.
pub(crate) fn palette_geometry(body: Rect) -> Option<PaletteGeom> {
    if body.width < PALETTE_MIN_W || body.height < PALETTE_FIXED_ROWS + 1 {
        return None;
    }
    let w = body.width.min(PALETTE_MAX_W);
    let outer = Rect::new(body.x + (body.width - w) / 2, body.y, w, body.height);
    let inner = outer.inner(Margin::new(1, 1));
    let rows = inner.height.saturating_sub(1);
    Some(PaletteGeom {
        outer,
        query: Rect::new(inner.x, inner.y, inner.width, 1),
        list: Rect::new(inner.x, inner.y + 1, inner.width, rows),
        rows: rows as usize,
    })
}

fn draw_palette(f: &mut Frame, app: &App, body: Rect) {
    let Some(p) = app.palette() else { return };
    let t = app.theme();
    let Some(g) = palette_geometry(body) else {
        return overlay::too_small(f, t, body, "commands");
    };
    overlay::page(f, t, body, g.outer, "Commands");
    let prompt = prompt_for(app, Action::CommandBar, ":");
    overlay::query(
        f,
        t,
        g.query,
        &prompt,
        &p.query,
        "type a command or chat name",
    );
    let items = app.palette_items();
    if items.is_empty() {
        return overlay::note(f, t, g.list, "No command or chat matches");
    }
    let w = g.list.width as usize;
    let ns = app.active();
    for (k, row) in crate::palette::rows(&items)
        .into_iter()
        .skip(p.top)
        .take(g.rows)
        .enumerate()
    {
        let area = Rect::new(g.list.x, g.list.y + k as u16, g.list.width, 1);
        let i = match row {
            crate::palette::PalRow::Heading(h) => {
                f.render_widget(Paragraph::new(Span::styled(h, bold())), area);
                continue;
            }
            crate::palette::PalRow::Item(i) => i,
        };
        let line = match &items[i] {
            crate::palette::PalItem::Cmd(id) => {
                let cmd = crate::commands::COMMANDS.iter().find(|c| c.id == *id);
                let (name, doc) = cmd.map_or(("", ""), |c| (c.name, c.doc));
                let reason = app.cmd_unavailable(*id);
                let off = reason.is_some();
                let name_style = if off { t.dim } else { bold() };
                let doc_style = if off { t.dim } else { t.hint };
                // A dimmed command says why, instead of its doc.
                let doc = reason.unwrap_or_else(|| doc.to_string());
                vec![
                    Span::styled(fit(&format!(":{name}"), PALETTE_NAME_W), name_style),
                    Span::raw(" "),
                    Span::styled(doc, doc_style),
                ]
            }
            crate::palette::PalItem::Chat(id) => {
                let title = ns
                    .data
                    .chats
                    .iter()
                    .find(|c| &c.id == id)
                    .map_or("", |c| c.title.as_str());
                vec![Span::raw(clean_line(title))]
            }
        };
        overlay::row(f, t, area, clip_spans(line, w), i == p.sel);
    }
}

// ---- search ----

const SEARCH_MAX_W: u16 = 100;
const SEARCH_MIN_W: u16 = 30;
/// Rows the box needs besides the hits: border (2), the query row and the status row.
const SEARCH_FIXED_ROWS: u16 = 4;

/// Where the parts of the search box are: shared by drawing and the key handling (scroll maths).
pub(crate) struct SearchGeom {
    pub outer: Rect,
    pub query: Rect,
    pub list: Rect,
    pub status: Rect,
    pub rows: usize,
}

/// The box fills the body, at most `SEARCH_MAX_W` wide and centred. None when it cannot show
/// even one hit.
pub(crate) fn search_geometry(body: Rect) -> Option<SearchGeom> {
    if body.width < SEARCH_MIN_W || body.height < SEARCH_FIXED_ROWS + 1 {
        return None;
    }
    let w = body.width.min(SEARCH_MAX_W);
    let outer = Rect::new(body.x + (body.width - w) / 2, body.y, w, body.height);
    let inner = outer.inner(Margin::new(1, 1));
    let rows = inner.height.saturating_sub(2);
    Some(SearchGeom {
        outer,
        query: Rect::new(inner.x, inner.y, inner.width, 1),
        list: Rect::new(inner.x, inner.y + 1, inner.width, rows),
        status: Rect::new(inner.x, inner.y + 1 + rows, inner.width, 1),
        rows: rows as usize,
    })
}

/// A snippet part's text as one safe line: control characters become spaces.
fn snippet_text(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn draw_search(f: &mut Frame, app: &App, body: Rect) {
    let Some(s) = app.search() else { return };
    let t = app.theme();
    let Some(g) = search_geometry(body) else {
        return overlay::too_small(f, t, body, "search");
    };
    // One chat (`search_chat`): its name is the title, and each row names the sender instead of
    // the network and the chat.
    let (title, placeholder) = match &s.scope {
        Some(c) => (
            format!("Search {}", clean_line(&c.title)),
            "type to search this chat",
        ),
        None => ("Search".to_string(), "type to search every chat"),
    };
    overlay::page(f, t, body, g.outer, &title);
    overlay::query(f, t, g.query, "/", &s.query, placeholder);
    let look = app.look();
    let w = g.list.width as usize;
    // Narrow: the network is one letter and the time goes, so the matched text keeps the room.
    let compact = w < 60;
    let title_w = (w / 4).clamp(if compact { 6 } else { 8 }, 22);
    for (k, hit) in s.hits.iter().skip(s.top).take(g.rows).enumerate() {
        let selected = s.top + k == s.sel;
        let mut spans = Vec::new();
        if s.scope.is_none() {
            let net_style = match hit.network {
                Network::Teams => t.network_teams,
                Network::WhatsApp => t.network_whatsapp,
            };
            let net_label = if compact {
                hit.network.label().chars().take(1).collect()
            } else {
                fit(hit.network.label(), 8)
            };
            spans.extend([Span::styled(net_label, net_style), Span::raw(" ")]);
        }
        let who = if s.scope.is_some() {
            &hit.sender
        } else {
            &hit.chat_title
        };
        spans.extend([
            Span::styled(fit(&clean_line(who), title_w), bold()),
            Span::raw(" "),
        ]);
        if !compact {
            spans.push(Span::styled(
                fit(
                    &look.clock.list_time_f(hit.ts, look.fmt),
                    look.fmt.time_width().max(8),
                ),
                t.dim,
            ));
            spans.push(Span::raw(" "));
        }
        // The match in bold: the words that hit, in the snippet's own context. On the selected
        // row the whole line is reverse video and bold, so the match is underlined as well.
        let hit_style = if selected {
            t.text.patch(bold()).add_modifier(Modifier::UNDERLINED)
        } else {
            t.text.patch(bold())
        };
        spans.extend(hit.snippet.iter().map(|p| {
            Span::styled(
                snippet_text(&p.text),
                if p.hit { hit_style } else { t.text },
            )
        }));
        let row = Rect::new(g.list.x, g.list.y + k as u16, g.list.width, 1);
        overlay::row(f, t, row, clip_spans(spans, w), selected);
    }
    let typed = !s.query.text().trim().is_empty();
    if typed && !s.pending && s.error.is_none() && s.hits.is_empty() {
        overlay::note(f, t, g.list, "No messages match");
    }
    let (status, style) = match (&s.error, !typed, s.hits.len()) {
        // The hits shown are the last text's until the worker answers.
        _ if s.pending => ("Searching...".to_string(), t.hint),
        (Some(e), _, _) => (e.clone(), t.error),
        (None, true, _) => ("Type to search".to_string(), t.hint),
        (None, false, 0) => ("0 hits".to_string(), t.hint),
        // The text as typed found nothing; its typos corrected did. Say what was searched.
        (None, false, n) if !s.fixes.is_empty() => (
            format!(
                "No exact match: {} of {n}{} for \"{}\"",
                s.sel + 1,
                if n as u32 >= crate::search::LIMIT {
                    "+"
                } else {
                    ""
                },
                clean_line(&s.shown)
            ),
            t.hint,
        ),
        (None, false, n) if n as u32 >= crate::search::LIMIT => (
            format!("{} of {n}+ hits: add words to narrow it", s.sel + 1),
            t.hint,
        ),
        (None, false, n) => (format!("{} of {n} hits", s.sel + 1), t.hint),
    };
    f.render_widget(
        Paragraph::new(Span::styled(
            truncate(&status, g.status.width as usize),
            style,
        )),
        g.status,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mute_question_lists_its_lengths() {
        let p = Prompt::MuteFor {
            network: chatcli_core::model::Network::WhatsApp,
            chat_id: "a".into(),
            lengths: chatcli_core::model::MuteLength::ALL.to_vec(),
        };
        let line = link_line(&p, &Keymap::default(), Context::List);
        assert!(
            line.starts_with("Mute for? 1 8 hours  2 1 week  3 Always"),
            "{line}"
        );
    }

    #[test]
    fn a_sticker_chip_is_just_the_word() {
        use chatcli_core::model::{Attachment, FetchRef, MediaKind};
        let mut a = Attachment {
            kind: MediaKind::Sticker,
            name: None,
            mime: Some("image/webp".into()),
            size: Some(8_000),
            fetch_ref: FetchRef::default(),
            open_url: None,
        };
        assert_eq!(chip_label(&a), "[sticker]");
        a.kind = MediaKind::Image;
        assert_eq!(chip_label(&a), "[image 8 KB]");
    }

    #[test]
    fn initials_and_avatars() {
        assert_eq!(initials("Alex Example"), "AE");
        assert_eq!(initials("Sam"), "S");
        assert_eq!(initials("Jordan de la Placeholder"), "JP");
        assert_eq!(initials("007 Agent"), "#");
        assert_eq!(initials("田中太郎"), "田");
        assert_eq!(initials("  "), "");
        let (top, bottom) = avatar_cells("Alex Example", Style::new().fg(Color::Green));
        assert_eq!(
            (top.content.as_ref(), bottom.content.as_ref()),
            (" AE ", "    ")
        );
        assert_eq!(top.style.bg, Some(Color::Green));
        let (top, _) = avatar_cells("田中太郎", Style::new());
        assert_eq!(top.content.as_ref(), " 田 ");
        assert!(
            top.style.add_modifier.contains(Modifier::REVERSED),
            "no colour: reverse video"
        );
    }

    #[test]
    fn a_person_keeps_one_colour() {
        let t = Theme::default();
        assert_eq!(t.person("u1"), t.person("u1"));
        let picked: std::collections::HashSet<_> =
            (0..40).map(|i| t.person(&format!("user-{i}")).fg).collect();
        assert!(
            picked.len() >= 6,
            "names spread over the colours: {picked:?}"
        );
        assert!(!picked.contains(&Some(Color::Red)), "red is for errors");
        assert_eq!(t.clone().without_colour().person("u1"), bold());
    }

    #[test]
    fn the_network_goes_after_the_uppercase_key_word() {
        assert_eq!(
            tag_network("BLOCKED: executable", "Teams"),
            "BLOCKED (Teams): executable"
        );
        assert_eq!(
            tag_network("PREVIEW FAILED: not a picture", "WhatsApp"),
            "PREVIEW FAILED (WhatsApp): not a picture"
        );
        // No key word: the network leads, as before.
        assert_eq!(tag_network("Opened.", "Teams"), "Teams: Opened.");
        assert_eq!(
            tag_network("Could not send: try again", "Teams"),
            "Teams: Could not send: try again"
        );
    }

    #[test]
    fn a_question_is_bold_and_the_danger_word_is_red() {
        let t = Theme::default();
        let spans = prompt_spans("Upload EXECUTABLE setup.exe to your OneDrive? y/n", &t);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "Upload EXECUTABLE setup.exe to your OneDrive? y/n");
        for s in &spans {
            assert!(
                s.style.add_modifier.contains(Modifier::BOLD),
                "{:?} is bold",
                s.content
            );
            assert!(!s.style.add_modifier.contains(Modifier::DIM));
        }
        let danger = spans.iter().find(|s| s.content.trim() == "EXECUTABLE");
        assert_eq!(danger.map(|s| s.style.fg), Some(t.error.fg));
        let delete = prompt_spans("Delete for everyone? y/n", &t);
        assert_eq!(delete[0].style.fg, t.error.fg);
    }

    #[test]
    fn short_status_words_read_as_states_and_differ() {
        let t = Theme::default();
        let words: Vec<&str> = [
            Status::Connecting,
            Status::NeedsLogin { reason: None },
            Status::LoggingIn,
        ]
        .iter()
        .map(|s| chip(s, true, &t).0)
        .collect();
        assert_eq!(words, ["CONN…", "NO LOGIN", "SIGNING"]);
        // Never a bare command word.
        assert!(words.iter().all(|w| *w != "SIGN-IN" && *w != "CONNECT"));
    }
}
