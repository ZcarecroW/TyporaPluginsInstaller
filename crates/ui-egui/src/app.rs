//! The app's window: a title bar with the menu, a toolbar, a banner when something needs the
//! user, the status overview, a dock with plugins, changelog, backups and the activity log, and
//! a status bar.
//!
//! The window owns nothing but its own interface state. Settings, what was found and the work in
//! progress live in the [`Controller`]; panels read it and act through it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use egui::{Align, Align2, Frame, Layout, Margin, RichText, Sense, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::controller::{Controller, Summary, Update, Work};
use crate::dialogs::Dialog;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, Appearance, Density, Mode, Tokens};
use crate::widgets::{self, Tone, Variant};
use crate::{APP_NAME, dialogs, dock, menus, overview, window};

const STORAGE_KEY: &str = "ui";
/// Seconds a toast stays.
const TOAST_SECONDS: f64 = 5.0;
/// Distance of the toasts from the window's bottom edge.
const TOAST_OFFSET: f32 = 48.0;
/// The frame at which a window that starts hidden is hidden: the first one after it appeared.
const FRAMES_BEFORE_HIDING: u8 = 2;
/// The window redraws at least this often while it is shown (a hidden window is looked after by
/// the desktop binary's upkeep thread and draws nothing).
const HEARTBEAT: Duration = Duration::from_secs(2);
/// Below this window width the toolbar's buttons show icons only.
const TOOLBAR_COMPACT_BELOW: f32 = 900.0;
/// Below this window width the dock is hidden to leave room for the overview.
const DOCK_HIDDEN_BELOW: f32 = 720.0;
/// The shortest time between two frame starts: 60 frames a second, what most screens show.
///
/// egui asks for a frame for every mouse move (and one more after it) and relies on vsync to
/// wait, which does not hold here: with OpenGL on Windows, a mouse that reports 1000 times a
/// second drew 1074 frames a second and took 132 % of a core. Measured on a 60 Hz screen with
/// an NVIDIA card (`PLUGINKEEPER_FRAME_STATS`): with this limit 59 frames and 9-11 % of a core
/// while the mouse moves over the window; with 120 frames a second (8.3 ms), 116 frames and
/// 18-20 %, because each frame after a pause costs the graphics driver more. A status window
/// gains nothing from more frames than the screen shows.
const MIN_FRAME: Duration = Duration::from_micros(16_667);
/// With this environment variable set, the window logs how many frames it drew and what they
/// cost, every [`STATS_EVERY`], and every frame slower than [`SLOW_FRAME`].
pub const FRAME_STATS_VARIABLE: &str = "PLUGINKEEPER_FRAME_STATS";
const STATS_EVERY: Duration = Duration::from_secs(5);
const SLOW_FRAME: Duration = Duration::from_millis(50);

/// The dock's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockTab {
    #[default]
    Plugins,
    Changelog,
    Backups,
    Log,
}

/// Interface state that survives restarts. Everything here is a preference, never a setting.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    pub appearance: Appearance,
    pub density: Density,
    pub show_dock: bool,
    pub dock_tab: DockTab,
}

impl Default for UiState {
    fn default() -> Self {
        Self { appearance: Appearance::System, density: Density::Compact, show_dock: true, dock_tab: DockTab::Plugins }
    }
}

pub type Pick = Box<dyn Fn() -> Option<PathBuf>>;
pub type Open = Box<dyn Fn(&str)>;

/// What the platform provides. The desktop binary fills these in; tests leave them empty.
#[derive(Default)]
pub struct Services {
    /// Asks for a folder (Typora's).
    pub pick_folder: Option<Pick>,
    /// Opens a folder, a file or a web page with Explorer.
    pub open: Option<Open>,
    /// Hides the window to the notification area. Without it, closing the window quits.
    pub hide: Option<Box<dyn Fn()>>,
    /// Set from outside the window (the notification-area menu) to ask the app to quit.
    pub quit_requested: Option<Arc<AtomicBool>>,
    /// Whether the user can see the native window (minimized counts as not). A hidden window may still run a frame when asked to
    /// repaint, so the frame itself proves nothing.
    pub visible: Option<Box<dyn Fn() -> bool>>,
}

struct Toast {
    message: String,
    error: bool,
    expires_at: f64,
}

