//! The shell's one integration binary: the controller's decisions with a backend that only writes
//! down what it was asked, and the window driven headlessly through its accessibility tree, the
//! way a user (or a screen reader) reaches it.

#[path = "../fixture.rs"]
mod fixture;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable as _};
use pluginkeeper_core::release::Version;
use pluginkeeper_core::{RepairMode, UpdateMode};
use pluginkeeper_engine::commands;
use pluginkeeper_typora::status::Status;
use pluginkeeper_ui_egui::backend::Outcome;
use pluginkeeper_ui_egui::controller::Controller;
use pluginkeeper_ui_egui::dialogs::Dialog;
use pluginkeeper_ui_egui::{App, Backend, UiState};
use serde_json::json;

fn recording() -> (Controller, Arc<Mutex<Vec<&'static str>>>) {
    let (backend, jobs) = Backend::recording();
    (Controller::with_backend(backend), jobs)
}

fn asked(jobs: &Arc<Mutex<Vec<&'static str>>>, job: &str) -> usize {
    jobs.lock().unwrap().iter().filter(|name| **name == job).count()
}

/// A `window.html` this process may write, so a repair takes the direct route.
fn writable_window_html(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("pluginkeeper-ui-test-{name}-{}.html", std::process::id()));
    std::fs::write(&path, "<html><body></body></html>").unwrap();
    path
}

fn with_window_html(mut status: Status, path: PathBuf) -> Status {
    if let Some(typora) = status.typora.as_mut() {
        typora.window_html = Some(path);
    }
    status
}

#[test]
fn a_new_plugin_system_is_installed_by_itself_only_when_the_setting_says_so() {
    let (mut c, jobs) = recording();
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.tick();
    assert_eq!(asked(&jobs, "installCore"), 1);
    assert_eq!(c.attention(), None, "nothing for the user to do");

    let (mut c, jobs) = recording();
    c.run(commands::SET_CORE_UPDATES, json!({ "mode": "notify" }));
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.tick();
    assert_eq!(asked(&jobs, "installCore"), 0);
    assert!(c.attention().is_some_and(|text| text.contains("2.10.96")));
}

#[test]
fn a_release_that_is_not_newer_changes_nothing() {
    let (mut c, jobs) = recording();
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 92)))));
    c.tick();
    assert_eq!(asked(&jobs, "installCore"), 0);
    assert!(c.live.core.available().is_none());
}

#[test]
fn a_missing_loader_is_put_back_once_without_asking_and_a_failure_waits_for_the_user() {
    let (mut c, jobs) = recording();
    let html = writable_window_html("repair");
    c.take(Outcome::Status(Box::new(with_window_html(fixture::active(), html.clone()))));
    c.take(Outcome::Status(Box::new(with_window_html(fixture::after_typora_update(), html.clone()))));
    c.tick();
    assert_eq!(asked(&jobs, "repair"), 1);
    // The repair failed: no second try by itself, and the user hears about it.
    c.take(Outcome::Repaired(Err("denied".to_owned())));
    c.tick();
    c.tick();
    assert_eq!(asked(&jobs, "repair"), 1);
    assert!(c.attention().is_some());
    // Once the loader is back (the user repaired it), the next Typora update is repaired again.
    c.live.failure = None;
    c.take(Outcome::Status(Box::new(with_window_html(fixture::active(), html.clone()))));
    c.take(Outcome::Status(Box::new(with_window_html(fixture::after_typora_update(), html.clone()))));
    c.tick();
    assert_eq!(asked(&jobs, "repair"), 2);
    let _ = std::fs::remove_file(html);
}

