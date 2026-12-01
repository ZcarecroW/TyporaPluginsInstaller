//! Versions and GitHub releases: which version is newer, and what a release offers.
//!
//! Two projects are followed: the community plugin system (its `typora-community-plugin.zip`)
//! and this app (its MSI and checksum list). A release is taken only when it is a published one
//! of the expected repository and its files lie exactly where that repository's release files
//! live, so an answer that was tampered with on the way cannot point a download elsewhere.

use std::fmt;

use serde::Deserialize;

/// Release notes longer than this are cut.
const MAX_NOTES_CHARS: usize = 20_000;

/// A release version: `major.minor.patch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch }
    }

    /// `2.10.96` or `v2.10.96`. Pre-releases (`2.11.0-beta`) and anything else are `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text
            .split('.')
            .map(|part| (!part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit())).then(|| part.parse().ok()).flatten());
        let version = Version { major: parts.next()??, minor: parts.next()??, patch: parts.next()?? };
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A GitHub repository whose releases are followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repo {
    pub owner: &'static str,
    pub name: &'static str,
}

impl Repo {
    /// GitHub's description of the newest release (drafts and pre-releases are never "latest").
    pub fn latest_api(self) -> String {
        format!("https://api.github.com/repos/{}/{}/releases/latest", self.owner, self.name)
    }

    pub fn page(self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.name)
    }

    pub fn releases_page(self) -> String {
        format!("{}/releases", self.page())
    }

    /// Where a release file lives: `…/releases/download/<tag>/<name>`.
    pub fn download(self, tag: &str, name: &str) -> String {
        format!("{}/download/{tag}/{name}", self.releases_page())
    }
}

/// The community plugin system.
pub const PLUGIN_SYSTEM: Repo = Repo { owner: "typora-community-plugin", name: "typora-community-plugin" };
/// The archive each of its releases carries.
pub const PLUGIN_SYSTEM_ZIP: &str = "typora-community-plugin.zip";
/// Its changelog, as Markdown.
pub const PLUGIN_SYSTEM_CHANGELOG: &str =
    "https://raw.githubusercontent.com/typora-community-plugin/typora-community-plugin/main/docs/en-us/user-guide/CHANGELOG.md";
/// This app.
pub const THIS_APP: Repo = Repo { owner: "ZcarecroW", name: "TyporaPluginsInstaller" };
/// The checksum list each of this app's releases carries.
pub const SUMS: &str = "SHA256SUMS.txt";

