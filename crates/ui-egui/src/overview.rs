//! The centre of the window: one row per part that has to be right for Typora to load the
//! community plugin system, each with what it is, where it stands, and the one step that
//! fixes it.

use egui::{Align, FontId, Layout, Rect, RichText, Sense, Ui, UiBuilder, vec2};
use pluginkeeper_engine::commands;
use pluginkeeper_typora::files::LinkState;
use pluginkeeper_typora::status::Status;
use pluginkeeper_typora::window_html::HookStatus;
use serde_json::json;

use crate::app::App;
use crate::controller::{Controller, Update, own_version};
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::menus;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Tone, Variant};

/// Width of a row's status column.
const STATUS_COLUMN: f32 = 230.0;
/// Width of a row's button column.
const ACTION_COLUMN: f32 = 150.0;
/// Below this width the status moves under the text.
const NARROW_BELOW: f32 = 560.0;

/// One row: icon, title, a second line, a status, and a button.
struct Row {
    icon: Icon,
    title: String,
    detail: String,
    tone: Option<Tone>,
    status: String,
    /// The button: label and menu command (or the autostart switch, below).
    action: Option<(String, &'static str)>,
    /// A switch instead of a button: (on, settings command).
    switch: Option<(bool, &'static str)>,
}

pub fn show(app: &mut App, c: &mut Controller, ui: &mut Ui, t: &Tokens) {
    // The rows own their words, so the status is only borrowed while they are made.
    let rows = {
        let c: &Controller = c;
        let Some(status) = c.live.status.as_ref() else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(tr("Looking at Typora…")).color(t.text.muted));
            });
            return;
        };
        [
            typora_row(status),
            plugin_system_row(c, status),
            loader_row(c, status),
            link_row(status),
            silent_row(c, status),
            app_row(c, status),
            autostart_row(c),
        ]
    };
    let mut clicked: Option<&'static str> = None;
    let mut switched: Option<(&'static str, bool)> = None;
    egui::ScrollArea::vertical().id_salt("overview").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for row in &rows {
            draw_row(app, c, ui, t, row, &mut clicked, &mut switched);
        }
        ui.add_space(t.space.section);
        let note =
            tr("Plugins themselves are installed, switched on and updated inside Typora: press Ctrl+. in Typora and open the Plugin Marketplace.");
        ui.horizontal(|ui| {
            ui.add_space(t.space.pad_panel);
            ui.add(egui::Label::new(RichText::new(note).size(t.font.label).color(t.text.faint)).wrap());
        });
    });
    let ctx = ui.ctx().clone();
    if let Some(id) = clicked {
        menus::invoke(app, c, &ctx, id);
    }
    if let Some((id, on)) = switched {
        c.run(id, json!({ "on": on }));
    }
}

