# Architecture

Plugin Keeper has three jobs: put the community plugin system where Typora loads it, keep it current, and notice when a Typora update has taken it out again. Each concern lives in its own layer.

## Layers

| Layer | Crate | Holds | May use |
|---|---|---|---|
| L0 | `core` | The settings and their file format; the pure logic: the loader tag in `window.html` (`hook`), versions and GitHub releases (`release`), the plugin system's JSON files (`plugins`), the changelog's Markdown (`markdown`) | serde |
| L1 | `engine` | `Session` (settings, snapshot undo) and the command catalog | L0 |
| L1 | `winsys` | Windows: registry, processes and program versions, replacing files that other programs hold (`files`), the local time (`time`), scheduled tasks, the UAC prompt, toast notifications, HTTPS through WinHTTP, fonts, the app's window and process, this app's self-update | L0, Windows APIs |
| L2 | `typora` | Everything done to Typora: finding it, `window.html` and its backups, the plugin folder and its junction, unpacking a release, the elevated steps, restarting Typora, one `Status` of it all | L0, L1 |
| L3 | `ui-egui` | The window, and `Controller` + `Backend`, the app without a window | L0–L2, egui |
| top | `pluginkeeper`, `pluginkeeper-cli`, `xtask` | Binaries | anything |

`cargo xtask layers` enforces that a crate depends only on strictly lower layers and that nothing below `ui-egui` uses egui, eframe, winit or rfd. `unsafe` is allowed only in `winsys`.

## What "installed" means

```text
 Typora.exe ── loads ──► C:\Program Files\Typora\resources\window.html
                            …<script src="typora://app/userData/plugins/loader.js" type="module"></script></body></html>
                                                     │
                     typora://app/userData = %APPDATA%\Typora
                                                     ▼
 %APPDATA%\Typora\plugins  ══ junction ══►  %USERPROFILE%\.typora\community-plugins
                                              loader.js     reads loader.json {"coreVersion":"2.10.96"}
                                              2.10.96\core.js, locales\…
                                              plugins\<id>\manifest.json   (the user's plugins)
                                              settings\plugins.json        (which are switched on)
```

Three things can break, and the overview shows one row for each: the files (`Installed`), the junction (`LinkState`), and the tag in `window.html` (`HookStatus`). A Typora update replaces `window.html` and so removes the tag; nothing else.

## Updates of the plugin system

`typora::net::latest` asks GitHub for the newest release; `files::install_archive` unpacks only `loader.js` and the `<version>\` folder into a staging folder (each file is read to its end, which is when its checksum is compared), moves them into place, and writes `loader.json` last (keeping its other settings, like `debug`). A folder that cannot be put in place leaves the old one where it was. Typora running at the time keeps the version it loaded; the previous version folder is kept for it, older ones go. The plugin system's own in-app updater writes the same files, so the two never disagree about what is installed: `loader.json` is the truth.

## The watcher and the decisions

```text
 watcher thread (every 2 s)          worker thread                  Controller (no egui)
 ─────────────────────────           ─────────────                  ────────────────────
 pulse: Typora's processes,          downloads, install,            what was found (Live),
 mtimes of window.html,              repair (direct / task /        the settings (Session),
 loader.json, plugins\               UAC), restart Typora,          the decisions (upkeep):
 moved? ─► full probe ─► Status ───► toasts, update checks ───────► install? repair? notify?
                                                                    show the window?
