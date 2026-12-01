//! The dock at the end of the window: the installed plugins, the plugin system's changelog, the
//! backups of `window.html`, and the activity log.

use egui::{Frame, Margin, RichText, Sense, Ui, vec2};
use pluginkeeper_core::markdown::{Block, Span};

use crate::app::{App, DockTab};
use crate::controller::{Controller, Level, Loadable};
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Tone, Variant};

/// Indentation per list level in the changelog, and the width of a bullet's column.
const LIST_INDENT: f32 = 14.0;
/// Radius of a list bullet.
const BULLET_RADIUS: f32 = 2.0;
/// Line height of the changelog's text, as a multiple of its size.
const LINE_HEIGHT: f32 = 1.45;

const TABS: [(DockTab, &str); 4] =
    [(DockTab::Plugins, "Plugins"), (DockTab::Changelog, "Changelog"), (DockTab::Backups, "Backups"), (DockTab::Log, "Log")];

pub fn show(app: &mut App, c: &mut Controller, ui: &mut Ui, t: &Tokens) {
    let rect = ui.max_rect();
    ui.painter().vline(rect.left() + 0.5, rect.y_range(), t.hairline());
    ui.spacing_mut().item_spacing.y = 0.0;
    let labels: Vec<&str> = TABS.iter().map(|(_, label)| tr(label)).collect();
    let active = TABS.iter().position(|(tab, _)| *tab == app.ui.dock_tab).unwrap_or(0);
    if let Some(clicked) = widgets::tabs(ui, &labels, active)
        && let Some((tab, _)) = TABS.get(clicked)
    {
        app.ui.dock_tab = *tab;
    }
    if app.ui.dock_tab == DockTab::Changelog {
        c.load_changelog();
    }
    let body = Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8));
    egui::ScrollArea::vertical().id_salt(("dock", active)).auto_shrink([false, false]).show(ui, |ui| {
        body.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = t.space.stack;
            match app.ui.dock_tab {
                DockTab::Plugins => plugins(app, c, ui, t),
                DockTab::Changelog => changelog(app, c, ui, t),
                DockTab::Backups => backups(app, c, ui, t),
                DockTab::Log => log(c, ui, t),
            }
        });
    });
}

fn faint(text: impl Into<String>, t: &Tokens) -> RichText {
    RichText::new(text).size(t.font.caption).color(t.text.faint)
}

fn wrapped(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap());
}

fn plugins(app: &mut App, c: &Controller, ui: &mut Ui, t: &Tokens) {
    let Some(status) = c.live.status.as_ref() else { return };
    if !status.is_installed() {
        wrapped(ui, faint(tr("Once the plugin system is installed, the plugins you add in Typora are listed here."), t));
        return;
    }
    let plugins = &status.plugins;
    if plugins.is_empty() {
        wrapped(
            ui,
            faint(
                tr(
                    "No plugins yet. In Typora, press Ctrl+. and open the Plugin Marketplace to add some. Plugins installed for one vault only are not listed.",
                ),
                t,
            ),
        );
        return;
    }
    let on = plugins.iter().filter(|plugin| plugin.enabled).count();
    ui.label(RichText::new(trf("{n} installed, {on} switched on", &[("n", &plugins.len()), ("on", &on)])).size(t.font.label).color(t.text.muted));
    widgets::search_field(ui, &mut app.plugin_search, tr("Filter plugins"), ui.available_width());
    let needle = app.plugin_search.trim().to_lowercase();
    for plugin in plugins.iter().filter(|plugin| {
        needle.is_empty()
            || [&plugin.manifest.name, &plugin.manifest.id, &plugin.manifest.description, &plugin.manifest.author]
                .iter()
                .any(|text| text.to_lowercase().contains(&needle))
    }) {
        let manifest = &plugin.manifest;
        ui.add_space(t.space.inline);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&manifest.name).family(theme::semibold()));
            if !manifest.version.is_empty() {
                ui.label(faint(&manifest.version, t));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (tone, text) = if plugin.enabled { (Some(Tone::Good), tr("On")) } else { (None, tr("Off")) };
                widgets::status_dot(ui, tone, text);
            });
        });
        if !manifest.description.is_empty() {
            wrapped(ui, RichText::new(&manifest.description).size(t.font.label).color(t.text.muted));
        }
        ui.horizontal(|ui| {
            if !manifest.author.is_empty() {
                ui.label(faint(trf("by {author}", &[("author", &manifest.author)]), t));
            }
            if let (Some(repo), Some(open)) = (&manifest.repo, &app.services.open)
                && ui.link(RichText::new(tr("Repository")).size(t.font.caption)).on_hover_text(repo).clicked()
            {
                open(repo);
            }
            if let Some(open) = &app.services.open
                && ui.link(RichText::new(tr("Folder")).size(t.font.caption)).clicked()
            {
                open(&plugin.folder.to_string_lossy());
            }
        });
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.center().y, t.hairline());
    }
}

