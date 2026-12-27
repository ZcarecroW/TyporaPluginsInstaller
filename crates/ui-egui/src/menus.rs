//! The menu catalog and the keyboard shortcuts.
//!
//! One static list drives the menu bar and the shortcut table. An id is an engine command id
//! (a settings change), or starts with `ui.` for what only the app does: the steps on Typora and
//! the plugin system, dialogs, appearance, quitting. The CLI reaches the same steps through its
//! own subcommands (`pluginkeeper-cli install`, `repair`, …).

use egui::{Key, KeyboardShortcut, Modifiers};
use pluginkeeper_engine::commands;
use serde_json::Value;

use crate::app::{App, DockTab};
use crate::controller::Controller;
use crate::dialogs::Dialog;
use crate::i18n::tr;
use crate::theme::Appearance;

pub const APP_SETTINGS: &str = "ui.app.settings";
pub const APP_HIDE: &str = "ui.app.hide";
pub const APP_QUIT: &str = "ui.app.quit";
pub const CHECK_NOW: &str = "ui.plugins.checkNow";
pub const INSTALL_CORE: &str = "ui.plugins.install";
pub const REPAIR: &str = "ui.plugins.repair";
pub const SETUP: &str = "ui.plugins.setupSilentRepairs";
pub const REMOVE: &str = "ui.plugins.remove";
pub const RESTART_TYPORA: &str = "ui.typora.restart";
pub const OPEN_PLUGIN_FOLDER: &str = "ui.plugins.openFolder";
pub const OPEN_TYPORA_FOLDER: &str = "ui.typora.openFolder";
pub const CHOOSE_TYPORA_FOLDER: &str = "ui.typora.chooseFolder";
pub const INSTALL_APP_UPDATE: &str = "ui.app.installUpdate";
/// Steps through the appearances (like Windows, light, dark): the title bar's button.
pub const VIEW_TOGGLE_MODE: &str = "ui.view.toggleMode";
pub const VIEW_APPEARANCE_SYSTEM: &str = "ui.view.appearanceSystem";
pub const VIEW_APPEARANCE_LIGHT: &str = "ui.view.appearanceLight";
pub const VIEW_APPEARANCE_DARK: &str = "ui.view.appearanceDark";
pub const VIEW_TOGGLE_DOCK: &str = "ui.view.toggleDock";
pub const VIEW_PLUGINS: &str = "ui.view.plugins";
pub const VIEW_CHANGELOG: &str = "ui.view.changelog";
pub const VIEW_BACKUPS: &str = "ui.view.backups";
pub const VIEW_LOG: &str = "ui.view.log";
pub const HELP_PROJECT: &str = "ui.help.project";
pub const HELP_PLUGIN_SYSTEM: &str = "ui.help.pluginSystem";
pub const HELP_ABOUT: &str = "ui.help.about";

pub struct MenuItem {
    pub menu: &'static str,
    /// English label; `None` takes the engine command's label.
    pub label: Option<&'static str>,
    pub id: &'static str,
    /// `None` takes the engine command's default shortcut.
    pub shortcut: Option<&'static str>,
}

const fn item(menu: &'static str, label: &'static str, id: &'static str, shortcut: Option<&'static str>) -> MenuItem {
    MenuItem { menu, label: Some(label), id, shortcut }
}

const fn command(menu: &'static str, id: &'static str) -> MenuItem {
    MenuItem { menu, label: None, id, shortcut: None }
}

pub const MENUS: &[&str] = &["File", "Edit", "Plugins", "Typora", "View", "Help"];

pub const CATALOG: &[MenuItem] = &[
    item("File", "Settings…", APP_SETTINGS, Some("Ctrl+Comma")),
    item("File", "Hide to the notification area", APP_HIDE, Some("Ctrl+W")),
    item("File", "Quit", APP_QUIT, Some("Ctrl+Q")),
    command("Edit", commands::UNDO),
    command("Edit", commands::REDO),
    item("Plugins", "Check for updates now", CHECK_NOW, Some("F5")),
    item("Plugins", "Install or update the plugin system", INSTALL_CORE, Some("Ctrl+I")),
    item("Plugins", "Repair Typora", REPAIR, Some("Ctrl+R")),
    item("Plugins", "Set up silent repairs…", SETUP, None),
    item("Plugins", "Open the plugin folder", OPEN_PLUGIN_FOLDER, Some("Ctrl+O")),
    item("Plugins", "Remove the plugin system from Typora…", REMOVE, None),
    item("Typora", "Restart Typora", RESTART_TYPORA, Some("Ctrl+Shift+R")),
    item("Typora", "Open Typora's folder", OPEN_TYPORA_FOLDER, None),
    item("Typora", "Choose Typora's folder…", CHOOSE_TYPORA_FOLDER, None),
    item("View", "Installed plugins", VIEW_PLUGINS, Some("Ctrl+1")),
    item("View", "Changelog", VIEW_CHANGELOG, Some("Ctrl+2")),
    item("View", "Backups of window.html", VIEW_BACKUPS, Some("Ctrl+3")),
    item("View", "Activity log", VIEW_LOG, Some("Ctrl+4")),
    item("View", "Show or hide the side panel", VIEW_TOGGLE_DOCK, Some("F4")),
    item("View", "Appearance like Windows", VIEW_APPEARANCE_SYSTEM, None),
    item("View", "Light appearance", VIEW_APPEARANCE_LIGHT, None),
    item("View", "Dark appearance", VIEW_APPEARANCE_DARK, None),
    item("Help", "Install the new version of Plugin Keeper", INSTALL_APP_UPDATE, None),
    item("Help", "Plugin Keeper on GitHub", HELP_PROJECT, None),
    item("Help", "The community plugin system on GitHub", HELP_PLUGIN_SYSTEM, None),
    item("Help", "About Plugin Keeper", HELP_ABOUT, None),
];

