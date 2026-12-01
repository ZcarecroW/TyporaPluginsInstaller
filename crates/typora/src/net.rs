//! The plugin system's releases on GitHub: the newest one, its archive, and the changelog.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pluginkeeper_core::release::{self, PLUGIN_SYSTEM, PLUGIN_SYSTEM_CHANGELOG, PLUGIN_SYSTEM_ZIP, Release};
use pluginkeeper_winsys::http::{self, Get};
use pluginkeeper_winsys::update::user_agent;

use crate::files::MAX_ARCHIVE_BYTES;

const MAX_RELEASE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CHANGELOG_BYTES: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

/// The plugin system's newest published release. `current` is this app's version (user agent).
pub fn latest(current: &str) -> Result<Release, String> {
    let body = http::fetch(&PLUGIN_SYSTEM.latest_api(), &user_agent(current), http::GITHUB_API, MAX_RELEASE_BYTES, TIMEOUT)?;
    release::parse_release(&body, PLUGIN_SYSTEM, &[PLUGIN_SYSTEM_ZIP], |_| Vec::new())
}

/// The release's archive, in memory.
pub fn archive(release: &Release, current: &str, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let asset = release.asset(PLUGIN_SYSTEM_ZIP).ok_or("The release has no archive.")?;
    let agent = user_agent(current);
    let mut bytes = Vec::new();
    let request = Get { url: &asset.url, agent: &agent, headers: &[], limit: MAX_ARCHIVE_BYTES, timeout: TIMEOUT };
    http::get(&request, &mut bytes, cancel, &mut |_, _| {})?;
    Ok(bytes)
}

/// The plugin system's changelog (Markdown).
pub fn changelog(current: &str) -> Result<String, String> {
    let body = http::fetch(PLUGIN_SYSTEM_CHANGELOG, &user_agent(current), &[], MAX_CHANGELOG_BYTES, TIMEOUT)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}
