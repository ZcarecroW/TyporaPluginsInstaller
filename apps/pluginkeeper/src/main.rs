#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

//! Plugin Keeper's desktop binary: arguments, logging, the window, the notification-area icon,
//! and the few steps that run elevated. Everything else lives in the crates so the CLI and the
//! tests share it.
//!
//! The same executable runs in three ways:
//!
//! - **The app** (no argument, or `--background` to start hidden in the notification area): the
//!   user's own rights; watches Typora and keeps the plugin system working.
//! - **An elevated step** (`--elevated-repair`, `--elevated-setup`, `--elevated-unhook`,
//!   `--elevated-restore <backup>`, `--elevated-update`): started through the UAC prompt or a
//!   scheduled task, does one fixed thing and exits with a code. See
//!   `pluginkeeper_typora::elevated`.
//! - **The update helper** (`--apply-update <msi>`): a copy of this executable in the
//!   installation's `updates` folder that closes the app, runs Windows Installer and starts the
//!   new version.

use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use pluginkeeper_core::release::Version;
use pluginkeeper_typora::elevated;
use pluginkeeper_ui_egui::{APP_ID, APP_NAME, App, Backend, Controller, Services, backend, icons, window};
use pluginkeeper_winsys::window::{SingleInstance, Window, error_box};
use pluginkeeper_winsys::{shell, tasks, time, update};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const DEFAULT_SIZE: [f32; 2] = [1040.0, 640.0];
const MIN_SIZE: [f32; 2] = [640.0, 460.0];
const USAGE: &str = "Usage: pluginkeeper [--background] [--quit] [--version]";
/// The name of the signal that asks the running app to quit. Machine-wide, so that an installer
/// running as the system account can reach the app in the user's session.
const QUIT_SIGNAL: &str = r"Global\dev.zcarecrow.pluginkeeper.quit";
/// The name that marks the one running instance.
const INSTANCE: &str = r"Global\dev.zcarecrow.pluginkeeper";
/// How long `--quit` and the update helper wait for the running app to be gone.
const QUIT_WAIT: Duration = Duration::from_secs(30);
/// The log file is started afresh when it has grown past this.
const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// How often the controller is looked after while the window is hidden and draws no frames.
const HIDDEN_TICK: Duration = Duration::from_secs(2);
/// Side of the window and notification-area icon images, in pixels.
const ICON_PIXELS: u32 = 64;
const MENU_OPEN: &str = "open";
const MENU_CHECK: &str = "check";
const MENU_RESTART: &str = "restart";
const MENU_QUIT: &str = "quit";

