//! The settings pages and the questions the window asks (delete, open a link, sign out, a Teams
//! sign-out). A change takes effect at once and is written to `settings.toml` one key at a time,
//! like the terminal app's settings screen (`crates/tui/src/app/settings.rs`); the three Teams
//! setup values go to `config.json` through `chatcli_core::config::TeamsField`. The demo writes
//! only its own temp copy of `settings.toml` and never `config.json`.

use std::path::PathBuf;
use std::sync::Arc;

use chatcli_client::keymap::Action;
use chatcli_core::config::{self, Config, TeamsField};
use chatcli_core::model::{Command, Network, Status};
use chatcli_core::settings::{self, SettingEdit, Settings};
use chatcli_core::{log, open, paths};

use super::{GuiApp, Out, Prompt};
use crate::prefs::{self, Id, Page};

/// Where the settings are written. None keeps a change for this session only (tests, a data
/// folder that cannot be found).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    pub settings: Option<PathBuf>,
    /// `config.json`. Never set for the demo.
    pub config: Option<PathBuf>,
}

/// The three Teams setup values as typed, and what is wrong with each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TeamsForm {
    pub draft: [String; 3],
    pub errors: [String; 3],
}

const TEAMS_FIELDS: [TeamsField; 3] = [
    TeamsField::ClientId,
    TeamsField::Tenant,
    TeamsField::RelayUrl,
];

/// The line the question dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptView {
    pub title: String,
    /// A second line: what exactly, when the title cannot say.
    pub body: String,
    /// The word of the Enter button.
    pub yes: &'static str,
    /// The answer cannot be undone.
    pub danger: bool,
}

/// What the Teams page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamsView {
    pub draft: [String; 3],
    pub errors: [String; 3],
    pub can_save: bool,
    /// config.json could not be read: nothing can be saved.
    pub unreadable: bool,
}

/// The line of a link question: the host the browser really goes to, flagged when it has
/// letters outside ASCII, since those can imitate a known site.
pub fn link_host(url: &str) -> String {
    let host = open::url_host(url).unwrap_or_else(|| "this link".to_string());
    if host.is_ascii() {
        host
    } else {
        format!("{host} (NON-ASCII NAME)")
    }
}

impl GuiApp {
    // ---- files ----

    /// The files settings and the Teams setup are written to, and the Teams setup read from
    /// (None: `config.json` could not be read, so it is never written over).
    pub fn with_files(mut self, files: Files, config: Option<Config>) -> GuiApp {
        self.files = files;
        self.config = config;
        self.reset_teams_form();
        self
    }

    pub(super) fn reset_teams_form(&mut self) {
        let mut form = TeamsForm::default();
        if let Some(c) = &self.config {
            for (i, f) in TEAMS_FIELDS.iter().enumerate() {
                form.draft[i] = f.get(c).unwrap_or_default().to_string();
            }
        }
        self.teams_form = form;
    }

    /// `config.json` for a live run: the file in the data folder, read at start (a save reads it
    /// again, so a setup run since is kept). A broken file is
    /// logged and left alone. The demo never reads or writes it.
    pub fn load_config(demo: bool) -> (Option<PathBuf>, Option<Config>) {
        if demo {
            return (None, Some(Config::default()));
        }
        let path = paths::config_file().ok();
        let config = config::load()
            .map_err(|e| log::error("gui", &format!("config.json: {e}")))
            .ok();
        (path, config)
    }

    // ---- pages ----

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn set_page(&mut self, page: Page) {
        self.page = page;
    }

