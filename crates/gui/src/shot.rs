//! `CHATCLI_GUI_SHOT=<prefix>` with `--demo`: signs the demo's Teams in, opens its first chat,
//! and writes the window itself as `<prefix>-<scene>-dark.png` and `<prefix>-<scene>-light.png`
//! for each scene (the chat, the pane with no chat open, the same chats in the bubble layout, a message selected a few up,
//! its pictures and files, files waiting in the message box, a file dragged over the window, the
//! Teams settings, Appearance, Appearance with a custom accent, message colours and a patterned
//! chat background (`colours`, and `bubbles-colours` in the open chat), the emoji picker, the stickers a WhatsApp chat holds (in both layouts), the `:` list with stickers and the picker's Stickers tab, the switcher, the chat list on its Unread chip, the question before mark all read, the side panel of a group on each tab (members, media, docs, links), the
//! `@` and `:` lists, the Ctrl+F search, the Teams page's Live updates in each state with the
//! secrets panel showing fake values, the thin network column, the chat list as avatars and
//! hidden, the open chat at 200% and at 80% zoom, the bubble layout at 200%, the Compact and
//! Grouped presets in both layouts, and last a long word beside the members panel at the
//! smallest window (`long-word`, both layouts)), then quits.
//! Scenes named `bubbles...` use the bubble layout, the rest the list layout; the columns are at their defaults except in the scenes that name them. For looking at the window without a screen grab.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chatcli_core::doctor::{Check, Level};
use chatcli_core::model::{MediaKind, MessageState, Network};
use chatcli_core::settings::GuiDensity;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{GuiApp, MsgAction, Out};
use crate::driver::Shell;
use crate::pics::{MediaKey, View};
use crate::prefs::Page;
use crate::ui::{MainWindow, Theme};

/// The demo chat with links, a reply, reactions and a file.
const CHAT: &str = "demo-teams-0";
/// The demo's group chat.
const GROUP: &str = "demo-teams-1";
/// The demo's first WhatsApp chat: the one the recording scenes use.
const WA_CHAT: &str = "demo-whatsapp-0";
/// Time for a freshly opened chat to be laid out before it is photographed.
const SETTLE: Duration = Duration::from_millis(1_200);
/// Time for a scene to draw, and for the colours to change.
const DRAW: Duration = Duration::from_millis(700);
const GIVE_UP: Duration = Duration::from_secs(240);
/// The search scene types this into the open box, once the panel is up.
const FIND_QUERY: &str = "page two";
/// The path scene types this into the open path box.
const PATH_TEXT: &str = "/home/me/Documents/report.pdf";
const TYPE_AFTER: Duration = Duration::from_millis(300);

const SCENES: [&str; 59] = [
    "chat",
    "empty",
    "networks-thin",
    "list-avatars",
    "list-hidden",
    "bubbles",
    "bubbles-group",
    "select",
    "bubbles-select",
    "bubbles-files",
    "audio",
    "bubbles-audio",
    "audio-strip",
    "bubbles-sent",
    "bubbles-narrow",
    "recording",
    "bubbles-recording",
    "reply",
    "files",
    "cards",
    "drop",
    "teams",
    "appearance",
    "colours",
    "bubbles-colours",
    "picker",
    "switcher",
    "list-unread",
    "mark-all",
    "panel-members",
    "panel-media",
    "bubbles-panel-media",
    "panel-docs",
    "panel-links",
    "mention",
    "emoji",
    "stickers",
    "bubbles-stickers",
    "sticker-list",
    "sticker-picker",
    "find",
    "path",
    "find-chat",
    "relay-none",
    "relay-saved",
    "relay-secrets",
    "relay-ready",
    "relay-refused",
    "relay-live",
    "relay-failed",
    "zoom-80",
    "zoom-200",
    "bubbles-zoom-200",
    "preset-compact",
    "bubbles-preset-compact",
    "preset-grouped",
    "bubbles-preset-grouped",
    "long-word",
    "bubbles-long-word",
];

/// The relay scenes show a page much taller than the window: they are drawn in a tall window.
const TALL: (f32, f32) = (1280.0, 1980.0);
const NORMAL: (f32, f32) = (1280.0, 800.0);
/// The smallest window the app allows.
const NARROW: (f32, f32) = (760.0, 480.0);
/// The smallest window at 200% zoom: the scenes at that zoom are drawn at it.
const ZOOMED: (f32, f32) = (1520.0, 960.0);

