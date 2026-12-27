# Plugin Keeper for Typora

A small Windows app that installs the [community plugin system for Typora](https://github.com/typora-community-plugin/typora-community-plugin) and keeps it working, so you never have to download archives or run scripts again.

![Plugin Keeper](docs/screenshot.png)

- **Installs** the plugin system with one click: downloads the newest release from GitHub, puts the files where the project's own installer puts them, and writes the loader into Typora.
- **Keeps it up to date**: new releases of the plugin system are installed by themselves (or announced, as you prefer). Typora loads the new version at its next start; Plugin Keeper offers to restart Typora for you.
- **Survives Typora updates**: every Typora update replaces the file that loads the plugin system. Plugin Keeper notices within seconds and puts the loader back, without a prompt once set up.
- **Starts with Windows** and waits in the notification area. When Typora starts, it shows up only if something needs you.
- **Shows what is going on**: Typora's version, the loader, the plugin folder, the installed plugins, the changelog, backups of Typora's original `window.html`, and an activity log.
- **Updates itself** from this repository's releases.

Plugins themselves are still installed, switched on and updated inside Typora (press `Ctrl+.` in Typora and open the Plugin Marketplace).

> Plugin Keeper is an independent tool. It is not made by Typora's makers or by the authors of the community plugin system; it downloads the plugin system unchanged from its GitHub releases. Third-party plugins can carry privacy and security risks: prefer open-source plugins whose code you can read.

## Install

1. Download `pluginkeeper-<version>-windows-x64.msi` from the [releases](https://github.com/ZcarecroW/TyporaPluginsInstaller/releases). The files are not code-signed, so Windows SmartScreen asks once whether to run it.
2. Run it. The first page shows the licence and offers a desktop shortcut. Plugin Keeper starts when the installation is done.
3. Click **Install plugin system**. Windows asks once for administrator rights: Typora lies under `Program Files`, and its `window.html` can only be changed with them. The same prompt sets up *silent repairs*: afterwards, putting the loader back after a Typora update and installing new versions of Plugin Keeper need no prompt at all.
4. Restart Typora. A ribbon on the left and file tabs above the editor mean the plugin system is active.

Requirements: Windows 10 or 11 (64-bit), Typora 1.4 or newer (tested with 1.14.18), an administrator account for the steps that change Typora's files. (An account without administrator rights works too, if somebody can type an administrator's password into each Windows prompt; silent repairs need an account that is an administrator itself.)

## What it changes on your computer

| Where | What | Why |
|---|---|---|
| `%USERPROFILE%\.typora\community-plugins` | The plugin system's files (`loader.js`, `loader.json`, one folder per version). Your plugins and their settings live here too and are never touched. | Where the project's own installer puts them |
| `%APPDATA%\Typora\plugins` | A junction to the folder above | Where Typora looks for them |
| `C:\Program Files\Typora\resources\window.html` | One line before `</body></html>`: `<script src="typora://app/userData/plugins/loader.js" type="module"></script>`. The original is copied to the backup folder before the first change. | Makes Typora load the plugin system at start |
| `HKCU\…\CurrentVersion\Run` | "Plugin Keeper for Typora" (if *Start with Windows* is on) | Start at sign-in, in the notification area |
| Task Scheduler | Three tasks named "Plugin Keeper for Typora - …" (only if silent repairs are set up) | Repairs and updates without a prompt; see below |
| `%APPDATA%\Plugin Keeper for Typora\settings.json` | The settings | |
| `%APPDATA%\Plugin Keeper for Typora\window.ron` | The window's place and size, appearance, open tab | |
| `%LOCALAPPDATA%\Plugin Keeper for Typora` | The app's log | |

Uninstalling Plugin Keeper (Windows Settings → Apps) removes its files, tasks, autostart entry, backups and logs. It leaves the plugin system in Typora working; use **Plugins → Remove the plugin system from Typora…** first if it should go too. Removing it takes the loader out of `window.html`, removes the junction, and sets *After a Typora update* to *Tell me* (or the loader would be put straight back); your plugins and their settings stay, so installing again brings everything back.

## Settings

| Setting | Choices (default first) |
|---|---|
| Plugin system updates | Install automatically · Tell me · Don't look |
| After a Typora update | Put the plugin system back automatically · Tell me, repair when I click · Do nothing |
| When Typora starts | Open the window only when something needs me · Always · Never (notifications only) |
| Offer to restart Typora | On · Off: a notification with a *Restart Typora* button when a change needs a restart |
| Start with Windows | On · Off |
| Plugin Keeper updates | Install automatically · Tell me · Don't look |
| Look for updates | every 1, 3, **6**, 12 or 24 hours (and when Typora starts). A look that fails (no network yet after signing in) is tried again after 1, 5, 15 and then every 60 minutes; so is an installation of the plugin system that fails |
| Typora's folder | Found automatically; set it for a Typora in an unusual place |

Restarting Typora closes its windows the way their close button does: Typora asks about unsaved documents as usual. Which documents reopen is decided by Typora's own setting (*General → On Launch*).

## How silent repairs work, and why they are safe

Plugin Keeper runs with your ordinary rights. Only three steps need administrator rights, and each is a fixed command of the installed `pluginkeeper.exe`:

- `--elevated-repair` writes the loader into the `window.html` of the Typora that its installer registered under Program Files (never a folder named by a user setting), only while the plugin system is installed for you, and backs up the original first.
- `--elevated-update` downloads the newest release of Plugin Keeper from this repository, checks the installer against the release's `SHA256SUMS.txt`, and installs it.
- `--background` (run with *least* privilege) starts Plugin Keeper again after such an update.

If a new version of Plugin Keeper cannot be installed, the old one is started again and says so; it does not try that version by itself again for a day (you can, with *Install*).

*Set up silent repairs* registers these as scheduled tasks for your account. Starting such a task needs no prompt, but it can only ever run that command: no arguments and no other program can be passed in. That is safe because the executable lies in `Program Files`, where only administrators can change it; a portable copy therefore never registers tasks and asks each time instead.

What the updates are trusted on: HTTPS to github.com with Windows' own certificate checks (WinHTTP), release files only from this repository's or the plugin system's own download addresses, and for Plugin Keeper's installer the SHA-256 from the release. The plugin system's releases carry no checksums; their archive is checked to contain exactly a loader and one version folder, every file must match the archive's own checksum for it, and nothing outside its folder is unpacked. An update is as trustworthy as the GitHub repository it comes from, as a manual download is.

## Command line

`pluginkeeper-cli.exe` (next to the app) does everything without a window and prints JSON:

```powershell
pluginkeeper-cli status          # Typora, the loader, the plugin system, plugins, backups, tasks
pluginkeeper-cli check           # the newest releases
pluginkeeper-cli install         # download and install the newest plugin system
pluginkeeper-cli repair          # write the loader (from an elevated terminal for Typora under Program Files)
pluginkeeper-cli remove          # take the plugin system out of Typora
pluginkeeper-cli restart-typora
pluginkeeper-cli plugins
pluginkeeper-cli commands        # the settings and every settings command
pluginkeeper-cli run settings.setRepair --params '{\"mode\":\"notify\"}'
```

## Building

Pure Rust with [egui](https://github.com/emilk/egui); no Electron, no web view.

```powershell
cargo xtask ci                     # format check, layering, clippy, tests
cargo run -p pluginkeeper          # the app
packaging\windows\package.ps1      # release build, portable zip, MSI (needs the WiX Toolset v5)
```

`docs/architecture.md` explains the crates; `AGENTS.md` holds the rules for changes.

The app is meant to be light: in the notification area it uses well under 1 % of one CPU core, with the window open and idle about the same, and it never draws more than 60 frames a second (otherwise a mouse that reports 1000 times a second makes an egui window draw a thousand, and take more than a whole CPU core while the mouse moves over it). To see what frames cost, start it with `PLUGINKEEPER_FRAME_STATS=1`: the log (`%LOCALAPPDATA%\Plugin Keeper for Typora\pluginkeeper.log`) then gets a line every five seconds.

## Licence

MIT, see [LICENSE](LICENSE). The interface icons are [Nucleo](https://nucleoapp.com) icons under their own licence; see [ATTRIBUTION.md](ATTRIBUTION.md).
