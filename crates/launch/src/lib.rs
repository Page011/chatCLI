//! Start-up and shutdown every chatcli front end shares: the one-instance lock, settings, the
//! store and media cache, the two network backends (or the demo's fake ones), desktop
//! notifications, and stopping it all cleanly. The terminal app and the window app both start a
//! [`Session`], hand its parts to their UI, then run its [`Stop`].

pub mod relay;
pub mod toast;

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chatcli_core::media::{self, MediaCache};
use chatcli_core::model::{Command, CommandTx, EventRx, Network};
use chatcli_core::runtime::{BackendCtx, NoNotifier, StartupNotice, UiCtx};
use chatcli_core::settings::{self, SettingsProblem, Severity};
use chatcli_core::store::Store;
use chatcli_core::{lock, log, paths, Result};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Backends get this long to clean up (Teams deletes its Graph subscription) after the UI exits.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// What a second chatcli (terminal or window) says while another one runs.
pub const ALREADY_RUNNING: &str = "chatcli is already running";

/// How long a chatcli the window app started itself waits for its parent to let go of the
/// instance lock: the parent stops its backends first (up to `SHUTDOWN_WAIT`), so the hand-over
/// must outlast that, but never hang for ever.
pub const HAND_OVER_WAIT: Duration = Duration::from_secs(5);

/// How often a waiting start looks at the lock again.
const LOCK_RETRY: Duration = Duration::from_millis(100);

/// What a command that changes sign-in state says when the full client holds the lock.
pub const COMMAND_BLOCKED: &str =
    "chatcli is running: quit it (Ctrl+C or :quit), then run this command again.";

/// Holds an exclusive OS file lock while this chatcli runs, so a second one stops. The terminal
/// app and the window app share it: both would link the same WhatsApp device and refresh the
/// same Teams token. The OS frees the lock when the process dies, so a crash never leaves a stale
/// lock.
pub fn single_instance() -> Result<File> {
    instance_lock(&paths::data_dir()?.join("chatcli.lock"))
}

/// [`single_instance`] for a chatcli that the window app's "Restart now" started: the old process
/// is still stopping, so a held lock is looked at again for up to `wait` before it counts as
/// "already running". A lock held by someone else for longer still gives that answer.
pub fn single_instance_waiting(wait: Duration) -> Result<File> {
    instance_lock_waiting(&paths::data_dir()?.join("chatcli.lock"), wait)
}

fn instance_lock_waiting(path: &Path, wait: Duration) -> Result<File> {
    let until = std::time::Instant::now() + wait;
    loop {
        match instance_lock(path) {
            Err(e) if e == ALREADY_RUNNING && std::time::Instant::now() < until => {
                std::thread::sleep(LOCK_RETRY);
            }
            other => return other,
        }
    }
}

fn instance_lock(path: &Path) -> Result<File> {
    match lock::try_acquire(path) {
        Ok(Some(file)) => Ok(file),
        Ok(None) => Err(ALREADY_RUNNING.to_string()),
        Err(e) => {
            // No access or a read-only folder is a different problem the user must see.
            let text = lock_error(&e, path);
            log::error("app", &text);
            Err(text)
        }
    }
}

/// The lock for a command that reads or writes the shared sign-in (`teams login`, `relay setup`,
/// ...). A running client may be mid token refresh: a logout in between would delete the
/// credential and the refresh would then store a new one, so the sign-in would come back after
/// "Signed out". Held for the whole command.
pub fn lock_for_command() -> Result<File> {
    single_instance().map_err(|e| command_lock_message(&e))
}

/// Pure so the wording is tested: only "already running" changes, other lock errors pass through.
fn command_lock_message(e: &str) -> String {
    if e == ALREADY_RUNNING {
        COMMAND_BLOCKED.to_string()
    } else {
        e.to_string()
    }
}

/// The message for a lock file that could not be opened at all (not "already running"). Pure, so
/// its test never writes to the real log.
fn lock_error(e: &std::io::Error, path: &Path) -> String {
    let dir = path.parent().unwrap_or(path).display();
    format!("Cannot create chatcli.lock in {dir}: {e}. Check the folder is writable.")
}

/// One start-up notice per `settings.toml` problem from core. A front end may add its own
/// problems (the terminal app's `[keys]` and `[theme]`) and fold them into one notice line.
pub fn startup_notices(problems: &[SettingsProblem]) -> Vec<StartupNotice> {
    problems
        .iter()
        .map(|p| StartupNotice {
            text: p.text(),
            is_error: p.severity == Severity::Error,
        })
        .collect()
}