pub struct App {
    pub controller: Arc<Mutex<Controller>>,
    pub ui: UiState,
    pub services: Services,
    /// The open dialog, if any.
    pub dialog: Option<Dialog>,
    /// The plugin list's filter.
    pub plugin_search: String,
    toasts: Vec<Toast>,
    /// The appearance last given to egui, to restyle only on change.
    applied: Option<(Mode, Density)>,
    /// Hide the window to the notification area as soon as it has appeared (`--background`).
    pub start_hidden: bool,
    /// Frames drawn so far, up to the few that matter at the start.
    frames: u8,
    /// The window is really closing, not hiding.
    quitting: bool,
    /// When the last frame started (see [`MIN_FRAME`]), and how long that frame waited for it.
    last_frame: Option<Instant>,
    slept: Duration,
    /// Frame statistics, when asked for with [`FRAME_STATS_VARIABLE`].
    stats: Option<FrameStats>,
    /// When the process started, to log how long the window took; taken by the first frame.
    pub started: Option<Instant>,
}

/// Counts frames and their cost for the log (see [`FRAME_STATS_VARIABLE`]).
struct FrameStats {
    since: Instant,
    frames: u32,
    busy: Duration,
    slowest: Duration,
}

impl FrameStats {
    fn new() -> Self {
        Self { since: Instant::now(), frames: 0, busy: Duration::ZERO, slowest: Duration::ZERO }
    }

    /// Adds one frame that cost `work`, and logs a summary when one is due.
    fn record(&mut self, work: Duration) {
        self.frames += 1;
        self.busy += work;
        self.slowest = self.slowest.max(work);
        if work > SLOW_FRAME {
            log::info!("pluginkeeper: slow frame: {:.1} ms", work.as_secs_f64() * 1000.0);
        }
        let span = self.since.elapsed();
        if span >= STATS_EVERY {
            let average = if self.frames == 0 { 0.0 } else { self.busy.as_secs_f64() * 1000.0 / f64::from(self.frames) };
            log::info!(
                "pluginkeeper: frames: {} in {:.1} s ({:.0} a second), {:.2} ms average, {:.2} ms slowest, {:.1} % of one core",
                self.frames,
                span.as_secs_f64(),
                f64::from(self.frames) / span.as_secs_f64(),
                average,
                self.slowest.as_secs_f64() * 1000.0,
                self.busy.as_secs_f64() / span.as_secs_f64() * 100.0,
            );
            *self = Self::new();
        }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, controller: Arc<Mutex<Controller>>, services: Services) -> Self {
        let ui = cc.storage.and_then(|storage| eframe::get_value(storage, STORAGE_KEY)).unwrap_or_default();
        let mut app = Self::with(controller, ui);
        app.services = services;
        app
    }

    /// The app without the platform's services and without a system behind it: tests and
    /// offscreen rendering.
    pub fn headless(ui: UiState) -> Self {
        Self::with(Arc::new(Mutex::new(Controller::headless())), ui)
    }

    fn with(controller: Arc<Mutex<Controller>>, ui: UiState) -> Self {
        Self {
            controller,
            ui,
            services: Services::default(),
            dialog: None,
            plugin_search: String::new(),
            toasts: Vec::new(),
            applied: None,
            start_hidden: false,
            frames: 0,
            quitting: false,
            last_frame: None,
            slept: Duration::ZERO,
            stats: std::env::var_os(FRAME_STATS_VARIABLE).is_some().then(FrameStats::new),
            started: None,
        }
    }

    /// Waits so that frames start at most every [`MIN_FRAME`], and returns how long it waited.
    fn pace(&mut self) -> Duration {
        let wait =
            self.last_frame.map(|last| last.elapsed()).filter(|elapsed| *elapsed < MIN_FRAME).map_or(Duration::ZERO, |elapsed| MIN_FRAME - elapsed);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        self.last_frame = Some(Instant::now());
        wait
    }

    /// The controller, for this frame. A panic elsewhere while it was locked leaves plain data.
    pub fn lock(controller: &Arc<Mutex<Controller>>) -> MutexGuard<'_, Controller> {
        controller.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs a settings command from outside a frame (tests, scripts).
    pub fn run(&mut self, id: &str, params: Value) -> Option<Value> {
        Self::lock(&self.controller).run(id, params)
    }

