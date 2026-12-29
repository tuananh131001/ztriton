//! Live Jellyfin credentials for the end-to-end tests.
//!
//! Each value comes from the environment if set, otherwise from the
//! git-ignored `.env` at the repository root (see `.env.example`), so the
//! tests run the same from `cargo test`, `make test` or an editor.

#![allow(dead_code)] // each test binary includes this module and uses only part of it.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::Path;
use ztriton::jellyfin::Jellyfin;

pub struct Credentials {
    pub url: String,
    pub user: String,
    pub password: String,
}

/// Authenticate with `.env`/environment credentials when present, otherwise
/// resume the app's saved Keychain session (read-only). `Ok(None)` when
/// neither is configured, so callers can skip.
pub fn connect() -> Result<Option<Jellyfin>> {
    if let Some(credentials) = load()? {
        return Ok(Some(Jellyfin::login(&credentials.url, &credentials.user, &credentials.password)?));
    }
    connect_keychain(None)
}

/// Like [`connect`], but against `base` (for example a local test proxy),
/// reusing the same environment login or Keychain session token.
pub fn connect_to(base: &str) -> Result<Option<Jellyfin>> {
    if let Some(credentials) = load()? {
        return Ok(Some(Jellyfin::login(base, &credentials.user, &credentials.password)?));
    }
    connect_keychain(Some(base))
}

/// Like [`connect`], but for tests that write the user's watch history.
/// Those tests require explicit `.env`/environment credentials and only use
/// the app's Keychain session with `ZTRITON_ALLOW_KEYCHAIN_WRITES=1`.
pub fn connect_writable() -> Result<Option<Jellyfin>> {
    if let Some(credentials) = load()? {
        return Ok(Some(Jellyfin::login(&credentials.url, &credentials.user, &credentials.password)?));
    }
    let allowed = std::env::var("ZTRITON_ALLOW_KEYCHAIN_WRITES").is_ok_and(|value| value == "1");
    if !allowed {
        return Ok(None);
    }
    connect_keychain(None)
}

fn connect_keychain(base: Option<&str>) -> Result<Option<Jellyfin>> {
    let Some(login) = ztriton::keychain::load()? else {
        return Ok(None);
    };
    let Some(session) = login.session else {
        return Ok(None);
    };
    let base = base.unwrap_or(&login.server);
    Ok(Some(Jellyfin::resume_session(base, &session.user_id, &session.token)?))
}

/// `Ok(None)` when no server is configured, so callers can skip.
pub fn load() -> Result<Option<Credentials>> {
    let file = read_env_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".env"))?;
    let value = |key: &str| std::env::var(key).ok().or_else(|| file.get(key).cloned());
    let Some(url) = value("JELLYFIN_URL").filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    let user = value("JELLYFIN_USER").context("JELLYFIN_URL is set but JELLYFIN_USER is not")?;
    let password = value("JELLYFIN_PASSWORD").unwrap_or_default();
    Ok(Some(Credentials {
        url,
        user,
        password,
    }))
}

/// `KEY=value` lines; blank lines and `#` comments are ignored, and one pair
/// of surrounding quotes is stripped so values may contain spaces.
fn read_env_file(path: &Path) -> Result<HashMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| {
            let key = key.trim().trim_start_matches("export ").trim();
            let value = value.trim();
            let unquoted = ['"', '\''].iter().find_map(|quote| {
                value
                    .strip_prefix(*quote)
                    .and_then(|v| v.strip_suffix(*quote))
            });
            (key.to_string(), unquoted.unwrap_or(value).to_string())
        })
        .collect())
}
