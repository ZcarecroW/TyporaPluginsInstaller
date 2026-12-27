//! The dialogs. One is open at a time; while it is, menus and shortcuts are off.
//!
//! Every dialog is drawn by [`frame`]: the same surface, padding and width, a title, a footer of
//! fixed height. Escape or a click beside the dialog cancels. Enter takes the primary action, but
//! never one that takes something away: Remove and Restore need their button.

use egui::{Align, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use pluginkeeper_core::{OnTyporaStart, RepairMode, UpdateMode};
use pluginkeeper_engine::commands;
use serde_json::{Value, json};

use crate::APP_NAME;
use crate::app::App;
use crate::backend::VERSION;
use crate::controller::Controller;
use crate::i18n::{tr, trf};
use crate::theme::{self, Appearance, Tokens};
use crate::widgets::{self, Variant};

/// What Remove and Restore do to the repair setting when it is [`RepairMode::Auto`].
const ENDS_AUTOMATIC_REPAIRS: &str =
    "Automatic repairs end with this: \"After a Typora update\" in the settings changes to \"Tell me, and repair when I click\".";
/// Hours offered between two update checks.
const CHECK_HOURS: [u32; 5] = [1, 3, 6, 12, 24];

pub enum Dialog {
    /// `folder` is the Typora folder field's text while it is edited.
    Settings {
        folder: String,
    },
    /// "Set up silent repairs?"
    Setup,
    /// "Remove the plugin system from Typora?"
    Remove,
    /// "Restore this backup?"
    Restore {
        name: String,
    },
    About,
}

/// What the user did with a dialog this frame.
enum Outcome {
    Open,
    Cancel,
    Confirm,
}

/// Draws a dialog and reports how it was left. `body` returns `Some(true)` to confirm,
/// `Some(false)` to cancel.
fn frame(ctx: &egui::Context, t: &Tokens, id: &'static str, title: &str, width: f32, body: impl FnOnce(&mut Ui) -> Option<bool>) -> Outcome {
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(Stroke::new(1.0, t.line.border))
        .corner_radius(egui::CornerRadius::same(t.radius.window))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(Margin::same(t.space.pad_dialog as i8));
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique(id)).frame(frame).backdrop_color(t.surface.scrim).show(ctx, |ui| {
        ui.set_width(width.min(ctx.content_rect().width() - 4.0 * t.space.pad_dialog));
        ui.spacing_mut().item_spacing.y = t.space.stack;
        ui.label(RichText::new(title).family(theme::semibold()).size(t.font.title));
        ui.add_space(t.space.inline);
        answer = body(ui);
    });
    match answer {
        Some(true) => Outcome::Confirm,
        Some(false) => Outcome::Cancel,
        None if modal.should_close() => Outcome::Cancel,
        None => Outcome::Open,
    }
}

/// A dialog's footer: buttons at the end, the primary one last. Returns the index of the
/// clicked button. Enter clicks the primary button when `enter` is set and it is enabled.
fn footer(ui: &mut Ui, t: &Tokens, buttons: &[(&str, Variant, bool)], enter: bool) -> Option<usize> {
    ui.add_space(t.space.item);
    let mut clicked = None;
    let size = vec2(ui.available_width(), t.size.control_md);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        for (index, (label, variant, enabled)) in buttons.iter().enumerate().rev() {
            ui.add_enabled_ui(*enabled, |ui| {
                if widgets::button_at_least(ui, label, *variant, t.size.dialog_button).clicked() {
                    clicked = Some(index);
                }
            });
        }
    });
    if clicked.is_none() && enter && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
        clicked = buttons.iter().position(|(_, variant, enabled)| *variant == Variant::Primary && *enabled);
    }
    clicked
}

fn text(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(t.text.muted)).wrap());
}

fn note(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(t.font.caption).color(t.text.faint)).wrap());
}

fn heading(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(t.space.item);
    ui.label(RichText::new(text).family(theme::semibold()).size(t.font.label).color(t.text.muted));
}

