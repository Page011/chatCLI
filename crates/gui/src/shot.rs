//! `CHATCLI_GUI_SHOT=<prefix>` with `--demo`: signs the demo's Teams in, opens its first chat,
//! and writes the window itself as `<prefix>-<scene>-dark.png` and `<prefix>-<scene>-light.png`
//! for each scene (the chat, the Teams settings, Appearance, the emoji picker, the switcher),
//! then quits. For looking at the window without a screen grab.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chatcli_core::model::{MessageState, Network};
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{GuiApp, MsgAction};
use crate::driver::Shell;
use crate::prefs::Page;
use crate::ui::{MainWindow, Theme};

/// The demo chat with links, a reply, reactions and a file.
const CHAT: &str = "demo-teams-0";
/// Time for a freshly opened chat to be laid out before it is photographed.
const SETTLE: Duration = Duration::from_millis(1_200);
/// Time for a scene to draw, and for the colours to change.
const DRAW: Duration = Duration::from_millis(700);
const GIVE_UP: Duration = Duration::from_secs(60);

const SCENES: [&str; 5] = ["chat", "teams", "appearance", "picker", "switcher"];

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

/// Closes whatever a scene opened.
fn clear(app: &mut GuiApp) {
    app.picker_close();
    app.switcher_close();
    app.menu_close();
    app.set_settings_open(false);
}

/// Opens scene `name` in the app.
fn setup(app: &mut GuiApp, name: &str) {
    clear(app);
    match name {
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
        "switcher" => {
            app.switcher_show();
            app.switcher_query("a");
        }
        _ => {}
    }
}

pub fn start(window: &MainWindow, shell: &Rc<Shell>, prefix: PathBuf) {
    let (window, shell) = (window.as_weak(), shell.clone());
    let step = Cell::new(Step::SignIn);
    let scene = Cell::new(0usize);
    let since = Cell::new(Instant::now());
    let began = Instant::now();
    let timer = Rc::new(Timer::default());
    let keep = timer.clone();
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
                next(Step::WaitChats);
            }
            Step::WaitChats => {
                if !shell.app().ns(Network::Teams).data.chats.is_empty() {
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
                theme.set_mode("dark".into());
                shell.act(|app| {
                    setup(app, which);
                    Vec::new()
                });
                next(Step::Dark);
            }
            Step::Dark => {
                if since.get().elapsed() > DRAW {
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
                        let _ = slint::quit_event_loop();
                    } else {
                        next(Step::Setup);
                    }
                }
            }
        }
    });
}