fn main() -> ExitCode {
    let started = std::time::Instant::now();
    let mut background = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "--background" => background = true,
            // Asks the running app to close and waits until it is gone. For installers and scripts.
            "--quit" => return quit_running(),
            "--version" | "-V" => {
                println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            // The elevated steps: one fixed job each, then exit.
            elevated::ARG_REPAIR => return exit(elevated::repair().code),
            elevated::ARG_SETUP => return exit(elevated::setup().code),
            elevated::ARG_UNHOOK => return exit(elevated::unhook().code),
            elevated::ARG_RESTORE => {
                let name = args.next().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                return exit(elevated::restore(&name).code);
            }
            elevated::ARG_UPDATE => return exit(elevated_update()),
            "--apply-update" => {
                let Some(installer) = args.next().map(PathBuf::from) else { return ExitCode::from(2) };
                return apply_update(&installer);
            }
            other => {
                eprintln!("error: unknown option {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    // One instance: a second start shows the first one's window instead (unless it was a
    // start in the background, which has nothing to show).
    let Some(_instance) = SingleInstance::claim(INSTANCE) else {
        if !background && let Some(window) = Window::find(APP_NAME) {
            window.show();
        }
        return ExitCode::SUCCESS;
    };

    init_logging();
    log::info!("pluginkeeper: {} starting{}", env!("CARGO_PKG_VERSION"), if background { " in the background" } else { "" });
    let last_update = update::installed_folder().as_deref().and_then(update::read_outcome);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("internal error: {info}");
        previous(info);
    }));
    backend::register_notifications(notification_icon().as_deref());
    let update_notice = last_update.and_then(update_notice);

    let hwnd = Arc::new(AtomicIsize::new(0));
    let quit = Arc::new(AtomicBool::new(false));
    let repaint: Arc<Mutex<Option<egui::Context>>> = Arc::default();
    {
        let (quit, hwnd, repaint) = (quit.clone(), hwnd.clone(), repaint.clone());
        pluginkeeper_winsys::window::on_signal(QUIT_SIGNAL, move || {
            log::info!("pluginkeeper: asked to quit by another process");
            ask_to_quit(&quit, &hwnd);
            if let Ok(ctx) = repaint.lock()
                && let Some(ctx) = ctx.as_ref()
            {
                ctx.request_repaint();
            }
        });
    }
    // Filled when the window is created; kept here so the icon leaves the notification area
    // when the app exits.
    let tray: Rc<RefCell<Option<Tray>>> = Rc::default();

    let icon = icons::app_icon_rgba(ICON_PIXELS).map(|rgba| egui::IconData { rgba, width: ICON_PIXELS, height: ICON_PIXELS });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(APP_ID)
        .with_inner_size(DEFAULT_SIZE)
        .with_min_inner_size(MIN_SIZE)
        .with_visible(!background);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: window::chromeless(viewport),
        persist_window: true,
        persistence_path: window_state_file(),
        ..Default::default()
    };
    let (tray_slot, creator_hwnd, creator_quit) = (tray.clone(), hwnd.clone(), quit.clone());
    let result = eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| {
            let fonts = pluginkeeper_winsys::fonts::ui_fonts();
            let faces = pluginkeeper_ui_egui::theme::Faces { regular: fonts.regular, semibold: fonts.semibold, mono: fonts.mono };
            pluginkeeper_ui_egui::theme::install_fonts(&cc.egui_ctx, faces);
            if let Some(handle) = native_window(cc) {
                creator_hwnd.store(handle, Ordering::Relaxed);
            }
            if let Ok(mut slot) = repaint.lock() {
                *slot = Some(cc.egui_ctx.clone());
            }
            let wake = cc.egui_ctx.clone();
            let backend = Backend::start(move || wake.request_repaint(), None);
            let settings = pluginkeeper_engine::settings_file(std::env::var_os("APPDATA").map(PathBuf::from));
            let mut opened = Controller::open(settings, backend);
            if let Some(last) = last_update {
                opened.app_installation(last.version, update::installer_succeeded(last.code), last.when);
            }
            if let Some((text, failed)) = update_notice {
                // Started in the background (after an update the helper starts it that way): the
                // window's own notice would go unseen, so Windows says it.
                if background {
                    opened.backend.notify(APP_NAME, &text, &[("open", "Open")], "app-update");
                }
                opened.live.notices.push((text.clone(), failed));
                opened.log(if failed { pluginkeeper_ui_egui::controller::Level::Error } else { pluginkeeper_ui_egui::controller::Level::Info }, text);
            }
            let shared = Arc::new(Mutex::new(opened));
            if let Some(window) = window_of(&creator_hwnd) {
                let ending_tray = tray_slot.clone();
                window.on_end_request(move || {
                    // The icon would linger in the notification area after the process is gone.
                    if let Ok(mut tray) = ending_tray.try_borrow_mut() {
                        drop(tray.take());
                    }
                    log::info!("pluginkeeper: asked to end by Windows or an installer");
                    std::process::exit(0)
                });
            }
            tick_while_hidden(shared.clone(), creator_hwnd.clone());
            let made = Tray::new(&shared, &creator_hwnd, &creator_quit, &cc.egui_ctx);
            let services = services(&creator_hwnd, &creator_quit, made.is_some());
            *tray_slot.borrow_mut() = made;
            let mut app = App::new(cc, shared, services);
            app.start_hidden = background;
            // Logged when the window first shows (not for a start in the notification area).
            app.started = (!background).then_some(started);
            log::info!("pluginkeeper: services ready, {} ms after the start", started.elapsed().as_millis());
            Ok(Box::new(app))
        }),
    );
    log::info!("pluginkeeper: the window closed");
    drop(tray.borrow_mut().take());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the window could not be opened: {error}");
            error_box(APP_NAME, &format!("Plugin Keeper could not open its window.\n\n{error}"));
            ExitCode::FAILURE
        }
    }
}