pub fn show(app: &mut App, c: &mut Controller, ctx: &egui::Context, t: &Tokens) {
    let Some(mut dialog) = app.dialog.take() else { return };
    // Remove and Restore switch automatic repairs off, or the next look would undo them.
    let repairs = if c.session.document().repair == RepairMode::Auto { tr(ENDS_AUTOMATIC_REPAIRS) } else { "" };
    let keep = match &mut dialog {
        Dialog::Settings { folder } => settings(app, c, ctx, t, folder),
        Dialog::Setup => confirm(
            ctx,
            t,
            "setup",
            tr("Set up silent repairs and updates?"),
            &[
                tr("Windows asks once for administrator rights. Plugin Keeper then registers three scheduled tasks under your account:"),
                tr("\"Repair Typora\" puts the loader back into Typora's window.html after a Typora update."),
                tr("\"Update\" installs new versions of Plugin Keeper from its GitHub releases."),
                tr("\"Start\" starts Plugin Keeper again after such an update, without administrator rights."),
                tr(
                    "The tasks run only the installed Plugin Keeper, which only administrators can change, with fixed arguments. Uninstalling Plugin Keeper removes them.",
                ),
            ],
            (tr("Set up"), Variant::Primary),
            || c.setup(),
        ),
        Dialog::Remove => confirm(
            ctx,
            t,
            "remove",
            tr("Remove the plugin system from Typora?"),
            &[
                tr(
                    "The loader comes out of Typora's window.html and the plugin folder's link is removed: Typora starts as it came. Your plugins and their settings stay on disk, so installing again brings everything back.",
                ),
                repairs,
                tr("Windows may ask for administrator rights."),
            ],
            (tr("Remove"), Variant::Danger),
            || {
                if c.session.document().repair == RepairMode::Auto {
                    c.run(commands::SET_REPAIR, json!({ "mode": "notify" }));
                }
                c.remove();
            },
        ),
        Dialog::Restore { name } => {
            let name = name.clone();
            confirm(
                ctx,
                t,
                "restore",
                tr("Restore Typora's original window.html?"),
                &[
                    &trf(
                        "{name} replaces Typora's window.html. Typora then starts without the plugin system until it is repaired.",
                        &[("name", &name)],
                    ),
                    repairs,
                    tr("Windows may ask for administrator rights."),
                ],
                (tr("Restore"), Variant::Danger),
                || {
                    if c.session.document().repair == RepairMode::Auto {
                        c.run(commands::SET_REPAIR, json!({ "mode": "notify" }));
                    }
                    c.restore(&name);
                },
            )
        }
        Dialog::About => about(app, ctx, t),
    };
    if keep && app.dialog.is_none() {
        app.dialog = Some(dialog);
    }
}

/// A question with Cancel and one action (its label and how it looks). Returns whether the
/// dialog stays open. Enter presses the action only when it is [`Variant::Primary`]: a
/// [`Variant::Danger`] one needs a click.
fn confirm(
    ctx: &egui::Context,
    t: &Tokens,
    id: &'static str,
    title: &str,
    lines: &[&str],
    (action, variant): (&str, Variant),
    then: impl FnOnce(),
) -> bool {
    let outcome = frame(ctx, t, id, title, t.size.dialog_width, |ui| {
        for line in lines.iter().filter(|line| !line.is_empty()) {
            text(ui, t, line);
        }
        footer(ui, t, &[(tr("Cancel"), Variant::Ghost, true), (action, variant, true)], true).map(|index| index == 1)
    });
    match outcome {
        Outcome::Open => true,
        Outcome::Cancel => false,
        Outcome::Confirm => {
            then();
            false
        }
    }
}

fn setting_switch(ui: &mut Ui, t: &Tokens, on: bool, label: &str, note_text: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = widgets::switch(ui, on, label).clicked();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(label);
            if !note_text.is_empty() {
                note(ui, t, note_text);
            }
        });
    });
    clicked
}

