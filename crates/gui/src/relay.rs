//! The Teams relay as the window sets it up: making the two secrets, asking whether they are
//! stored, and checking the Worker. Everything goes through [`RelayOps`], so the app and its tests
//! run on a fake and only a real start touches the credential store and `config.json`; the demo
//! has a fake of its own that writes nothing.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chatcli_core::config;
use chatcli_core::doctor::{Check, Level};
use chatcli_launch::relay as launch;

pub use chatcli_launch::relay::SECRETS_EXIST;

/// The two secrets just made, for the one time they are shown. Never printed: `Debug` hides
/// them, so a stray `{:?}` or an assertion message cannot put them in the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Made {
    pub token: String,
    pub client_state: String,
}

impl fmt::Debug for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Made(..)")
    }
}

/// What the app needs from the relay's setup. Blocking: the app runs [`check`](Self::check) on a
/// thread of its own, the rest are quick local reads and writes.
pub trait RelayOps: Send + Sync {
    /// Whether both secrets are stored.
    fn secrets_stored(&self) -> Result<bool, String>;
    /// `chatcli relay setup <url> [--rotate]`.
    fn setup(&self, url: &str, rotate: bool) -> Result<Made, String>;
    /// The relay checks of `chatcli doctor`. Slow: it asks the network.
    fn check(&self) -> Vec<Check>;
}

/// The real relay: the credential store, `config.json` and the network.
pub struct Live {
    rt: Option<tokio::runtime::Handle>,
}