#[test]
fn a_repair_that_would_ask_for_administrator_rights_is_left_to_the_user() {
    let (mut c, jobs) = recording();
    c.window_visible = false;
    // Not writable, and no silent-repair task: only the UAC prompt would do.
    let html = PathBuf::from(r"Z:\no\such\window.html");
    c.take(Outcome::Status(Box::new(with_window_html(fixture::active(), html.clone()))));
    c.take(Outcome::Status(Box::new(with_window_html(fixture::after_typora_update(), html))));
    c.tick();
    assert_eq!(asked(&jobs, "repair"), 0, "no UAC prompt out of the blue");
    assert_eq!(asked(&jobs, "notify"), 1, "a notification offers the repair instead");
    assert!(c.attention().is_some());
}

#[test]
fn repairs_switched_off_stay_off() {
    let (mut c, jobs) = recording();
    c.run(commands::SET_REPAIR, json!({ "mode": "off" }));
    assert_eq!(c.session.document().repair, RepairMode::Off);
    let html = writable_window_html("off");
    c.take(Outcome::Status(Box::new(with_window_html(fixture::active(), html.clone()))));
    c.take(Outcome::Status(Box::new(with_window_html(fixture::after_typora_update(), html.clone()))));
    c.tick();
    assert_eq!(asked(&jobs, "repair"), 0);
    let _ = std::fs::remove_file(html);
}

#[test]
fn typora_starting_shows_the_window_only_when_something_needs_the_user() {
    let closed = || Status { running: Vec::new(), ..fixture::active() };
    let (mut c, _) = recording();
    c.take(Outcome::Status(Box::new(closed())));
    c.take(Outcome::Status(Box::new(fixture::active())));
    assert!(!c.take_show_request(), "all is well: stay in the notification area");

    let (mut c, _) = recording();
    c.run(commands::SET_CORE_UPDATES, json!({ "mode": "notify" }));
    c.take(Outcome::Status(Box::new(closed())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.take(Outcome::Status(Box::new(fixture::active())));
    assert!(c.take_show_request(), "an update waits for a click");
    assert!(!c.take_show_request(), "asked once");

    let (mut c, _) = recording();
    c.run(commands::SET_ON_TYPORA_START, json!({ "mode": "always" }));
    c.take(Outcome::Status(Box::new(closed())));
    c.take(Outcome::Status(Box::new(fixture::active())));
    assert!(c.take_show_request());
}

#[test]
fn a_change_while_typora_runs_offers_a_restart_until_typora_closes() {
    let (mut c, jobs) = recording();
    c.window_visible = false;
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
    assert!(c.restart_reason.is_some());
    assert_eq!(asked(&jobs, "notify"), 1, "a notification with a Restart button");
    c.take(Outcome::NotificationClicked("restart".to_owned()));
    assert_eq!(asked(&jobs, "restartTypora"), 1);
    c.take(Outcome::TyporaRestarted(Ok(pluginkeeper_typora::restart::Restarted::Restarted)));
    assert!(c.restart_reason.is_none());

    // A change while Typora is closed needs no restart.
    let (mut c, _) = recording();
    c.take(Outcome::Status(Box::new(Status { running: Vec::new(), ..fixture::active() })));
    c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
    assert!(c.restart_reason.is_none());
}

#[test]
fn updates_are_looked_for_on_schedule_unless_switched_off() {
    let (mut c, jobs) = recording();
    c.checks_due_now();
    c.tick();
    assert_eq!((asked(&jobs, "checkCore"), asked(&jobs, "checkApp")), (1, 1));
    c.tick();
    assert_eq!((asked(&jobs, "checkCore"), asked(&jobs, "checkApp")), (1, 1), "not again before the interval");

    let (mut c, jobs) = recording();
    c.run(commands::SET_CORE_UPDATES, json!({ "mode": "off" }));
    c.run(commands::SET_APP_UPDATES, json!({ "mode": "off" }));
    assert_eq!(c.session.document().app_updates, UpdateMode::Off);
    c.checks_due_now();
    c.tick();
    assert_eq!((asked(&jobs, "checkCore"), asked(&jobs, "checkApp")), (0, 0));
}

#[test]
fn a_failed_look_for_updates_is_tried_again_soon_then_less_often_and_never_later_than_the_interval() {
    let (mut c, _) = recording();
    c.take(Outcome::Status(Box::new(fixture::active())));
    // How far from now a planned retry is.
    let wait = |retry: Option<SystemTime>| retry.expect("a retry is planned").duration_since(SystemTime::now()).unwrap_or_default();
    let mut waits = Vec::new();
    for _ in 0..5 {
        c.take(Outcome::CoreChecked(Err("No connection to the server could be made.".to_owned())));
        waits.push(wait(c.live.core_retry));
    }
    assert!(waits[0] <= Duration::from_secs(60) && waits[0] > Duration::from_secs(30), "the first retry comes within a minute: {waits:?}");
    assert!(waits.windows(2).all(|pair| pair[1] + Duration::from_secs(1) >= pair[0]), "then less often: {waits:?}");
    assert!(waits[4] <= Duration::from_secs(60 * 60), "the regular interval is six hours, a retry comes hourly at most: {waits:?}");

    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    assert_eq!(c.live.core_retry, None, "a look that works ends the retries");
    c.take(Outcome::CoreChecked(Err("offline".to_owned())));
    assert!(wait(c.live.core_retry) <= Duration::from_secs(60), "and the next failure starts again with a short wait");

    // The same for this app's own releases; no retry is planned when looking is switched off.
    c.take(Outcome::AppChecked(Err("offline".to_owned())));
    assert!(wait(c.live.app_retry) <= Duration::from_secs(60));
    c.run(commands::SET_CHECK_HOURS, json!({ "hours": 1 }));
    c.run(commands::SET_CORE_UPDATES, json!({ "mode": "off" }));
    c.take(Outcome::CoreChecked(Err("offline".to_owned())));
    assert_eq!(c.live.core_retry, None);
}

// --- The window ---------------------------------------------------------------------------

fn harness(status: Option<Status>) -> Harness<'static, App> {
    let app = App::headless(UiState::default());
    if let Some(status) = status {
        App::lock(&app.controller).take(Outcome::Status(Box::new(status)));
    }
    let mut harness = Harness::builder()
        .with_context_setup(|ctx| pluginkeeper_ui_egui::theme::install_fonts(ctx, pluginkeeper_ui_egui::theme::Faces::default()))
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, app: &mut App| {
                app.step(&ui.ctx().clone());
                app.draw(ui);
            },
            app,
        );
    harness.run();
    harness
}