fn settings(app: &mut App, c: &mut Controller, ctx: &egui::Context, t: &Tokens, folder: &mut String) -> bool {
    // Room for the dialog's margins, title and buttons and a gap to the window's edges: below
    // that the settings scroll, and the buttons stay in view.
    let chrome = 4.0 * t.space.pad_dialog + 2.0 * t.font.title + t.size.control_md + 2.0 * t.space.item;
    let max_body = (ctx.content_rect().height() - chrome).max(t.size.row_tall);
    let mut pick = false;
    let outcome = frame(ctx, t, "settings", tr("Settings"), t.size.dialog_width + 80.0, |ui| {
        egui::ScrollArea::vertical().id_salt("settings-body").max_height(max_body).auto_shrink([false, true]).show(ui, |ui| {
            settings_body(c, ui, t, &mut app.ui.appearance, folder, &mut pick);
        });
        footer(ui, t, &[(tr("Close"), Variant::Primary, true)], true).map(|_| true)
    });
    if pick && let Some(chosen) = app.services.pick_folder.as_ref().and_then(|pick| pick()) {
        *folder = chosen.display().to_string();
        c.run(commands::SET_TYPORA_FOLDER, json!({ "folder": folder }));
    }
    let open = matches!(outcome, Outcome::Open);
    if !open {
        c.session.commit_gesture();
    }
    open
}

