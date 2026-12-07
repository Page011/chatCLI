//! The Teams relay as a front end drives it: make the secrets, ask whether they exist, and run
//! the relay half of `chatcli doctor`. The window app uses this instead of depending on the
//! Teams crate and its network stack; the terminal app's `chatcli relay ...` commands call the
//! same functions underneath.

pub use chatcli_core::doctor::{Check, Level};
use chatcli_core::Result;
pub use chatcli_teams::relay::{RelaySecrets, SECRETS_EXIST};

/// `chatcli relay setup <url> [--rotate]`: makes the two secrets, keeps them in the credential
/// store and saves the URL to `config.json`. With working secrets already stored and no
/// `rotate` it changes nothing and fails with [`SECRETS_EXIST`].
pub fn setup(url: &str, rotate: bool) -> Result<RelaySecrets> {
    chatcli_teams::relay_setup(url, rotate)
}

/// Whether both secrets are in the credential store (their values are never read out here).
pub fn secrets_stored() -> Result<bool> {
    Ok(chatcli_teams::relay::load_secrets()?.is_some())
}

/// The relay checks of `chatcli doctor`: the URL and secrets are there, `/health` answers, and
/// the Worker accepts the stored token. Plain GETs; nothing is sent that a browser would not.
pub async fn check() -> Vec<Check> {
    // The Teams doctor runs the sign-in checks first and the relay ones last; the relay ones
    // are told apart by their name.
    chatcli_teams::doctor::checks(false)
        .await
        .into_iter()
        .filter(|c| c.name.starts_with("Relay"))
        .collect()
}
