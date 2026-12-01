//! A made-up system for the UI tests and the offscreen renders: the same on every machine, and
//! nothing on the real one is touched.

#![allow(dead_code)]

use std::path::PathBuf;
use std::time::SystemTime;

use pluginkeeper_core::plugins::{Loader, Manifest};
use pluginkeeper_core::release::{Asset, PLUGIN_SYSTEM, PLUGIN_SYSTEM_ZIP, Release, Version};
use pluginkeeper_typora::backups::Backup;
use pluginkeeper_typora::files::{Installed, LinkState, Paths, Plugin};
use pluginkeeper_typora::locate::{FoundBy, Typora};
use pluginkeeper_typora::status::Status;
use pluginkeeper_typora::window_html::HookStatus;

pub const TYPORA: &str = r"C:\Program Files\Typora";

pub fn typora() -> Typora {
    Typora {
        folder: PathBuf::from(TYPORA),
        exe: PathBuf::from(format!(r"{TYPORA}\Typora.exe")),
        version: Some("1.14.18".to_owned()),
        window_html: Some(PathBuf::from(format!(r"{TYPORA}\resources\window.html"))),
        found_by: FoundBy::Installer,
        machine_wide: true,
    }
}

fn plugin(id: &str, name: &str, version: &str, description: &str, enabled: bool) -> Plugin {
    Plugin {
        manifest: Manifest {
            id: id.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
            author: "typora-community-plugin".to_owned(),
            description: description.to_owned(),
            repo: Some(format!("https://github.com/typora-community-plugin/typora-plugin-{id}")),
        },
        enabled,
        folder: PathBuf::from(format!(r"C:\Users\me\.typora\community-plugins\plugins\{id}")),
    }
}

/// Typora with the plugin system 2.10.92 in place and three plugins.
pub fn active() -> Status {
    let paths = Paths {
        link: PathBuf::from(r"C:\Users\me\AppData\Roaming\Typora\plugins"),
        community: PathBuf::from(r"C:\Users\me\.typora\community-plugins"),
    };
    Status {
        typora: Some(typora()),
        running: vec![(4120, Some(1))],
        hook: HookStatus::Present,
        writable: false,
        link: LinkState::Linked(paths.community.clone()),
        root: Some(paths.link.clone()),
        paths: Some(paths),
        installed: Some(Installed {
            loader: Loader { core_version: Version::new(2, 10, 92), debug: false },
            core_present: true,
            versions: vec![Version::new(2, 10, 92), Version::new(2, 10, 86)],
        }),
        plugins: vec![
            plugin("callout", "Callout", "1.1.3", "Support Obsidian-like callouts.", true),
            plugin("wikilink", "Wikilink", "2.4.0", "Support [[wikilinks]] with autocomplete.", true),
            plugin("mini-outline", "Mini Outline", "0.3.1", "A floating outline on the right side of the editor.", false),
        ],
        backups: vec![Backup {
            path: PathBuf::from(r"C:\Program Files\Plugin Keeper for Typora\backups\window-1.14.18-20261130-234500.html"),
            name: "window-1.14.18-20261130-234500.html".to_owned(),
            typora_version: "1.14.18".to_owned(),
            created: Some(SystemTime::now()),
            size: 91_749,
        }],
        backups_folder: Some(PathBuf::from(r"C:\Program Files\Plugin Keeper for Typora\backups")),
        installed_copy: true,
    }
}

/// Typora found, nothing installed yet.
pub fn fresh() -> Status {
    Status {
        hook: HookStatus::Missing,
        link: LinkState::Missing,
        root: None,
        installed: None,
        plugins: Vec::new(),
        backups: Vec::new(),
        running: Vec::new(),
        ..active()
    }
}

/// A Typora update replaced `window.html`: the loader is gone.
pub fn after_typora_update() -> Status {
    Status { hook: HookStatus::Missing, ..active() }
}

pub fn release(version: Version) -> Release {
    let tag = version.to_string();
    Release {
        version,
        page: format!("{}/tag/{tag}", PLUGIN_SYSTEM.releases_page()),
        published: "2026-11-28T14:13:13Z".to_owned(),
        notes: String::new(),
        assets: vec![Asset { name: PLUGIN_SYSTEM_ZIP.to_owned(), url: PLUGIN_SYSTEM.download(&tag, PLUGIN_SYSTEM_ZIP), size: 108_709 }],
        tag,
    }
}

/// The start of the plugin system's changelog, shortened.
pub const CHANGELOG: &str = "# Changelog\n\n## v2.10.96\n\n- feat(core/io/helper): add a macOS file operation helper client [#116](https://github.com/typora-community-plugin/typora-community-plugin/issues/116)\n\n- **Settings**\n  - feat(core/ui/settings): settings navigation supports keyboard operation and screen readers\n  - fix(core/ui/settings/tabs/about): clear update badges after turning off automatic update checks\n\n## v2.10.92\n\n- fix(core): reduce repeated authorization dialogs when using Typora v1.14.16 on macOS\n\n- **Installer**\n  - fix(installer/windows): avoid injecting the loader repeatedly; match the `userData` path against the whole document\n";