/// Asks the app to end. A window that is shown or minimized notices the flag in its next frame
/// (the caller asks for one). A hidden one draws none: asked to close, it ends the app at once
/// (see [`Window::on_end_request`]), without flashing up first.
fn ask_to_quit(quit: &AtomicBool, hwnd: &AtomicIsize) {
    quit.store(true, Ordering::Relaxed);
    if let Some(window) = window_of(hwnd).filter(|window| window.is_hidden()) {
        window.close();
    }
}

fn exit(code: u32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// `--quit`: asks the running instance to close and waits until it has.
fn quit_running() -> ExitCode {
    if !pluginkeeper_winsys::window::send_signal(QUIT_SIGNAL) {
        // Nothing is running: that is what was asked for.
        return ExitCode::SUCCESS;
    }
    if wait_for_instance_to_end() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn wait_for_instance_to_end() -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < QUIT_WAIT {
        if let Some(claim) = SingleInstance::claim(INSTANCE) {
            // Let go at once: the installer may start the app, and the new version needs the claim.
            drop(claim);
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// `--elevated-update`, run by the update task: if a newer release exists, downloads and checks
/// its installer into the installation folder and hands over to the update helper.
fn elevated_update() -> u32 {
    let Some(folder) = update::installed_folder() else {
        elevated::log("Update: this copy was not installed with the installer; it does not update itself.");
        return elevated::EXIT_NOTHING_TO_DO;
    };
    let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version::new(0, 0, 0));
    let release = match update::check(env!("CARGO_PKG_VERSION")) {
        Ok(release) if release.version > current => release,
        Ok(_) => {
            elevated::log("Update: this is the newest version.");
            return elevated::EXIT_NOTHING_TO_DO;
        }
        Err(error) => {
            elevated::log(&format!("Update: could not look for a new version: {error}"));
            return elevated::EXIT_FAILED;
        }
    };
    let installer = match update::download(&release, &folder, env!("CARGO_PKG_VERSION"), &AtomicBool::new(false)) {
        Ok(installer) => installer,
        Err(error) => {
            elevated::log(&format!("Update: {error}"));
            return elevated::EXIT_FAILED;
        }
    };
    elevated::log(&format!("Update: {} downloaded and checked; handing over to the update helper.", release.version));
    match update::start_helper(&installer, &folder) {
        Ok(()) => elevated::EXIT_DONE,
        Err(error) => {
            elevated::log(&format!("Update: {error}"));
            elevated::EXIT_FAILED
        }
    }
}

/// The update helper: closes the app, runs the installer without any window, records how it
/// went, and starts the app again as the user (through the "Start" task, not elevated).
fn apply_update(installer: &Path) -> ExitCode {
    if !update::is_staged_installer(installer) {
        elevated::log(&format!("Update: not installing {}: it is not an update this helper was given.", installer.display()));
        return ExitCode::from(2);
    }
    let Some(folder) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.to_owned())) else {
        return ExitCode::FAILURE;
    };
    let version = installer
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("pluginkeeper-")?.strip_suffix("-windows-x64.msi"))
        .and_then(Version::parse)
        .unwrap_or(Version::new(0, 0, 0));
    pluginkeeper_winsys::window::send_signal(QUIT_SIGNAL);
    if !wait_for_instance_to_end() {
        elevated::log("Update: the app did not close; the update was not installed.");
        // It was asked to close and may still do so: then it has to come back. While it runs, a
        // second start does nothing.
        let _ = tasks::run(elevated::TASK_START);
        return ExitCode::FAILURE;
    }
    elevated::log(&format!("Update: installing {}", installer.display()));
    let code = update::run_installer(installer, &update::installer_log(&folder)).unwrap_or_else(|error| {
        elevated::log(&format!("Update: {error}"));
        u32::MAX
    });
    elevated::log(&format!("Update: Windows Installer finished with code {code}"));
    update::write_outcome(&folder, version, code);
    if update::installer_succeeded(code) {
        update::clean_up(&folder, installer);
    }
    if let Err(error) = tasks::run(elevated::TASK_START) {
        elevated::log(&format!("Update: the app could not be started again: {error}"));
    }
    ExitCode::SUCCESS
}

