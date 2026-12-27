//! Renders the window offscreen to PNG files, to look at a change without opening the app.
//!
//! `PLUGINKEEPER_SNAPSHOT_DIR=<dir> cargo test -p pluginkeeper-ui-egui --test snapshot -- --ignored`
//!
//! Add a state here for everything worth seeing. No test compares pictures: a screenshot is for
//! eyes, the accessibility tree is for asserts. The system behind the window is made up
//! (`fixture.rs`), so the pictures are the same on any machine.

#[path = "fixture.rs"]
mod fixture;

use std::time::SystemTime;

use egui_kittest::Harness;
use pluginkeeper_core::markdown;
use pluginkeeper_core::release::Version;
use pluginkeeper_typora::elevated::TaskState;
use pluginkeeper_typora::status::Status;
use pluginkeeper_ui_egui::app::DockTab;
use pluginkeeper_ui_egui::backend::Outcome;
use pluginkeeper_ui_egui::controller::{Level, Loadable, Update};
use pluginkeeper_ui_egui::dialogs::Dialog;
use pluginkeeper_ui_egui::theme::{Appearance, Faces};
use pluginkeeper_ui_egui::{App, UiState};

/// An app looking at `status`, with the tasks set up and a few log lines.
fn app(status: Status, appearance: Appearance, tab: DockTab) -> App {
    let app = App::headless(UiState { appearance, dock_tab: tab, ..UiState::default() });
    {
        let mut c = App::lock(&app.controller);
        c.take(Outcome::Status(Box::new(status)));
        c.live.tasks = Some(TaskState { repair: true, update: true, start: true });
        c.live.checked_core = Some(SystemTime::now());
        c.live.app = Update::UpToDate(fixture::release(Version::new(0, 1, 0)), SystemTime::now());
        c.live.changelog = Loadable::Ready(Ok(markdown::parse(fixture::CHANGELOG)));
        c.log(Level::Info, "Typora was started.");
        c.log(Level::Warning, "Typora no longer loads the plugin system: a Typora update replaced its window.html.");
        c.log(Level::Info, "Repair: The loader was put back without a prompt.");
    }
    app
}

fn faces() -> Faces {
    // The faces the app draws in on Windows, so the pictures show what users see.
    let fonts = pluginkeeper_winsys::fonts::ui_fonts();
    Faces { regular: fonts.regular, semibold: fonts.semibold, mono: fonts.mono }
}

fn render(app: App, size: [f32; 2], ppp: f32, path: &std::path::Path) {
    // `build_eframe` runs the app as eframe does (`logic`, then `ui`) on the whole window.
    let mut harness = Harness::builder()
        .with_context_setup(|ctx| pluginkeeper_ui_egui::theme::install_fonts(ctx, faces()))
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(|_| app);
    harness.run();
    harness.run();
    harness.render().unwrap().save(path).unwrap();
}

#[test]
#[ignore = "requires an offscreen GPU; run explicitly with --ignored"]
fn window_states() {
    let Some(dir) = std::env::var_os("PLUGINKEEPER_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
        eprintln!("PLUGINKEEPER_SNAPSHOT_DIR is not set; nothing rendered");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let window = [1040.0, 640.0];
    let dark = || app(fixture::active(), Appearance::Dark, DockTab::Plugins);
    render(dark(), window, 1.0, &dir.join("active-dark.png"));
    render(app(fixture::active(), Appearance::Light, DockTab::Changelog), window, 1.0, &dir.join("changelog-light.png"));
    render(app(fixture::fresh(), Appearance::Dark, DockTab::Plugins), window, 1.0, &dir.join("fresh.png"));
    render(app(fixture::after_typora_update(), Appearance::Dark, DockTab::Log), window, 1.0, &dir.join("after-typora-update.png"));
    render(app(fixture::active(), Appearance::Dark, DockTab::Backups), window, 1.0, &dir.join("backups.png"));

    let update = app(fixture::active(), Appearance::Dark, DockTab::Changelog);
    {
        let mut c = App::lock(&update.controller);
        c.run(pluginkeeper_engine::commands::SET_CORE_UPDATES, serde_json::json!({ "mode": "notify" }));
        c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    }
    render(update, window, 1.0, &dir.join("update-available.png"));

    let mut settings = dark();
    settings.dialog = Some(Dialog::Settings { folder: String::new() });
    render(settings, window, 1.0, &dir.join("settings.png"));
    let mut setup = dark();
    setup.dialog = Some(Dialog::Setup);
    render(setup, window, 1.0, &dir.join("setup-dialog.png"));
    let mut remove = app(fixture::active(), Appearance::Light, DockTab::Plugins);
    remove.dialog = Some(Dialog::Remove);
    render(remove, window, 1.0, &dir.join("remove-dialog-light.png"));

    // Offline right after signing in: both looks failed, a retry is planned.
    let offline = dark();
    {
        let mut c = App::lock(&offline.controller);
        c.take(Outcome::CoreChecked(Err("No connection to the server could be made.".to_owned())));
        c.take(Outcome::AppChecked(Err("No connection to the server could be made.".to_owned())));
    }
    render(offline, window, 1.0, &dir.join("offline.png"));

    // The changelog could not be fetched: a button tries again.
    let no_changelog = app(fixture::active(), Appearance::Dark, DockTab::Changelog);
    App::lock(&no_changelog.controller).live.changelog = Loadable::Ready(Err("No connection to the server could be made.".to_owned()));
    render(no_changelog, window, 1.0, &dir.join("changelog-failed.png"));

    render(dark(), [640.0, 460.0], 1.0, &dir.join("minimum.png"));
    render(dark(), window, 1.25, &dir.join("active-125.png"));
    render(dark(), window, 1.5, &dir.join("active-150.png"));
}
