//! Non-secret settings in `config.json` in the data folder.
//!
//! Every user registers their own Microsoft Entra app and deploys their own relay, so no app
//! id, tenant or URL is built into the binary. Secrets (tokens) never go here: they live in
//! Windows Credential Manager (`secrets`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Application (client) id of the user's own Entra app registration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teams_client_id: Option<String>,
    /// Directory (tenant) id or domain the app is registered in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teams_tenant_id: Option<String>,
    /// Base URL of the user's relay Worker, e.g. `https://chatcli-relay.example.workers.dev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
}

pub fn load() -> Result<Config> {
    load_from(&crate::paths::config_file()?)
}

pub fn save(config: &Config) -> Result<()> {
    save_to(&crate::paths::config_file()?, config)
}

/// A missing file is an empty config. A broken file is an error naming the file, never a
/// silent reset (that would quietly drop the user's setup).
pub fn load_from(path: &Path) -> Result<Config> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            format!(
                "{} is not valid settings JSON ({e}). Fix or delete it.",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

pub fn save_to(path: &Path, config: &Config) -> Result<()> {
    let text = serde_json::to_string_pretty(config).map_err(|e| format!("settings: {e}"))?;
    write_atomic(path, &text)
}

/// Applies Teams setup changes to `config.json` as it is on disk right now and writes it, so a
/// `chatcli teams setup` or a second window that ran since this one started is not undone. The
/// file is read again here, never the copy a screen has held since it opened. A broken file is
/// an error, never overwritten. Returns the config as it now stands, written only when a value
/// really changed.
pub fn save_changes(path: &Path, changes: &[(TeamsField, Option<String>)]) -> Result<Config> {
    let mut config = load_from(path)?;
    let mut changed = false;
    for (field, value) in changes {
        changed |= field.set(&mut config, value.clone());
    }
    if changed {
        save_to(path, &config)?;
    }
    Ok(config)
}

/// Writes a temp file then renames it, so a crash mid-write cannot leave half a file. The temp
/// file is this save's own (process id + counter, created exclusively): CLI setup commands run
/// without the instance lock, so two saves at once must never share one temp file, or one would
/// rename the other's content and the second rename would fail. The temp file is removed if
/// writing or renaming fails, and the old file is then untouched.
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    write_atomic_as(path, text, false)
}

/// `write_atomic` for a file only its owner may read: on Unix the temp file is created with
/// mode 0600, so the content is never readable by anyone else, not even before the rename.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    write_atomic_as(path, text, true)
}