/// The relay URL the scenes save (nothing is made there).
const RELAY_URL: &str = "https://chatcli-relay.example.workers.dev";

/// The scenes that wait for a download first (the demo answers after 0.7 s).
const SLOW: [&str; 13] = [
    "stickers",
    "bubbles-stickers",
    "sticker-list",
    "sticker-picker",
    "recording",
    "bubbles-recording",
    "audio",
    "bubbles-audio",
    "audio-strip",
    "files",
    "bubbles-files",
    "panel-media",
    "bubbles-panel-media",
];
const SLOW_DRAW: Duration = Duration::from_millis(2_200);
/// When the audio scenes move the note: the demo has answered the download by then.
const AUDIO_AFTER: Duration = Duration::from_millis(1_400);

#[derive(Clone, Copy, PartialEq)]
enum Step {
    SignIn,
    WaitChats,
    WaitMessages,
    /// Set the scene up (index in `SCENES`).
    Setup,
    Dark,
    Light,
}

fn save(window: &MainWindow, path: PathBuf) {
    let saved = window
        .window()
        .take_snapshot()
        .map_err(|e| e.to_string())
        .and_then(|buf| {
            image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec())
                .ok_or_else(|| "the snapshot has the wrong size".to_string())?
                .save(&path)
                .map_err(|e| e.to_string())
        });
    match saved {
        Ok(()) => eprintln!("saved {}", path.display()),
        Err(e) => eprintln!("could not save {}: {e}", path.display()),
    }
}

fn check(level: Level, name: &str, detail: &str) -> Check {
    Check {
        name: name.to_string(),
        level,
        detail: detail.to_string(),
        fix: None,
    }
}

/// Closes whatever a scene opened.
fn clear(app: &mut GuiApp) {
    app.hover_end();
    while !app.cards_view().is_empty() {
        app.remove_card(0);
    }
    app.picker_close();
    app.switcher_close();
    app.menu_close();
    let _ = app.prompt_no();
    app.set_list_filter(crate::view::ListFilter::All);
    app.find_close();
    app.panel_close();
    app.set_settings_open(false);
    // Colours and zoom a scene chose are put back, so the next scene starts plain.
    app.set_pref("gui.reset_colours", "press");
    app.set_pref("gui.zoom", "100");
    // The arrangement a preset scene chose goes back to today's window, folds included.
    let g = &app.settings().gui;
    if g.top_bar || g.chat_sections || g.side_panel_kept || g.density != GuiDensity::Comfortable {
        app.set_pref("gui.preset", "Classic");
    }
    for key in app.settings().gui.folded_sections.clone() {
        app.section_toggled(&key);
    }
    app.keys_left();
    // An empty box, with no list over it.
    app.fill_draft(Network::Teams, "");
    app.fill_draft(Network::WhatsApp, "");
    app.audio_stop();
    app.audio_set_speed(Network::Teams, 10);
    // A note being recorded stops, and the scenes go back to the Teams tab.
    let _ = app.record_cancel();
    app.set_active(Network::Teams);
}

/// The message of the demo chat that has a file called `name`.
fn message_with(app: &GuiApp, name: &str) -> Option<String> {
    app.ns(Network::Teams)
        .data
        .messages
        .get(CHAT)?
        .iter()
        .find(|m| {
            m.attachments
                .iter()
                .any(|a| a.name.as_deref() == Some(name))
        })
        .map(|m| m.id.clone())
}

/// The demo chat's voice note (`voice`) or its MP3.
fn audio_message(app: &GuiApp, voice: bool) -> Option<String> {
    app.ns(Network::Teams)
        .data
        .messages
        .get(CHAT)?
        .iter()
        .find(|m| {
            m.attachments.iter().any(|a| {
                a.kind == MediaKind::Audio
                    && (a.mime.as_deref().is_some_and(|m| m.contains("opus")) == voice)
            })
        })
        .map(|m| m.id.clone())
}