/// After an update: what to tell the user once, as (text, is an error).
fn update_notice(last: update::LastInstallation) -> Option<(String, bool)> {
    let update::LastInstallation { version, code, .. } = last;
    let marker = pluginkeeper_typora::local_folder()?.join("last-update-outcome.txt");
    let seen = std::fs::read_to_string(&marker).unwrap_or_default();
    let key = format!("{version} {code}");
    if seen.trim() == key {
        return None;
    }
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&marker, &key);
    if update::installer_succeeded(code) {
        Some((format!("Plugin Keeper was updated to {}.", env!("CARGO_PKG_VERSION")), false))
    } else {
        let log = update::installer_log(&update::installed_folder()?);
        Some((
            format!(
                "The update to Plugin Keeper {version} could not be installed (Windows Installer code {code}). The details are in {}.",
                log.display()
            ),
            true,
        ))
    }
}

/// Where eframe keeps the window's place and size and the interface's preferences: beside the
/// settings, in `%APPDATA%\Plugin Keeper for Typora\window.ron`. Versions before 0.2 let eframe
/// pick `%APPDATA%\<app id>\data\app.ron`; that file is moved over once.
fn window_state_file() -> Option<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    let file = appdata.join(pluginkeeper_engine::APP_FOLDER).join("window.ron");
    let old_folder = appdata.join(APP_ID);
    let old = old_folder.join("data").join("app.ron");
    if old.is_file() && !file.exists() {
        let moved = file.parent().is_some_and(|folder| std::fs::create_dir_all(folder).is_ok()) && std::fs::rename(&old, &file).is_ok();
        if moved {
            let _ = std::fs::remove_dir(old_folder.join("data"));
            let _ = std::fs::remove_dir(&old_folder);
        }
    }
    Some(file)
}

/// The icon Windows shows beside the app's notifications: written once into `%LOCALAPPDATA%`.
fn notification_icon() -> Option<PathBuf> {
    let path = pluginkeeper_typora::local_folder()?.join("notification-icon.ico");
    if !path.is_file() {
        std::fs::create_dir_all(path.parent()?).ok()?;
        std::fs::write(&path, icons::app_icon_ico(&[16, 24, 32, 48, 64, 256])?).ok()?;
    }
    Some(path)
}

/// A hidden window draws no frames, and the controller's upkeep happens once per frame. While
/// the window is hidden or minimized this thread does it instead, and shows the window when the controller
/// asks for it (Typora started and something needs the user, or a notification was clicked).
fn tick_while_hidden(controller: Arc<Mutex<Controller>>, hwnd: Arc<AtomicIsize>) {
    let spawned = std::thread::Builder::new().name("pluginkeeper-hidden-tick".to_owned()).spawn(move || {
        loop {
            std::thread::sleep(HIDDEN_TICK);
            let Some(window) = window_of(&hwnd) else { continue };
            let show = match controller.try_lock() {
                Ok(mut controller) => {
                    if !window.is_on_screen() {
                        controller.window_visible = false;
                        controller.tick();
                    }
                    controller.take_show_request()
                }
                Err(_) => false,
            };
            if show {
                window.show();
            }
        }
    });
    if let Err(error) = spawned {
        log::warn!("no upkeep while the window is hidden: {error}");
    }
}

