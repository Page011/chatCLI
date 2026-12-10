//! chatcli's window client: Teams and WhatsApp in one window, on the same shared crates as the
//! terminal app. `chatcli-gui` runs the real thing, `chatcli-gui --demo` runs on fake backends.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod attach;
mod audio;
mod away;
mod bind;
mod clip;
mod clock;
mod colours;
mod compose;
mod dialog;
mod driver;
#[cfg(test)]
mod e2e;
mod emoji;
mod find;
mod markup;
mod motion;
mod pics;
mod prefs;
mod qr;
mod relay;
mod room;
mod shot;
mod stickers;
mod switcher;
mod view;
#[cfg(windows)]
mod winicon;
mod winstate;

use chatcli_core::log;
use chatcli_launch::{single_instance, single_instance_waiting, Session, HAND_OVER_WAIT};
use driver::Exit;
use slint::ComponentHandle;

mod ui {
    slint::include_modules!();
}

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Live,
    Demo,
}

/// Set on the window that "Restart now" starts, so it waits for the one that is stopping to let
/// go of the instance lock instead of saying chatcli is already running.
const RESTARTED: &str = "CHATCLI_GUI_RESTARTED";

/// No arguments is the real client, `--demo` the one on fake backends. Anything else is an
/// error with the text to show.
fn parse_args(args: &[String]) -> Result<Mode, String> {
    match args {
        [] => Ok(Mode::Live),
        [a] if a == "--demo" => Ok(Mode::Demo),
        _ => Err(format!(
            "Unknown option: {}. Run chatcli-gui with no arguments, or with --demo.",
            args.join(" ")
        )),
    }
}

/// A window that says what went wrong, with a Close button, then ends the process. A windowed
/// app has no console to print to.
fn problem(message: &str, code: i32) -> ! {
    log::error("gui", message);
    let shown = ui::ProblemWindow::new().map(|w| {
        w.set_message(message.into());
        w.on_dismiss(|| {
            let _ = slint::quit_event_loop();
        });
        #[cfg(windows)]
        winicon::apply_soon(&w);
        w.run()
    });
    if shown.is_err() {
        eprintln!("{message}");
    }
    std::process::exit(code);
}

fn main() {
    log_panics();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = parse_args(&args).unwrap_or_else(|e| problem(&e, 2));
    // The demo needs no lock: it never touches the real store or the network. A window that a
    // restart started waits a few seconds for its parent's lock; any other second one does not.
    let handed_over = std::env::var_os(RESTARTED).is_some();
    let lock = (mode == Mode::Live).then(|| {
        if handed_over {
            single_instance_waiting(HAND_OVER_WAIT)
        } else {
            single_instance()
        }
        .unwrap_or_else(|e| problem(&e, 1))
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| problem(&format!("cannot start: {e}"), 1));
    let _in_runtime = rt.enter();
    let session = match mode {
        Mode::Live => Session::live(),
        Mode::Demo => Session::demo(false),
    }
    .unwrap_or_else(|e| problem(&e, 1));
    let Session {
        ctx,
        events,
        commands,
        stop,
    } = session;
    // A panic in a window callback must not skip `stop`: Teams would keep its Graph subscription.
    let result = guarded(|| driver::run(ctx, events, commands)).and_then(|r| r);
    rt.block_on(stop.run());
    match result {
        Err(e) => problem(&e, 1),
        Ok(Exit::Restart) => {
            // The backends have stopped; the lock goes before the new window asks for it.
            drop(lock);
            if let Err(e) = relaunch(&args) {
                problem(&e, 1);
            }
        }
        Ok(Exit::Closed) => {}
    }
}

/// Starts this program again with the same arguments, marked as a hand-over.
fn relaunch(args: &[String]) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("cannot restart: {e}"))?;
    std::process::Command::new(me)
        .args(args)
        .env(RESTARTED, "1")
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot restart: {e}. Start chatcli-gui again by hand."))
}

/// Runs `f`; a panic comes back as the error text instead of unwinding out of `main`, so the
/// backends are still stopped and the user is told.
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|p| {
        let what = p
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".to_string());
        format!("chatcli stopped after an error ({what}). The log file has the details.")
    })
}

/// Writes a panic to chatcli's log: a windowed app has no console, so the default message
/// would be seen by nobody.
fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        let place = info
            .location()
            .map_or_else(String::new, |l| format!(" at {}:{}", l.file(), l.line()));
        log::error("gui", &format!("panic{place}: {info}"));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_is_live_and_demo_is_demo() {
        assert_eq!(parse_args(&args(&[])), Ok(Mode::Live));
        assert_eq!(parse_args(&args(&["--demo"])), Ok(Mode::Demo));
    }

    #[test]
    fn a_panic_comes_back_as_text_and_a_normal_run_as_its_value() {
        assert_eq!(guarded(|| 7), Ok(7));
        let e = guarded(|| -> u8 { panic!("callback broke") }).unwrap_err();
        assert!(
            e.contains("callback broke") && e.contains("log file"),
            "{e}"
        );
        let e = guarded(|| -> u8 { panic!("{}", String::from("formatted")) }).unwrap_err();
        assert!(e.contains("formatted"), "{e}");
    }

    #[test]
    fn the_icon_file_holds_exactly_the_ten_sizes() {
        // The Windows exes embed this file and the window asks it for 16 px (title bar) and
        // 24 px (taskbar) at 100% scale, 30 and 36 px at 125% and 150%: a missing or swapped
        // size would show a wrong or blurry icon.
        let ico = include_bytes!("../../../assets/icon/chatcli.ico");
        assert_eq!(&ico[..4], &[0, 0, 1, 0], "not an icon file");
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        // A width byte of 0 means 256; every size is square.
        let sizes: Vec<u32> = (0..count)
            .map(|i| {
                let e = &ico[6 + 16 * i..6 + 16 * (i + 1)];
                assert_eq!(e[0], e[1], "entry {i} is not square");
                if e[0] == 0 {
                    256
                } else {
                    u32::from(e[0])
                }
            })
            .collect();
        assert_eq!(sizes, [16, 20, 24, 30, 32, 36, 48, 64, 128, 256]);
    }

    #[test]
    fn anything_else_is_an_error_naming_it() {
        for bad in [&["--tour"][..], &["--demo", "x"], &["doctor"], &["demo"]] {
            let e = parse_args(&args(bad)).unwrap_err();
            assert!(e.contains(&bad.join(" ")), "{e}");
        }
    }
}
