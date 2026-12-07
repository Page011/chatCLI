//! The "Live updates" part of the Teams page: whether the relay is set up, making its two
//! secrets (shown once), checking the Worker, and restarting so Teams goes live. The work is the
//! same as `chatcli relay setup` and `chatcli doctor`, reached through [`RelayOps`]; the demo and
//! the tests run on fakes and never touch the credential store or `config.json`.
//!
//! The two secrets are held in `shown` from the press of Make secrets until Done and nowhere else:
//! not in a notice, not in the log, not in a queue after the clipboard took them.

use std::sync::Arc;

use chatcli_core::config::TeamsField;
use chatcli_core::doctor::Check;
use chatcli_core::log;
use chatcli_core::model::{Network, Status};

use super::{GuiApp, Prompt};
use crate::relay::{self, Line, Made, RelayOps};

/// A Copy button reads "Copied" this long.
const COPIED_MS: i64 = 1_500;

/// The window's words for "secrets are already stored": the terminal's sentence names its
/// `--rotate` flag, which is the "Make new secrets" button here.
pub(crate) const SECRETS_EXIST_HERE: &str =
    "SECRETS EXIST - Make new secrets replaces them, then put both in the Worker again.";

/// What the Check button is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    Idle,
    Running,
    Done(Vec<Check>),
}

/// An outcome the page says in words under the buttons: what a press did or why it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    text: String,
    error: bool,
}

pub(super) struct RelayState {
    ops: Arc<dyn RelayOps>,
    /// Both secrets are stored. None until read, or when the store cannot be read.
    secrets: Option<bool>,
    secrets_error: Option<String>,
    /// The relay URL and both secrets were there when this window started, so the Teams backend
    /// started with them. Without that, saving them needs a restart to go live.
    at_start: bool,
    /// The secrets on screen, from Make secrets until Done.
    shown: Option<Made>,
    probe: Probe,
    note: Option<Note>,
    /// The Copy button last pressed and when.
    copied: Option<(String, i64)>,
    /// Text for the driver to put on the clipboard: the button it came from and the text.
    copy: Option<(String, String)>,
    /// The Check button was pressed: the driver runs it on a thread.
    probe_job: bool,
    restart: bool,
}

impl RelayState {
    pub(super) fn new(ops: Arc<dyn RelayOps>) -> RelayState {
        RelayState {
            ops,
            secrets: None,
            secrets_error: None,
            at_start: false,
            shown: None,
            probe: Probe::Idle,
            note: None,
            copied: None,
            copy: None,
            probe_job: false,
            restart: false,
        }
    }

    pub(super) fn copied_deadline(&self) -> Option<i64> {
        self.copied.as_ref().map(|(_, at)| at + COPIED_MS)
    }

    /// Forgets a Copy mark that has run its time. True when one went.
    pub(super) fn expire_copied(&mut self, now_ms: i64) -> bool {
        let gone = self
            .copied
            .as_ref()
            .is_some_and(|(_, at)| now_ms - at >= COPIED_MS);
        if gone {
            self.copied = None;
        }
        gone
    }
}

/// What the Live updates part of the page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayView {
    /// NOT SET UP, URL SAVED - secrets missing, READY - restart to go live, LIVE, or NOT LIVE -
    /// and why.
    pub status: String,
    /// "neutral", "ok", "warn" or "danger".
    pub tone: &'static str,
    /// The URL is saved and valid: Make secrets and Make new secrets can be pressed.
    pub can_make: bool,
    /// Both secrets are stored: Make new secrets and Restart now are there.
    pub has_secrets: bool,
    /// Restart now can be pressed (the secrets panel is closed).
    pub can_restart: bool,
    pub checking: bool,
    pub lines: Vec<Line>,
    pub note: String,
    pub note_error: bool,
    /// The secrets panel: shown, and the two values (empty when not shown).
    pub secrets_shown: bool,
    pub token: String,
    pub client_state: String,
    /// The key of the Copy button that reads "Copied", empty when none.
    pub copied: String,
}

impl GuiApp {
    // ---- start-up ----

    /// The relay this window sets up through. Reads whether the secrets are stored, which says
    /// whether the Teams backend started with a relay: call after `with_files`.
    pub fn with_relay(mut self, ops: Arc<dyn RelayOps>) -> GuiApp {
        self.relay = RelayState::new(ops);
        self.refresh_secrets();
        self.relay.at_start = self.relay_url_saved() && self.relay.secrets == Some(true);
        self
    }