fn settings_body(c: &mut Controller, ui: &mut Ui, t: &Tokens, appearance: &mut Appearance, folder: &mut String, pick: &mut bool) {
    let settings = c.session.document().clone();

    heading(ui, t, tr("Plugin system updates"));
    for (mode, label) in [
        (UpdateMode::Install, tr("Install new plugin system versions automatically")),
        (UpdateMode::Notify, tr("Tell me about new plugin system versions")),
        (UpdateMode::Off, tr("Do not look for new plugin system versions")),
    ] {
        if ui.radio(settings.core_updates == mode, label).clicked() {
            c.run(commands::SET_CORE_UPDATES, json!({ "mode": mode.as_str() }));
        }
    }
    note(ui, t, tr("A new version is installed beside the one Typora runs; Typora uses it from its next start."));

    heading(ui, t, tr("After a Typora update"));
    for (mode, label) in [
        (RepairMode::Auto, tr("Put the plugin system back automatically")),
        (RepairMode::Notify, tr("Tell me, and repair when I click")),
        (RepairMode::Off, tr("Do nothing")),
    ] {
        if ui.radio(settings.repair == mode, label).clicked() {
            c.run(commands::SET_REPAIR, json!({ "mode": mode.as_str() }));
        }
    }
    let silent = c.live.tasks.is_some_and(|tasks| tasks.repair);
    let writable = c.live.status.as_ref().is_some_and(|status| status.writable);
    note(
        ui,
        t,
        if writable {
            tr("Typora is installed for your account only, so repairs need no administrator rights.")
        } else if silent {
            tr("Silent repairs are set up: repairs need no Windows prompt.")
        } else {
            tr("Typora lies under Program Files: without silent repairs set up, each repair asks for administrator rights.")
        },
    );

    heading(ui, t, tr("When Typora starts"));
    for (mode, label) in [
        (OnTyporaStart::WhenNeeded, tr("Open this window only when something needs me")),
        (OnTyporaStart::Always, tr("Always open this window")),
        (OnTyporaStart::Notify, tr("Never open the window; use Windows notifications")),
    ] {
        if ui.radio(settings.on_typora_start == mode, label).clicked() {
            c.run(commands::SET_ON_TYPORA_START, json!({ "mode": mode.as_str() }));
        }
    }
    if setting_switch(
        ui,
        t,
        settings.restart_notice,
        tr("Offer to restart Typora"),
        tr("A notification with a Restart button when Typora must restart to load a change."),
    ) {
        c.run(commands::SET_RESTART_NOTICE, Value::Null);
    }

    heading(ui, t, tr("Start"));
    if setting_switch(
        ui,
        t,
        settings.start_with_windows,
        tr("Start with Windows"),
        tr("Waits in the notification area, watches for Typora and keeps the plugin system working."),
    ) {
        c.run(commands::SET_START_WITH_WINDOWS, Value::Null);
    }

    heading(ui, t, tr("Plugin Keeper updates"));
    let itself = c.updates_itself();
    for (mode, label) in [
        (UpdateMode::Install, tr("Install new versions of Plugin Keeper automatically")),
        (UpdateMode::Notify, tr("Tell me about new versions of Plugin Keeper")),
        (UpdateMode::Off, tr("Do not look for new versions of Plugin Keeper")),
    ] {
        let possible = mode != UpdateMode::Install || itself;
        if ui.add_enabled(possible, egui::RadioButton::new(settings.app_updates == mode, label)).clicked() {
            c.run(commands::SET_APP_UPDATES, json!({ "mode": mode.as_str() }));
        }
    }
    if !itself {
        note(ui, t, tr("Installing updates by itself needs the installed version of Plugin Keeper with silent updates set up."));
    }

    heading(ui, t, tr("Look for updates"));
    ui.horizontal_wrapped(|ui| {
        for hours in CHECK_HOURS {
            let label = if hours == 1 { tr("every hour").to_owned() } else { trf("every {n} hours", &[("n", &hours)]) };
            if ui.radio(settings.check_hours == hours, label).clicked() {
                c.run(commands::SET_CHECK_HOURS, json!({ "hours": hours }));
            }
        }
    });

    heading(ui, t, tr("Typora's folder"));
    let label = ui.label(RichText::new(tr("Leave empty to find Typora automatically.")).size(t.font.caption).color(t.text.faint));
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 2.0 * t.size.dialog_button).max(120.0);
        let id = ui.make_persistent_id("typora-folder");
        // The typed text lives only while the field has focus; otherwise it shows the setting as it
        // is now (a reset, an undo or the command line may have changed it).
        if !ui.memory(|memory| memory.has_focus(id)) {
            *folder = settings.typora_folder.clone().unwrap_or_default();
        }
        let field = widgets::text_field(ui, folder, id, label.id, true, width);
        if field.gained_focus() {
            c.session.begin_gesture();
        }
        if field.changed() {
            let value = if folder.trim().is_empty() { Value::Null } else { json!(folder.trim()) };
            c.run(commands::SET_TYPORA_FOLDER, json!({ "folder": value }));
        }
        if field.lost_focus() {
            c.session.commit_gesture();
        }
        if widgets::button(ui, tr("Choose…"), Variant::Secondary).clicked() {
            *pick = true;
        }
    });

    // A preference of this window, not a setting: no engine command, no undo step.
    heading(ui, t, tr("Appearance"));
    for (look, label) in [(Appearance::System, tr("Like Windows")), (Appearance::Light, tr("Light")), (Appearance::Dark, tr("Dark"))] {
        if ui.radio(*appearance == look, label).clicked() {
            *appearance = look;
        }
    }

    ui.add_space(t.space.item);
    if widgets::button(ui, tr("Reset all settings"), Variant::Ghost).clicked() {
        c.run(commands::RESET, Value::Null);
    }
}

fn about(app: &App, ctx: &egui::Context, t: &Tokens) -> bool {
    let mut open_project = false;
    let outcome = frame(ctx, t, "about", &trf("{name} {version}", &[("name", &APP_NAME), ("version", &VERSION)]), t.size.dialog_width, |ui| {
        text(ui, t, tr("Installs the community plugin system for Typora, keeps it up to date, and puts it back after Typora updates. Windows only."));
        note(
            ui,
            t,
            tr(
                "An independent tool, not made by Typora's makers or by the plugin system's authors. The plugin system comes unchanged from github.com/typora-community-plugin. Icons by Nucleo (nucleoapp.com).",
            ),
        );
        if app.services.open.is_some() && ui.link(tr("Plugin Keeper on GitHub")).clicked() {
            open_project = true;
        }
        footer(ui, t, &[(tr("Close"), Variant::Primary, true)], true).map(|_| true)
    });
    if open_project && let Some(open) = &app.services.open {
        open(&pluginkeeper_core::release::THIS_APP.page());
    }
    matches!(outcome, Outcome::Open)
}