/// This app's installer for a version, as `packaging/windows/package.ps1` names it.
pub fn installer_name(version: Version) -> String {
    format!("pluginkeeper-{version}-windows-x64.msi")
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A published release with the files that were asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The tag as written (`2.10.96`, `v0.1.0`).
    pub tag: String,
    /// The release's page, for people.
    pub page: String,
    /// When it was published (ISO 8601), as GitHub says.
    pub published: String,
    /// What changed, as the release describes it (Markdown).
    pub notes: String,
    /// The files asked for, in the order asked.
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Reads GitHub's description of a release of `repo`. `files` names the files the release must
/// carry; `files_for` may name more that depend on the version (this app's MSI). Refuses a
/// release that is a draft or pre-release, has a tag that is not a version, lacks a file, or
/// whose files lie anywhere but the repository's own download addresses.
pub fn parse_release(json: &[u8], repo: Repo, files: &[&str], files_for: impl Fn(Version) -> Vec<String>) -> Result<Release, String> {
    let raw: RawRelease = serde_json::from_slice(json).map_err(|error| format!("GitHub's answer could not be read: {error}"))?;
    if raw.draft || raw.prerelease {
        return Err("The newest release is not a published one.".to_owned());
    }
    let version = Version::parse(&raw.tag_name).ok_or_else(|| format!("The newest release has a tag that is not a version: {}", raw.tag_name))?;
    let mut wanted: Vec<String> = files.iter().map(|name| (*name).to_owned()).collect();
    wanted.extend(files_for(version));
    let mut assets = Vec::new();
    for name in &wanted {
        let found = raw.assets.iter().find(|asset| &asset.name == name).ok_or_else(|| format!("The release {version} has no file {name}."))?;
        let expected = repo.download(&raw.tag_name, name);
        if found.browser_download_url != expected {
            return Err(format!("The release file {name} is not where {}'s files are.", repo.name));
        }
        assets.push(Asset { name: name.clone(), url: expected, size: found.size });
    }
    let page = if raw.html_url.starts_with(&format!("{}/", repo.releases_page())) { raw.html_url } else { repo.releases_page() };
    let notes = raw.body.unwrap_or_default().chars().take(MAX_NOTES_CHARS).collect();
    Ok(Release { version, tag: raw.tag_name, page, published: raw.published_at.unwrap_or_default(), notes, assets })
}

/// The SHA-256 that a `SHA256SUMS.txt` gives for `name` (lines of `<hex>  <name>`).
pub fn expected_sha256(sums: &str, name: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        if file != name || hex.len() != 64 {
            return None;
        }
        let mut digest = [0u8; 32];
        for (byte, pair) in digest.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(digest)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(repo: Repo, tag: &str, assets: &[(&str, String)]) -> Vec<u8> {
        let assets: Vec<serde_json::Value> =
            assets.iter().map(|(name, url)| serde_json::json!({ "name": name, "browser_download_url": url, "size": 123 })).collect();
        serde_json::to_vec(&serde_json::json!({
            "tag_name": tag, "html_url": format!("{}/tag/{tag}", repo.releases_page()), "body": "Notes",
            "published_at": "2026-11-28T14:13:13Z", "draft": false, "prerelease": false, "assets": assets,
        }))
        .unwrap()
    }

    #[test]
    fn versions_compare_by_number_and_pre_releases_are_not_versions() {
        let version = |text| Version::parse(text).unwrap();
        assert!(version("2.10.96") > version("2.10.92"));
        assert!(version("v0.10.0") > version("0.9.99"));
        assert_eq!(version("v0.1.2").to_string(), "0.1.2");
        for refused in ["2.11.0-beta", "2.10", "2.10.96.1", "v", "x.1.2", "0..1", "+1.2.3", "1.2.3 ", "1.2.99999999999"] {
            assert_eq!(Version::parse(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_plugin_system_release_is_taken_with_its_archive_at_the_projects_address() {
        let at = |tag: &str| PLUGIN_SYSTEM.download(tag, PLUGIN_SYSTEM_ZIP);
        let good = release_json(PLUGIN_SYSTEM, "2.10.96", &[(PLUGIN_SYSTEM_ZIP, at("2.10.96"))]);
        let release = parse_release(&good, PLUGIN_SYSTEM, &[PLUGIN_SYSTEM_ZIP], |_| Vec::new()).unwrap();
        assert_eq!(release.version, Version::new(2, 10, 96));
        assert_eq!(release.asset(PLUGIN_SYSTEM_ZIP).unwrap().url, at("2.10.96"));
        assert!(release.page.starts_with(&PLUGIN_SYSTEM.releases_page()));

        let elsewhere = release_json(PLUGIN_SYSTEM, "2.10.96", &[(PLUGIN_SYSTEM_ZIP, THIS_APP.download("2.10.96", PLUGIN_SYSTEM_ZIP))]);
        assert!(parse_release(&elsewhere, PLUGIN_SYSTEM, &[PLUGIN_SYSTEM_ZIP], |_| Vec::new()).is_err());
        let missing = release_json(PLUGIN_SYSTEM, "2.10.96", &[]);
        assert!(parse_release(&missing, PLUGIN_SYSTEM, &[PLUGIN_SYSTEM_ZIP], |_| Vec::new()).is_err());
        assert!(parse_release(b"<html>rate limited</html>", PLUGIN_SYSTEM, &[], |_| Vec::new()).is_err());
    }

    #[test]
    fn this_apps_release_needs_the_installer_of_its_own_version() {
        let msi = installer_name(Version::new(0, 2, 0));
        let at = |name: &str| THIS_APP.download("v0.2.0", name);
        let good = release_json(THIS_APP, "v0.2.0", &[(SUMS, at(SUMS)), (msi.as_str(), at(&msi))]);
        let release = parse_release(&good, THIS_APP, &[SUMS], |version| vec![installer_name(version)]).unwrap();
        assert_eq!(release.assets.len(), 2);
        // The installer of another version does not count.
        let older = installer_name(Version::new(0, 1, 0));
        let wrong = release_json(THIS_APP, "v0.2.0", &[(SUMS, at(SUMS)), (older.as_str(), at(&older))]);
        assert!(parse_release(&wrong, THIS_APP, &[SUMS], |version| vec![installer_name(version)]).is_err());
    }

    #[test]
    fn the_checksum_list_gives_the_hash_of_the_named_file_only() {
        let hash = "819bf460".repeat(8);
        let sums = format!("{}  pluginkeeper-0.1.1-windows-x64-portable.zip\n{hash}  pluginkeeper-0.1.1-windows-x64.msi\n", "00".repeat(32));
        let digest = expected_sha256(&sums, "pluginkeeper-0.1.1-windows-x64.msi").unwrap();
        assert_eq!(digest[..4], [0x81, 0x9b, 0xf4, 0x60]);
        assert_eq!(expected_sha256(&sums, "pluginkeeper-0.1.1-windows-x64.ms"), None);
        assert_eq!(expected_sha256("zz  a.msi", "a.msi"), None);
    }
}