/// The window's native handle.
fn native_window(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

fn window_of(hwnd: &AtomicIsize) -> Option<Window> {
    Some(hwnd.load(Ordering::Relaxed)).filter(|handle| *handle != 0).map(Window)
}

fn services(hwnd: &Arc<AtomicIsize>, quit: &Arc<AtomicBool>, has_tray: bool) -> Services {
    let hide_hwnd = hwnd.clone();
    Services {
        pick_folder: Some(Box::new(|| rfd::FileDialog::new().set_title("Choose Typora's folder (the one with Typora.exe)").pick_folder())),
        open: Some(Box::new(shell::open)),
        // Without a notification-area icon a hidden window could never come back: then closing quits.
        hide: has_tray.then(|| -> Box<dyn Fn()> {
            Box::new(move || {
                if let Some(window) = window_of(&hide_hwnd) {
                    window.hide();
                }
            })
        }),
        quit_requested: Some(quit.clone()),
        visible: Some(Box::new({
            let hwnd = hwnd.clone();
            move || window_of(&hwnd).is_some_and(Window::is_on_screen)
        })),
    }
}

/// The icon in the notification area. Its menu works while the window is hidden, when no frame
/// is drawn: the handlers act on the controller and on the native window directly.
struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    fn new(controller: &Arc<Mutex<Controller>>, hwnd: &Arc<AtomicIsize>, quit: &Arc<AtomicBool>, ctx: &egui::Context) -> Option<Self> {
        let open = MenuItem::with_id(MenuId::new(MENU_OPEN), "Open Plugin Keeper", true, None);
        let check = MenuItem::with_id(MenuId::new(MENU_CHECK), "Check for updates now", true, None);
        let restart = MenuItem::with_id(MenuId::new(MENU_RESTART), "Restart Typora", true, None);
        let quit_item = MenuItem::with_id(MenuId::new(MENU_QUIT), "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &check, &restart, &PredefinedMenuItem::separator(), &quit_item]).ok()?;
        let image = tray_icon::Icon::from_rgba(icons::app_icon_rgba(ICON_PIXELS)?, ICON_PIXELS, ICON_PIXELS).ok()?;
        let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(false).with_tooltip(APP_NAME).with_icon(image).build();
        let icon = match icon {
            Ok(icon) => icon,
            Err(error) => {
                log::warn!("no notification-area icon: {error}");
                return None;
            }
        };
        let show = {
            let (hwnd, ctx) = (hwnd.clone(), ctx.clone());
            move || {
                if let Some(window) = window_of(&hwnd) {
                    window.show();
                }
                ctx.request_repaint();
            }
        };
        let (menu_show, menu_controller, menu_quit, menu_ctx, menu_hwnd) =
            (show.clone(), controller.clone(), quit.clone(), ctx.clone(), hwnd.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| match event.id.0.as_str() {
            MENU_OPEN => menu_show(),
            MENU_CHECK | MENU_RESTART => {
                if let Some(mut controller) = lock_soon(&menu_controller) {
                    if event.id.0 == MENU_CHECK {
                        controller.check_now();
                    } else {
                        controller.restart_typora();
                    }
                }
                menu_ctx.request_repaint();
            }
            MENU_QUIT => {
                ask_to_quit(&menu_quit, &menu_hwnd);
                menu_ctx.request_repaint();
            }
            _ => {}
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show();
            }
        }));
        Some(Self { _icon: icon })
    }
}

/// The controller, once the upkeep thread is done with it (a few milliseconds at most). `None`
/// when it stays taken: this may run inside a frame that holds it (a folder dialog is open),
/// where waiting for good would hang the app.
fn lock_soon(controller: &Mutex<Controller>) -> Option<MutexGuard<'_, Controller>> {
    for _ in 0..20 {
        match controller.try_lock() {
            Ok(controller) => return Some(controller),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    log::warn!("pluginkeeper: busy, a click in the notification area's menu was dropped");
    None
}

/// Logs to `%LOCALAPPDATA%\Plugin Keeper for Typora\pluginkeeper.log`: a release build has no console.
fn init_logging() {
    struct FileLog(Mutex<Option<std::fs::File>>);
    impl log::Log for FileLog {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.level() <= log::Level::Info
        }
        fn log(&self, record: &log::Record<'_>) {
            if !self.enabled(record.metadata()) || !(record.target().starts_with("pluginkeeper") || record.level() <= log::Level::Warn) {
                return;
            }
            let line = format!("{} {:<5} {}\n", time::log_stamp(), record.level(), record.args());
            if cfg!(debug_assertions) {
                eprint!("{line}");
            }
            if let Ok(mut file) = self.0.lock()
                && let Some(file) = file.as_mut()
            {
                let _ = file.write_all(line.as_bytes());
            }
        }
        fn flush(&self) {}
    }
    let file = pluginkeeper_typora::local_folder().and_then(|folder| {
        std::fs::create_dir_all(&folder).ok()?;
        let path = folder.join("pluginkeeper.log");
        let grown = std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_LOG_BYTES);
        std::fs::OpenOptions::new().create(true).append(!grown).write(true).truncate(grown).open(path).ok()
    });
    if log::set_boxed_logger(Box::new(FileLog(Mutex::new(file)))).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}
