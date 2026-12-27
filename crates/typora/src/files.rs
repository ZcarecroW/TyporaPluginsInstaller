//! The plugin system's files: where they live, which version is installed, which plugins are
//! there, and putting a release in place.
//!
//! The layout is the project's own (see its `install-windows.ps1`): the files live in
//! `%USERPROFILE%\.typora\community-plugins`, and Typora reaches them as
//! `%APPDATA%\Typora\plugins`, a junction to that folder. Inside:
//!
//! ```text
//! loader.js, loader.json      the loader Typora starts, and which core version it loads
//! <version>\core.js …          one folder per core version
//! plugins\<id>\manifest.json   installed community plugins
//! settings\plugins.json        which of them are switched on
//! ```
//!
//! Only `loader.js`, `loader.json` and version folders are ever written or removed here; the
//! user's plugins and settings are left alone.

use std::io::{Read as _, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pluginkeeper_core::plugins::{self, Loader, MAX_JSON_BYTES, Manifest};
use pluginkeeper_core::release::Version;
use pluginkeeper_winsys::files::rename;

/// The largest release archive accepted. Releases are about 100 KB.
pub const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
/// The most files an archive may hold, and the most bytes they may unpack to.
const MAX_ENTRIES: usize = 2000;
const MAX_UNPACKED_BYTES: u64 = 128 * 1024 * 1024;
/// The start of the names of the folders this app works in while it installs.
const WORK_PREFIX: &str = ".pluginkeeper-";
/// Work folders older than this were left by a run that was cut short.
const WORK_FOLDER_LIFE: Duration = Duration::from_secs(24 * 60 * 60);
/// How many plugin folders are looked at.
const MAX_PLUGINS: usize = 500;

/// Where the plugin system lives for the current user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// `%APPDATA%\Typora\plugins`: what Typora opens.
    pub link: PathBuf,
    /// `%USERPROFILE%\.typora\community-plugins`: where the project's installer puts the files.
    pub community: PathBuf,
}

impl Paths {
    /// The current user's paths, from `%APPDATA%` and `%USERPROFILE%`.
    pub fn for_user() -> Option<Self> {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
        let profile = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
        Some(Self { link: appdata.join("Typora").join("plugins"), community: profile.join(".typora").join("community-plugins") })
    }
}

/// What `%APPDATA%\Typora\plugins` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// A junction (or link) to a folder that exists.
    Linked(PathBuf),
    /// A plain folder: the files are there directly.
    Folder,
    /// Nothing there.
    Missing,
    /// A junction to a folder that is gone.
    Broken(PathBuf),
}

/// What the link path is.
pub fn link_state(paths: &Paths) -> LinkState {
    let Ok(metadata) = std::fs::symlink_metadata(&paths.link) else { return LinkState::Missing };
    match std::fs::read_link(&paths.link) {
        Ok(target) => {
            let target = PathBuf::from(target.to_string_lossy().trim_start_matches(r"\\?\").to_owned());
            // Asked through the link: a link the user made may name its target relative to itself.
            if paths.link.is_dir() { LinkState::Linked(target) } else { LinkState::Broken(target) }
        }
        Err(_) if metadata.is_dir() => LinkState::Folder,
        Err(_) => LinkState::Broken(paths.link.clone()),
    }
}

/// The folder Typora loads the plugin system from, if it exists.
pub fn root(paths: &Paths) -> Option<PathBuf> {
    match link_state(paths) {
        LinkState::Linked(_) | LinkState::Folder => Some(paths.link.clone()),
        LinkState::Missing | LinkState::Broken(_) => None,
    }
}

/// Makes `%APPDATA%\Typora\plugins` reach the plugin folder, as the project's installer does:
/// a junction to `community` (created if needed). A plain folder that is already there is used as
/// it is. Returns the folder to install into.
pub fn ensure_link(paths: &Paths) -> Result<PathBuf, String> {
    match link_state(paths) {
        LinkState::Linked(_) | LinkState::Folder => return Ok(paths.link.clone()),
        LinkState::Broken(_) => {
            // A junction is removed like an empty folder; its target is untouched.
            std::fs::remove_dir(&paths.link).map_err(|error| format!("The broken link {} could not be removed: {error}", paths.link.display()))?;
        }
        LinkState::Missing => {}
    }
    std::fs::create_dir_all(&paths.community).map_err(|error| format!("The folder {} could not be made: {error}", paths.community.display()))?;
    if let Some(parent) = paths.link.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("The folder {} could not be made: {error}", parent.display()))?;
    }
    junction::create(&paths.community, &paths.link)
        .map_err(|error| format!("The link {} → {} could not be made: {error}", paths.link.display(), paths.community.display()))?;
    Ok(paths.link.clone())
}

