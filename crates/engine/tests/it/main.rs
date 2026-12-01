//! The engine's one integration binary.

use pluginkeeper_core::{RepairMode, UpdateMode};
use pluginkeeper_engine::{CommandError, Session, catalog, commands};
use serde_json::{Value, json};

#[test]
fn a_typing_run_is_one_undo_step_and_escape_restores_the_start() {
    let mut session = Session::default();
    let start = session.document().clone();

    // Typing a folder sends a change per key; undo takes the whole run back at once.
    session.begin_gesture();
    for folder in [r"D", r"D:\A", r"D:\Apps\Typora"] {
        session.execute(commands::SET_TYPORA_FOLDER, &json!({ "folder": folder })).unwrap();
    }
    session.commit_gesture();
    assert_eq!(session.document().typora_folder.as_deref(), Some(r"D:\Apps\Typora"));
    session.execute(commands::UNDO, &Value::Null).unwrap();
    assert_eq!(session.document(), &start);

    // A cancelled run changes nothing and adds no step.
    session.execute(commands::REDO, &Value::Null).unwrap();
    let after = session.document().clone();
    session.begin_gesture();
    session.execute(commands::SET_TYPORA_FOLDER, &json!({ "folder": "E:" })).unwrap();
    session.cancel_gesture();
    assert_eq!(session.document(), &after);
    session.execute(commands::UNDO, &Value::Null).unwrap();
    assert_eq!(session.document(), &start);
}

#[test]
fn switches_flip_without_a_parameter_and_choices_return_to_their_default() {
    let mut session = Session::default();
    let before = session.document().start_with_windows;
    session.execute(commands::SET_START_WITH_WINDOWS, &Value::Null).unwrap();
    assert_eq!(session.document().start_with_windows, !before);
    session.execute(commands::SET_START_WITH_WINDOWS, &json!({ "on": before })).unwrap();
    assert_eq!(session.document().start_with_windows, before);

    session.execute(commands::SET_REPAIR, &json!({ "mode": "off" })).unwrap();
    session.execute(commands::SET_CORE_UPDATES, &json!({ "mode": "notify" })).unwrap();
    assert_eq!((session.document().repair, session.document().core_updates), (RepairMode::Off, UpdateMode::Notify));
    session.execute(commands::SET_REPAIR, &Value::Null).unwrap();
    assert_eq!(session.document().repair, RepairMode::Auto);
}

#[test]
fn a_change_that_changes_nothing_leaves_no_undo_step() {
    let mut session = Session::default();
    let hours = session.document().check_hours;
    session.execute(commands::SET_CHECK_HOURS, &json!({ "hours": hours })).unwrap();
    assert!(!session.can_undo());
    assert!(!session.is_dirty());
    session.execute(commands::SET_CHECK_HOURS, &json!({ "hours": hours + 1 })).unwrap();
    assert!(session.can_undo() && session.is_dirty());
}

#[test]
fn reset_brings_back_the_defaults_as_one_step() {
    let mut session = Session::default();
    session.execute(commands::SET_APP_UPDATES, &json!({ "mode": "off" })).unwrap();
    session.execute(commands::SET_CHECK_HOURS, &json!({ "hours": 48 })).unwrap();
    let changed = session.document().clone();
    session.execute(commands::RESET, &Value::Null).unwrap();
    assert_eq!(session.document(), &pluginkeeper_core::Document::default());
    session.execute(commands::UNDO, &Value::Null).unwrap();
    assert_eq!(session.document(), &changed);
}

/// Every command, with every kind of odd parameter, either runs or says why not. None panics,
/// and a refused command leaves the settings as they were.
#[test]
fn hostile_parameters_never_panic_or_half_apply() {
    let odd = [
        Value::Null,
        json!({}),
        json!([]),
        json!("text"),
        json!({ "on": "yes" }),
        json!({ "on": 1 }),
        json!({ "mode": "sometimes" }),
        json!({ "mode": 3 }),
        json!({ "hours": 0 }),
        json!({ "hours": -5 }),
        json!({ "hours": 1e40 }),
        json!({ "hours": 169 }),
        json!({ "folder": 7 }),
        json!({ "folder": "x".repeat(5000) }),
    ];
    for spec in catalog() {
        for params in &odd {
            let mut session = Session::default();
            session.execute(commands::SET_CHECK_HOURS, &json!({ "hours": 12 })).unwrap();
            let before = session.document().clone();
            match session.execute(spec.id, params) {
                Ok(_) => {}
                Err(CommandError::BadParam { .. } | CommandError::Disabled { .. }) => assert_eq!(session.document(), &before, "{} {params}", spec.id),
                Err(error) => panic!("{}: unexpected {error}", spec.id),
            }
        }
    }
}

#[test]
fn saved_settings_load_back_equal() {
    let mut session = Session::default();
    session.execute(commands::SET_ON_TYPORA_START, &json!({ "mode": "always" })).unwrap();
    let loaded = Session::load(&session.save().unwrap()).unwrap();
    assert_eq!(loaded.document(), session.document());
}
