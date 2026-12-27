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
use pluginkeeper_ui_egui::backend::{Done, Outcome};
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

#[test]
fn a_failed_installation_is_tried_again_later_and_not_at_once() {
    let (mut c, jobs) = recording();
    c.window_visible = false;
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    // Before 0.3 every tick after a failure started the next download.
    for _ in 0..5 {
        c.tick();
        c.take(Outcome::CoreInstalled(Err("the folder is in use".to_owned())));
    }
    assert_eq!(asked(&jobs, "installCore"), 1);
    assert!(c.attention().is_some_and(|text| text.contains("in use")));
    c.checks_due_now();
    c.tick();
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.tick();
    assert_eq!(asked(&jobs, "installCore"), 2, "after the wait it is tried again");
    c.take(Outcome::CoreInstalled(Err("the folder is in use".to_owned())));
    assert_eq!(asked(&jobs, "notify"), 1, "the user hears about it once");
    // A click does not wait.
    c.install_core();
    assert_eq!(asked(&jobs, "installCore"), 3);
    c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
    assert_eq!(c.live.failure, None);
}

#[test]
fn an_update_by_itself_leaves_a_missing_loader_to_the_repair_setting() {
    let html = PathBuf::from(r"Z:\no\such\window.html");
    let missing = || with_window_html(fixture::after_typora_update(), html.clone());
    let (mut c, jobs) = recording();
    c.run(commands::SET_REPAIR, json!({ "mode": "off" }));
    c.take(Outcome::Status(Box::new(missing())));
    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.tick();
    assert_eq!(asked(&jobs, "installCore"), 1);
    c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
    c.tick();
    assert_eq!((asked(&jobs, "repair"), asked(&jobs, "setup")), (0, 0), "no UAC prompt out of the blue, and repairs are off");
    // The user clicked Install: now the loader belongs to it.
    c.install_core();
    c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
    assert_eq!(asked(&jobs, "repair") + asked(&jobs, "setup"), 1);
}

#[test]
fn a_typora_closed_and_opened_between_two_looks_has_loaded_the_change() {
    use pluginkeeper_ui_egui::controller::filetime;
    let running = |pid: u32, started: SystemTime| Status { running: vec![(pid, Some(filetime(started)))], ..fixture::active() };
    let (now, minute) = (SystemTime::now(), Duration::from_secs(60));
    let changed = |c: &mut Controller| {
        c.take(Outcome::Status(Box::new(running(10, now - 10 * minute))));
        c.take(Outcome::CoreInstalled(Ok(Version::new(2, 10, 96))));
        assert!(c.restart_reason.is_some());
    };
    let (mut c, _) = recording();
    changed(&mut c);
    c.take(Outcome::Status(Box::new(running(20, now + minute))));
    assert_eq!(c.restart_reason, None);
    // Opened again before the change was made: it runs the old version.
    let (mut c, _) = recording();
    changed(&mut c);
    c.take(Outcome::Status(Box::new(running(20, now - minute))));
    assert!(c.restart_reason.is_some());
    // One more process of the same Typora is not a restart.
    let (mut c, _) = recording();
    changed(&mut c);
    let mut two = running(10, now - 10 * minute);
    two.running.push((21, Some(filetime(now + minute))));
    c.take(Outcome::Status(Box::new(two)));
    assert!(c.restart_reason.is_some());
}

#[test]
fn the_changelog_is_fetched_again_for_a_newer_release_and_after_a_failure() {
    use pluginkeeper_ui_egui::controller::Loadable;
    let (mut c, jobs) = recording();
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.load_changelog();
    c.take(Outcome::Changelog(Err("offline".to_owned())));
    c.load_changelog();
    assert_eq!(asked(&jobs, "changelog"), 1, "it is called once per frame: no endless retries");
    c.reload_changelog();
    assert_eq!((asked(&jobs, "changelog"), &c.live.changelog), (2, &Loadable::Loading));
    c.take(Outcome::Changelog(Ok("## v2.10.92".to_owned())));
    c.load_changelog();
    assert_eq!(asked(&jobs, "changelog"), 2);

    c.take(Outcome::CoreChecked(Ok(fixture::release(Version::new(2, 10, 96)))));
    c.load_changelog();
    c.load_changelog();
    assert_eq!(asked(&jobs, "changelog"), 3, "2.10.96 is not in the old one");
    assert!(matches!(c.live.changelog, Loadable::Ready(Ok(_))), "which stays in view meanwhile");
    c.take(Outcome::Changelog(Err("offline".to_owned())));
    assert!(matches!(c.live.changelog, Loadable::Ready(Ok(_))), "and when the new one cannot be had");
}