#[test]
fn a_fresh_machine_offers_to_install_and_every_part_is_listed() {
    let harness = harness(Some(fixture::fresh()));
    harness.get_by_label("Install plugin system");
    for part in ["Typora 1.14.18:", "Community plugin system:", "Loader in Typora:", "Plugin folder:", "Start with Windows:"] {
        assert!(harness.query_by_label_contains(part).is_some(), "{part} is not shown");
    }
}

#[test]
fn after_a_typora_update_the_window_offers_the_repair() {
    let harness = harness(Some(fixture::after_typora_update()));
    harness.get_by_label("Repair Typora");
    assert!(harness.query_by_label_contains("Typora no longer loads the plugin system").is_some());
}

#[test]
fn the_settings_dialog_changes_settings_through_the_engine_and_undo_takes_them_back() {
    let mut harness = harness(Some(fixture::active()));
    harness.get_by_label("Settings").click();
    harness.run();
    assert!(harness.state().dialog.is_some(), "the title bar's button opens the settings");
    // A dialog's first frame only measures it; it takes clicks from the next one.
    harness.run();
    // The click on the title bar just before counts towards a double click there; start afresh.
    harness.state_mut().dialog = Some(pluginkeeper_ui_egui::dialogs::Dialog::Settings { folder: String::new() });
    harness.step();
    harness.get_by_label("Tell me about new plugin system versions").click();
    harness.run();
    harness.get_by_label("Do nothing").click();
    harness.run();
    let repair = |harness: &Harness<'_, App>| App::lock(&harness.state().controller).session.document().repair;
    assert_eq!(repair(&harness), RepairMode::Off);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().dialog.is_none(), "Escape closes the dialog");
    harness.state_mut().run(commands::UNDO, serde_json::Value::Null);
    harness.run();
    assert_eq!(repair(&harness), RepairMode::Auto);
    harness.state_mut().run(commands::UNDO, serde_json::Value::Null);
    let core = App::lock(&harness.state().controller).session.document().core_updates;
    assert_eq!(core, UpdateMode::Install, "each click was its own undo step");
}