/// Three files for the message box: a good one, one over the network's limit and a folder.
fn make_files(dir: &Path) -> Vec<PathBuf> {
    let _ = std::fs::create_dir_all(dir.join("Site photos"));
    let report = dir.join("Quarterly report.pdf");
    let video = dir.join("Factory walkthrough.mov");
    let made = std::fs::write(&report, vec![b'x'; 184 * 1024])
        .and_then(|()| std::fs::File::create(&video).and_then(|f| f.set_len(150 * 1024 * 1024)));
    if let Err(e) = made {
        eprintln!("could not make the sample files: {e}");
    }
    vec![report, video, dir.join("Site photos")]
}

/// Opens scene `name` in the app.
fn setup(app: &mut GuiApp, name: &str, files: &Path) -> Out {
    clear(app);
    let mut out = Out::new();
    match name {
        "files" | "bubbles-files" => {
            out.extend(app.open_chat(Network::Teams, CHAT));
            // The picture loads, the expired one fails, the text file is downloaded and opened,
            // the OneDrive file offers the browser, and the executable stays refused.
            for file in ["sunset.png", "old-photo.jpg", "notes.txt", "report.docx"] {
                if let Some(id) = message_with(app, file) {
                    out.extend(app.file_clicked(Network::Teams, &id, 0));
                }
            }
        }
        // The voice note plays at 1.5x beside the MP3's card; `audio-strip` leaves the chat while
        // it plays. The scene moves it to a place once it has been downloaded.
        "audio" | "bubbles-audio" | "audio-strip" => {
            out.extend(app.open_chat(Network::Teams, CHAT));
            app.audio_set_speed(Network::Teams, 15);
            if let Some(id) = audio_message(app, true) {
                out.extend(app.audio_toggle(Network::Teams, &id, 0));
            }
        }
        // A note being recorded from the demo's tone in a WhatsApp chat: the strip replaces the
        // box. The time it shows is the real time the scene waited.
        "recording" | "bubbles-recording" => {
            app.set_active(Network::WhatsApp);
            out.extend(app.open_chat(Network::WhatsApp, WA_CHAT));
            out.extend(app.record_start(Network::WhatsApp));
        }
        // A reply waiting in the box: the newest message stays wholly above it.
        "reply" => {
            let newest = app
                .ns(Network::Teams)
                .data
                .messages
                .get(CHAT)
                .and_then(|l| l.last())
                .map(|m| m.id.clone());
            if let Some(id) = newest {
                app.message_action(Network::Teams, &id, MsgAction::Reply);
            }
        }
        // A message a few above the newest selected with Up, in both layouts.
        "select" | "bubbles-select" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            app.select_newest(Network::Teams);
            for _ in 0..3 {
                app.select_step(Network::Teams, -1);
            }
        }
        // The bubble layout (set by `start`) in the one-to-one chat and in the group.
        "bubbles" | "bubbles-narrow" => out.extend(app.open_chat(Network::Teams, CHAT)),
        // Your own messages: one long enough to wrap, and a short one, on their way.
        "bubbles-sent" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            out.extend(app.send(
                Network::Teams,
                "A message of mine that is long enough to wrap onto a second line in the bubble",
            ));
            out.extend(app.send(Network::Teams, "ok"));
        }
        "bubbles-group" => out.extend(app.open_chat(Network::Teams, GROUP)),
        // One word wider than the pane, sent by you, with the members panel open beside it.
        "long-word" | "bubbles-long-word" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            out.extend(app.panel_toggle(Network::Teams));
            out.extend(app.panel_tab_picked(Network::Teams, "members"));
            let word = "Supercalifragilisticexpialidocious".repeat(4);
            // Both scenes show the same chat, so the second one finds the word there. They come
            // last, so no other scene sees it.
            let held = app.ns(Network::Teams).data.messages.get(GROUP);
            let sent = held.is_some_and(|l| l.iter().any(|m| m.from_me && m.text == word));
            if !sent {
                out.extend(app.send(Network::Teams, &word));
            }
        }
        // The open chat at the largest and the smallest zoom, with a message selected.
        "zoom-200" | "bubbles-zoom-200" | "zoom-80" => {
            app.set_pref("gui.zoom", if name == "zoom-80" { "80" } else { "200" });
            out.extend(app.open_chat(Network::Teams, GROUP));
            app.select_newest(Network::Teams);
            for _ in 0..3 {
                app.select_step(Network::Teams, -1);
            }
        }
        // No chat open: the logo over "Pick a chat".
        "empty" => app.close_chat(Network::Teams),
        "cards" => {
            // The files are tiny and local: looked at here instead of on the worker, so the
            // scene is whole when it is shot.
            app.attach_paths(make_files(files));
            for job in app.take_inspects() {
                let cards = crate::attach::cards_for(&job.paths);
                app.cards_ready(job, cards);
            }
        }
        "drop" => {
            let good = files.join("Quarterly report.pdf");
            app.hover_file(good);
        }
        "teams" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            // A wrong tenant, so the red line under a box can be seen.
            app.teams_edited(1, "mytenant");
        }
        "appearance" => {
            app.set_page(Page::Appearance);
            app.set_settings_open(true);
        }
        // A custom accent, own and other message colours, a background and the dots pattern.
        "colours" | "bubbles-colours" => {
            for (key, value) in [
                ("gui.accent", "#d97706"),
                ("gui.bubble_own", "#1e3a5f"),
                ("gui.bubble_other", "#ece6d4"),
                ("gui.chat_background", "#dfe9e0"),
                ("gui.chat_pattern", "Dots"),
            ] {
                app.set_pref(key, value);
            }
            if name == "colours" {
                app.set_page(Page::Appearance);
                app.set_settings_open(true);
            } else {
                out.extend(app.open_chat(Network::Teams, GROUP));
            }
        }
        // The Live updates steps, in the order a person meets them. Each scene carries on from
        // the one before.
        "relay-none" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
        }
        "relay-saved" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.teams_edited(2, RELAY_URL);
            out.extend(app.teams_save());
        }
        "relay-secrets" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.relay_make();
            app.relay_copy("token");
            if let Some((key, _)) = app.take_relay_copy() {
                app.relay_copy_done(key, Ok(()));
            }
        }
        "relay-ready" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.relay_done();
        }
        // Make secrets again over working ones: refused with the CLI's sentence.
        "relay-refused" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.relay_make();
        }
        "relay-live" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.relay_restart();
            app.relay_checked(vec![
                check(
                    Level::Ok,
                    "Relay: secrets",
                    "RELAY_TOKEN and CLIENT_STATE are stored",
                ),
                check(Level::Ok, "Relay: /health", "the relay answers HTTP 200"),
                check(
                    Level::Ok,
                    "Relay: token",
                    "the Worker accepts the stored token",
                ),
            ]);
        }
        "relay-failed" => {
            app.set_page(Page::Teams);
            app.set_settings_open(true);
            app.relay_checked(vec![
                check(Level::Ok, "Relay: /health", "the relay answers HTTP 200"),
                Check {
                    name: "Relay: token".to_string(),
                    level: Level::Fail,
                    detail: "the Worker rejects the stored token (HTTP 401)".to_string(),
                    fix: Some("chatcli relay setup <url> --rotate, then redo both wrangler secret put steps.".to_string()),
                },
            ]);
        }
        "picker" => {
            let id = app
                .ns(Network::Teams)
                .data
                .messages
                .get(CHAT)
                .and_then(|l| {
                    l.iter()
                        .find(|m| !m.from_me && m.state == MessageState::Sent)
                })
                .map(|m| m.id.clone());
            if let Some(id) = id {
                app.message_action(Network::Teams, &id, MsgAction::React);
            }
        }
        // The presets in both message layouts: Compact (top bar, one-line rows) and Grouped
        // (sections, the side panel open). The list variant of Grouped folds Direct.
        "preset-compact"
        | "bubbles-preset-compact"
        | "preset-grouped"
        | "bubbles-preset-grouped" => {
            let preset = if name.ends_with("compact") {
                "Compact"
            } else {
                "Grouped"
            };
            app.set_pref("gui.preset", preset);
            let layout = if name.starts_with("bubbles") {
                "Bubbles"
            } else {
                "List"
            };
            app.set_pref("gui.message_layout", layout);
            out.extend(app.open_chat(Network::Teams, GROUP));
            if name == "preset-grouped" {
                app.section_toggled("direct");
            }
        }
        "list-unread" => app.set_list_filter(crate::view::ListFilter::Unread),
        "mark-all" => {
            app.list_menu_open(0.0, 0.0);
            app.menu_pick("readall");
        }
        "switcher" => {
            app.switcher_show();
            app.switcher_query("a");
        }
        // The side panel of the group on each of its tabs. The Media scenes first download
        // the newest pictures, so their squares show (the pictures are in the cache by then).
        "panel-members" | "panel-media" | "bubbles-panel-media" | "panel-docs" | "panel-links" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            out.extend(app.panel_toggle(Network::Teams));
            let tab = match name {
                "panel-members" => "members",
                "panel-docs" => "docs",
                "panel-links" => "links",
                _ => "media",
            };
            out.extend(app.panel_tab_picked(Network::Teams, tab));
            if tab == "media" {
                // Pictures are the shared messages whose number is not 2 or 3 modulo 5. One an
                // earlier scene showed already is left alone: a click would open it in its app.
                for i in (0..40)
                    .rev()
                    .filter(|i| ![2, 3].contains(&(i % 5)))
                    .take(14)
                {
                    let key = MediaKey {
                        chat: GROUP.to_string(),
                        msg: format!("{GROUP}-shared{i:02}"),
                        idx: 0,
                    };
                    let item = app.ns(Network::Teams).media.get(&key);
                    if item.is_none_or(|m| m.view == View::Hidden) {
                        out.extend(app.file_clicked(Network::Teams, &key.msg, 0));
                    }
                }
            }
        }
        "mention" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            out.extend(app.fill_draft(Network::Teams, "Can you check this, @sa"));
        }
        "emoji" => {
            out.extend(app.open_chat(Network::Teams, GROUP));
            out.extend(app.fill_draft(Network::Teams, "Thanks :sm"));
        }
        // Stickers (WhatsApp only): two received ones, loaded as a click loads them; the list
        // that `:L` opens, and the picker's Stickers tab. The demo's library has five.
        "stickers" | "bubbles-stickers" => {
            app.set_active(Network::WhatsApp);
            out.extend(app.open_chat(Network::WhatsApp, WA_CHAT));
            // A sticker an earlier scene showed already is left alone: a click would open it in its
            // app.
            for i in 0..2 {
                let key = MediaKey {
                    chat: WA_CHAT.to_string(),
                    msg: format!("{WA_CHAT}-sticker{i}"),
                    idx: 0,
                };
                let item = app.ns(Network::WhatsApp).media.get(&key);
                if item.is_none_or(|m| m.view == View::Hidden) {
                    out.extend(app.file_clicked(Network::WhatsApp, &key.msg, 0));
                }
            }
        }
        "sticker-list" => {
            app.set_active(Network::WhatsApp);
            out.extend(app.open_chat(Network::WhatsApp, WA_CHAT));
            out.extend(app.fill_draft(Network::WhatsApp, "Thanks :o"));
        }
        "sticker-picker" => {
            app.set_active(Network::WhatsApp);
            out.extend(app.open_chat(Network::WhatsApp, WA_CHAT));
            app.compose_emoji(Network::WhatsApp);
            app.picker_set_tab(crate::app::PickerTab::Stickers);
        }
        // The query is typed into the box by `start`, as a person would, so the box shows it.
        "find" => {
            app.find_open();
            app.find_scope(false);
        }
        "find-chat" => {
            app.find_open();
            app.find_scope(true);
        }
        _ => {}
    }
    out
}