```

`Controller::upkeep` decides, in this order: scheduled checks (every *n* hours, and when Typora starts if the last look is older than an hour); installing a new plugin system (setting *Install*); putting the loader back once when it went missing (setting *Auto*, only by a route that needs no prompt; otherwise a notification offers *Repair*); installing a new Plugin Keeper while the window is hidden. A change made while Typora runs sets `restart_reason` and, with the window hidden, sends a notification with a *Restart Typora* button.

A hidden or minimized window asks for no frames: the desktop binary's upkeep thread calls `Controller::tick` every two seconds while the user cannot see the window (`Window::is_on_screen`), and shows it when the controller asks (`take_show_request`).

A failed look for updates (no network yet right after signing in, a firewall prompt) is tried again after 1, 5, 15 and then every 60 minutes, never later than the regular interval (`RETRY_AFTER`); the status bar says when. A look that works ends the retries.

What fails by itself never repeats at once, or a full disk would mean a download every tick: an installation of the plugin system follows the same waits (`next_core_install`); an update of this app that Windows Installer refused is left to the user for a day (`app_blocked`, from the helper's `outcome.txt`), because each try closes and restarts the app; one whose task never closed the app within ten minutes is noticed (`APP_UPDATE_WAIT`). An update of the plugin system that came by itself never leads to a UAC prompt: a loader missing afterwards is the repair setting's business.

Typora has loaded a change when it was closed since, or when all its processes were replaced by ones started after the change (closed and opened between two looks).

Settings that cannot be read are not an empty file. While another program holds `settings.json`, the app runs on the defaults, saves nothing and does nothing by them (`Controller::unread`), and takes the file over as soon as it can be read; a damaged one is moved aside.

## Rights

The app runs as the user (`asInvoker`). `typora::elevated::route` picks how `window.html` is changed:

1. **Direct**: the user may write it (Typora installed for the user only, or the app was started elevated).
2. **Task**: the scheduled task "Plugin Keeper for Typora - Repair Typora", registered once by `--elevated-setup`, runs `pluginkeeper.exe --elevated-repair` with the highest rights the account has. Only for the MSI-installed copy under Program Files.
3. **Prompt**: `ShellExecuteEx(runas)` of the same fixed command; the user confirms the UAC prompt.

An elevated step takes no input from the user's side except its fixed argument (and a backup's file name, which it checks): it finds Typora itself through the installer's machine-wide registration under Program Files, and writes only `window.html` there and backups in the installation folder. It asks Windows for Program Files, never the environment: a user can set `%ProgramFiles(x86)%` for the processes a task starts. When a user without administrator rights had somebody else answer the prompt, the process runs as that other account (`elevate::borrowed_account`): the repair is done, the tasks are not registered.

## Self-update

`winsys::update::check` reads this repository's newest release. To install, the app starts the "Update" task; the elevated `--elevated-update` downloads the MSI into `Program Files\Plugin Keeper for Typora\updates` (administrators only), checks it against `SHA256SUMS.txt`, copies itself there as the update helper and exits. The helper (`--apply-update`) asks the app to quit, waits, runs `msiexec /qn`, records the outcome, deletes the installers of earlier versions (Windows Installer may need the current one to repair the app), and starts the new version through the "Start" task, with the user's ordinary rights. The new version reports how it went.

## The window

ArtCraft suite look (tokens in `theme.rs`), app-drawn title bar with the menu, toolbar with the one primary action for the current state, a banner for what needs the user, the overview rows, a dock (plugins, changelog, backups, log) and a status bar. Text in Segoe UI and Consolas from the Windows font folder; Nucleo icons in a 24 and a 16 px grid, snapped to whole pixels at every display scaling (`icons.rs`).

Frames are cheap and rationed. egui asks for a frame for every mouse move and while something animates (a hover fade, smooth scrolling), and relies on vsync to wait, which does not hold with OpenGL on Windows: a 1000 Hz mouse drew 1074 frames a second. `App::pace` makes frames start at most every 16.7 ms (60 a second); a limit of 120 a second cost twice the CPU on a 60 Hz screen for frames nobody saw. While the window is shown it asks for a frame every two seconds (`HEARTBEAT`) and when the backend reports; hidden, for none. The spinner (`widgets::spinner`) asks for 30 frames a second, not for every one. A frame borrows what it shows (no copy of `Status`). `PLUGINKEEPER_FRAME_STATS=1` logs frames per five seconds, their average and slowest cost, and every frame over 50 ms; the log also says how long the window took to appear after the start.

eframe keeps the window's place and the interface preferences in `%APPDATA%\Plugin Keeper for Typora\window.ron` (`NativeOptions::persistence_path`), beside the settings; 0.1 kept them under `%APPDATA%\dev.zcarecrow.pluginkeeper`, which 0.2 moves over once.

## What is not automated

These need administrator rights, a real Typora, or a person, and are checked by hand before a release:

- the MSI installs, starts the app, upgrades over the running app and uninstalls leaving the plugin system in Typora working;
- *Install plugin system* on a Typora under Program Files (one UAC prompt), and Typora then shows the plugin system's ribbon;
- *Set up silent repairs* registers the three tasks; restoring the original `window.html` (as a Typora update would) is repaired within seconds without a prompt;
- a notification's *Restart Typora* button restarts Typora; Typora asks about unsaved documents;
- a self-update from the previous release.