    pub fn settings_open(&self) -> bool {
        self.settings_open
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The rows of the open page.
    pub fn page_rows(&self) -> Vec<prefs::Row> {
        prefs::rows(self.page, &self.settings)
    }

    /// The red line under a row, empty when it is fine.
    pub fn pref_error(&self, id: Id) -> &str {
        self.pref_errors.get(&id).map_or("", String::as_str)
    }

    /// A control changed: `key` names the setting (`Id::key`), `value` is on / off, a label or
    /// a number. A refused value shows its sentence under the row and changes nothing.
    pub fn set_pref(&mut self, key: &str, value: &str) -> Out {
        let Some(id) = Id::from_key(key) else {
            log::error("gui", &format!("unknown setting {key}"));
            return Vec::new();
        };
        match prefs::change(&self.settings, id, value) {
            Ok((new, edits)) => {
                self.pref_errors.remove(&id);
                if new == *self.settings {
                    return Vec::new();
                }
                let out = self.apply_settings(new);
                self.save_edits(&edits);
                out
            }
            Err(msg) => {
                self.pref_errors.insert(id, msg);
                Vec::new()
            }
        }
    }

    /// A zoom key: one step, or back to 100%. The new zoom shows as a notice that fades.
    pub(super) fn zoom_key(&mut self, action: Action) -> Out {
        let value = match action {
            Action::ZoomIn => "+",
            Action::ZoomOut => "-",
            _ => "reset",
        };
        let out = self.set_pref(Id::Zoom.key(), value);
        // A failed save (or any other error) stays in view: the zoom notice never covers it.
        if !self.notice().is_some_and(|n| n.is_error) {
            let n = self.active;
            let text = format!("Zoom {}%", self.settings.gui.zoom);
            self.push_notice(n, &text, false);
        }
        out
    }

    /// The chat list was dragged or double-clicked to `px` wide: kept and written like any other
    /// setting, once, when the drag ends.
    pub fn set_chat_list_width(&mut self, px: u16) -> Out {
        let (new, edits) = prefs::change_chat_list_width(&self.settings, px);
        if new == *self.settings {
            return Vec::new();
        }
        let out = self.apply_settings(new);
        self.save_edits(&edits);
        out
    }

    /// Makes `new` the live settings. The backends get a copy when something they read changed.
    pub(super) fn apply_settings(&mut self, new: Settings) -> Out {
        if self.settings.teams.photos != new.teams.photos {
            self.ns_mut(Network::Teams).data.avatars.clear();
        }
        let backend = self.settings.teams != new.teams
            || self.settings.whatsapp != new.whatsapp
            || self.settings.media != new.media;
        self.settings = Arc::new(new);
        // The file was read again: `[keys]` edited by hand since the start apply too.
        self.keys = chatcli_client::keymap::Keymap::build(&self.settings.keys).0;
        // Times and the rows' words follow the layout settings.
        for ns in &mut self.nets {
            ns.msgs_rev += 1;
        }
        if !backend {
            return Vec::new();
        }
        Network::ALL
            .iter()
            .map(|n| (*n, Command::Settings(self.settings.clone())))
            .collect()
    }

    /// Writes the edits to `settings.toml`. A failure is one red line; the change still applies
    /// for this session.
    pub(super) fn save_edits(&mut self, edits: &[SettingEdit]) {
        let Some(path) = self.files.settings.clone() else {
            return;
        };
        if let Err(e) = settings::save_edits(&path, edits) {
            log::error("gui", &e);
            let n = self.active;
            self.push_notice(n, &e, true);
        }
    }

    // ---- Teams setup ----

    /// A Teams setup box was typed in (`field` 0 client ID, 1 tenant, 2 relay URL). A bad value
    /// shows its sentence under the box.
    pub fn teams_edited(&mut self, field: usize, text: &str) {
        let Some(f) = TEAMS_FIELDS.get(field) else {
            return;
        };
        self.teams_form.draft[field] = text.to_string();
        self.teams_form.errors[field] = if text.trim().is_empty() {
            String::new()
        } else {
            f.check(text)
                .err()
                .map_or(String::new(), |e| format!("INVALID - {e}"))
        };
    }

    /// The values that would change: (field, new value or None to clear). Bad boxes are not
    /// among them.
    fn teams_changes(&self) -> Vec<(TeamsField, Option<String>)> {
        let Some(config) = &self.config else {
            return Vec::new();
        };
        TEAMS_FIELDS
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let text = &self.teams_form.draft[i];
                let value = if text.trim().is_empty() {
                    None
                } else {
                    Some(f.check(text).ok()?)
                };
                (value.as_deref() != f.get(config)).then_some((*f, value))
            })
            .collect()
    }

    /// Save is possible: the file was readable, no box is wrong, and something changed.
    pub fn teams_can_save(&self) -> bool {
        self.config.is_some()
            && self.teams_form.errors.iter().all(String::is_empty)
            && !self.teams_changes().is_empty()
    }

    pub fn teams_view(&self) -> TeamsView {
        TeamsView {
            draft: self.teams_form.draft.clone(),
            errors: self.teams_form.errors.clone(),
            can_save: self.teams_can_save(),
            unreadable: self.config.is_none(),
        }
    }

    /// Save, or Ctrl+S. Replacing an ID while Teams is signed in asks first: that sign-in
    /// belongs to the old app registration, so saving signs out.
    pub fn teams_save(&mut self) -> Out {
        if !self.teams_can_save() {
            return Vec::new();
        }
        let changes = self.teams_changes();
        let signed_out = matches!(
            self.ns(Network::Teams).data.status,
            Status::NeedsLogin { .. }
        );
        let needs = self.config.as_ref().is_some_and(|c| {
            changes
                .iter()
                .any(|(f, v)| f.needs_new_sign_in(f.get(c), v.as_deref()))
        });
        if needs && !signed_out {
            self.prompt = Some(Prompt::TeamsSetup { changes });
            return Vec::new();
        }
        self.save_teams(&changes);
        Vec::new()
    }

    /// Writes the Teams values to `config.json` (never for the demo: it has no path) and adopts
    /// the file as it now stands. The file is read again first, so a `chatcli teams setup` run
    /// since this window started is kept. A failed write changes nothing here: the boxes keep
    /// what was typed, and the caller must not sign out. True when saved.
    pub(super) fn save_teams(&mut self, changes: &[(TeamsField, Option<String>)]) -> bool {
        let Some(current) = self.config.as_ref() else {
            return false;
        };
        let next = match self.files.config.clone() {
            Some(path) => match config::save_changes(&path, changes) {
                Ok(c) => c,
                Err(e) => {
                    let text = format!("NOT SAVED - {e}");
                    log::error("gui", &text);
                    let n = self.active;
                    self.push_notice(n, &text, true);
                    return false;
                }
            },
            None => {
                let mut c = current.clone();
                for (f, v) in changes {
                    f.set(&mut c, v.clone());
                }
                c
            }
        };
        self.config = Some(next);
        self.reset_teams_form();
        true
    }

    // ---- the About page ----

    /// The About page's lines. Paths that cannot be found read `-`.
    pub fn about_lines(&self) -> Vec<(&'static str, String)> {
        let shown = |p: Result<PathBuf, String>| {
            p.map_or_else(|_| "-".to_string(), |p| p.display().to_string())
        };
        let settings = self.files.settings.as_ref().map_or("-".to_string(), |p| {
            let text = p.display().to_string();
            if self.demo {
                format!("{text} (demo copy, deleted on exit)")
            } else {
                text
            }
        });
        vec![
            (
                "Version",
                concat!("chatcli ", env!("CARGO_PKG_VERSION")).to_string(),
            ),
            ("Data folder", shown(paths::data_dir_path())),
            ("Log file", shown(paths::log_file_path())),
            ("Settings file", settings),
        ]
    }

    // ---- questions ----

    /// A link was clicked: the question names the host it really goes to.
    pub fn ask_link(&mut self, url: &str) {
        if open::web_url(url).is_some() {
            self.prompt = Some(Prompt::OpenLink {
                url: url.to_string(),
            });
        }
    }

    pub fn prompt_view(&self) -> Option<PromptView> {
        Some(match self.prompt.as_ref()? {
            Prompt::Delete { .. } => PromptView {
                title: "Delete for everyone?".to_string(),
                body: "It cannot be undone.".to_string(),
                yes: "Delete",
                danger: true,
            },
            Prompt::OpenLink { url } => PromptView {
                title: format!("Open {}?", link_host(url)),
                body: url.clone(),
                yes: "Open",
                danger: false,
            },
            Prompt::SendFiles {
                first,
                count,
                executables,
                onedrive,
                ..
            } => {
                let (title, body, yes) =
                    GuiApp::send_question(first, *count, *executables, *onedrive);
                PromptView {
                    title,
                    body,
                    yes,
                    danger: *executables > 0,
                }
            }
            Prompt::SignOut(n) => PromptView {
                title: format!("Sign out of {}?", n.label()),
                body: String::new(),
                yes: "Sign out",
                danger: false,
            },
            Prompt::MarkAllRead(n) => {
                let count = self.mark_all_read_count(*n);
                PromptView {
                    title: format!(
                        "Mark {count} {} {} read?",
                        n.label(),
                        if count == 1 { "chat" } else { "chats" }
                    ),
                    body: String::new(),
                    yes: "Mark read",
                    danger: false,
                }
            }
            Prompt::TeamsSetup { .. } => PromptView {
                title: "Saving signs you out of Teams. Continue?".to_string(),
                body: String::new(),
                yes: "Save",
                danger: false,
            },
            Prompt::RelayRotate => PromptView {
                title: "Live Teams stops until both new secrets are put in the Worker. Continue?"
                    .to_string(),
                body: String::new(),
                yes: "Make new secrets",
                danger: false,
            },
        })
    }

    /// Enter on the question.
    pub fn prompt_yes(&mut self) -> Out {
        let Some(p) = self.prompt.take() else {
            return Vec::new();
        };
        self.focus_epoch += 1;
        match p {
            Prompt::Delete {
                network,
                chat_id,
                message_id,
            } => self.confirm_delete(network, chat_id, message_id),
            Prompt::OpenLink { url } => {
                if let Err(e) = open::open_url(&url) {
                    let n = self.active;
                    self.push_notice(n, &e, true);
                }
                Vec::new()
            }
            Prompt::SendFiles {
                network,
                chat_id,
                caption,
                ..
            } => self.deliver_cards(network, &chat_id, &caption),
            Prompt::SignOut(n) => vec![(n, Command::Logout)],
            Prompt::MarkAllRead(n) => self.mark_all_read(n),
            Prompt::RelayRotate => {
                self.relay_rotate_yes();
                Vec::new()
            }
            Prompt::TeamsSetup { changes } => {
                // Signed out only when the new IDs are really saved: otherwise the old sign-in
                // still matches the file.
                if self.save_teams(&changes) {
                    vec![(Network::Teams, Command::Logout)]
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// Esc on the question.
    pub fn prompt_no(&mut self) -> Out {
        if self.prompt.take().is_some() {
            self.focus_epoch += 1;
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use chatcli_core::model::{Capabilities, Event};
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::{GuiTheme, TimeFormat};

    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const ID_A: &str = "00000000-0000-0000-0000-00000000000a";
    const ID_B: &str = "00000000-0000-0000-0000-00000000000b";

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("chatcli-gui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_in(dir: &std::path::Path, config: Option<Config>) -> GuiApp {
        GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        )
        .with_files(
            Files {
                settings: Some(dir.join("settings.toml")),
                config: Some(dir.join("config.json")),
            },
            config,
        )
    }

    fn reload(dir: &std::path::Path) -> Settings {
        settings::load_from(&dir.join("settings.toml")).settings
    }

    fn sign_in_teams(a: &mut GuiApp) {
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Online {
                live: true,
                detail: None,
            },
        ));
    }

    #[test]
    fn each_page_reads_what_is_in_the_file_and_saves_one_key() {
        let dir = temp("pages");
        std::fs::write(
            dir.join("settings.toml"),
            "# mine\n[layout]\ntime_format = \"12h\"\n",
        )
        .unwrap();
        let s = settings::load_from(&dir.join("settings.toml")).settings;
        let mut a = GuiApp::new(Arc::new(s), None, Arc::new(NoNotifier), T0).with_files(
            Files {
                settings: Some(dir.join("settings.toml")),
                config: None,
            },
            Some(Config::default()),
        );
        a.set_page(Page::Layout);
        let time = a.page_rows().into_iter().find(|r| r.id == Id::TimeFormat);
        assert_eq!(
            time.map(|r| r.value).as_deref(),
            Some("12h"),
            "the page shows the file"
        );
        a.set_pref("layout.date_order", "YYYY-MM-DD");
        a.set_pref("gui.theme", "Light");
        a.set_pref("gui.radius", "6");
        a.set_pref("gui.message_layout", "Bubbles");
        a.set_pref("notifications.sound", "off");
        a.set_pref("media.retention_days", "90");
        a.set_pref("whatsapp.send_typing", "off");
        let back = reload(&dir);
        assert_eq!(
            back.layout.time_format,
            TimeFormat::H12,
            "untouched keys stay"
        );
        assert_eq!(
            back.layout.date_order,
            chatcli_core::settings::DateOrder::Ymd
        );
        assert_eq!((back.gui.theme, back.gui.radius), (GuiTheme::Light, 6));
        assert_eq!(
            back.gui.message_layout,
            chatcli_core::settings::MessageLayout::Bubbles
        );
        assert!(!back.notifications.sound && !back.whatsapp.send_typing);
        assert_eq!(back.media.retention_days, 90);
        let text = std::fs::read_to_string(dir.join("settings.toml")).unwrap();
        assert!(text.starts_with("# mine"), "comments are kept: {text}");
        assert_eq!(*a.settings(), back, "what is live is what is saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_value_shows_under_its_row_and_changes_and_saves_nothing() {
        let dir = temp("refuse");
        let mut a = app_in(&dir, Some(Config::default()));
        assert!(a.set_pref("media.cache_max_mb", "0").is_empty());
        assert_eq!(a.pref_error(Id::CacheMaxMb), prefs::MSG_CACHE);
        assert_eq!(a.settings().media.cache_max_mb, 200);
        assert!(!dir.join("settings.toml").exists());
        // A good value clears the line.
        a.set_pref("media.cache_max_mb", "300");
        assert_eq!(a.pref_error(Id::CacheMaxMb), "");
        assert_eq!(reload(&dir).media.cache_max_mb, 300);
        // An unknown key is ignored, and setting the same value again writes nothing new.
        assert!(a.set_pref("nope.nothing", "1").is_empty());
        let before = std::fs::read_to_string(dir.join("settings.toml")).unwrap();
        a.set_pref("media.cache_max_mb", "300");
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.toml")).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backend_settings_reach_both_backends_and_the_others_stay_here() {
        let mut a = app_in(&temp("backend"), Some(Config::default()));
        let out = a.set_pref("whatsapp.send_typing", "off");
        assert_eq!(out.len(), 2);
        for (n, c) in &out {
            assert!(
                matches!(c, Command::Settings(s) if !s.whatsapp.send_typing),
                "{n:?}"
            );
        }
        assert_eq!(
            out.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            Network::ALL
        );
        assert_eq!(a.set_pref("media.max_file_mb", "20").len(), 2);
        assert_eq!(a.set_pref("teams.photos", "on").len(), 2);
        assert!(a.set_pref("gui.theme", "Dark").is_empty());
        assert!(a.set_pref("layout.time_format", "12h").is_empty());
        assert!(a.set_pref("notifications.enabled", "off").is_empty());
    }

    #[test]
    fn a_file_that_cannot_be_written_is_one_red_line_and_the_change_still_applies() {
        let dir = temp("notsaved");
        std::fs::write(dir.join("settings.toml"), "[layout\nbroken").unwrap();
        let mut a = app_in(&dir, Some(Config::default()));
        a.set_pref("gui.radius", "4");
        assert_eq!(a.settings().gui.radius, 4);
        let n = a.notice().expect("a notice");
        assert!(n.is_error && n.text.starts_with("NOT SAVED"), "{}", n.text);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.toml")).unwrap(),
            "[layout\nbroken",
            "a file that does not parse is never written"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_layout_change_moves_the_times_at_once() {
        let mut a = app_in(&temp("fmt"), Some(Config::default()));
        let before = a.ns(Network::Teams).msgs_rev;
        a.set_pref("layout.time_format", "12h");
        assert!(
            a.ns(Network::Teams).msgs_rev > before,
            "the rows are rebuilt"
        );
        assert_eq!(a.fmt().time, TimeFormat::H12);
    }

    fn typed(a: &mut GuiApp, id: &str, tenant: &str, relay: &str) {
        a.teams_edited(0, id);
        a.teams_edited(1, tenant);
        a.teams_edited(2, relay);
    }

    #[test]
    fn teams_boxes_are_checked_as_the_terminal_checks_them_and_save_waits_for_a_good_change() {
        let dir = temp("teams");
        let mut a = app_in(&dir, Some(Config::default()));
        assert!(!a.teams_can_save(), "nothing changed");
        a.teams_edited(0, "not-a-guid");
        let v = a.teams_view();
        assert!(v.errors[0].starts_with("INVALID - 'not-a-guid' is not an Application (client) ID"));
        assert!(!v.can_save);
        a.teams_edited(1, "contoso");
        assert!(
            a.teams_view().errors[1].starts_with("INVALID - 'contoso' is not a Directory (tenant)")
        );
        a.teams_edited(2, "http://relay.example.dev");
        assert!(a.teams_view().errors[2].contains("https://"));
        assert!(!a.teams_can_save());
        // Fixing one box is not enough while another is wrong.
        a.teams_edited(0, ID_A);
        assert!(!a.teams_can_save());
        a.teams_edited(1, "");
        a.teams_edited(2, "");
        assert!(a.teams_can_save());
        assert_eq!(a.teams_view().errors, <[String; 3]>::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_the_first_id_writes_config_json_and_does_not_sign_out() {
        let dir = temp("teams-first");
        let mut a = app_in(&dir, Some(Config::default()));
        sign_in_teams(&mut a);
        typed(
            &mut a,
            ID_A,
            "contoso.onmicrosoft.com",
            " https://relay.example.dev/ ",
        );
        assert!(a.teams_save().is_empty(), "first setup: no sign-out");
        assert!(a.prompt_view().is_none());
        let saved = config::load_from(&dir.join("config.json")).unwrap();
        assert_eq!(saved.teams_client_id.as_deref(), Some(ID_A));
        assert_eq!(
            saved.teams_tenant_id.as_deref(),
            Some("contoso.onmicrosoft.com")
        );
        assert_eq!(
            saved.relay_url.as_deref(),
            Some("https://relay.example.dev")
        );
        assert!(!a.teams_can_save(), "saved: nothing left to save");
        assert_eq!(
            a.teams_view().draft[2],
            "https://relay.example.dev",
            "shown as stored"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_an_id_while_signed_in_asks_first_and_yes_saves_and_signs_out() {
        let dir = temp("teams-replace");
        let start = Config {
            teams_client_id: Some(ID_A.into()),
            teams_tenant_id: Some("contoso.onmicrosoft.com".into()),
            relay_url: None,
        };
        config::save_to(&dir.join("config.json"), &start).unwrap();
        let mut a = app_in(&dir, Some(start.clone()));
        sign_in_teams(&mut a);
        a.teams_edited(0, ID_B);
        assert!(a.teams_save().is_empty());
        let v = a.prompt_view().expect("the question");
        assert_eq!(v.title, "Saving signs you out of Teams. Continue?");
        let on_disk = || config::load_from(&dir.join("config.json")).unwrap();
        assert_eq!(on_disk(), start, "nothing is written before yes");
        // Esc: nothing happens, the box keeps what was typed.
        assert!(a.prompt_no().is_empty());
        assert_eq!(on_disk(), start);
        assert_eq!(a.teams_view().draft[0], ID_B);
        // Enter: saved, and Teams is signed out.
        a.teams_save();
        assert_eq!(a.prompt_yes(), vec![(Network::Teams, Command::Logout)]);
        let saved = config::load_from(&dir.join("config.json")).unwrap();
        assert_eq!(saved.teams_client_id.as_deref(), Some(ID_B));
        assert_eq!(saved.teams_tenant_id, start.teams_tenant_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_keeps_the_old_ids_the_typed_boxes_and_the_sign_in() {
        let dir = temp("teams-fail");
        let start = Config {
            teams_client_id: Some(ID_A.into()),
            ..Config::default()
        };
        let mut a = app_in(&dir, Some(start.clone()));
        // The data folder is gone, so the write fails.
        a.files.config = Some(dir.join("missing").join("config.json"));
        sign_in_teams(&mut a);
        a.teams_edited(0, ID_B);
        a.teams_save();
        assert!(a.prompt_view().is_some());
        assert!(a.prompt_yes().is_empty(), "no sign-out after a failed save");
        let n = a.notice().expect("a notice");
        assert!(n.is_error && n.text.starts_with("NOT SAVED"), "{}", n.text);
        assert_eq!(a.config, Some(start), "the held config is unchanged");
        assert_eq!(
            a.teams_view().draft[0],
            ID_B,
            "the box keeps what was typed"
        );
        assert!(a.teams_can_save(), "and it can be tried again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_keeps_a_value_another_setup_run_wrote_since_the_window_started() {
        let dir = temp("teams-race");
        let mut a = app_in(&dir, Some(Config::default()));
        config::save_to(
            &dir.join("config.json"),
            &Config {
                teams_tenant_id: Some("contoso.onmicrosoft.com".into()),
                ..Config::default()
            },
        )
        .unwrap();
        a.teams_edited(0, ID_A);
        a.teams_save();
        let saved = config::load_from(&dir.join("config.json")).unwrap();
        assert_eq!(saved.teams_client_id.as_deref(), Some(ID_A));
        assert_eq!(
            saved.teams_tenant_id.as_deref(),
            Some("contoso.onmicrosoft.com"),
            "not undone by the window's older copy"
        );
        assert_eq!(a.teams_view().draft[1], "contoso.onmicrosoft.com");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_an_id_while_signed_out_or_changing_only_the_relay_saves_without_asking() {
        let dir = temp("teams-quiet");
        let start = Config {
            teams_client_id: Some(ID_A.into()),
            ..Config::default()
        };
        let mut a = app_in(&dir, Some(start));
        a.handle_event(Event::Status(
            Network::Teams,
            Status::NeedsLogin { reason: None },
        ));
        a.teams_edited(0, ID_B);
        assert!(a.teams_save().is_empty());
        assert!(a.prompt_view().is_none());
        assert_eq!(
            config::load_from(&dir.join("config.json"))
                .unwrap()
                .teams_client_id
                .as_deref(),
            Some(ID_B)
        );
        sign_in_teams(&mut a);
        a.teams_edited(2, "https://relay.example.dev");
        assert!(a.teams_save().is_empty());
        assert!(
            a.prompt_view().is_none(),
            "a relay change needs no new sign-in"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_a_box_removes_the_value_and_an_unreadable_config_is_never_written() {
        let dir = temp("teams-clear");
        let start = Config {
            relay_url: Some("https://relay.example.dev".into()),
            ..Config::default()
        };
        let mut a = app_in(&dir, Some(start));
        a.teams_edited(2, "  ");
        assert!(a.teams_can_save());
        a.teams_save();
        assert_eq!(
            config::load_from(&dir.join("config.json")).unwrap(),
            Config::default()
        );

        let mut broken = app_in(&dir, None);
        assert!(broken.teams_view().unreadable);
        typed(&mut broken, ID_A, "", "");
        assert!(!broken.teams_can_save());
        assert!(broken.teams_save().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_demo_never_writes_config_json_but_its_own_settings_copy_is_written() {
        let dir = temp("demo");
        let (path, config) = GuiApp::load_config(true);
        assert_eq!(
            (path.clone(), config.clone()),
            (None, Some(Config::default()))
        );
        let mut a = GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        )
        .with_files(
            Files {
                settings: Some(dir.join("settings.toml")),
                config: path,
            },
            config,
        );
        a.demo = true;
        typed(&mut a, ID_A, "contoso.onmicrosoft.com", "");
        a.teams_save();
        assert!(!dir.join("config.json").exists());
        assert_eq!(a.teams_view().draft[0], ID_A, "kept for the session");
        a.set_pref("gui.radius", "5");
        assert_eq!(reload(&dir).gui.radius, 5);
        assert!(a.about_lines()[3]
            .1
            .ends_with("(demo copy, deleted on exit)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn about_lists_version_folders_and_the_settings_file() {
        let dir = temp("about");
        let a = app_in(&dir, Some(Config::default()));
        let lines = a.about_lines();
        let labels: Vec<&str> = lines.iter().map(|l| l.0).collect();
        assert_eq!(
            labels,
            ["Version", "Data folder", "Log file", "Settings file"]
        );
        assert!(lines[0].1.starts_with("chatcli "));
        assert!(lines[2].1.ends_with("chatcli.log"));
        assert!(lines[3].1.ends_with("settings.toml"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_asks_first_and_shows_the_host_it_really_goes_to() {
        let mut a = app_in(&temp("link"), Some(Config::default()));
        a.ask_link("https://login.microsoftonline.com@evil.example/path");
        let v = a.prompt_view().expect("a question");
        assert_eq!(v.title, "Open evil.example?");
        assert_eq!(
            v.body,
            "https://login.microsoftonline.com@evil.example/path"
        );
        assert!(!v.danger);
        assert!(a.prompt_no().is_empty());
        assert!(a.prompt_view().is_none());
        // A look-alike host with non-ASCII letters is flagged.
        a.ask_link("https://m\u{456}crosoft.com/");
        assert!(a.prompt_view().unwrap().title.contains("(NON-ASCII NAME)"));
        a.prompt_no();
        // Not a web link: no question at all.
        a.ask_link("javascript:alert(1)");
        assert!(a.prompt_view().is_none());
        assert_eq!(link_host("https://Example.com:8080/x"), "example.com");
    }

    #[test]
    fn caps_do_not_matter_to_settings() {
        let mut a = app_in(&temp("caps"), Some(Config::default()));
        a.handle_event(Event::Capabilities {
            network: Network::Teams,
            caps: Capabilities::default(),
        });
        a.set_pref("gui.theme", "Dark");
        assert_eq!(a.gui_theme(), GuiTheme::Dark);
    }
}