    /// Really quits (the close button only hides the window when there is a notification-area icon).
    pub fn quit(&mut self, ctx: &egui::Context) {
        log::info!("pluginkeeper: quitting, closing the window");
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Opens the dock on `tab`.
    pub fn show_tab(&mut self, tab: DockTab) {
        self.ui.show_dock = true;
        self.ui.dock_tab = tab;
    }

    // --- Frame -------------------------------------------------------------------------------

    /// The part of a frame that is not drawing: appearance, incoming data, shortcuts, closing.
    pub fn step(&mut self, ctx: &egui::Context) {
        let mode = self.ui.appearance.mode(ctx.system_theme());
        if self.applied != Some((mode, self.ui.density)) {
            theme::apply(ctx, mode, self.ui.density);
            self.applied = Some((mode, self.ui.density));
        }
        // The windowing layer shows the window after its first frame whatever it was asked, so a
        // start in the notification area hides it right after that.
        self.frames = self.frames.saturating_add(1);
        if self.start_hidden && self.frames == FRAMES_BEFORE_HIDING {
            self.start_hidden = false;
            if let Some(hide) = &self.services.hide {
                hide();
            }
        } else if self.start_hidden {
            ctx.request_repaint();
        }
        let visible = !self.start_hidden && self.services.visible.as_ref().is_none_or(|visible| visible());
        // A hidden window asks for no frames: the upkeep thread looks after the controller then.
        if visible || self.quitting {
            ctx.request_repaint_after(HEARTBEAT);
        }
        if visible && let Some(started) = self.started.take() {
            log::info!("pluginkeeper: the window is ready, {} ms after the start", started.elapsed().as_millis());
        }
        let controller = self.controller.clone();
        let mut c = Self::lock(&controller);
        c.window_visible = visible;
        c.tick();
        let now = ctx.input(|input| input.time);
        for (message, error) in c.live.notices.drain(..) {
            self.toasts.retain(|toast| toast.message != message);
            self.toasts.push(Toast { message, error, expires_at: now + TOAST_SECONDS });
        }
        // Escape during a typing run takes the whole run back.
        if c.session.in_gesture() && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            c.session.cancel_gesture();
        }
        if self.dialog.is_none() {
            menus::shortcuts(self, &mut c, ctx);
        }
        let quit_asked = self.services.quit_requested.as_ref().is_some_and(|flag| flag.swap(false, Ordering::Relaxed));
        if quit_asked {
            self.quit(ctx);
        } else if self.quitting {
            // A close command sent in a pass without a shown window can be lost: ask until it takes.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            match &self.services.hide {
                // The close button hides: the app keeps watching Typora from the notification area.
                Some(hide) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    hide();
                }
                None => self.quitting = true,
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let t = Tokens::get(&ctx);
        let controller = self.controller.clone();
        let mut c = Self::lock(&controller);
        let c = &mut *c;
        let chrome = Frame::NONE.fill(t.surface.chrome);
        let bar = |id: &'static str, height: f32| egui::Panel::top(id).exact_size(height).resizable(false).frame(chrome);
        bar("title-bar", t.size.bar_title).show(ui, |ui| self.title_bar(c, ui, &t));
        bar("toolbar", t.size.bar_options).show(ui, |ui| self.toolbar(c, ui, &t));
        if let Some((tone, text, actions)) = banner(c) {
            egui::Panel::top("banner").resizable(false).frame(Frame::NONE).show(ui, |ui| {
                let labels: Vec<&str> = actions.iter().map(|(label, _)| tr(label)).collect();
                if let Some(id) = widgets::banner(ui, tone, &text, &labels).and_then(|index| actions.get(index)).map(|(_, id)| *id) {
                    if id == DISMISS_FAILURE {
                        c.live.failure = None;
                    } else {
                        menus::invoke(self, c, &ctx, id);
                    }
                }
            });
        }
        egui::Panel::bottom("status-bar").exact_size(t.size.bar_status).resizable(false).frame(chrome).show(ui, |ui| status_bar(c, ui, &t));
        if self.ui.show_dock && ctx.content_rect().width() >= DOCK_HIDDEN_BELOW {
            let panel = Frame::NONE.fill(t.surface.panel);
            egui::Panel::right("dock").exact_size(t.size.dock_column).resizable(false).frame(panel).show(ui, |ui| dock::show(self, c, ui, &t));
        }
        egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.canvas)).show(ui, |ui| overview::show(self, c, ui, &t));
        dialogs::show(self, c, &ctx, &t);
        self.show_toasts(&ctx, &t);
        window::window_edges(&ctx);
    }

    fn title_bar(&mut self, c: &mut Controller, ui: &mut Ui, t: &Tokens) {
        window::title_bar_drag(ui);
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
        ui.horizontal_centered(|ui| {
            ui.add_space(window::leading_inset() + t.space.pad_panel);
            let (mark, _) = ui.allocate_exact_size(vec2(t.size.icon_md, t.size.icon_md), Sense::hover());
            icons::paint(ui, Icon::Puzzle, mark.center(), t.size.icon_md, t.accent.text);
            ui.label(RichText::new(APP_NAME).family(theme::semibold()).size(t.font.title));
            menus::menu_bar(self, c, ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if window::draws_caption_buttons() {
                    window::caption_buttons(ui, t.size.bar_title);
                }
                ui.add_space(t.space.inline);
                let ctx = ui.ctx().clone();
                if widgets::icon_button(ui, Icon::Gear, tr("Settings"), t.size.control_md, false).clicked() {
                    menus::invoke(self, c, &ctx, menus::APP_SETTINGS);
                }
                // The icon shows the appearance chosen now; a click moves to the next one.
                let (icon, label) = match self.ui.appearance {
                    Appearance::System => (Icon::Contrast, "Appearance: like Windows. Click for light"),
                    Appearance::Light => (Icon::Sun, "Appearance: light. Click for dark"),
                    Appearance::Dark => (Icon::Moon, "Appearance: dark. Click to follow Windows"),
                };
                if widgets::icon_button(ui, icon, tr(label), t.size.control_md, false).clicked() {
                    menus::invoke(self, c, &ctx, menus::VIEW_TOGGLE_MODE);
                }
            });
        });
    }

    fn toolbar(&mut self, c: &mut Controller, ui: &mut Ui, t: &Tokens) {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
        let compact = rect.width() < TOOLBAR_COMPACT_BELOW;
        let ctx = ui.ctx().clone();
        ui.horizontal_centered(|ui| {
            ui.add_space(t.space.pad_panel);
            if let Some((icon, label, id)) = primary_action(c) {
                let enabled = menus::enabled(self, c, id);
                let clicked = ui.add_enabled_ui(enabled, |ui| widgets::button_with_icon(ui, icon, &label, Variant::Primary)).inner.clicked();
                if clicked {
                    menus::invoke(self, c, &ctx, id);
                }
            } else {
                ui.add_space(t.space.inline);
                widgets::status_dot(ui, Some(Tone::Good), tr("All set"));
                ui.add_space(t.space.inline);
            }
            separator(ui, t);
            let buttons = [
                (Icon::Refresh, "Check now", "Look for new versions now", menus::CHECK_NOW),
                (Icon::Restart, "Restart Typora", "Restart Typora so it loads the plugin system", menus::RESTART_TYPORA),
                (Icon::Folder, "Plugin folder", "Open the plugin folder", menus::OPEN_PLUGIN_FOLDER),
            ];
            let primary = primary_action(c).map(|(_, _, id)| id);
            // The main button already offers it (Restart Typora): not twice side by side.
            for (icon, short, long, id) in buttons.into_iter().filter(|button| Some(button.3) != primary) {
                let enabled = menus::enabled(self, c, id);
                let clicked = ui
                    .add_enabled_ui(enabled, |ui| {
                        if compact {
                            widgets::icon_button(ui, icon, tr(long), t.size.control_md, false)
                        } else {
                            widgets::button_with_icon(ui, icon, tr(short), Variant::Secondary).on_hover_text(tr(long))
                        }
                    })
                    .inner
                    .clicked();
                if clicked {
                    menus::invoke(self, c, &ctx, id);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(t.space.pad_panel);
                if let Some(work) = &c.live.work {
                    widgets::spinner(ui, t.size.icon_sm);
                    ui.label(RichText::new(work_text(work)).size(t.font.label).color(t.text.muted));
                }
            });
        });
    }

    pub fn toast(&mut self, ctx: &egui::Context, message: impl Into<String>, error: bool) {
        let now = ctx.input(|input| input.time);
        let message = message.into();
        self.toasts.retain(|toast| toast.message != message);
        self.toasts.push(Toast { message, error, expires_at: now + TOAST_SECONDS });
    }

    fn show_toasts(&mut self, ctx: &egui::Context, t: &Tokens) {
        let now = ctx.input(|input| input.time);
        self.toasts.retain(|toast| toast.expires_at > now);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        egui::Area::new(egui::Id::unique("toasts")).order(egui::Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -TOAST_OFFSET)).show(
            ctx,
            |ui| {
                for toast in &self.toasts {
                    let tone = if toast.error { &t.status.bad } else { &t.status.good };
                    let frame = Frame::new()
                        .fill(tone.bg)
                        .stroke(Stroke::new(1.0, tone.border))
                        .corner_radius(egui::CornerRadius::same(t.radius.surface))
                        .inner_margin(Margin::symmetric(t.space.section as i8, t.space.item as i8));
                    frame.show(ui, |ui| {
                        ui.set_max_width(t.size.dialog_width);
                        ui.label(RichText::new(&toast.message).color(tone.fg));
                    });
                }
            },
        );
    }
}