/// Start-up upkeep: age and size eviction of the media cache, and old pasted pictures. A failure
/// is logged and never stops the client.
fn housekeeping(cache: &MediaCache) {
    let now = chrono::Utc::now().timestamp_millis();
    if let Err(e) = cache.evict(now) {
        log::error("app", &format!("media cache cleanup failed: {e}"));
    }
    if let Err(e) = media::clean_temp(now) {
        log::error("app", &format!("temp folder cleanup failed: {e}"));
    }
}

/// What the demo's own settings file starts with: the tour starts from the defaults, a plain
/// demo from a copy of the user's file (`real` = its text, None when missing), so themes, layout
/// and keys can be tried. Pure.
fn demo_settings_text(tour: bool, real: Option<String>) -> String {
    if tour {
        String::new()
    } else {
        real.unwrap_or_default()
    }
}

/// A started chatcli: what its UI needs (`ctx`, the backend `events`, one command sender per
/// network) and how to stop it. The UI takes the first three; [`Stop::run`] runs after the UI
/// returns.
pub struct Session {
    pub ctx: UiCtx,
    pub events: EventRx,
    pub commands: HashMap<Network, CommandTx>,
    pub stop: Stop,
}

impl Session {
    /// The real thing: settings, the store, the media cache (cleaned up first) and the Teams and
    /// WhatsApp backends. Call inside a tokio runtime, while holding [`single_instance`].
    pub fn live() -> Result<Session> {
        let report = settings::load();
        let settings = Arc::new(report.settings.clone());
        let db = paths::store_db()?;
        // The UI's connection opens first: it runs the schema migration once, before the two
        // backends open theirs.
        let ui_store = Store::open(&db)?;
        let cache = MediaCache::open(&paths::media_dir()?, &settings.media)?;
        housekeeping(&cache);

        let (events_tx, events) = mpsc::unbounded_channel();
        let (teams_tx, teams_rx) = mpsc::unbounded_channel();
        let (wa_tx, wa_rx) = mpsc::unbounded_channel();
        let mut commands = HashMap::new();
        commands.insert(Network::Teams, teams_tx.clone());
        commands.insert(Network::WhatsApp, wa_tx.clone());
        // One connection per task: each backend and the UI own their Store.
        let backend_ctx = |store: Store| BackendCtx {
            store,
            settings: settings.clone(),
            media: cache.clone(),
        };
        let teams = tokio::spawn(chatcli_teams::run(
            backend_ctx(Store::open(&db)?),
            teams_rx,
            events_tx.clone(),
        ));
        let whatsapp = tokio::spawn(chatcli_whatsapp::run(
            backend_ctx(Store::open(&db)?),
            wa_rx,
            events_tx,
        ));

        let ctx = UiCtx {
            settings,
            startup_notices: startup_notices(&report.problems),
            store: ui_store,
            media: cache,
            notifier: toast::system_notifier(),
            demo: false,
            settings_path: (!report.path.as_os_str().is_empty()).then(|| report.path.clone()),
            tour: false,
        };
        Ok(Session {
            ctx,
            events,
            commands,
            stop: Stop(StopKind::Live {
                senders: vec![teams_tx, wa_tx],
                tasks: vec![teams, whatsapp],
            }),
        })
    }

    /// The demo keeps its messages in memory and its media cache and `settings.toml` copy in a
    /// temp folder that [`Stop::run`] deletes. It only ever reads the real `settings.toml`:
    /// changes made on the settings screen go to the copy. It never touches the real store, the
    /// real cache or the network, and needs no instance lock. Call inside a tokio runtime.
    pub fn demo(tour: bool) -> Result<Session> {
        let real_path = settings::load().path;
        let dir = std::env::temp_dir().join(format!("chatcli-demo-{}", std::process::id()));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let real = std::fs::read_to_string(&real_path).ok();
        let copy = dir.join("settings.toml");
        std::fs::write(&copy, demo_settings_text(tour, real))
            .map_err(|e| format!("cannot write {}: {e}", copy.display()))?;
        let report = settings::load_from(&copy);
        let mut shown = report.settings.clone();
        // The demo's sticker library is its own: a few made-up pictures in the temp folder, never
        // the folder the user's own settings name.
        shown.gui.sticker_dir = String::new();
        if let Err(e) = chatcli_client::demo::write_demo_stickers(&dir.join("stickers")) {
            log::error("app", &format!("demo stickers not written: {e}"));
        }
        let settings = Arc::new(shown);
        let cache = MediaCache::open(&dir.join("media"), &settings.media)?;
        let store = Store::open_in_memory()?;
        let (events, commands) = chatcli_client::demo::spawn(store.clone(), cache.clone());
        let ctx = UiCtx {
            settings,
            startup_notices: startup_notices(&report.problems),
            store,
            media: cache,
            notifier: Arc::new(NoNotifier),
            demo: true,
            settings_path: Some(copy),
            tour,
        };
        Ok(Session {
            ctx,
            events,
            commands,
            stop: Stop(StopKind::Demo { dir }),
        })
    }
}