/// A settings file of its own in a scratch folder, with one setting that is not the default.
fn settings_file(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("pluginkeeper-ui-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mine = pluginkeeper_core::Document { check_hours: 24, start_with_windows: false, ..Default::default() };
    std::fs::write(folder.join("settings.json"), pluginkeeper_core::write(&mine, "test").unwrap()).unwrap();
    folder.join("settings.json")
}

fn hours_in(file: &std::path::Path) -> u32 {
    pluginkeeper_core::read(&std::fs::read(file).unwrap()).unwrap().check_hours
}

/// Holds a file as a backup program might: nobody else may read it, though it may be replaced.
fn hold(file: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;
    /// FILE_SHARE_DELETE.
    const SHARE_DELETE: u32 = 4;
    std::fs::OpenOptions::new().read(true).share_mode(SHARE_DELETE).open(file).unwrap()
}

#[test]
fn settings_that_cannot_be_read_at_the_start_are_not_replaced_by_the_defaults() {
    let file = settings_file("held");
    let held = hold(&file);
    let (backend, jobs) = Backend::recording();
    let mut c = Controller::open(file.clone(), backend);
    c.tick();
    assert_eq!(asked(&jobs, "autostart"), 0, "nothing is done by settings that are not the user's");
    c.run(commands::SET_RESTART_NOTICE, json!({ "on": false }));
    assert!(c.live.notices.iter().any(|(text, _)| text.contains("not saved")), "{:?}", c.live.notices);
    drop(held);
    assert_eq!(hours_in(&file), 24);
    std::thread::sleep(Duration::from_millis(2100));
    c.tick();
    assert_eq!(c.session.document().check_hours, 24, "read as soon as it can be");
    assert!(!c.session.document().start_with_windows);
    c.run(commands::SET_CHECK_HOURS, json!({ "hours": 12 }));
    assert_eq!(hours_in(&file), 12, "and saved to again");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn a_change_from_outside_is_taken_over_even_when_the_file_is_held_at_first() {
    let file = settings_file("outside");
    let (backend, _) = Backend::recording();
    let mut c = Controller::open(file.clone(), backend);
    assert_eq!(c.session.document().check_hours, 24);
    let other = pluginkeeper_core::Document { check_hours: 3, ..Default::default() };
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, pluginkeeper_core::write(&other, "test").unwrap()).unwrap();
    let held = hold(&file);
    c.tick();
    assert_eq!(c.session.document().check_hours, 24);
    drop(held);
    std::thread::sleep(Duration::from_millis(2100));
    c.tick();
    assert_eq!(c.session.document().check_hours, 3);
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

/// A hidden, installed copy with its tasks set up, and a new version of it on offer.
fn with_app_update(last_installation: Option<(Version, bool, SystemTime)>) -> (Controller, Arc<Mutex<Vec<&'static str>>>) {
    use pluginkeeper_typora::elevated::TaskState;
    let (mut c, jobs) = recording();
    c.window_visible = false;
    if let Some((version, succeeded, when)) = last_installation {
        c.app_installation(version, succeeded, when);
    }
    c.take(Outcome::Tasks(TaskState { repair: true, update: true, start: true }));
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::AppChecked(Ok(fixture::release(Version::new(99, 0, 0)))));
    c.tick();
    (c, jobs)
}

#[test]
fn an_update_of_the_app_that_failed_is_not_installed_again_and_again() {
    let new = Version::new(99, 0, 0);
    let (now, hour) = (SystemTime::now(), Duration::from_secs(60 * 60));
    let (_, jobs) = with_app_update(None);
    assert_eq!(asked(&jobs, "installApp"), 1);
    // The installer failed, the helper started the old version again. Trying at once would close
    // and start the app every minute.
    let (mut c, jobs) = with_app_update(Some((new, false, now - hour)));
    assert_eq!(asked(&jobs, "installApp"), 0);
    assert!(c.attention().is_some_and(|text| text.contains("99.0.0")), "it is left to the user");
    c.install_app_update();
    assert_eq!(asked(&jobs, "installApp"), 1, "who may try at any time");
    for (case, last) in [
        ("a day later", (new, false, now - 25 * hour)),
        ("a newer version than the one that failed", (Version::new(98, 0, 0), false, now - hour)),
        ("the last one worked", (new, true, now - hour)),
    ] {
        assert_eq!(asked(&with_app_update(Some(last)).1, "installApp"), 1, "{case}");
    }
}

#[test]
fn an_update_of_the_app_that_never_arrives_is_noticed() {
    let (mut c, jobs) = with_app_update(None);
    c.take(Outcome::AppInstallStarted(Ok(())));
    c.tick();
    assert_eq!(asked(&jobs, "installApp"), 1);
    assert_eq!(c.live.app.available(), None, "it is being installed");
    c.checks_due_now();
    c.tick();
    assert!(c.live.log.iter().any(|line| line.text.contains("did not finish")));
    assert_eq!(c.live.failure, None, "started by itself: tried again by itself");
    // Started by a click: the user is told.
    c.take(Outcome::AppChecked(Ok(fixture::release(Version::new(99, 0, 0)))));
    c.window_visible = true;
    c.install_app_update();
    c.take(Outcome::AppInstallStarted(Ok(())));
    c.checks_due_now();
    c.tick();
    assert!(c.live.failure.as_deref().is_some_and(|text| text.contains("did not finish")));
    c.take(Outcome::AppChecked(Ok(fixture::release(Version::new(99, 0, 0)))));
    c.install_app_update();
    assert_eq!(asked(&jobs, "installApp"), 3, "and may try again");
}

#[test]
fn a_loader_the_user_took_out_is_not_reported_as_missing() {
    let (mut c, _) = recording();
    c.run(commands::SET_REPAIR, json!({ "mode": "notify" }));
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.restore("window-1.14.18-20261130-234500.html");
    c.take(Outcome::Restored(Ok(Done { message: "put back".to_owned(), changed: true })));
    c.take(Outcome::Status(Box::new(fixture::after_typora_update())));
    assert_eq!(c.attention(), None);
    assert!(!c.live.log.iter().any(|line| line.text.contains("a Typora update replaced")));
    // Repaired, and then lost to a real Typora update.
    c.take(Outcome::Repaired(Ok(Done { message: "written".to_owned(), changed: true })));
    c.take(Outcome::Status(Box::new(fixture::active())));
    c.take(Outcome::Status(Box::new(fixture::after_typora_update())));
    assert!(c.attention().is_some());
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

#[test]
fn undo_while_typing_a_filter_does_not_take_back_a_setting() {
    let mut harness = harness(Some(fixture::active()));
    let on = |harness: &Harness<'_, App>| App::lock(&harness.state().controller).session.document().start_with_windows;
    harness.get_by_label("Start with Windows").click();
    harness.run();
    assert!(!on(&harness));
    harness.get(By::new().role(egui::Role::TextInput)).focus();
    harness.run();
    harness.get(By::new().role(egui::Role::TextInput)).type_text("wiki");
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert!(!on(&harness), "the setting stays; the undo meant the typed text");
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert!(on(&harness), "outside a text field it undoes the setting");
}

#[test]
fn a_changelog_that_could_not_be_loaded_offers_to_try_again() {
    use pluginkeeper_ui_egui::app::DockTab;
    let mut harness = harness(Some(fixture::active()));
    App::lock(&harness.state().controller).take(Outcome::Changelog(Err("No connection to the server could be made.".to_owned())));
    harness.state_mut().show_tab(DockTab::Changelog);
    harness.run();
    harness.get_by_label("Load the changelog again").click();
    harness.run();
}
