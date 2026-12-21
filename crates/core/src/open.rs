//! Opening links and files with the OS default app. Shared by open-media, open-link, the Teams
//! file fallback and the sign-in browser. `opener` passes the argument straight to the OS (no
//! shell), so a crafted file name or URL cannot become a command line.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::media::is_blocked;
use crate::Result;

/// The trimmed URL when it is http or https with a host and has no whitespace, control or
/// backslash characters. `file:`, `javascript:`, `data:` and everything else give None.
pub fn web_url(s: &str) -> Option<String> {
    let url = s.trim();
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    // `rest` is the same length as the original after the scheme, so slice the original.
    let host = host_of(&url[url.len() - rest.len()..])?;
    (!host.is_empty()).then(|| url.to_string())
}

/// The host of a web URL for the "Open <host>? y/n" line: lowercased, as written (no IDN
/// decoding), without port or credentials. `https://good.example.invalid@example.com/` gives
/// `example.com`, the host the browser really goes to.
pub fn url_host(url: &str) -> Option<String> {
    let url = web_url(url)?;
    let rest = url.split_once("://")?.1;
    host_of(rest).map(|h| h.to_ascii_lowercase())
}

/// Authority part up to the first `/`, `?` or `#`, minus credentials and port.
fn host_of(after_scheme: &str) -> Option<String> {
    let end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host_port.starts_with('[') {
        // IPv6 literal: keep the brackets, drop the port after them.
        &host_port[..host_port.find(']').map_or(host_port.len(), |i| i + 1)]
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    (!host.is_empty()).then(|| host.to_string())
}

/// Checks the URL with `web_url`, then opens the default browser. Works with no browser
/// running (the OS starts one).
pub fn open_url(url: &str) -> Result<()> {
    let url = web_url(url).ok_or("Only http and https links can be opened.")?;
    opener::open_browser(&url).map_err(|e| {
        format!("Could not open the browser ({e}): copy the link and open it yourself.")
    })
}

/// How long a launcher may run before the open counts as done. A launcher that finds no app
/// exits within moments; one that stays is a player that started.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
const OPEN_GRACE: Duration = Duration::from_secs(3);

/// Refuses executable types ("BLOCKED: executable") and files that are not there
/// ("FILE NOT FOUND"), then opens the file with the OS default app, the path as one argument.
///
/// On Linux and the BSDs the launcher (`xdg-open`) reports "no app for this type" only through
/// its exit code, after this function has returned. `late` is then called once, from another
/// thread, with the notice text (it names the saved file). It is not called when the open
/// worked, nor on any other system.
pub fn open_file(path: &Path, late: impl FnOnce(String) + Send + 'static) -> Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    if is_blocked(name.as_deref(), None) {
        return Err("BLOCKED: executable".to_string());
    }
    if !path.is_file() {
        return Err("FILE NOT FOUND".to_string());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::env::var_os("WSL_DISTRO_NAME").is_none() && std::env::var_os("WSL_INTEROP").is_none() {
        let notice = no_app_notice(path);
        let args = [path.as_os_str().to_owned()];
        let started = watch_launcher("xdg-open", &args, OPEN_GRACE, move |failed| {
            if failed {
                late(notice);
            }
        });
        if started.is_ok() {
            return Ok(());
        }
        // xdg-open itself is missing: opener has its own list of launchers to try.
        return opener::open(path).map_err(open_error);
    }
    let _ = late;
    opener::open(path).map_err(open_error)
}

fn open_error(e: opener::OpenError) -> String {
    format!("Could not open the file ({e}): open the cache folder and find it there.")
}

/// The late notice for a file no program was found for.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn no_app_notice(path: &Path) -> String {
    let kind = match path.extension() {
        Some(ext) => format!(".{} files", ext.to_string_lossy()),
        None => "this kind of file".to_string(),
    };
    format!(
        "NO APP FOR THIS FILE - no program opens {kind} here; it is saved at {}",
        path.display()
    )
}

/// Runs `program args` with no input or output and watches it on a thread of its own. `done` is
/// called once: with `true` when it exits non-zero within `grace`, with `false` when it exits
/// zero or is still running when `grace` ends (a player that started). Err when the program
/// cannot be started, and then `done` is never called. The thread outlives `grace` only to
/// reap a launcher that stays.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn watch_launcher(
    program: &str,
    args: &[std::ffi::OsString],
    grace: Duration,
    done: impl FnOnce(bool) + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < grace {
            match child.try_wait() {
                Ok(Some(status)) => return done(!status.success()),
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => return done(false),
            }
        }
        done(false);
        let _ = child.wait();
    }))
}