/// Removes the link (or nothing, when the files are in a plain folder): Typora no longer finds
/// the plugin system. The files, the user's plugins and their settings stay.
pub fn remove_link(paths: &Paths) -> Result<bool, String> {
    match link_state(paths) {
        LinkState::Linked(_) | LinkState::Broken(_) => {
            std::fs::remove_dir(&paths.link).map_err(|error| format!("The link {} could not be removed: {error}", paths.link.display()))?;
            Ok(true)
        }
        LinkState::Folder | LinkState::Missing => Ok(false),
    }
}

/// The installed plugin system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub loader: Loader,
    /// Whether the version `loader.json` names has its `core.js`.
    pub core_present: bool,
    /// The version folders on disk, newest first.
    pub versions: Vec<Version>,
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_JSON_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_JSON_BYTES).then_some(bytes)
}

/// What is installed in `root`: `None` without `loader.js` and a readable `loader.json`.
pub fn installed(root: &Path) -> Option<Installed> {
    if !root.join("loader.js").is_file() {
        return None;
    }
    let loader = plugins::read_loader(&read_small(&root.join("loader.json"))?).ok()?;
    let core_present = root.join(loader.core_version.to_string()).join("core.js").is_file();
    Some(Installed { core_present, versions: versions(root), loader })
}

/// The version folders in `root`, newest first.
fn versions(root: &Path) -> Vec<Version> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut found: Vec<Version> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Version::parse(entry.file_name().to_str()?))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found
}

/// An installed community plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub manifest: Manifest,
    pub enabled: bool,
    pub folder: PathBuf,
}

/// The community plugins installed for all vaults (`root\plugins`), by name.
pub fn plugins(root: &Path) -> Vec<Plugin> {
    let enabled = read_small(&root.join("settings").join("plugins.json")).map(|bytes| plugins::read_enabled(&bytes)).unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(root.join("plugins")) else { return Vec::new() };
    let mut found: Vec<Plugin> = entries
        .flatten()
        .take(MAX_PLUGINS)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let manifest = plugins::read_manifest(&read_small(&entry.path().join("manifest.json"))?).ok()?;
            Some(Plugin { enabled: enabled.contains(&manifest.id), manifest, folder: entry.path() })
        })
        .collect();
    found.sort_by_key(|plugin| plugin.manifest.name.to_lowercase());
    found
}