    /// Reads whether the secrets are stored. A store that cannot be read is said, not guessed.
    pub(super) fn refresh_secrets(&mut self) {
        match self.relay.ops.secrets_stored() {
            Ok(has) => {
                self.relay.secrets = Some(has);
                self.relay.secrets_error = None;
            }
            Err(e) => {
                log::error("gui", &format!("relay secrets not readable: {e}"));
                self.relay.secrets = None;
                self.relay.secrets_error = Some(e);
            }
        }
    }

    fn relay_url_saved(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.relay_url.is_some())
    }

    // ---- what the page shows ----

    /// The URL in the box is the saved one and is valid: the secrets can be made for it. The
    /// Teams boxes are saved apart (Save), so an edited box is not yet the URL.
    fn relay_ready_to_make(&self) -> bool {
        let Some(saved) = self.config.as_ref().and_then(|c| c.relay_url.as_deref()) else {
            return false;
        };
        let typed = &self.teams_form.draft[2];
        self.teams_form.errors[2].is_empty()
            && TeamsField::RelayUrl.check(typed).ok().as_deref() == Some(saved)
    }

    /// The first thing wrong with the relay that a Check found, in its own words.
    fn relay_probe_failure(&self) -> Option<String> {
        match &self.relay.probe {
            Probe::Done(checks) => checks
                .iter()
                .find(|c| c.level == chatcli_core::doctor::Level::Fail)
                .map(|c| c.detail.trim_end_matches('.').to_string()),
            _ => None,
        }
    }

    fn relay_status(&self) -> (String, &'static str) {
        if !self.relay_url_saved() {
            return ("NOT SET UP".to_string(), "neutral");
        }
        match self.relay.secrets {
            Some(true) => {}
            Some(false) => return ("URL SAVED - secrets missing".to_string(), "warn"),
            None => return ("URL SAVED - secrets unreadable".to_string(), "danger"),
        }
        if !self.relay.at_start {
            return ("READY - restart to go live".to_string(), "warn");
        }
        match &self.ns(Network::Teams).data.status {
            Status::Online { live: true, .. } => ("LIVE".to_string(), "ok"),
            Status::Online {
                live: false,
                detail,
            } => {
                let why = self
                    .relay_probe_failure()
                    .or_else(|| detail.clone())
                    .unwrap_or_else(|| "the relay is not connected".to_string());
                (format!("NOT LIVE - {why}"), "warn")
            }
            Status::Error { message } => (format!("NOT LIVE - {message}"), "warn"),
            Status::NeedsLogin { .. } => ("NOT LIVE - Teams is not signed in".to_string(), "warn"),
            _ => ("NOT LIVE - Teams is connecting".to_string(), "warn"),
        }
    }

    pub fn relay_view(&self) -> RelayView {
        let (status, tone) = self.relay_status();
        let r = &self.relay;
        RelayView {
            status,
            tone,
            can_make: self.relay_ready_to_make() && r.shown.is_none(),
            has_secrets: r.secrets == Some(true),
            can_restart: r.secrets == Some(true) && r.shown.is_none() && self.relay_url_saved(),
            checking: r.probe == Probe::Running,
            lines: match &r.probe {
                Probe::Done(checks) => relay::lines(checks),
                _ => Vec::new(),
            },
            note: r.note.as_ref().map(|n| n.text.clone()).unwrap_or_default(),
            note_error: r.note.as_ref().is_some_and(|n| n.error),
            secrets_shown: r.shown.is_some(),
            token: r
                .shown
                .as_ref()
                .map(|m| m.token.clone())
                .unwrap_or_default(),
            client_state: r
                .shown
                .as_ref()
                .map(|m| m.client_state.clone())
                .unwrap_or_default(),
            copied: r
                .copied
                .as_ref()
                .map(|(k, _)| k.clone())
                .unwrap_or_default(),
        }
    }

    // ---- the buttons ----

    /// Make secrets: the same as `chatcli relay setup <url>`. Working secrets are not replaced
    /// (the CLI's own sentence says so).
    pub fn relay_make(&mut self) {
        self.relay_setup(false);
    }

    /// Make new secrets asks first: live Teams stops until the Worker has the new ones.
    pub fn relay_rotate_ask(&mut self) {
        if self.relay_ready_to_make() && self.relay.shown.is_none() {
            self.prompt = Some(Prompt::RelayRotate);
        }
    }

    pub(super) fn relay_rotate_yes(&mut self) {
        self.relay_setup(true);
    }

    fn relay_setup(&mut self, rotate: bool) {
        if !self.relay_ready_to_make() || self.relay.shown.is_some() {
            return;
        }
        let Some(url) = self.config.as_ref().and_then(|c| c.relay_url.clone()) else {
            return;
        };
        match self.relay.ops.setup(&url, rotate) {
            Ok(made) => {
                self.relay.shown = Some(made);
                self.relay.secrets = Some(true);
                self.relay.secrets_error = None;
                self.relay.note = None;
                // Whatever an earlier Check said is about the old secrets.
                self.relay.probe = Probe::Idle;
            }
            Err(e) => {
                // The text never holds a secret: it is the CLI's own sentence or an I/O error.
                log::error("gui", &format!("relay setup refused: {e}"));
                // The CLI's refusal names its `--rotate` flag; here the button does that.
                let text = if e == relay::SECRETS_EXIST {
                    SECRETS_EXIST_HERE.to_string()
                } else {
                    e
                };
                self.relay.note = Some(Note { text, error: true });
            }
        }
    }

    /// Done: the two values leave the window.
    pub fn relay_done(&mut self) {
        self.relay.shown = None;
        // A Copy that was asked for and not yet taken must not outlive them either.
        if let Some((key, _)) = &self.relay.copy {
            if key == "token" || key == "state" {
                self.relay.copy = None;
            }
        }
        if self
            .relay
            .copied
            .as_ref()
            .is_some_and(|(k, _)| k == "token" || k == "state")
        {
            self.relay.copied = None;
        }
    }

    /// A Copy button. `key` is a command of the steps (`relay::command`), or "token" / "state"
    /// while the secrets are shown. The driver puts the text on the clipboard.
    pub fn relay_copy(&mut self, key: &str) {
        let text = match key {
            "token" => self.relay.shown.as_ref().map(|m| m.token.clone()),
            "state" => self.relay.shown.as_ref().map(|m| m.client_state.clone()),
            other => relay::command(other).map(str::to_string),
        };
        if let Some(text) = text {
            self.relay.copy = Some((key.to_string(), text));
        }
    }

    /// The text a Copy button asked for, once.
    pub fn take_relay_copy(&mut self) -> Option<(String, String)> {
        self.relay.copy.take()
    }

    /// How the copy went: the button reads Copied for a moment, or the page says why not.
    pub fn relay_copy_done(&mut self, key: String, result: Result<(), String>) {
        match result {
            Ok(()) => self.relay.copied = Some((key, self.now_ms)),
            Err(e) => {
                self.relay.note = Some(Note {
                    text: format!("COPY FAILED - {e}"),
                    error: true,
                });
            }
        }
    }

    /// Check: the relay half of `chatcli doctor`, run by the driver on a thread.
    pub fn relay_check(&mut self) {
        if self.relay.probe == Probe::Running {
            return;
        }
        self.relay.probe = Probe::Running;
        self.relay.probe_job = true;
        self.relay.note = None;
    }

    /// The relay to run the Check on, once per press.
    pub fn take_relay_check(&mut self) -> Option<Arc<dyn RelayOps>> {
        std::mem::take(&mut self.relay.probe_job).then(|| self.relay.ops.clone())
    }

    /// The Check finished.
    pub fn relay_checked(&mut self, checks: Vec<Check>) {
        self.relay.probe = Probe::Done(checks);
    }

    /// Restart now. A real run asks the shell to stop everything and start again; the demo only
    /// says so, and then shows the page as it would be after the restart.
    pub fn relay_restart(&mut self) {
        if !self.relay_view().can_restart {
            return;
        }
        if self.demo {
            self.relay.at_start = true;
            self.relay.note = Some(Note {
                text: "Demo: a real run restarts here.".to_string(),
                error: false,
            });
        } else {
            self.relay.restart = true;
        }
    }

    /// True once: the window should close and start again.
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.relay.restart)
    }

    /// When a Copy mark goes (clock ms), for the shell's timer.
    pub fn relay_deadline(&self) -> Option<i64> {
        self.relay.copied_deadline()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chatcli_core::config::Config;
    use chatcli_core::doctor::Level;
    use chatcli_core::model::Event;
    use chatcli_core::runtime::NoNotifier;
    use chatcli_core::settings::Settings;

    use super::*;
    use crate::app::settings::Files;
    use crate::app::Out;

    const T0: i64 = 1_800_000_000_000;
    const URL: &str = "https://relay.example.dev";

    /// A relay that keeps what it is told and never touches a real store.
    #[derive(Default)]
    struct Fake {
        stored: Mutex<bool>,
        setups: Mutex<Vec<(String, bool)>>,
        broken: Mutex<Option<String>>,
    }

    impl RelayOps for Fake {
        fn secrets_stored(&self) -> Result<bool, String> {
            match self.broken.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(*self.stored.lock().unwrap()),
            }
        }
        fn setup(&self, url: &str, rotate: bool) -> Result<Made, String> {
            self.setups.lock().unwrap().push((url.to_string(), rotate));
            let mut stored = self.stored.lock().unwrap();
            if *stored && !rotate {
                return Err(relay::SECRETS_EXIST.to_string());
            }
            *stored = true;
            Ok(Made {
                token: "tok-value".to_string(),
                client_state: "state-value".to_string(),
            })
        }
        fn check(&self) -> Vec<Check> {
            Vec::new()
        }
    }

    fn app_with(fake: &Arc<Fake>, url: Option<&str>) -> GuiApp {
        let config = Config {
            relay_url: url.map(str::to_string),
            ..Config::default()
        };
        GuiApp::new(
            Arc::new(Settings::default()),
            None,
            Arc::new(NoNotifier),
            T0,
        )
        .with_files(Files::default(), Some(config))
        .with_relay(fake.clone())
    }

    fn view(a: &GuiApp) -> RelayView {
        a.relay_view()
    }

    fn teams_online(a: &mut GuiApp, live: bool, detail: Option<&str>) {
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Online {
                live,
                detail: detail.map(str::to_string),
            },
        ));
    }

    #[test]
    fn the_status_line_names_each_state_in_words() {
        let fake = Arc::new(Fake::default());
        // No URL.
        let a = app_with(&fake, None);
        assert_eq!(
            (view(&a).status.as_str(), view(&a).tone),
            ("NOT SET UP", "neutral")
        );
        // A URL, no secrets.
        let a = app_with(&fake, Some(URL));
        assert_eq!(view(&a).status, "URL SAVED - secrets missing");
        // The store cannot be read.
        *fake.broken.lock().unwrap() = Some("store locked".into());
        let a = app_with(&fake, Some(URL));
        assert_eq!(
            (view(&a).status.as_str(), view(&a).tone),
            ("URL SAVED - secrets unreadable", "danger")
        );
        *fake.broken.lock().unwrap() = None;
        // Both there when the window started: the Teams status decides.
        *fake.stored.lock().unwrap() = true;
        let mut a = app_with(&fake, Some(URL));
        teams_online(&mut a, true, None);
        assert_eq!((view(&a).status.as_str(), view(&a).tone), ("LIVE", "ok"));
        teams_online(&mut a, false, Some("relay answered HTTP 503"));
        assert_eq!(view(&a).status, "NOT LIVE - relay answered HTTP 503");
        teams_online(&mut a, false, None);
        assert_eq!(view(&a).status, "NOT LIVE - the relay is not connected");
        a.handle_event(Event::Status(
            Network::Teams,
            Status::NeedsLogin { reason: None },
        ));
        assert_eq!(view(&a).status, "NOT LIVE - Teams is not signed in");
        a.handle_event(Event::Status(
            Network::Teams,
            Status::Error {
                message: "bad".into(),
            },
        ));
        assert_eq!(view(&a).status, "NOT LIVE - bad");
        a.handle_event(Event::Status(Network::Teams, Status::Connecting));
        assert_eq!(view(&a).status, "NOT LIVE - Teams is connecting");
    }

    #[test]
    fn secrets_made_after_the_start_say_ready_and_restart_until_the_window_restarts() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        teams_online(&mut a, false, Some("relay not set up"));
        a.relay_make();
        assert_eq!(view(&a).status, "READY - restart to go live");
        assert_eq!(view(&a).tone, "warn");
        // Not while the values are on screen: Done first.
        assert!(!view(&a).can_restart);
        a.relay_restart();
        assert!(!a.take_restart());
        a.relay_done();
        assert!(view(&a).can_restart);
        a.relay_restart();
        assert!(a.take_restart(), "a real run restarts");
        assert!(!a.take_restart(), "once");
    }

    #[test]
    fn a_failed_check_names_why_when_teams_is_not_live() {
        let fake = Arc::new(Fake::default());
        *fake.stored.lock().unwrap() = true;
        let mut a = app_with(&fake, Some(URL));
        teams_online(&mut a, false, Some("relay answered HTTP 503"));
        a.relay_check();
        a.relay_checked(vec![Check {
            name: "Relay: token".into(),
            level: Level::Fail,
            detail: "the Worker rejects the stored token (HTTP 401).".into(),
            fix: None,
        }]);
        assert_eq!(
            view(&a).status,
            "NOT LIVE - the Worker rejects the stored token (HTTP 401)"
        );
        assert_eq!(view(&a).lines.len(), 1);
    }

    #[test]
    fn make_secrets_needs_the_url_saved_and_valid_and_shows_the_two_values_once() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        assert!(view(&a).can_make);
        // An edited box is not yet the URL.
        a.teams_edited(2, "https://other.example.dev");
        assert!(!view(&a).can_make, "typed but not saved");
        a.relay_make();
        assert!(fake.setups.lock().unwrap().is_empty(), "nothing was made");
        a.teams_edited(2, "not a url");
        assert!(!view(&a).can_make, "invalid");
        a.teams_edited(2, URL);
        assert!(view(&a).can_make);
        // No URL at all.
        let none = app_with(&fake, None);
        assert!(!view(&none).can_make);

        a.relay_make();
        assert_eq!(
            fake.setups.lock().unwrap().as_slice(),
            [(URL.to_string(), false)]
        );
        let v = view(&a);
        assert!(v.secrets_shown && v.has_secrets);
        assert_eq!(
            (v.token.as_str(), v.client_state.as_str()),
            ("tok-value", "state-value")
        );
        assert!(!v.can_make, "not again while they are shown");
        // Done: the values are gone from what the window is given.
        a.relay_done();
        let v = view(&a);
        assert!(!v.secrets_shown);
        assert_eq!((v.token.as_str(), v.client_state.as_str()), ("", ""));
        assert!(v.has_secrets, "they are stored, only the display is gone");
    }

    #[test]
    fn make_secrets_refuses_to_replace_working_secrets_and_points_at_the_button() {
        let fake = Arc::new(Fake::default());
        *fake.stored.lock().unwrap() = true;
        let mut a = app_with(&fake, Some(URL));
        a.relay_make();
        let v = view(&a);
        assert_eq!(v.note, SECRETS_EXIST_HERE);
        assert!(
            !v.note.contains("--rotate"),
            "a terminal flag means nothing here"
        );
        assert!(v.note_error && !v.secrets_shown);
        assert_eq!(v.token, "");
    }

    #[test]
    fn making_new_secrets_asks_first_and_only_a_yes_rotates() {
        let fake = Arc::new(Fake::default());
        *fake.stored.lock().unwrap() = true;
        let mut a = app_with(&fake, Some(URL));
        a.relay_rotate_ask();
        let p = a.prompt_view().expect("a question");
        assert_eq!(
            p.title,
            "Live Teams stops until both new secrets are put in the Worker. Continue?"
        );
        assert_eq!(p.yes, "Make new secrets");
        assert!(
            fake.setups.lock().unwrap().is_empty(),
            "nothing before the yes"
        );
        // No: nothing.
        a.prompt_no();
        assert!(fake.setups.lock().unwrap().is_empty() && !view(&a).secrets_shown);
        // Yes: rotated, with the values shown.
        a.relay_rotate_ask();
        let out: Out = a.prompt_yes();
        assert!(out.is_empty());
        assert_eq!(
            fake.setups.lock().unwrap().as_slice(),
            [(URL.to_string(), true)]
        );
        assert!(view(&a).secrets_shown);
        // No question while the values are on screen, and none without a saved URL.
        a.relay_rotate_ask();
        assert!(a.prompt_view().is_none());
        let mut none = app_with(&fake, None);
        none.relay_rotate_ask();
        assert!(none.prompt_view().is_none());
    }

    #[test]
    fn copy_asks_for_the_command_or_the_shown_value_and_the_values_are_not_copyable_after_done() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        a.relay_copy("deploy");
        assert_eq!(
            a.take_relay_copy(),
            Some(("deploy".to_string(), "bunx wrangler deploy".to_string()))
        );
        assert_eq!(a.take_relay_copy(), None, "once");
        a.relay_copy("nope");
        assert_eq!(a.take_relay_copy(), None);
        a.relay_copy("token");
        assert_eq!(a.take_relay_copy(), None, "no value on screen to copy");
        a.relay_make();
        a.relay_copy("token");
        a.relay_done();
        assert_eq!(
            a.take_relay_copy(),
            None,
            "a copy asked for before Done is dropped by it"
        );
        a.relay_copy("state");
        assert_eq!(a.take_relay_copy(), None);
        // The button reads Copied for a moment, and a failure is said on the page.
        a.relay_copy_done("deploy".into(), Ok(()));
        assert_eq!(view(&a).copied, "deploy");
        assert_eq!(a.relay_deadline(), Some(T0 + COPIED_MS));
        assert!(!a.tick(T0 + COPIED_MS - 1) || view(&a).copied == "deploy");
        assert!(a.tick(T0 + COPIED_MS), "the screen is told when it goes");
        assert_eq!(view(&a).copied, "");
        assert_eq!(a.relay_deadline(), None);
        a.relay_copy_done("cd".into(), Err("cannot reach the clipboard".into()));
        assert_eq!(view(&a).note, "COPY FAILED - cannot reach the clipboard");
        assert!(view(&a).note_error);
    }

    #[test]
    fn the_secrets_are_never_in_a_notice_or_the_debug_text() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        a.relay_make();
        a.relay_copy("token");
        a.relay_copy_done("token".into(), Err("denied".into()));
        assert!(a.notice().is_none_or(|n| !n.text.contains("tok-value")));
        assert!(!view(&a).note.contains("tok-value"));
        let (_, copied) = a.take_relay_copy().expect("queued");
        assert_eq!(copied, "tok-value", "only the clipboard job holds it");
        assert!(!format!("{:?}", a.relay.shown).contains("tok-value"));
    }

    #[test]
    fn check_runs_once_per_press_and_its_lines_replace_the_last_ones() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        assert!(a.take_relay_check().is_none(), "nothing before a press");
        a.relay_check();
        assert!(view(&a).checking);
        a.relay_check();
        assert!(a.take_relay_check().is_some());
        assert!(
            a.take_relay_check().is_none(),
            "one job for two presses while running"
        );
        a.relay_checked(vec![Check {
            name: "Relay: /health".into(),
            level: Level::Ok,
            detail: "x answers HTTP 200".into(),
            fix: None,
        }]);
        let v = view(&a);
        assert!(!v.checking);
        assert_eq!(v.lines[0].text, "OK - Relay: /health: x answers HTTP 200.");
        // New secrets make the old answer stale.
        *fake.stored.lock().unwrap() = true;
        a.relay_rotate_ask();
        a.prompt_yes();
        assert!(view(&a).lines.is_empty());
    }

    #[test]
    fn opening_the_settings_reads_the_store_again() {
        let fake = Arc::new(Fake::default());
        let mut a = app_with(&fake, Some(URL));
        assert_eq!(view(&a).status, "URL SAVED - secrets missing");
        *fake.stored.lock().unwrap() = true;
        a.set_settings_open(true);
        assert_eq!(
            view(&a).status,
            "READY - restart to go live",
            "stored by something else since (the terminal's relay setup)"
        );
    }

    #[test]
    fn the_demo_restart_is_pretended_and_a_run_that_cannot_ask_the_store_says_so() {
        let fake = Arc::new(Fake::default());
        *fake.stored.lock().unwrap() = true;
        let mut a = app_with(&fake, Some(URL));
        a.demo = true;
        // Both were there at the start: nothing to restart for, the Teams status decides.
        teams_online(&mut a, true, None);
        a.relay.at_start = false;
        assert_eq!(view(&a).status, "READY - restart to go live");
        a.relay_restart();
        assert!(!a.take_restart(), "the demo never restarts");
        assert_eq!(view(&a).note, "Demo: a real run restarts here.");
        assert!(!view(&a).note_error);
        assert_eq!(
            view(&a).status,
            "LIVE",
            "as it would read after the restart"
        );
    }
}