/// The English label of a menu command, for places that show it outside the menu bar.
pub fn label(id: &str) -> &'static str {
    CATALOG.iter().find(|entry| entry.id == id).map_or("", label_of)
}

fn label_of(entry: &MenuItem) -> &'static str {
    entry.label.or_else(|| pluginkeeper_engine::find(entry.id).map(|spec| spec.label)).unwrap_or(entry.id)
}

fn shortcut_of(entry: &MenuItem) -> Option<KeyboardShortcut> {
    entry.shortcut.or_else(|| pluginkeeper_engine::find(entry.id).and_then(|spec| spec.shortcut)).and_then(parse_shortcut)
}

/// `"Ctrl+Shift+Z"` as an egui shortcut.
pub fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+') {
        match part {
            "Ctrl" => modifiers |= Modifiers::COMMAND,
            "Shift" => modifiers |= Modifiers::SHIFT,
            "Alt" => modifiers |= Modifiers::ALT,
            name => key = Key::from_name(name),
        }
    }
    key.map(|key| KeyboardShortcut::new(modifiers, key))
}

/// Whether the command would do something now; items grey out by it.
pub fn enabled(app: &App, c: &Controller, id: &str) -> bool {
    let status = c.live.status.as_ref();
    let idle = c.live.work.is_none();
    let typora = status.and_then(|status| status.typora.as_ref());
    let installed = status.is_some_and(|status| status.is_installed());
    match id {
        APP_HIDE => app.services.hide.is_some(),
        INSTALL_CORE => idle && typora.is_some() && !c.live.core.busy(),
        REPAIR => idle && installed && typora.is_some_and(|typora| typora.window_html.is_some()),
        SETUP => idle && status.is_some_and(|status| status.installed_copy) && !c.live.tasks.is_some_and(|tasks| tasks.all()),
        REMOVE => idle && (installed || status.is_some_and(|status| status.hook.loads())),
        RESTART_TYPORA => idle && status.is_some_and(|status| status.typora_running()),
        OPEN_PLUGIN_FOLDER => status.and_then(|status| status.root.as_ref()).is_some(),
        OPEN_TYPORA_FOLDER => typora.is_some(),
        CHOOSE_TYPORA_FOLDER => app.services.pick_folder.is_some(),
        INSTALL_APP_UPDATE => idle && c.updates_itself() && c.live.app.available().is_some(),
        HELP_PROJECT | HELP_PLUGIN_SYSTEM => app.services.open.is_some(),
        _ if id.starts_with("ui.") => true,
        _ => c.session.enabled(id),
    }
}

/// For a menu item that is one of several choices: whether it is the chosen one. Such an item is
/// drawn as a radio button.
fn checked(app: &App, id: &str) -> Option<bool> {
    let appearance = match id {
        VIEW_APPEARANCE_SYSTEM => Appearance::System,
        VIEW_APPEARANCE_LIGHT => Appearance::Light,
        VIEW_APPEARANCE_DARK => Appearance::Dark,
        _ => return None,
    };
    Some(app.ui.appearance == appearance)
}