/// Unpacks a release archive of the plugin system into `root` and switches the loader to it.
///
/// The archive's own `loader.json` names its version; its `<version>\` folder and `loader.js`
/// are unpacked into a staging folder first and moved into place; `loader.json` is written last,
/// keeping its other settings, so Typora never starts on half an update. A step that fails
/// leaves the installed version as it was. Version folders older than the previous one are
/// removed. Returns the installed version.
pub fn install_archive(archive: &[u8], root: &Path) -> Result<Version, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|error| format!("The download is not a ZIP archive: {error}"))?;
    if zip.len() > MAX_ENTRIES {
        return Err("The archive holds too many files.".to_owned());
    }
    let shipped = plugins::read_loader(&read_entry(&mut zip, "loader.json", MAX_JSON_BYTES as u64)?)
        .map_err(|error| format!("The archive's loader.json: {error}"))?;
    let version = shipped.core_version;
    let folder = format!("{version}/");

    std::fs::create_dir_all(root).map_err(|error| format!("The folder {} could not be made: {error}", root.display()))?;
    remove_old_work_folders(root);
    let staging = root.join(format!("{WORK_PREFIX}staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked = unpack(&mut zip, &staging, |name| name == "loader.js" || name.starts_with(&folder));
    let moved = unpacked.and_then(|()| {
        if !staging.join(version.to_string()).join("core.js").is_file() || !staging.join("loader.js").is_file() {
            return Err(format!("The archive for {version} lacks core.js or loader.js."));
        }
        let previous = installed(root).map(|installed| installed.loader.core_version);
        let aside = root.join(format!("{WORK_PREFIX}old-{version}-{}", std::process::id()));
        swap_folder(&staging.join(version.to_string()), &root.join(version.to_string()), &aside)?;
        replace_file(&staging.join("loader.js"), &root.join("loader.js"))?;
        let loader_json = root.join("loader.json");
        let existing = read_small(&loader_json);
        let text = plugins::write_loader(existing.as_deref(), version);
        std::fs::write(staging.join("loader.json"), text).map_err(|error| format!("loader.json could not be written: {error}"))?;
        replace_file(&staging.join("loader.json"), &loader_json)?;
        // Keep the version Typora may still be running from (when this version was installed over
        // itself: the newest of the others); older ones go.
        let others: Vec<Version> = versions(root).into_iter().filter(|other| *other != version).collect();
        let kept = previous.filter(|previous| *previous != version).or_else(|| others.first().copied());
        for old in others.into_iter().filter(|old| Some(*old) != kept) {
            let _ = std::fs::remove_dir_all(root.join(old.to_string()));
        }
        Ok(version)
    });
    let _ = std::fs::remove_dir_all(&staging);
    moved
}

/// Puts the folder `new` in place of `target`, which may not exist yet; `aside` is where the old
/// one waits meanwhile. If the new one cannot be put in place, the old one goes back.
fn swap_folder(new: &Path, target: &Path, aside: &Path) -> Result<(), String> {
    let replaces = target.exists();
    if replaces {
        let _ = std::fs::remove_dir_all(aside);
        rename(target, aside).map_err(|error| format!("{} could not be replaced: {error}", target.display()))?;
    }
    if let Err(error) = rename(new, target) {
        let back = if replaces { rename(aside, target) } else { Ok(()) };
        let lost = back.err().map(|why| format!(" The old one could not be put back either ({why}); it is in {}.", aside.display()));
        return Err(format!("{} could not be put in place: {error}.{}", target.display(), lost.unwrap_or_default()));
    }
    if replaces {
        let _ = std::fs::remove_dir_all(aside);
    }
    Ok(())
}

/// Removes work folders that an earlier run left behind when it was cut short.
fn remove_old_work_folders(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(WORK_PREFIX)) {
        let age = entry.metadata().and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) && age.is_some_and(|age| age > WORK_FOLDER_LIFE) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    rename(from, to).map_err(|error| format!("{} could not be written: {error}", to.display()))
}

/// One file of the archive, read whole (up to `limit` bytes).
fn read_entry<R: std::io::Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str, limit: u64) -> Result<Vec<u8>, String> {
    let entry = zip.by_name(name).map_err(|_| format!("The archive has no {name}."))?;
    if entry.size() > limit {
        return Err(format!("{name} in the archive is too large."));
    }
    let mut bytes = Vec::new();
    entry.take(limit + 1).read_to_end(&mut bytes).map_err(|error| format!("{name} could not be unpacked: {error}"))?;
    Ok(bytes)
}