/// What the backend is doing, in a few words.
pub fn work_text(work: &Work) -> String {
    match work {
        Work::InstallingCore(version) => trf("Installing the plugin system {version}…", &[("version", version)]),
        Work::Repairing => tr("Putting the loader into Typora…").to_owned(),
        Work::SettingUp => tr("Setting up (confirm the Windows prompt)…").to_owned(),
        Work::Removing => tr("Removing the plugin system from Typora…").to_owned(),
        Work::Restoring => tr("Restoring window.html…").to_owned(),
        Work::RestartingTypora => tr("Restarting Typora…").to_owned(),
        Work::StartingAppUpdate => tr("Starting the update of Plugin Keeper…").to_owned(),
    }
}

/// The toolbar's main button for the state the system is in: (icon, label, menu command).
pub fn primary_action(c: &Controller) -> Option<(Icon, String, &'static str)> {
    let status = c.live.status.as_ref()?;
    if status.typora.is_none() {
        return Some((Icon::Folder, tr("Choose Typora's folder…").to_owned(), menus::CHOOSE_TYPORA_FOLDER));
    }
    if !status.is_installed() {
        return Some((Icon::Download, tr("Install plugin system").to_owned(), menus::INSTALL_CORE));
    }
    if !status.hook.loads() {
        return Some((Icon::Wrench, tr("Repair Typora").to_owned(), menus::REPAIR));
    }
    if let Some(release) = c.live.core.available() {
        return Some((Icon::Download, trf("Update to {version}", &[("version", &release.version)]), menus::INSTALL_CORE));
    }
    if c.restart_reason.is_some() {
        return Some((Icon::Restart, tr("Restart Typora").to_owned(), menus::RESTART_TYPORA));
    }
    None
}