/// Stops what a [`Session`] started. Run it after the UI has returned.
pub struct Stop(StopKind);

enum StopKind {
    Live {
        senders: Vec<CommandTx>,
        tasks: Vec<JoinHandle<()>>,
    },
    Demo {
        dir: PathBuf,
    },
}

impl Stop {
    /// Live: asks each backend to shut down and waits up to 5 s for them (Teams deletes its
    /// Graph subscription). Demo: deletes the temp folder.
    pub async fn run(self) {
        match self.0 {
            StopKind::Live { senders, tasks } => {
                for tx in &senders {
                    let _ = tx.send(Command::Shutdown);
                }
                let joined = tokio::time::timeout(SHUTDOWN_WAIT, async {
                    for task in tasks {
                        let _ = task.await;
                    }
                })
                .await;
                if joined.is_err() {
                    log::error("app", "a backend did not stop within 5 s");
                }
            }
            StopKind::Demo { dir } => {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Error;

    #[test]
    fn an_unopenable_lock_file_names_the_folder() {
        let p = Path::new("data/chatcli.lock");
        let text = lock_error(&Error::from_raw_os_error(5), p);
        assert!(
            text.starts_with("Cannot create chatcli.lock in data"),
            "{text}"
        );
    }

    #[test]
    fn a_second_instance_is_refused_until_the_first_ends() {
        let dir = std::env::temp_dir().join(format!("chatcli-launch-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chatcli.lock");
        let first = instance_lock(&path).expect("the first instance gets the lock");
        assert_eq!(instance_lock(&path).unwrap_err(), ALREADY_RUNNING);
        drop(first);
        assert!(
            instance_lock(&path).is_ok(),
            "the lock is free once the first one ends"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restarted_start_waits_for_the_lock_and_still_refuses_a_real_second_instance() {
        let dir = std::env::temp_dir().join(format!("chatcli-launch-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chatcli.lock");
        let first = instance_lock(&path).expect("the parent holds the lock");
        // The parent lets go a moment later: the start that waits gets it, with no complaint.
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(first);
        });
        let began = std::time::Instant::now();
        let got = instance_lock_waiting(&path, HAND_OVER_WAIT);
        assert!(got.is_ok(), "{got:?}");
        assert!(
            began.elapsed() >= Duration::from_millis(300) && began.elapsed() < HAND_OVER_WAIT,
            "it waited for the hand-over, not the whole allowance: {:?}",
            began.elapsed()
        );
        letting_go.join().unwrap();
        // Held by someone who never lets go: the wait ends with the usual answer.
        let began = std::time::Instant::now();
        assert_eq!(
            instance_lock_waiting(&path, Duration::from_millis(300)).unwrap_err(),
            ALREADY_RUNNING
        );
        assert!(began.elapsed() >= Duration::from_millis(300));
        // No wait at all is the plain check.
        assert_eq!(
            instance_lock_waiting(&path, Duration::ZERO).unwrap_err(),
            ALREADY_RUNNING
        );
        drop(got);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_demo_settings_copy_is_the_users_file_or_empty_for_the_tour() {
        let real = || {
            Some(
                "[layout]
density = \"compact\"
"
                .to_string(),
            )
        };
        assert_eq!(demo_settings_text(true, real()), "");
        assert_eq!(demo_settings_text(false, real()), real().unwrap());
        assert_eq!(demo_settings_text(false, None), "");
    }

    #[test]
    fn a_command_blocked_by_the_client_says_what_to_do() {
        assert_eq!(command_lock_message(ALREADY_RUNNING), COMMAND_BLOCKED);
        assert_eq!(
            command_lock_message("Cannot create chatcli.lock in x: denied."),
            "Cannot create chatcli.lock in x: denied."
        );
    }

    #[test]
    fn each_settings_problem_becomes_one_notice_with_its_severity() {
        let report = settings::parse(
            "[layout]\ndensity = \"tiny\"\n[teams]\nfiles_reed = true\n",
            Path::new("settings.toml"),
        );
        let notices = startup_notices(&report.problems);
        assert_eq!(notices.len(), 2);
        assert!(notices[0].is_error && notices[0].text.contains("[layout] density"));
        assert!(!notices[1].is_error && notices[1].text.contains("unknown setting"));
    }

    #[tokio::test]
    async fn the_demo_session_starts_and_its_stop_deletes_the_temp_folder() {
        let session = Session::demo(true).expect("demo starts");
        assert!(session.ctx.demo && session.ctx.tour);
        assert_eq!(session.commands.len(), Network::ALL.len());
        let dir = session
            .ctx
            .settings_path
            .clone()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(dir.is_dir());
        session.stop.run().await;
        assert!(!dir.exists(), "the demo leaves nothing behind");
    }
}