/// Opens a folder in the system's file manager. A path that is not a folder is refused.
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        return Err("FOLDER NOT FOUND".to_string());
    }
    opener::open(path).map_err(|e| format!("Could not open the folder ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clean_http_and_https_urls_pass() {
        for ok in [
            "https://example.invalid",
            "http://example.invalid/path?q=1#frag",
            "  https://example.invalid/a  ",
            "HTTPS://EXAMPLE.INVALID/",
            "https://user:pw@example.com:8443/x",
            "https://[::1]:8080/",
        ] {
            assert!(web_url(ok).is_some(), "{ok:?} should pass");
        }
        for bad in [
            "",
            "example.invalid",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "ftp://example.invalid",
            "https://",
            "https:///path",
            "https://example.invalid/a b",
            "https://example.invalid/\u{7}",
            "https://example.invalid\\@evil.invalid",
            "https://@/path",
            "mailto:a@example.com",
            "//example.invalid",
            "https:example.invalid",
        ] {
            assert!(web_url(bad).is_none(), "{bad:?} must be refused");
        }
        assert_eq!(
            web_url("  https://example.invalid/a  ").as_deref(),
            Some("https://example.invalid/a"),
            "the trimmed URL is returned"
        );
    }

    #[test]
    fn host_is_the_one_the_browser_goes_to() {
        let h = |u: &str| url_host(u);
        assert_eq!(
            h("https://Example.INVALID/path").as_deref(),
            Some("example.invalid")
        );
        assert_eq!(
            h("https://example.invalid:8443/").as_deref(),
            Some("example.invalid")
        );
        assert_eq!(
            h("https://good.example.invalid@example.com/x").as_deref(),
            Some("example.com"),
            "credentials never hide the real host"
        );
        assert_eq!(h("https://[::1]:80/").as_deref(), Some("[::1]"));
        assert_eq!(
            h("https://xn--bcher-kva.example/").as_deref(),
            Some("xn--bcher-kva.example")
        );
        assert_eq!(
            h("https://example.invalid?x=1").as_deref(),
            Some("example.invalid")
        );
        assert_eq!(h("javascript:alert(1)"), None);
    }

    /// Stand-in launcher: a shell command that ends with `code` after `secs` seconds.
    fn stand_in(secs: u32, code: i32) -> (&'static str, Vec<std::ffi::OsString>) {
        if cfg!(windows) {
            let line = format!("ping -n {} 127.0.0.1 >nul & exit {code}", secs + 1);
            ("cmd", vec!["/C".into(), line.into()])
        } else {
            (
                "sh",
                vec!["-c".into(), format!("sleep {secs}; exit {code}").into()],
            )
        }
    }

    fn watch(secs: u32, code: i32, grace_ms: u64) -> bool {
        let (prog, args) = stand_in(secs, code);
        let (tx, rx) = std::sync::mpsc::channel();
        watch_launcher(
            prog,
            &args,
            Duration::from_millis(grace_ms),
            move |failed| {
                let _ = tx.send(failed);
            },
        )
        .expect("the stand-in starts");
        rx.recv_timeout(Duration::from_secs(20))
            .expect("done is called")
    }

    #[test]
    fn a_launcher_that_exits_non_zero_in_time_is_a_failed_open() {
        assert!(watch(0, 3, 15_000));
    }

    #[test]
    fn a_launcher_that_exits_zero_is_an_open() {
        assert!(!watch(0, 0, 15_000));
    }

    #[test]
    fn a_launcher_still_running_after_the_grace_is_an_open_and_not_waited_for() {
        let t = Instant::now();
        // Would exit non-zero after 4 s, but the grace ends first.
        assert!(!watch(4, 1, 300));
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "done came at the end of the grace"
        );
    }

    #[test]
    fn a_program_that_is_not_there_cannot_be_watched() {
        let r = watch_launcher(
            "chatcli-no-such-launcher",
            &[],
            Duration::from_millis(50),
            |_| panic!("done must not be called"),
        );
        assert!(r.is_err());
    }

    #[test]
    fn the_late_notice_names_the_kind_and_the_saved_path() {
        let n = no_app_notice(Path::new("/cache/voice.ogg"));
        assert!(n.starts_with("NO APP FOR THIS FILE - "), "{n}");
        assert!(n.contains(".ogg files") && n.contains("voice.ogg"), "{n}");
        assert!(no_app_notice(Path::new("/cache/voice")).contains("this kind of file"));
    }

    #[test]
    fn open_file_refuses_blocked_and_missing_without_launching_anything() {
        assert_eq!(
            open_file(Path::new("Z:/nowhere/setup.exe"), |_| {}).unwrap_err(),
            "BLOCKED: executable"
        );
        assert_eq!(
            open_file(Path::new("Z:/nowhere/run.PS1"), |_| {}).unwrap_err(),
            "BLOCKED: executable"
        );
        assert_eq!(
            open_file(Path::new("Z:/nowhere/report.pdf"), |_| {}).unwrap_err(),
            "FILE NOT FOUND"
        );
        // A folder is not a file either.
        assert_eq!(
            open_file(&std::env::temp_dir(), |_| {}).unwrap_err(),
            "FILE NOT FOUND"
        );
        assert!(open_url("file:///C:/x.exe").is_err());
    }
}
