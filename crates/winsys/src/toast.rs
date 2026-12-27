//! Windows notifications ("toasts") with buttons, for when the window is hidden: "the plugin
//! system was updated, restart Typora to use it".
//!
//! A program that is not packaged must tell Windows its name and icon under an app id
//! (`HKCU\Software\Classes\AppUserModelId\<id>`) before its toasts show. A click on the toast
//! or one of its buttons is reported to the callback while this process runs; a click after the
//! process has ended does nothing.

use std::path::Path;
use std::sync::Mutex;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};
use windows::core::{HSTRING, IInspectable, Interface, Ref};

use crate::registry;
use crate::util::{ComGuard, xml_escape};

/// The toasts shown by this process, kept so their click handlers stay registered.
static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());
/// How many shown toasts are kept.
const KEEP: usize = 8;

/// Registers the app's name and icon for its notifications. `icon` should be a PNG.
pub fn register(app_id: &str, display_name: &str, icon: Option<&Path>) -> Result<(), String> {
    let key = format!(r"Software\Classes\AppUserModelId\{app_id}");
    registry::set_user_string(&key, "DisplayName", display_name)?;
    if let Some(icon) = icon {
        registry::set_user_string(&key, "IconUri", &icon.to_string_lossy())?;
    }
    Ok(())
}

/// Removes the registration (for uninstalling).
pub fn unregister(app_id: &str) {
    let key = format!(r"Software\Classes\AppUserModelId\{app_id}");
    let _ = registry::delete_user_value(&key, "DisplayName");
    let _ = registry::delete_user_value(&key, "IconUri");
}

/// A notification: a title, a line of text, and up to three buttons `(argument, label)`.
pub struct Toast<'a> {
    pub title: &'a str,
    pub text: &'a str,
    pub buttons: &'a [(&'a str, &'a str)],
    /// Replaces an earlier toast with the same tag instead of adding another.
    pub tag: &'a str,
}

/// The toast's XML.
fn xml(toast: &Toast<'_>) -> String {
    let buttons: String = toast
        .buttons
        .iter()
        .take(3)
        .map(|(argument, label)| {
            format!(r#"<action content="{}" arguments="{}" activationType="foreground"/>"#, xml_escape(label), xml_escape(argument))
        })
        .collect();
    let actions = if buttons.is_empty() { String::new() } else { format!("<actions>{buttons}</actions>") };
    format!(
        r#"<toast launch="open"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{actions}</toast>"#,
        xml_escape(toast.title),
        xml_escape(toast.text)
    )
}

/// Shows a toast. `clicked` hears the argument of what was clicked: a button's argument, or
/// `"open"` for the toast itself. It runs on a thread of Windows' choosing.
pub fn show(app_id: &str, toast: &Toast<'_>, clicked: impl Fn(&str) + Send + Sync + 'static) -> Result<(), String> {
    let _com = ComGuard::new();
    let fail = |error: windows::core::Error| format!("The notification could not be shown: {}", error.message());
    let document = XmlDocument::new().map_err(fail)?;
    document.LoadXml(&HSTRING::from(xml(toast))).map_err(fail)?;
    let notification = ToastNotification::CreateToastNotification(&document).map_err(fail)?;
    notification.SetTag(&HSTRING::from(toast.tag)).map_err(fail)?;
    let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(move |_: Ref<ToastNotification>, args: Ref<IInspectable>| {
        let argument = args.as_ref().and_then(|args| args.cast::<ToastActivatedEventArgs>().ok()).and_then(|args| args.Arguments().ok());
        clicked(&argument.map(|argument| argument.to_string_lossy()).unwrap_or_default());
        Ok(())
    });
    notification.Activated(&handler).map_err(fail)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id)).map_err(fail)?;
    notifier.Show(&notification).map_err(fail)?;
    let mut shown = SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    shown.push(notification);
    let extra = shown.len().saturating_sub(KEEP);
    shown.drain(..extra);
    Ok(())
}

/// Whether Windows shows this app's notifications, as a word (`Enabled`, `DisabledForUser`, …).
pub fn setting(app_id: &str) -> Result<String, String> {
    let _com = ComGuard::new();
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id)).map_err(|error| error.message())?;
    let setting = notifier.Setting().map_err(|error| error.message())?;
    Ok(match setting.0 {
        0 => "Enabled".to_owned(),
        1 => "DisabledForApplication".to_owned(),
        2 => "DisabledForUser".to_owned(),
        3 => "DisabledByGroupPolicy".to_owned(),
        4 => "DisabledByManifest".to_owned(),
        other => format!("unknown ({other})"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists the app's notifications in the notification centre.
    /// `cargo test -p pluginkeeper-winsys toast::tests::list_notifications -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the live notification centre"]
    fn list_notifications() {
        let _com = ComGuard::new();
        let history = ToastNotificationManager::History().unwrap().GetHistoryWithId(&HSTRING::from("dev.zcarecrow.pluginkeeper")).unwrap();
        for toast in history {
            println!("tag={} {}", toast.Tag().unwrap().to_string_lossy(), toast.Content().unwrap().GetXml().unwrap().to_string_lossy());
        }
    }

    /// Shows a real notification under the app's id and reads Windows' answer. Look at the screen.
    /// `cargo test -p pluginkeeper-winsys toast::tests::a_real_notification -- --ignored --nocapture`
    #[test]
    #[ignore = "shows a notification on the live system"]
    fn a_real_notification() {
        const APP_ID: &str = "dev.zcarecrow.pluginkeeper";
        println!("setting: {:?}", setting(APP_ID));
        let toast = Toast { title: "Plugin Keeper test", text: "If you see this, notifications work.", buttons: &[("ok", "OK")], tag: "test" };
        show(APP_ID, &toast, |argument| println!("clicked: {argument}")).unwrap();
        let _com = ComGuard::new();
        let history = ToastNotificationManager::History().unwrap().GetHistoryWithId(&HSTRING::from(APP_ID)).unwrap();
        println!("in the notification centre: {}", history.Size().unwrap());
    }

    #[test]
    fn the_toast_xml_escapes_its_text_and_keeps_three_buttons() {
        let toast = Toast {
            title: "Typora & <plugins>",
            text: "\"quoted\"",
            buttons: &[("restart", "Restart Typora"), ("open", "Open"), ("a", "A"), ("b", "B")],
            tag: "t",
        };
        let xml = xml(&toast);
        assert!(xml.contains("<text>Typora &amp; &lt;plugins&gt;</text>"));
        assert!(xml.contains("<text>&quot;quoted&quot;</text>"));
        assert_eq!(xml.matches("<action ").count(), 3);
        assert!(xml.contains(r#"arguments="restart""#));
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&HSTRING::from(xml)).expect("well-formed");
    }
}