#[test]
fn the_start_with_windows_switch_is_a_setting() {
    let mut harness = harness(Some(fixture::active()));
    let on = |harness: &Harness<'_, App>| App::lock(&harness.state().controller).session.document().start_with_windows;
    assert!(on(&harness));
    harness.get_by_label("Start with Windows").click();
    harness.run();
    assert!(!on(&harness));
}

#[test]
fn the_installed_plugins_are_listed_with_their_state() {
    let harness = harness(Some(fixture::active()));
    for name in ["Callout", "Wikilink", "Mini Outline"] {
        harness.get_by_label(name);
    }
    assert!(harness.query_by_label_contains("3 installed, 2 switched on").is_some());
}

#[test]
fn like_the_system_follows_a_change_of_the_system_mode_and_a_chosen_look_wins() {
    use pluginkeeper_ui_egui::theme::{Appearance, Mode, Tokens};
    let mut harness = harness(None);
    let mode = |harness: &Harness<'_, App>| Tokens::get(&harness.ctx).mode;
    harness.input_mut().system_theme = Some(egui::Theme::Light);
    harness.run();
    assert_eq!(mode(&harness), Mode::Light);
    harness.input_mut().system_theme = Some(egui::Theme::Dark);
    harness.run();
    assert_eq!(mode(&harness), Mode::Dark);
    harness.state_mut().ui.appearance = Appearance::Light;
    harness.run();
    assert_eq!(mode(&harness), Mode::Light, "a chosen look wins over the system's mode");
}

#[test]
fn enter_does_not_remove_the_plugin_system_only_its_button_does() {
    let mut harness = harness(Some(fixture::active()));
    let repair = |harness: &Harness<'_, App>| App::lock(&harness.state().controller).session.document().repair;
    harness.state_mut().dialog = Some(Dialog::Remove);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.state().dialog.is_some(), "Enter leaves a dialog that takes something away open");
    assert_eq!(repair(&harness), RepairMode::Auto, "and changes nothing");
    harness.get(By::new().role(egui::Role::Button).label("Remove")).click();
    harness.run();
    assert!(harness.state().dialog.is_none());
    assert_eq!(repair(&harness), RepairMode::Notify, "removing switches automatic repairs off, or they would put it straight back");
}

#[test]
fn the_folder_field_shows_a_folder_set_elsewhere_while_nobody_types_in_it() {
    let mut harness = harness(Some(fixture::active()));
    harness.state_mut().dialog = Some(Dialog::Settings { folder: String::new() });
    harness.run();
    let shown =
        |harness: &Harness<'_, App>| harness.get(By::new().role(egui::Role::TextInput).label("Leave empty to find Typora automatically.")).value();
    assert_eq!(shown(&harness).as_deref().unwrap_or_default(), "");
    // The command line (or an undo, or a reset) changes the setting while the dialog is open.
    harness.state_mut().run(commands::SET_TYPORA_FOLDER, json!({ "folder": r"D:\Tools\Typora" }));
    harness.run();
    assert_eq!(shown(&harness).as_deref(), Some(r"D:\Tools\Typora"));
    harness.state_mut().run(commands::UNDO, serde_json::Value::Null);
    harness.run();
    assert_eq!(shown(&harness).as_deref().unwrap_or_default(), "", "an undo shows in the field too");
}