/// Runs a menu command the way a click on its menu item does.
pub fn invoke(app: &mut App, c: &mut Controller, ctx: &egui::Context, id: &str) {
    if app.dialog.is_some() || !enabled(app, c, id) {
        return;
    }
    let open = |app: &App, target: &str| {
        if let Some(open) = &app.services.open {
            open(target);
        }
    };
    match id {
        APP_SETTINGS => app.dialog = Some(Dialog::Settings { folder: c.session.document().typora_folder.clone().unwrap_or_default() }),
        APP_HIDE => {
            if let Some(hide) = &app.services.hide {
                hide();
            }
        }
        APP_QUIT => app.quit(ctx),
        CHECK_NOW => {
            c.check_now();
            app.toast(ctx, tr("Looking for new versions…"), false);
        }
        INSTALL_CORE => c.install_core(),
        REPAIR => c.repair(),
        SETUP => app.dialog = Some(Dialog::Setup),
        REMOVE => app.dialog = Some(Dialog::Remove),
        RESTART_TYPORA => c.restart_typora(),
        OPEN_PLUGIN_FOLDER => {
            if let Some(root) = c.live.status.as_ref().and_then(|status| status.root.clone()) {
                open(app, &root.to_string_lossy());
            }
        }
        OPEN_TYPORA_FOLDER => {
            if let Some(folder) = c.live.status.as_ref().and_then(|status| status.typora.as_ref()).map(|typora| typora.folder.clone()) {
                open(app, &folder.to_string_lossy());
            }
        }
        CHOOSE_TYPORA_FOLDER => {
            if let Some(folder) = app.services.pick_folder.as_ref().and_then(|pick| pick()) {
                c.run(commands::SET_TYPORA_FOLDER, serde_json::json!({ "folder": folder }));
            }
        }
        INSTALL_APP_UPDATE => c.install_app_update(),
        VIEW_TOGGLE_MODE => app.ui.appearance = app.ui.appearance.next(),
        VIEW_APPEARANCE_SYSTEM => app.ui.appearance = Appearance::System,
        VIEW_APPEARANCE_LIGHT => app.ui.appearance = Appearance::Light,
        VIEW_APPEARANCE_DARK => app.ui.appearance = Appearance::Dark,
        VIEW_TOGGLE_DOCK => app.ui.show_dock = !app.ui.show_dock,
        VIEW_PLUGINS => app.show_tab(DockTab::Plugins),
        VIEW_CHANGELOG => {
            app.show_tab(DockTab::Changelog);
            c.load_changelog();
        }
        VIEW_BACKUPS => app.show_tab(DockTab::Backups),
        VIEW_LOG => app.show_tab(DockTab::Log),
        HELP_PROJECT => open(app, &pluginkeeper_core::release::THIS_APP.page()),
        HELP_PLUGIN_SYSTEM => open(app, &pluginkeeper_core::release::PLUGIN_SYSTEM.page()),
        HELP_ABOUT => app.dialog = Some(Dialog::About),
        _ => {
            c.run(id, Value::Null);
        }
    }
}

/// The menu bar. Draw it inside the title bar.
pub fn menu_bar(app: &mut App, c: &mut Controller, ui: &mut egui::Ui) {
    let mut clicked = None;
    ui.scope(|ui| {
        // Menu titles are plain text on the bar until hovered, not boxed buttons.
        let idle = &mut ui.visuals_mut().widgets.inactive;
        idle.weak_bg_fill = egui::Color32::TRANSPARENT;
        idle.bg_stroke = egui::Stroke::NONE;
        ui.spacing_mut().item_spacing.x = 0.0;
        for menu in MENUS {
            ui.menu_button(tr(menu), |ui| {
                for entry in CATALOG.iter().filter(|entry| entry.menu == *menu) {
                    if let Some(checked) = checked(app, entry.id) {
                        if ui.radio(checked, tr(label_of(entry))).clicked() {
                            clicked = Some(entry.id);
                        }
                        continue;
                    }
                    let mut button = egui::Button::new(tr(label_of(entry)));
                    if let Some(shortcut) = shortcut_of(entry) {
                        button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
                    }
                    if ui.add_enabled(enabled(app, c, entry.id), button).clicked() {
                        clicked = Some(entry.id);
                    }
                }
            });
        }
    });
    if let Some(id) = clicked {
        let ctx = ui.ctx().clone();
        invoke(app, c, &ctx, id);
    }
}

/// Runs the commands whose shortcuts were pressed. Call once per frame, before the UI.
pub fn shortcuts(app: &mut App, c: &mut Controller, ctx: &egui::Context) {
    let mut table: Vec<(KeyboardShortcut, &'static str)> = CATALOG.iter().filter_map(|entry| Some((shortcut_of(entry)?, entry.id))).collect();
    // Ctrl+Shift+R before Ctrl+R: a shortcut also matches with extra Shift held.
    table.sort_by_key(|(shortcut, _)| std::cmp::Reverse(modifier_count(shortcut.modifiers)));
    let typing = ctx.egui_wants_keyboard_input();
    for (shortcut, id) in table {
        // A bare key belongs to the text field while one is being edited.
        if typing && !shortcut.modifiers.command {
            continue;
        }
        // Undo and redo while typing mean the typed text, not the last changed setting.
        if (id == commands::UNDO || id == commands::REDO) && ctx.text_edit_focused() {
            continue;
        }
        if ctx.input_mut(|input| input.consume_shortcut(&shortcut)) {
            invoke(app, c, ctx, id);
        }
    }
}

fn modifier_count(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.command) + u8::from(modifiers.shift) + u8::from(modifiers.alt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_item_names_a_real_command_and_a_listed_menu() {
        let mut shortcuts = std::collections::HashMap::new();
        for entry in CATALOG {
            assert!(entry.id.starts_with("ui.") || pluginkeeper_engine::find(entry.id).is_some(), "{} is not an engine command", entry.id);
            assert!(MENUS.contains(&entry.menu), "{} is in an unlisted menu", entry.id);
            if let Some(text) = entry.shortcut.or_else(|| pluginkeeper_engine::find(entry.id).and_then(|spec| spec.shortcut)) {
                assert!(parse_shortcut(text).is_some(), "{} has an unreadable shortcut {text}", entry.id);
                // Two commands on one chord would make one of them unreachable.
                assert_eq!(shortcuts.insert(text, entry.id), None, "{text} is used twice");
            }
        }
    }
}