fn write_atomic_as(path: &Path, text: &str, private: bool) -> Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SAVES: AtomicU64 = AtomicU64::new(0);

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy())
        .unwrap_or_default();
    let tmp = path.with_extension(format!(
        "{ext}.{}.{}.tmp",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let written = options
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", tmp.display()));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

/// 8-4-4-4-12 hex digits, the shape of every Entra id.
pub fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A tenant is a GUID or a verified domain (`contoso.onmicrosoft.com`). The value goes into
/// the sign-in URL path, so only these characters are allowed.
pub fn is_tenant(s: &str) -> bool {
    is_guid(s)
        || (s.contains('.')
            && s.len() <= 255
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
}

/// `https://host` only: no path, query or credentials. Returned without a trailing slash.
pub fn normalize_relay_url(s: &str) -> Result<String> {
    let s = s.trim().trim_end_matches('/');
    let host = s
        .strip_prefix("https://")
        .ok_or("The relay URL must start with https://")?;
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
    {
        return Err("The relay URL must be just https://<host>, with no path or query".into());
    }
    Ok(s.to_string())
}

/// One Teams setup value in `config.json`. `chatcli teams setup`, the settings screen and the
/// window app all check and store these values here, so they accept and refuse the same ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamsField {
    ClientId,
    Tenant,
    RelayUrl,
}

impl TeamsField {
    pub fn get(self, config: &Config) -> Option<&str> {
        match self {
            Self::ClientId => config.teams_client_id.as_deref(),
            Self::Tenant => config.teams_tenant_id.as_deref(),
            Self::RelayUrl => config.relay_url.as_deref(),
        }
    }

    /// The value as it is stored, or the sentence to show. A blank value is refused here:
    /// clearing a field is `set(config, None)`.
    pub fn check(self, value: &str) -> Result<String> {
        let value = value.trim();
        match self {
            Self::ClientId if is_guid(value) => Ok(value.to_string()),
            Self::ClientId => Err(format!(
                "'{value}' is not an Application (client) ID: expected 8-4-4-4-12 hex digits"
            )),
            Self::Tenant if is_tenant(value) => Ok(value.to_string()),
            Self::Tenant => Err(format!(
                "'{value}' is not a Directory (tenant) ID or domain"
            )),
            Self::RelayUrl => normalize_relay_url(value),
        }
    }

    /// Stores a value that passed `check` (or None to clear it). True when it changed.
    pub fn set(self, config: &mut Config, value: Option<String>) -> bool {
        let slot = match self {
            Self::ClientId => &mut config.teams_client_id,
            Self::Tenant => &mut config.teams_tenant_id,
            Self::RelayUrl => &mut config.relay_url,
        };
        if *slot == value {
            return false;
        }
        *slot = value;
        true
    }

    /// A stored sign-in belongs to the app registration and tenant it was made with: once
    /// either id changes, the next token refresh fails. So replacing an id means signing out
    /// and in again. Setting an id for the first time, or changing the relay URL, does not.
    pub fn needs_new_sign_in(self, before: Option<&str>, after: Option<&str>) -> bool {
        self != Self::RelayUrl && before.is_some() && before != after
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_and_tenant_shapes() {
        assert!(is_guid("00000000-0000-0000-0000-000000000000"));
        assert!(is_guid("aBcDeF01-2345-6789-abcd-ef0123456789"));
        assert!(!is_guid("0000000-0000-0000-0000-000000000000"));
        assert!(!is_guid("zzzzzzzz-0000-0000-0000-000000000000"));
        assert!(is_tenant("contoso.onmicrosoft.com"));
        assert!(is_tenant("00000000-0000-0000-0000-000000000000"));
        assert!(!is_tenant("contoso/../x"));
        assert!(
            !is_tenant("common"),
            "a named tenant is required, not the multi-tenant alias"
        );
    }

    #[test]
    fn save_changes_keeps_what_another_run_wrote_since() {
        let dir = std::env::temp_dir().join(format!("chatcli-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        // A second run saved a tenant after this screen read the file.
        let other = Config {
            teams_tenant_id: Some("contoso.onmicrosoft.com".into()),
            ..Config::default()
        };
        save_to(&path, &other).unwrap();
        let id = "00000000-0000-0000-0000-000000000001";
        let now = save_changes(&path, &[(TeamsField::ClientId, Some(id.into()))]).unwrap();
        assert_eq!(now.teams_client_id.as_deref(), Some(id));
        assert_eq!(
            load_from(&path).unwrap().teams_tenant_id.as_deref(),
            Some("contoso.onmicrosoft.com"),
            "the field this save did not touch survives"
        );
        // Nothing to change: the file is not rewritten.
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        save_changes(&path, &[(TeamsField::ClientId, Some(id.into()))]).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        // A broken file is an error and stays as it is.
        std::fs::write(&path, "{ broken").unwrap();
        assert!(save_changes(&path, &[(TeamsField::Tenant, None)]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_url_is_https_host_only() {
        assert_eq!(
            normalize_relay_url(" https://relay.example.workers.dev/ ").unwrap(),
            "https://relay.example.workers.dev"
        );
        assert!(normalize_relay_url("http://relay.example.dev").is_err());
        assert!(normalize_relay_url("https://relay.example.dev/path").is_err());
        assert!(normalize_relay_url("https://user:pw@relay.example.dev").is_err());
        assert!(normalize_relay_url("https://").is_err());
    }

    #[test]
    fn teams_fields_check_set_and_sign_in_rule() {
        let id = "00000000-0000-0000-0000-000000000001";
        assert_eq!(TeamsField::ClientId.check(&format!(" {id} ")).unwrap(), id);
        assert!(TeamsField::ClientId
            .check("not-a-guid")
            .unwrap_err()
            .contains("Application (client) ID"));
        assert!(TeamsField::ClientId.check("").is_err());
        assert!(TeamsField::Tenant
            .check("common")
            .unwrap_err()
            .contains("tenant"));
        assert_eq!(
            TeamsField::RelayUrl
                .check("https://relay.example.dev/")
                .unwrap(),
            "https://relay.example.dev"
        );

        let mut c = Config::default();
        assert!(TeamsField::ClientId.set(&mut c, Some(id.into())));
        assert!(!TeamsField::ClientId.set(&mut c, Some(id.into())));
        assert_eq!(TeamsField::ClientId.get(&c), Some(id));
        assert!(TeamsField::ClientId.set(&mut c, None));
        assert_eq!(c, Config::default());

        let other = "00000000-0000-0000-0000-000000000002";
        assert!(!TeamsField::ClientId.needs_new_sign_in(None, Some(id)));
        assert!(!TeamsField::ClientId.needs_new_sign_in(Some(id), Some(id)));
        assert!(TeamsField::ClientId.needs_new_sign_in(Some(id), Some(other)));
        assert!(TeamsField::Tenant.needs_new_sign_in(Some("a.example"), None));
        assert!(
            !TeamsField::RelayUrl.needs_new_sign_in(Some("https://a.dev"), Some("https://b.dev"))
        );
    }

    #[test]
    fn missing_file_is_empty_broken_file_is_an_error_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("chatcli-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_from(&path).unwrap(), Config::default());
        let config = Config {
            teams_client_id: Some("00000000-0000-0000-0000-000000000001".into()),
            teams_tenant_id: Some("contoso.onmicrosoft.com".into()),
            relay_url: None,
        };
        save_to(&path, &config).unwrap();
        assert_eq!(load_from(&path).unwrap(), config);
        std::fs::write(&path, "{ not json").unwrap();
        assert!(load_from(&path)
            .unwrap_err()
            .contains("not valid settings JSON"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_saves_never_share_a_temp_file_and_leave_none_behind() {
        let dir = std::env::temp_dir().join(format!("chatcli-config-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let config = Config {
                        relay_url: Some(format!("https://relay{i}.example.invalid")),
                        ..Config::default()
                    };
                    for _ in 0..20 {
                        save_to(&path, &config)?;
                    }
                    Ok::<(), String>(())
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap().expect("every save succeeds");
        }
        // The file is one whole config (the last writer's), never a mix.
        let loaded = load_from(&path).unwrap();
        assert!(loaded.relay_url.unwrap().starts_with("https://relay"));
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_rename_removes_its_temp_file() {
        let dir = std::env::temp_dir().join(format!("chatcli-config-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The target is a non-empty folder, so the rename cannot replace it.
        let path = dir.join("config.json");
        std::fs::create_dir_all(path.join("inner")).unwrap();
        assert!(save_to(&path, &Config::default()).is_err());
        let tmps = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(tmps, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