/// Unpacks the entries whose name (with `/` as separator) `wanted` accepts into `into`. Names
/// that would land outside `into` are refused, and so are archives that unpack too large and
/// files whose content does not match the archive's checksum for them.
fn unpack<R: std::io::Read + Seek>(zip: &mut zip::ZipArchive<R>, into: &Path, wanted: impl Fn(&str) -> bool) -> Result<(), String> {
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|error| format!("The archive is damaged: {error}"))?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("The archive holds a file outside its folder: {}", entry.name().map(|name| name.into_owned()).unwrap_or_default()));
        };
        let name = relative.to_string_lossy().replace('\\', "/");
        if !wanted(&name) {
            continue;
        }
        let target = into.join(&relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|error| format!("{} could not be made: {error}", target.display()))?;
            continue;
        }
        total = total.saturating_add(entry.size());
        if total > MAX_UNPACKED_BYTES {
            return Err("The archive unpacks to more than expected.".to_owned());
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("{} could not be made: {error}", parent.display()))?;
        }
        let mut file = std::fs::File::create(&target).map_err(|error| format!("{} could not be written: {error}", target.display()))?;
        // One byte more than the file should have: only a read at the end of the entry checks its
        // checksum, and a read that stops right at the size never gets there.
        let size = entry.size();
        let copied = std::io::copy(&mut (&mut entry).take(size + 1), &mut file)
            .map_err(|error| format!("{} could not be unpacked: {error}", target.display()))?;
        if copied != size {
            return Err(format!("The archive is damaged: {name} is not as long as it says."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// A release archive like the project's: loader files, one version folder, scripts.
    fn archive(version: &str, extra: &[(&str, &str)]) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut bytes);
        let options = zip::write::SimpleFileOptions::default();
        let mut files = vec![
            ("loader.js".to_owned(), "/* loader */".to_owned()),
            ("loader.json".to_owned(), format!(r#"{{"coreVersion":"{version}","debug":false}}"#)),
            (format!("{version}/core.js"), "/* core */".to_owned()),
            (format!("{version}/locales/lang.en.json"), "{}".to_owned()),
            ("install-windows.ps1".to_owned(), "# script".to_owned()),
        ];
        files.extend(extra.iter().map(|(name, text)| ((*name).to_owned(), (*text).to_owned())));
        for (name, text) in files {
            zip.start_file(name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        bytes.into_inner()
    }

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("pluginkeeper-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn an_update_keeps_the_previous_version_settings_and_plugins_and_drops_older_ones() {
        let root = scratch("install");
        std::fs::create_dir_all(root.join(r"plugins\callout")).unwrap();
        std::fs::write(root.join(r"plugins\callout\manifest.json"), r#"{"id":"callout","name":"Callout","version":"1.1.3"}"#).unwrap();
        std::fs::create_dir_all(root.join("settings")).unwrap();
        std::fs::write(root.join(r"settings\plugins.json"), r#"{"callout":true}"#).unwrap();

        assert_eq!(install_archive(&archive("2.10.86", &[]), &root).unwrap(), Version::new(2, 10, 86));
        // The user switched debug logging on; an update keeps it.
        std::fs::write(root.join("loader.json"), r#"{"coreVersion":"2.10.86","debug":true}"#).unwrap();
        install_archive(&archive("2.10.92", &[]), &root).unwrap();
        install_archive(&archive("2.10.96", &[]), &root).unwrap();

        let now = installed(&root).unwrap();
        assert_eq!(now.loader, Loader { core_version: Version::new(2, 10, 96), debug: true });
        assert!(now.core_present);
        assert_eq!(now.versions, [Version::new(2, 10, 96), Version::new(2, 10, 92)]);
        assert!(!root.join("install-windows.ps1").exists(), "only the loader and the version folder are unpacked");
        let plugins = plugins(&root);
        assert_eq!(plugins.len(), 1);
        assert!(plugins[0].enabled);
        // No staging folder is left behind.
        assert!(std::fs::read_dir(&root).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with(".pluginkeeper")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_broken_or_hostile_archive_changes_nothing() {
        let root = scratch("hostile");
        install_archive(&archive("2.10.92", &[]), &root).unwrap();
        let before = std::fs::read(root.join("loader.json")).unwrap();
        assert!(install_archive(b"not a zip", &root).is_err());
        assert!(install_archive(&archive("2.10.96", &[("2.10.96/../../escape.txt", "x")]), &root).is_err());
        assert!(!root.parent().unwrap().join("escape.txt").exists());
        // An archive whose loader names a version it does not carry.
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut bytes);
        zip.start_file("loader.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"coreVersion":"9.9.9"}"#).unwrap();
        zip.start_file("loader.js", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        assert!(install_archive(&bytes.into_inner(), &root).is_err());
        assert_eq!(std::fs::read(root.join("loader.json")).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_does_not_match_its_checksum_is_not_installed() {
        let root = scratch("checksum");
        install_archive(&archive("2.10.92", &[]), &root).unwrap();
        // Stored, not compressed, so one changed byte is still a readable archive.
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in
            [("loader.js", "/* loader */"), ("loader.json", r#"{"coreVersion":"2.10.96"}"#), ("2.10.96/core.js", "/* the whole core */")]
        {
            zip.start_file(name, stored).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let mut bytes = zip.finish().unwrap().into_inner();
        assert_eq!(install_archive(&bytes, &scratch("checksum-good")).unwrap(), Version::new(2, 10, 96));
        let at = bytes.windows(14).position(|window| window == b"the whole core").unwrap();
        bytes[at] = b'X';
        let error = install_archive(&bytes, &root).unwrap_err();
        assert!(error.contains("core.js"), "{error}");
        let now = installed(&root).unwrap();
        assert_eq!((now.loader.core_version, now.versions), (Version::new(2, 10, 92), vec![Version::new(2, 10, 92)]));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(scratch("checksum-good"));
    }

    #[test]
    fn a_folder_that_cannot_be_replaced_stays_and_the_version_typora_runs_from_is_kept() {
        let root = scratch("swap");
        let (target, aside) = (root.join("2.10.96"), root.join(".pluginkeeper-old"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("core.js"), "old").unwrap();
        // The new folder is not there: the second of the two renames fails.
        assert!(swap_folder(&root.join("no-such-folder"), &target, &aside).is_err());
        assert_eq!(std::fs::read_to_string(target.join("core.js")).unwrap(), "old");
        assert!(!aside.exists());
        std::fs::remove_dir_all(&root).unwrap();

        // Typora runs from 2.10.92; 2.10.96 is installed, and then once more over itself.
        for version in ["2.10.86", "2.10.92", "2.10.96", "2.10.96"] {
            install_archive(&archive(version, &[]), &root).unwrap();
        }
        assert_eq!(installed(&root).unwrap().versions, [Version::new(2, 10, 96), Version::new(2, 10, 92)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_with_a_relative_target_is_not_broken() {
        let base = scratch("relative-link");
        let paths = Paths { link: base.join(r"Typora\plugins"), community: base.join("elsewhere") };
        std::fs::create_dir_all(base.join("mine")).unwrap();
        std::fs::create_dir_all(base.join("Typora")).unwrap();
        // Making a symbolic link needs administrator rights or Windows' developer mode.
        if let Err(error) = std::os::windows::fs::symlink_dir(r"..\mine", &paths.link) {
            println!("skipped, no right to make a symbolic link: {error}");
        } else {
            assert_eq!(link_state(&paths), LinkState::Linked(PathBuf::from(r"..\mine")));
            assert_eq!(ensure_link(&paths).unwrap(), paths.link, "the user's own link is used, not replaced");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_link_is_made_like_the_projects_installer_makes_it_and_removed_without_the_files() {
        let base = scratch("link");
        let paths = Paths { link: base.join(r"AppData\Typora\plugins"), community: base.join(r".typora\community-plugins") };
        assert_eq!(link_state(&paths), LinkState::Missing);
        let root = ensure_link(&paths).unwrap();
        assert!(matches!(link_state(&paths), LinkState::Linked(_)));
        install_archive(&archive("2.10.96", &[]), &root).unwrap();
        assert!(paths.community.join("loader.js").is_file(), "the files land in the community folder");
        assert!(remove_link(&paths).unwrap());
        assert_eq!(link_state(&paths), LinkState::Missing);
        assert!(paths.community.join("loader.js").is_file(), "removing the link keeps the files");
        let _ = std::fs::remove_dir_all(&base);
    }
}