/// A thin vertical rule between groups of a bar.
pub fn separator(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(t.space.item, t.size.control_sm), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), t.hairline());
}

/// The banner's "put it away" for a failure, which is not a menu command.
const DISMISS_FAILURE: &str = "ui.banner.dismissFailure";

/// A banner: how it is coloured, what it says, and the buttons it offers (label, menu command),
/// the main one first.
type Notice = (Tone, String, Vec<(&'static str, &'static str)>);

/// The one thing the user most needs to know right now, if anything.
fn banner(c: &Controller) -> Option<Notice> {
    let status = c.live.status.as_ref()?;
    if let Some(failure) = &c.live.failure {
        return Some((Tone::Bad, failure.clone(), vec![("Show the log", menus::VIEW_LOG), ("Dismiss", DISMISS_FAILURE)]));
    }
    if status.typora.is_none() {
        return Some((
            Tone::Warn,
            tr("Typora was not found. If it is installed somewhere unusual, choose its folder.").to_owned(),
            vec![("Choose folder…", menus::CHOOSE_TYPORA_FOLDER)],
        ));
    }
    if !status.is_installed() {
        return Some((
            Tone::Info,
            tr("The community plugin system is not installed yet. Install downloads it from GitHub and sets Typora up to load it.").to_owned(),
            vec![("Install", menus::INSTALL_CORE)],
        ));
    }
    if !status.hook.loads() && c.live.work.is_none() {
        if c.loader_taken_out {
            return Some((
                Tone::Info,
                tr("Typora starts without the plugin system, as you asked. Repair puts it back.").to_owned(),
                vec![("Repair", menus::REPAIR)],
            ));
        }
        let text = match &status.hook {
            pluginkeeper_typora::window_html::HookStatus::Unreadable(why) => trf("Typora's window.html cannot be used: {why}", &[("why", why)]),
            _ => tr("Typora no longer loads the plugin system, most likely because Typora was updated.").to_owned(),
        };
        return Some((Tone::Warn, text, vec![("Repair", menus::REPAIR)]));
    }
    if let Some(reason) = &c.restart_reason {
        return Some((Tone::Info, trf("{reason} Restart Typora to load it.", &[("reason", reason)]), vec![("Restart now", menus::RESTART_TYPORA)]));
    }
    if let Some(release) = c.live.core.available() {
        return Some((
            Tone::Info,
            trf("The plugin system {version} is available.", &[("version", &release.version)]),
            vec![("Update", menus::INSTALL_CORE)],
        ));
    }
    if let Some(release) = c.live.app.available() {
        let text = trf("Plugin Keeper {version} is available.", &[("version", &release.version)]);
        return Some(if c.updates_itself() {
            (Tone::Info, text, vec![("Install", menus::INSTALL_APP_UPDATE)])
        } else {
            (
                Tone::Info,
                format!("{text} {}", tr("This copy cannot update itself; download it from the project page.")),
                vec![("Project page", menus::HELP_PROJECT)],
            )
        });
    }
    None
}