pub fn start(window: &MainWindow, shell: &Rc<Shell>, prefix: PathBuf) {
    let (window, shell) = (window.as_weak(), shell.clone());
    let step = Cell::new(Step::SignIn);
    let scene = Cell::new(0usize);
    let typed = Cell::new(false);
    let since = Cell::new(Instant::now());
    let began = Instant::now();
    let timer = Rc::new(Timer::default());
    let keep = timer.clone();
    let files = std::env::temp_dir().join(format!("chatcli-gui-shot-{}", std::process::id()));
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        let _keep = &keep;
        let Some(win) = window.upgrade() else { return };
        let next = |s: Step| {
            step.set(s);
            since.set(Instant::now());
        };
        let name = |suffix: &str| {
            let mut p = prefix.clone().into_os_string();
            p.push(suffix);
            PathBuf::from(p)
        };
        if began.elapsed() > GIVE_UP {
            let _ = slint::quit_event_loop();
            return;
        }
        let theme = win.global::<Theme>();
        match step.get() {
            Step::SignIn => {
                shell.sign_in(Network::Teams);
                // WhatsApp too: the sticker and recording scenes are WhatsApp chats.
                shell.sign_in(Network::WhatsApp);
                next(Step::WaitChats);
            }
            Step::WaitChats => {
                let signed_in = |n| !shell.app().ns(n).data.chats.is_empty();
                if signed_in(Network::Teams) && signed_in(Network::WhatsApp) {
                    shell.pick_chat(CHAT);
                    next(Step::WaitMessages);
                }
            }
            Step::WaitMessages => {
                let held = shell
                    .app()
                    .ns(Network::Teams)
                    .data
                    .messages
                    .get(CHAT)
                    .map_or(0, Vec::len);
                if held >= 8 && since.get().elapsed() > SETTLE {
                    next(Step::Setup);
                }
            }
            Step::Setup => {
                let which = SCENES[scene.get()];
                let (w, h) = if which.starts_with("relay") {
                    TALL
                } else if which == "bubbles-narrow" || which.ends_with("long-word") {
                    NARROW
                } else if which.ends_with("zoom-200") {
                    ZOOMED
                } else {
                    NORMAL
                };
                win.window().set_size(slint::LogicalSize::new(w, h));
                theme.set_mode("dark".into());
                theme.set_bubbles(which.starts_with("bubbles"));
                // Every scene sets both columns, so one that changes them leaves nothing behind.
                win.set_rail_thin(
                    which == "networks-thin"
                        || which.ends_with("preset-compact")
                        || which.ends_with("preset-grouped"),
                );
                win.set_list_width(match which {
                    "list-avatars" => 72.0,
                    "list-hidden" => 0.0,
                    _ => 280.0,
                });
                shell.act(|app| setup(app, which, &files));
                // A scene that changes the zoom makes the window take the settings' theme again.
                theme.set_mode("dark".into());
                theme.set_bubbles(which.starts_with("bubbles"));
                // The one-line path box is the window's own state, not the app's.
                win.set_path_open(which == "path");
                typed.set(false);
                next(Step::Dark);
            }
            Step::Dark => {
                let typing = match SCENES[scene.get()] {
                    "find" | "find-chat" => FIND_QUERY,
                    "path" => PATH_TEXT,
                    _ => "",
                };
                if !typing.is_empty() && !typed.get() && since.get().elapsed() > TYPE_AFTER {
                    typed.set(true);
                    for c in typing.chars() {
                        let text: slint::SharedString = c.into();
                        win.window()
                            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                        win.window()
                            .dispatch_event(WindowEvent::KeyReleased { text });
                    }
                }
                // The note is down and playing: put it a third of the way along (the screenshot's
                // player never moves on by itself), and for the strip leave its chat.
                if matches!(
                    SCENES[scene.get()],
                    "audio" | "bubbles-audio" | "audio-strip"
                ) && !typed.get()
                    && since.get().elapsed() > AUDIO_AFTER
                {
                    typed.set(true);
                    shell.act(|app| {
                        if let Some(id) = audio_message(app, true) {
                            app.audio_seek(Network::Teams, &id, 0, 0.35);
                        }
                        if SCENES[scene.get()] == "audio-strip" {
                            return app.open_chat(Network::Teams, GROUP);
                        }
                        Out::new()
                    });
                }
                // One scene shows the "In chat" bar a hovered square has.
                if SCENES[scene.get()] == "bubbles-panel-media"
                    && !typed.get()
                    && since.get().elapsed() > DRAW
                {
                    typed.set(true);
                    win.window().dispatch_event(WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(1025.0, 200.0),
                    });
                }
                let wait = if SLOW.contains(&SCENES[scene.get()]) {
                    SLOW_DRAW
                } else {
                    DRAW
                };
                if since.get().elapsed() > wait {
                    save(&win, name(&format!("-{}-dark.png", SCENES[scene.get()])));
                    theme.set_mode("light".into());
                    next(Step::Light);
                }
            }
            Step::Light => {
                if since.get().elapsed() > DRAW {
                    save(&win, name(&format!("-{}-light.png", SCENES[scene.get()])));
                    scene.set(scene.get() + 1);
                    if scene.get() == SCENES.len() {
                        let _ = std::fs::remove_dir_all(&files);
                        let _ = slint::quit_event_loop();
                    } else {
                        next(Step::Setup);
                    }
                }
            }
        }
    });
}
