# Rules for changes in this repository

Plugin Keeper for Typora is a Windows-only desktop app in pure Rust (egui/eframe) that installs Typora's community plugin system and keeps it working, plus a headless CLI over the same crates, and nothing else: no handwritten JavaScript or TypeScript, no Tauri, Electron or web view. The interface is English only.

## Layout

```text
crates/ core (L0) | engine, winsys (L1) | typora (L2) | ui-egui (L3)
apps/   pluginkeeper (desktop, also the elevated steps and the update helper) | pluginkeeper-cli (headless)
packaging/windows/  the MSI (WiX v5) and package.ps1
xtask/  ci | layers
```

- `core`: settings and their file format; pure logic (the loader tag, versions and releases, the plugin system's JSON, Markdown). No I/O.
- `engine`: the settings session, undo and the command catalog. No I/O, no Windows.
- `winsys`: Windows APIs (registry, processes, tasks, UAC, toasts, WinHTTP, fonts, window, self-update). `unsafe`, each block with a `// SAFETY:` comment.
- `typora`: everything done to Typora and the plugin system, and the elevated steps.
- `ui-egui`: the window. `controller.rs` is the app without a window; `backend.rs` keeps slow work off the frame.

A crate depends only on strictly lower layers, and nothing below `ui-egui` uses egui, eframe, winit or rfd. Register a new crate in `xtask/src/main.rs` (`LAYERS`). `docs/architecture.md` has the details.

## Conventions

1. **Every change to the settings is an engine command** (`crates/engine/src/commands.rs`). Steps on the system (install, repair, restart Typora) are controller methods reached through `ui.*` ids in `crates/ui-egui/src/menus.rs`, and CLI subcommands; both call the same `typora` functions.
2. **Command ids are stable API.** Rename labels freely, never ids.
3. **The frame never blocks.** Network, the elevated steps and restarting Typora go through `Backend` (a job for the worker, an `Outcome` on a later frame).
4. **Elevated code takes nothing it did not find itself.** An `--elevated-*` step gets one fixed argument (a backup's name at most, checked), finds Typora only through its machine-wide registration under Program Files, and writes only `window.html` there and files in the installation folder. Scheduled tasks are registered only for the MSI-installed copy.
5. **Leave the user's things alone.** In the plugin folder only `loader.js`, `loader.json` and version folders are written or removed; never `plugins\`, `settings\` or anything else. `window.html` is backed up before its first change and written atomically, as UTF-8 with its byte order mark kept as found.
6. **No surprise prompts.** A UAC prompt appears only after a click; automatic repairs use the task or the direct route, else they notify.
7. **Colours and sizes come from `theme::Tokens`.** Icons are drawn at 16 or 24 points through `icons::paint`; a new icon comes in both grids (`assets/icons/` Nucleo Core 24, `assets/icons/16/` Nucleo Classic 16), the same motif, and is counted in `ATTRIBUTION.md` (at most 100 Nucleo icons in this public repository).
8. **Text goes through `tr("English text")`.** Only glyphs every font has: no arrows or bullets as text (egui's fallback font lacks them and panics).
9. **Every control has a role and a name** in the accessibility tree, works by keyboard, and shows focus.
10. **Non-test code does not panic.** Files, archives, GitHub's answers and command parameters are untrusted: check sizes and ranges first.
11. **Do not present partial or placeholder behaviour as success.**
12. **Tests earn their place**: the controller's decisions (with `Backend::recording`), the loader tag, archives, backups, releases. Tests never touch the real Typora, the real registry outside `HKCU\Software\PluginKeeperTest`, or need administrator rights.

## Checks

```powershell
cargo xtask ci                                   # before calling work done
cargo test -p <crate>                            # while working
$env:PLUGINKEEPER_SNAPSHOT_DIR = "shots"; cargo test -p pluginkeeper-ui-egui --test snapshot -- --ignored   # look at the window
cargo test -p pluginkeeper-winsys -- --ignored --nocapture                                                  # live-system checks
```

Report what ran and what did not; a check that did not run is not a pass. Fix what a lint reports instead of silencing it.