fn status_bar(c: &Controller, ui: &mut Ui, t: &Tokens) {
    let rect = ui.max_rect();
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, t.hairline());
    ui.horizontal_centered(|ui| {
        ui.add_space(t.space.pad_panel);
        let caption = |text: String| RichText::new(text).size(t.font.caption).color(t.text.faint);
        let typora = match c.live.status.as_ref() {
            Some(status) if status.typora_running() => tr("Typora is running").to_owned(),
            Some(status) if status.typora.is_some() => tr("Typora is closed").to_owned(),
            _ => tr("Watching for Typora").to_owned(),
        };
        ui.label(caption(typora));
        separator(ui, t);
        let checked = match (&c.live.core, c.live.checked_core) {
            (Update::Checking, _) => tr("Looking for updates…").to_owned(),
            (Update::Failed(_), Some(when)) => match c.live.core_retry {
                Some(retry) => {
                    trf("Could not look for updates at {time}; trying again at {retry}", &[("time", &clock(when)), ("retry", &clock(retry))])
                }
                None => trf("Could not look for updates at {time}", &[("time", &clock(when))]),
            },
            (_, Some(when)) => trf("Last looked for updates at {time}", &[("time", &clock(when))]),
            _ => tr("Not looked for updates yet").to_owned(),
        };
        ui.label(caption(checked));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(t.space.pad_panel);
            let (tone, text) = c.summary();
            widgets::status_dot(ui, summary_tone(tone), &text);
        });
    });
}

pub fn summary_tone(summary: Summary) -> Option<Tone> {
    match summary {
        Summary::Neutral => None,
        Summary::Good => Some(Tone::Good),
        Summary::Info => Some(Tone::Info),
        Summary::Warn => Some(Tone::Warn),
        Summary::Bad => Some(Tone::Bad),
    }
}

/// The local time of day, as `HH:MM`.
pub fn clock(time: std::time::SystemTime) -> String {
    pluginkeeper_winsys::time::local(time, "%H:%M")
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // eframe reports the previous frame's time, which includes the wait at its start.
        let waited = self.slept;
        self.slept = self.pace();
        if let (Some(stats), Some(seconds)) = (self.stats.as_mut(), frame.info().cpu_usage) {
            stats.record(Duration::from_secs_f32(seconds.max(0.0)).saturating_sub(waited));
        }
        self.step(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.ui);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}