impl Live {
    /// Call on a thread inside the tokio runtime, which the checks run on.
    pub fn new() -> Live {
        Live {
            rt: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

impl RelayOps for Live {
    fn secrets_stored(&self) -> Result<bool, String> {
        launch::secrets_stored()
    }

    fn setup(&self, url: &str, rotate: bool) -> Result<Made, String> {
        launch::setup(url, rotate).map(|s| Made {
            token: s.token,
            client_state: s.client_state,
        })
    }

    fn check(&self) -> Vec<Check> {
        match &self.rt {
            Some(rt) => rt.block_on(launch::check()),
            None => vec![Check {
                name: "Relay: check".to_string(),
                level: Level::Fail,
                detail: "the check could not start".to_string(),
                fix: None,
            }],
        }
    }
}

/// The demo's relay: values that look like secrets and are not, kept in memory and gone with the
/// window. It never touches the credential store or `config.json`.
#[derive(Default)]
pub struct Demo {
    stored: Mutex<bool>,
}

/// What the demo shows where the real secrets would be.
const DEMO_TOKEN: &str = "demo-token-NOT-A-SECRET-0123456789abcdefghijklmn";
const DEMO_STATE: &str = "demo-state-NOT-A-SECRET-0123456789abcdefghijklm";

/// The demo's check takes this long, so the "Checking..." state can be seen.
const DEMO_CHECK_TIME: Duration = Duration::from_millis(700);

impl Demo {
    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        // A panic while holding it leaves a plain bool: the value is still good.
        self.stored.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl RelayOps for Demo {
    fn secrets_stored(&self) -> Result<bool, String> {
        Ok(*self.lock())
    }

    fn setup(&self, url: &str, rotate: bool) -> Result<Made, String> {
        config::normalize_relay_url(url)?;
        let mut stored = self.lock();
        if *stored && !rotate {
            return Err(SECRETS_EXIST.to_string());
        }
        *stored = true;
        Ok(Made {
            token: DEMO_TOKEN.to_string(),
            client_state: DEMO_STATE.to_string(),
        })
    }

    fn check(&self) -> Vec<Check> {
        std::thread::sleep(DEMO_CHECK_TIME);
        let ok = |name: &str, detail: &str| Check {
            name: name.to_string(),
            level: Level::Ok,
            detail: detail.to_string(),
            fix: None,
        };
        vec![
            ok("Relay: secrets", "RELAY_TOKEN and CLIENT_STATE are stored"),
            ok("Relay: /health", "the demo relay answers HTTP 200"),
            ok("Relay: token", "the Worker accepts the stored token"),
        ]
    }
}

/// One result of the Check button, as one line of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// "ok", "warn" or "danger".
    pub tone: &'static str,
}

/// What the doctor's fix sentences say to do at a terminal, said as what to press here. A
/// sentence that is not recognised is shown as it is.
fn window_fix(fix: &str) -> String {
    if fix.contains("chatcli relay setup <url> --rotate") {
        "Press Make new secrets, then redo both wrangler secret put steps.".to_string()
    } else if fix.contains("chatcli relay url") {
        "Check the Relay URL above.".to_string()
    } else if fix.contains("chatcli relay setup") {
        "Press Make secrets below.".to_string()
    } else {
        fix.to_string()
    }
}

/// The lines for a Check press: `OK`, `WARN` or `FAILED`, the check, what it found, and the fix.
/// No result at all is itself a failure: the check that was asked for did not run.
pub fn lines(checks: &[Check]) -> Vec<Line> {
    if checks.is_empty() {
        return vec![Line {
            text: "FAILED - Relay: no check ran".to_string(),
            tone: "danger",
        }];
    }
    checks
        .iter()
        .map(|c| {
            let (word, tone) = match c.level {
                Level::Ok => ("OK", "ok"),
                Level::Warn => ("WARN", "warn"),
                Level::Fail => ("FAILED", "danger"),
            };
            let fix = c
                .fix
                .as_deref()
                .filter(|_| c.level != Level::Ok)
                .map(|f| format!(" {}", window_fix(f)))
                .unwrap_or_default();
            Line {
                text: format!(
                    "{word} - {}: {}.{fix}",
                    c.name,
                    c.detail.trim_end_matches('.')
                ),
                tone,
            }
        })
        .collect()
}

/// Runs `ops.check()` on a thread of its own and hands the answer to `done` there: the checks
/// ask the network, and the window must not wait for them. A panic in a check is an answer too.
pub fn run_check(ops: Arc<dyn RelayOps>, done: impl FnOnce(Vec<Check>) + Send + 'static) {
    std::thread::spawn(move || {
        let checks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ops.check()))
            .unwrap_or_else(|_| {
                chatcli_core::log::error("gui", "the relay check panicked");
                vec![Check {
                    name: "Relay: check".to_string(),
                    level: Level::Fail,
                    detail: "the check stopped".to_string(),
                    fix: None,
                }]
            });
        done(checks);
    });
}

/// The commands of the setup steps, by the key the Copy buttons send. The page shows these same
/// words (a test holds the page to them).
pub const COMMANDS: [(&str, &str); 7] = [
    ("clone", "git clone https://github.com/Page011/chatCLI.git"),
    ("cd", "cd relay"),
    ("install", "bun install"),
    ("login", "bunx wrangler login"),
    ("deploy", "bunx wrangler deploy"),
    ("put-token", "bunx wrangler secret put RELAY_TOKEN"),
    ("put-state", "bunx wrangler secret put CLIENT_STATE"),
];

/// The command a Copy button asks for.
pub fn command(key: &str) -> Option<&'static str> {
    COMMANDS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, level: Level, detail: &str, fix: Option<&str>) -> Check {
        Check {
            name: name.into(),
            level,
            detail: detail.into(),
            fix: fix.map(str::to_string),
        }
    }

    #[test]
    fn a_line_leads_with_ok_warn_or_failed_and_a_failure_carries_its_fix_in_window_words() {
        let got = lines(&[
            check("Relay: /health", Level::Ok, "x.dev answers HTTP 200", None),
            check(
                "Relay: setup",
                Level::Warn,
                "no relay URL",
                Some("chatcli relay setup <url> (README, relay setup)"),
            ),
            check(
                "Relay: token",
                Level::Fail,
                "the Worker rejects the stored token (HTTP 401)",
                Some(
                    "chatcli relay setup <url> --rotate, then redo both wrangler secret put steps.",
                ),
            ),
            check(
                "Relay: token",
                Level::Fail,
                "the relay is not reachable: timeout",
                Some("Check the relay URL: chatcli relay url <url>"),
            ),
            check(
                "Relay: /health",
                Level::Fail,
                "answered HTTP 503",
                Some("Deploy the Worker again: cd relay, then bunx wrangler deploy."),
            ),
        ]);
        let words: Vec<(&str, &str)> = got
            .iter()
            .map(|l| (l.tone, l.text.split(' ').next().unwrap_or("")))
            .collect();
        assert_eq!(
            words,
            [
                ("ok", "OK"),
                ("warn", "WARN"),
                ("danger", "FAILED"),
                ("danger", "FAILED"),
                ("danger", "FAILED")
            ]
        );
        assert_eq!(got[0].text, "OK - Relay: /health: x.dev answers HTTP 200.");
        assert!(
            got[1].text.ends_with("Press Make secrets below."),
            "{}",
            got[1].text
        );
        assert!(got[2]
            .text
            .ends_with("Press Make new secrets, then redo both wrangler secret put steps."));
        assert!(got[3].text.ends_with("Check the Relay URL above."));
        assert!(
            got[4]
                .text
                .ends_with("Deploy the Worker again: cd relay, then bunx wrangler deploy."),
            "an unknown sentence is shown as it is"
        );
        assert!(
            got.iter().all(|l| !l.text.contains("chatcli relay")),
            "no terminal command is left in a line"
        );
    }

    #[test]
    fn an_ok_check_shows_no_fix_and_no_result_at_all_is_a_failure() {
        let got = lines(&[check("a", Level::Ok, "fine", Some("never shown"))]);
        assert_eq!(got[0].text, "OK - a: fine.");
        let none = lines(&[]);
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].tone, "danger");
        assert!(none[0].text.starts_with("FAILED"));
    }

    #[test]
    fn the_demo_makes_fake_secrets_once_refuses_a_second_set_and_rotates_on_request() {
        let demo = Demo::default();
        assert_eq!(demo.secrets_stored(), Ok(false));
        let made = demo.setup("https://relay.example.dev", false).unwrap();
        assert!(made.token.contains("NOT-A-SECRET") && made.client_state.contains("NOT-A-SECRET"));
        assert_eq!(demo.secrets_stored(), Ok(true));
        assert_eq!(
            demo.setup("https://relay.example.dev", false).unwrap_err(),
            SECRETS_EXIST
        );
        assert!(demo.setup("https://relay.example.dev", true).is_ok());
        assert!(
            demo.setup("not a url", true).is_err(),
            "the URL is checked like the real one"
        );
    }

    #[test]
    fn a_made_pair_never_prints() {
        let made = Made {
            token: "tok-secret".into(),
            client_state: "state-secret".into(),
        };
        let shown = format!("{made:?} {:?}", Some(made.clone()));
        assert!(!shown.contains("secret"), "{shown}");
    }

    struct Where(std::sync::mpsc::Sender<std::thread::ThreadId>);

    impl RelayOps for Where {
        fn secrets_stored(&self) -> Result<bool, String> {
            Ok(false)
        }
        fn setup(&self, _: &str, _: bool) -> Result<Made, String> {
            Err("not here".into())
        }
        fn check(&self) -> Vec<Check> {
            let _ = self.0.send(std::thread::current().id());
            Vec::new()
        }
    }

    #[test]
    fn the_check_runs_on_a_thread_of_its_own_and_answers_there() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        run_check(Arc::new(Where(tx)), move |checks| {
            let _ = done_tx.send((std::thread::current().id(), checks.len()));
        });
        let ran = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the check ran");
        let (answered, n) = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("it answered");
        assert_ne!(ran, std::thread::current().id(), "not the calling thread");
        assert_eq!(ran, answered, "the answer comes from the same worker");
        assert_eq!(n, 0);
    }

    struct Panics;

    impl RelayOps for Panics {
        fn secrets_stored(&self) -> Result<bool, String> {
            Ok(false)
        }
        fn setup(&self, _: &str, _: bool) -> Result<Made, String> {
            Err(String::new())
        }
        fn check(&self) -> Vec<Check> {
            panic!("a bug in a check")
        }
    }

    #[test]
    fn a_check_that_panics_answers_with_a_failure() {
        let (tx, rx) = std::sync::mpsc::channel();
        run_check(Arc::new(Panics), move |checks| {
            let _ = tx.send(checks);
        });
        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("it answered");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].level, Level::Fail);
    }

    #[test]
    fn every_command_has_a_distinct_key_and_the_page_shows_its_words() {
        let page = include_str!("../ui/relay.slint");
        for (i, (key, text)) in COMMANDS.iter().enumerate() {
            assert_eq!(command(key), Some(*text));
            assert!(
                COMMANDS.iter().skip(i + 1).all(|(k, _)| k != key),
                "{key} twice"
            );
            assert!(
                page.contains(&format!("key: \"{key}\""))
                    && page.contains(&format!("text: \"{text}\"")),
                "the page does not show {key}: {text}"
            );
        }
        assert_eq!(command("nope"), None);
    }
}