fn draw_row(
    app: &App,
    c: &Controller,
    ui: &mut Ui,
    t: &Tokens,
    row: &Row,
    clicked: &mut Option<&'static str>,
    switched: &mut Option<(&'static str, bool)>,
) {
    let width = ui.available_width();
    let narrow = width < NARROW_BELOW;
    let height = if narrow { t.size.row_tall + t.size.control_md } else { t.size.row_tall + t.space.item };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    // A screen reader hears the row as one item: what it is and where it stands.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, format!("{}: {}", row.title, row.status)));
    let fill = if response.hovered() { t.state.hover } else { t.surface.panel };
    ui.painter().rect_filled(rect, 0.0, fill);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    let pad = t.space.pad_panel;
    let icon_box = Rect::from_center_size(
        egui::pos2(rect.left() + pad + t.size.icon_lg / 2.0, rect.top() + t.size.row_tall / 2.0 + t.space.item / 2.0),
        vec2(t.size.icon_lg, t.size.icon_lg),
    );
    icons::paint(ui, row.icon, icon_box.center(), t.size.icon_lg, t.text.muted);
    let text_left = icon_box.right() + pad;
    let right_columns = if narrow { 0.0 } else { STATUS_COLUMN + ACTION_COLUMN };
    let text_width = (rect.right() - text_left - right_columns - pad).max(40.0);
    let title_font = FontId::new(t.font.body, theme::semibold());
    let title = widgets::elided(ui, &row.title, title_font, t.text.normal, text_width);
    let detail = widgets::elided(ui, &row.detail, FontId::proportional(t.font.label), t.text.faint, text_width);
    let top = icon_box.top() - 1.0;
    ui.painter().galley(egui::pos2(text_left, top), title.clone(), t.text.normal);
    ui.painter().galley(egui::pos2(text_left, top + title.size().y + 1.0), detail, t.text.faint);
    if row.detail.len() > 40 {
        ui.interact(
            Rect::from_min_size(egui::pos2(text_left, top), vec2(text_width, t.size.row_tall)),
            ui.scope_id().with(&row.title),
            Sense::hover(),
        )
        .on_hover_text(&row.detail);
    }
    let (status_rect, action_rect) = if narrow {
        let line = Rect::from_min_max(
            egui::pos2(text_left, rect.bottom() - t.size.control_md - t.space.inline),
            egui::pos2(rect.right() - pad, rect.bottom() - t.space.inline),
        );
        (
            Rect::from_min_max(line.min, egui::pos2(line.right() - ACTION_COLUMN, line.bottom())),
            Rect::from_min_max(egui::pos2(line.right() - ACTION_COLUMN, line.top()), line.max),
        )
    } else {
        let action = Rect::from_min_max(egui::pos2(rect.right() - pad - ACTION_COLUMN, rect.top()), egui::pos2(rect.right() - pad, rect.bottom()));
        (Rect::from_min_max(egui::pos2(action.left() - STATUS_COLUMN, rect.top()), egui::pos2(action.left(), rect.bottom())), action)
    };
    // Children placed inside the row that do not move the list's cursor (a scope would).
    let mut status_ui = ui.new_child(UiBuilder::new().max_rect(status_rect).layout(Layout::left_to_right(Align::Center)));
    widgets::status_dot(&mut status_ui, row.tone, &row.status);
    let mut action_ui = ui.new_child(UiBuilder::new().max_rect(action_rect).layout(Layout::right_to_left(Align::Center)));
    {
        let ui = &mut action_ui;
        if let Some((on, id)) = row.switch {
            if widgets::switch(ui, on, &row.title).clicked() {
                *switched = Some((id, !on));
            }
        } else if let Some((label, id)) = &row.action {
            let enabled = menus::enabled(app, c, id);
            // "Open folder" and "Try again" appear in more than one row: the name says which.
            let name = format!("{label} ({})", row.title);
            if ui.add_enabled_ui(enabled, |ui| widgets::button_named(ui, label, &name, Variant::Secondary)).inner.clicked() {
                *clicked = Some(id);
            }
        }
    }
}

fn typora_row(status: &Status) -> Row {
    match &status.typora {
        Some(typora) => {
            let title = match &typora.version {
                Some(version) => trf("Typora {version}", &[("version", version)]),
                None => tr("Typora").to_owned(),
            };
            let (tone, text) = if status.typora_running() { (Some(Tone::Good), tr("Running")) } else { (None, tr("Closed")) };
            Row {
                icon: Icon::Pen,
                title,
                detail: typora.folder.display().to_string(),
                tone,
                status: text.to_owned(),
                action: Some((tr("Open folder").to_owned(), menus::OPEN_TYPORA_FOLDER)),
                switch: None,
            }
        }
        None => Row {
            icon: Icon::Pen,
            title: tr("Typora").to_owned(),
            detail: tr("Not found where its installer puts it").to_owned(),
            tone: Some(Tone::Warn),
            status: tr("Not found").to_owned(),
            action: Some((tr("Choose folder…").to_owned(), menus::CHOOSE_TYPORA_FOLDER)),
            switch: None,
        },
    }
}

fn plugin_system_row(c: &Controller, status: &Status) -> Row {
    let installed = status.installed.as_ref();
    let title = match installed {
        Some(installed) => trf("Community plugin system {version}", &[("version", &installed.loader.core_version)]),
        None => tr("Community plugin system").to_owned(),
    };
    let detail = match &status.root {
        Some(root) => root.display().to_string(),
        None => tr("typora-community-plugin, from GitHub").to_owned(),
    };
    let (tone, text, action) = match (installed, &c.live.core) {
        (_, Update::Installing(release)) => (Some(Tone::Info), trf("Installing {version}…", &[("version", &release.version)]), None),
        (None, _) => (None, tr("Not installed").to_owned(), Some((tr("Install").to_owned(), menus::INSTALL_CORE))),
        (Some(installed), _) if !installed.core_present => {
            (Some(Tone::Bad), tr("Files incomplete").to_owned(), Some((tr("Reinstall").to_owned(), menus::INSTALL_CORE)))
        }
        (Some(_), Update::Available(release)) => {
            (Some(Tone::Info), trf("{version} available", &[("version", &release.version)]), Some((tr("Update").to_owned(), menus::INSTALL_CORE)))
        }
        (Some(_), Update::UpToDate(..)) => (Some(Tone::Good), tr("Up to date").to_owned(), Some((tr("Check now").to_owned(), menus::CHECK_NOW))),
        (Some(_), Update::Checking) => (None, tr("Looking for updates…").to_owned(), None),
        (Some(_), Update::Failed(_)) => {
            (Some(Tone::Warn), tr("Could not look for updates").to_owned(), Some((tr("Try again").to_owned(), menus::CHECK_NOW)))
        }
        (Some(_), Update::Unknown) => (Some(Tone::Good), tr("Installed").to_owned(), Some((tr("Check now").to_owned(), menus::CHECK_NOW))),
    };
    Row { icon: Icon::Puzzle, title, detail, tone, status: text, action, switch: None }
}

fn loader_row(c: &Controller, status: &Status) -> Row {
    let detail = status
        .typora
        .as_ref()
        .and_then(|typora| typora.window_html.as_ref())
        .map_or_else(|| tr("Typora's window.html").to_owned(), |path| path.display().to_string());
    let repair = Some((tr("Repair").to_owned(), menus::REPAIR));
    let (tone, text, action) = match &status.hook {
        HookStatus::Present => (Some(Tone::Good), tr("In place").to_owned(), None),
        HookStatus::Duplicated => (Some(Tone::Warn), tr("In place twice").to_owned(), repair),
        HookStatus::Missing if !status.is_installed() => (None, tr("Not set up").to_owned(), None),
        HookStatus::Missing if c.live.work.is_some() => (Some(Tone::Info), tr("Being put back…").to_owned(), None),
        HookStatus::Missing => (Some(Tone::Warn), tr("Missing").to_owned(), repair),
        HookStatus::NoFile => (Some(Tone::Warn), tr("window.html not found").to_owned(), None),
        HookStatus::Unreadable(_) => (Some(Tone::Bad), tr("Cannot be read").to_owned(), None),
    };
    Row { icon: Icon::Wrench, title: tr("Loader in Typora").to_owned(), detail, tone, status: text, action, switch: None }
}

fn link_row(status: &Status) -> Row {
    let link = status.paths.as_ref().map(|paths| paths.link.display().to_string()).unwrap_or_default();
    let (detail, tone, text) = match &status.link {
        LinkState::Linked(target) => {
            (trf("{link}, linked to {target}", &[("link", &link), ("target", &target.display())]), Some(Tone::Good), tr("Linked"))
        }
        LinkState::Folder => (link, Some(Tone::Good), tr("Folder")),
        LinkState::Missing => (link, None, tr("Not there yet")),
        LinkState::Broken(target) => {
            (trf("{link}, linked to the missing {target}", &[("link", &link), ("target", &target.display())]), Some(Tone::Bad), tr("Broken link"))
        }
    };
    let action = status.root.is_some().then(|| (tr("Open folder").to_owned(), menus::OPEN_PLUGIN_FOLDER));
    Row { icon: Icon::Link, title: tr("Plugin folder").to_owned(), detail, tone, status: text.to_owned(), action, switch: None }
}

fn silent_row(c: &Controller, status: &Status) -> Row {
    let tasks = c.live.tasks.unwrap_or_default();
    let detail = tr("Scheduled tasks that repair Typora and update Plugin Keeper without a Windows prompt").to_owned();
    let (tone, text, action) = if !status.installed_copy {
        (None, tr("Needs the installed version").to_owned(), None)
    } else if tasks.all() {
        (Some(Tone::Good), tr("Set up").to_owned(), None)
    } else if c.live.tasks.is_none() {
        (None, tr("Checking…").to_owned(), None)
    } else if status.writable {
        (None, tr("Not needed for repairs").to_owned(), Some((tr("Set up…").to_owned(), menus::SETUP)))
    } else {
        (Some(Tone::Warn), tr("Not set up").to_owned(), Some((tr("Set up…").to_owned(), menus::SETUP)))
    };
    Row { icon: Icon::ShieldLock, title: tr("Silent repairs and updates").to_owned(), detail, tone, status: text, action, switch: None }
}

fn app_row(c: &Controller, status: &Status) -> Row {
    let title = trf("Plugin Keeper {version}", &[("version", &own_version())]);
    let detail =
        if status.installed_copy { tr("Updates itself from its GitHub releases") } else { tr("Portable copy: tells you about new versions") };
    let (tone, text, action) = match &c.live.app {
        Update::Available(release) if c.updates_itself() => (
            Some(Tone::Info),
            trf("{version} available", &[("version", &release.version)]),
            Some((tr("Install").to_owned(), menus::INSTALL_APP_UPDATE)),
        ),
        Update::Available(release) => (
            Some(Tone::Info),
            trf("{version} available", &[("version", &release.version)]),
            Some((tr("Project page").to_owned(), menus::HELP_PROJECT)),
        ),
        Update::Installing(_) => (Some(Tone::Info), tr("Installing…").to_owned(), None),
        Update::UpToDate(..) => (Some(Tone::Good), tr("Up to date").to_owned(), None),
        Update::Checking => (None, tr("Looking for updates…").to_owned(), None),
        Update::Failed(_) => (Some(Tone::Warn), tr("Could not look for updates").to_owned(), Some((tr("Try again").to_owned(), menus::CHECK_NOW))),
        Update::Unknown => (None, tr("Not looked yet").to_owned(), None),
    };
    Row { icon: Icon::Download, title, detail: detail.to_owned(), tone, status: text, action, switch: None }
}

fn autostart_row(c: &Controller) -> Row {
    let on = c.session.document().start_with_windows;
    let text = match c.live.autostart {
        Some(applied) if applied != on => tr("Windows does not agree yet"),
        _ if on => tr("On"),
        _ => tr("Off"),
    };
    Row {
        icon: Icon::Power,
        title: tr("Start with Windows").to_owned(),
        detail: tr("Waits in the notification area and acts when Typora starts or is updated").to_owned(),
        tone: on.then_some(Tone::Good),
        status: text.to_owned(),
        action: None,
        switch: Some((on, commands::SET_START_WITH_WINDOWS)),
    }
}
