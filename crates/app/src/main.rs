//! chatcli entry point. No arguments: the full-screen client. Otherwise a subcommand.

mod cli;
mod doctor;

use std::io::IsTerminal;

use chatcli_core::{log, Result};
use chatcli_launch::{lock_for_command, single_instance, Session};

fn require_terminal() -> Result<()> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        Ok(())
    } else {
        Err("chatcli needs an interactive terminal: run it from Windows Terminal or a console window.".to_string())
    }
}

/// The options of the full-screen client: `chatcli [--demo] [--tour]`, any order.
#[derive(Debug, Default, PartialEq, Eq)]
struct RunArgs {
    demo: bool,
    /// `--tour`: the guided tour. Implies the demo.
    tour: bool,
}

/// None = these arguments are not the full-screen client's (a subcommand, or a typo: the usage
/// text is printed).
fn parse_run_args(args: &[&str]) -> Option<RunArgs> {
    let mut out = RunArgs::default();
    for arg in args {
        match *arg {
            "--demo" => out.demo = true,
            "--tour" => {
                out.tour = true;
                out.demo = true;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Runs the terminal app on a live or demo session, then stops the session.
async fn run_terminal(session: Session) -> Result<()> {
    let Session {
        ctx,
        events,
        commands,
        stop,
    } = session;
    let result = chatcli_tui::run(ctx, events, commands).await;
    stop.run().await;
    result
}

fn fail(e: &str) -> ! {
    log::error("app", e);
    eprintln!("error: {e}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["--version"] = args.as_slice() {
        println!("chatcli {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let ["--help"] | ["-h"] | ["help"] = args.as_slice() {
        for line in cli::USAGE {
            println!("{line}");
        }
        println!("{}", cli::log_line());
        return;
    }
    if let Some(run) = parse_run_args(&args) {
        if let Err(e) = require_terminal() {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        // The demo needs no lock: it never touches the real store or the network.
        let _lock = (!run.demo).then(|| {
            single_instance().unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            })
        });
        let session = if run.demo {
            Session::demo(run.tour)
        } else {
            Session::live()
        };
        let result = match session {
            Ok(session) => run_terminal(session).await,
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            fail(&e);
        }
        return;
    }
    // Commands that touch the shared sign-in or the media cache hold the same lock as the full
    // client, so they never run beside it.
    let _lock = if cli::needs_instance_lock(&args) {
        Some(lock_for_command().unwrap_or_else(|e| fail(&e)))
    } else {
        None
    };
    match cli::run(&args).await {
        Some(Ok(())) => {}
        Some(Err(e)) => fail(&e),
        None => {
            for line in cli::USAGE {
                eprintln!("{line}");
            }
            eprintln!("{}", cli::log_line());
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_args_accept_the_flags() {
        assert_eq!(parse_run_args(&[]), Some(RunArgs::default()));
        assert_eq!(
            parse_run_args(&["--demo"]),
            Some(RunArgs {
                demo: true,
                tour: false
            })
        );
    }

    #[test]
    fn the_tour_flag_implies_the_demo_in_any_order() {
        let tour = Some(RunArgs {
            demo: true,
            tour: true,
        });
        assert_eq!(parse_run_args(&["--tour"]), tour);
        assert_eq!(parse_run_args(&["--demo", "--tour"]), tour);
        assert_eq!(parse_run_args(&["--tour", "--demo"]), tour);
        assert_eq!(parse_run_args(&["--tour", "extra"]), None);
    }

    #[test]
    fn run_args_reject_everything_else() {
        // Key presets are gone, and with them `--keys`.
        assert_eq!(parse_run_args(&["--keys"]), None);
        assert_eq!(parse_run_args(&["--keys", "vim"]), None);
        assert_eq!(parse_run_args(&["--demo", "extra"]), None);
        assert_eq!(parse_run_args(&["doctor"]), None);
        assert_eq!(parse_run_args(&["teams", "login"]), None);
    }
}