fn changelog(app: &App, c: &Controller, ui: &mut Ui, t: &Tokens) {
    let blocks = match &c.live.changelog {
        Loadable::Idle | Loadable::Loading => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(t.size.icon_sm));
                ui.label(faint(tr("Loading the changelog from GitHub…"), t));
            });
            return;
        }
        Loadable::Ready(Err(error)) => {
            wrapped(ui, RichText::new(trf("The changelog could not be loaded: {error}", &[("error", error)])).color(t.status.bad.fg));
            return;
        }
        Loadable::Ready(Ok(blocks)) => blocks,
    };
    let installed =
        c.live.status.as_ref().and_then(|status| status.installed.as_ref()).map(|installed| format!("v{}", installed.loader.core_version));
    for block in blocks {
        match block {
            // The document's own title ("Changelog") repeats the tab.
            Block::Heading(1, _) => {}
            Block::Heading(_, spans) => {
                ui.add_space(t.space.item);
                ui.horizontal(|ui| {
                    let text = pluginkeeper_core::markdown::plain(spans);
                    ui.label(RichText::new(&text).family(theme::semibold()).size(t.font.title));
                    if installed.as_deref() == Some(text.trim()) {
                        widgets::status_dot(ui, Some(Tone::Good), tr("installed"));
                    }
                });
            }
            Block::Item { depth, spans } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(f32::from(*depth) * LIST_INDENT);
                    // The bullet is drawn, not a glyph: every font has a circle.
                    let (mark, _) = ui.allocate_exact_size(vec2(LIST_INDENT, t.font.label + 4.0), Sense::hover());
                    ui.painter().circle_filled(egui::pos2(mark.center().x, mark.top() + (t.font.label + 4.0) / 2.0), BULLET_RADIUS, t.text.faint);
                    inline(app, ui, spans, t);
                });
            }
            Block::Paragraph(spans) => inline(app, ui, spans, t),
        }
    }
}

/// A block's runs, wrapped. Links open in the browser.
fn inline(app: &App, ui: &mut Ui, spans: &[Span], t: &Tokens) {
    // One line height for every run, so a run in another face (code) sits on the same line.
    let line = Some(t.font.label * LINE_HEIGHT);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for span in spans {
            match span {
                Span::Text(text) => {
                    ui.label(RichText::new(text).size(t.font.label).line_height(line));
                }
                Span::Strong(text) => {
                    ui.label(RichText::new(text).size(t.font.label).line_height(line).family(theme::semibold()));
                }
                Span::Code(text) => {
                    ui.label(RichText::new(text).size(t.font.mono).line_height(line).family(egui::FontFamily::Monospace).color(t.text.muted));
                }
                Span::Link(text, address) => {
                    if ui.link(RichText::new(text).size(t.font.label).line_height(line)).on_hover_text(address).clicked()
                        && let Some(open) = &app.services.open
                    {
                        open(address);
                    }
                }
            }
        }
    });
}

fn backups(app: &mut App, c: &Controller, ui: &mut Ui, t: &Tokens) {
    let Some(status) = c.live.status.as_ref() else { return };
    wrapped(
        ui,
        faint(
            tr(
                "Before the loader first goes into a window.html, the original is copied here. If Typora ever stays white, restore the copy of your Typora version.",
            ),
            t,
        ),
    );
    let current = status.typora.as_ref().and_then(|typora| typora.version.clone()).unwrap_or_default();
    if status.backups.is_empty() {
        ui.label(faint(tr("No backups yet."), t));
    }
    let mut restore = None;
    for backup in &status.backups {
        ui.add_space(t.space.inline);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(trf("Typora {version}", &[("version", &backup.typora_version)])).family(theme::semibold()));
                let when =
                    backup.created.map(|time| chrono::DateTime::<chrono::Local>::from(time).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
                ui.label(faint(format!("{when} · {} KB", backup.size.div_ceil(1024)), t));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fits = backup.typora_version == current;
                let idle = c.live.work.is_none();
                let response = ui.add_enabled_ui(fits && idle, |ui| widgets::button(ui, tr("Restore…"), Variant::Secondary)).inner;
                let response = if fits { response } else { response.on_disabled_hover_text(tr("This copy belongs to another Typora version.")) };
                if response.clicked() {
                    restore = Some(backup.name.clone());
                }
            });
        });
    }
    if let Some(name) = restore {
        app.dialog = Some(Dialog::Restore { name });
    }
    if let (Some(folder), Some(open)) = (&status.backups_folder, &app.services.open) {
        ui.add_space(t.space.item);
        if widgets::button_with_icon(ui, Icon::Archive, tr("Open the backup folder"), Variant::Ghost).clicked() {
            let _ = std::fs::create_dir_all(folder);
            open(&folder.to_string_lossy());
        }
    }
}

fn log(c: &Controller, ui: &mut Ui, t: &Tokens) {
    let lines = &c.live.log;
    if lines.is_empty() {
        ui.label(faint(tr("Nothing has happened yet."), t));
    }
    ui.spacing_mut().item_spacing.y = t.space.inline;
    // Newest first: what just happened is what people look for.
    for line in lines.iter().rev() {
        let ink = match line.level {
            Level::Info => t.text.muted,
            Level::Warning => t.status.warn.fg,
            Level::Error => t.status.bad.fg,
        };
        ui.horizontal_top(|ui| {
            let time = chrono::DateTime::<chrono::Local>::from(line.time).format("%H:%M:%S").to_string();
            ui.label(RichText::new(time).family(egui::FontFamily::Monospace).size(t.font.mono).color(t.text.faint));
            ui.add(egui::Label::new(RichText::new(&line.text).size(t.font.label).color(ink)).wrap());
        });
    }
}
