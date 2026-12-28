//! App links: links that open an app instead of a page, such as `slack://...`.
//! The user lists the ones LinkLane should catch, by prefix (the link's
//! scheme). They then open the picker like web links do: open one in its app
//! here, or send it to a linked device, whose LinkLane opens it in the app
//! there. That gets a sign-in done in this computer's browser back to the app
//! on another computer that started it.

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};
use url::Url;

use crate::commands::apps::{png_data_url, InstalledApp};
use crate::platform;
use crate::settings::{save_settings, Settings};
use crate::state::AppState;

/// A prefix the user listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkPrefix {
    pub scheme: String,
    /// The app that opened these links before LinkLane, as `platform` names
    /// it: they still go there when the user picks this computer.
    #[serde(default)]
    pub app: Option<String>,
}

/// Prefixes that aren't an app's: the web, files, mail, and ones the system
/// handles, which another device mustn't open here.
const NOT_APPS: [&str; 34] = [
    "http", "https", "ws", "wss", "ftp", "file", "data", "blob", "about", "javascript", "vbscript", "view-source", "res",
    "mailto", "tel", "sms", "facetime", "webcal", "webcals", "urn", "ldap", "ldaps", "ssh", "sftp", "telnet", "smb", "afp",
    "vnc", "rdp", "shell", "search", "read", "help", "applescript",
];
const NOT_APP_PREFIXES: [&str; 7] = ["ms-", "microsoft", "windows", "search-", "web+", "x-apple", "com.apple"];

/// Whether `scheme` (lowercase) can be an app's own link prefix.
fn is_app_scheme(scheme: &str) -> bool {
    is_scheme(scheme) && !NOT_APP_PREFIXES.iter().any(|p| scheme.starts_with(p))
}

/// Whether a macOS app may wait for a `scheme:` link to end its sign-in. Wider
/// than the list: the app here asks for it, and only until the sign-in is over.
#[cfg(target_os = "macos")]
pub fn is_callback_scheme(scheme: &str) -> bool {
    is_scheme(scheme) && !["x-apple", "com.apple"].iter().any(|p| scheme.starts_with(p))
}

fn is_scheme(scheme: &str) -> bool {
    // One letter is a Windows drive (`C:\...`). Google's sign-in prefixes have
    // over 70.
    (2..=128).contains(&scheme.len())
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
        && !NOT_APPS.contains(&scheme)
}

/// `raw` as an app link that is safe on a command line: apps are started with
/// it between quotes, and `Url` leaves these characters in `app:text`.
pub fn app_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok().filter(|u| is_app_scheme(u.scheme()))?;
    let safe = url.as_str().replace('"', "%22").replace(' ', "%20").replace('\\', "%5C");
    Url::parse(&safe).ok()
}

/// What the user typed (`slack`, `slack://` or a whole link) as a prefix.
fn parse_prefix(text: &str) -> Result<String, String> {
    let scheme = text.trim().split(':').next().unwrap_or_default().to_ascii_lowercase();
    if is_app_scheme(&scheme) {
        Ok(scheme)
    } else if scheme.is_empty() {
        Err("Type the start of the link, such as slack://".into())
    } else {
        Err(format!("LinkLane can't catch {scheme}: links, only those of an app."))
    }
}

/// `raw` when it is an app link with a prefix on the user's list.
fn listed<'a>(settings: &'a Settings, raw: &str) -> Option<(Url, &'a LinkPrefix)> {
    let url = app_url(raw)?;
    let prefix = settings.link_prefixes.iter().find(|p| p.scheme == url.scheme())?;
    Some((url, prefix))
}

/// Opens an app link in its app on this computer. `None`: not a link with a
/// listed prefix.
pub fn open_here(state: &AppState, raw: &str) -> Option<Result<(), String>> {
    let (url, app) = {
        let settings = state.settings.lock().unwrap();
        let (url, prefix) = listed(&settings, raw)?;
        (url, prefix.app.clone())
    };
    // The link itself isn't logged: a sign-in's holds a secret.
    let scheme = url.scheme();
    Some(match platform::scheme_app(scheme, app.as_deref()) {
        Some(app) => {
            log::info!("opening a {scheme}: link in its app");
            platform::open_with(&app, url.as_str())
        }
        None => Err(format!("No app there opens {scheme}: links.")),
    })
}

/// Opens an app link a linked device sent. Only with a prefix on this
/// computer's own list, so a linked device can't open just any app.
pub fn open_from_device(app: &tauri::AppHandle, raw: &str) -> Result<(), String> {
    // Asked for by an app here that waits for exactly this kind of link.
    #[cfg(target_os = "macos")]
    if crate::sign_in::finish(app, raw) {
        return Ok(());
    }
    open_here(&app.state::<AppState>(), raw).unwrap_or_else(|| {
        let prefix = app_url(raw).map(|u| format!("{}: ", u.scheme())).unwrap_or_default();
        Err(format!("Add {prefix}to App links in its LinkLane first (Preferences, Devices)."))
    })
}

/// For the picker: the app on this computer that opens the app link `url`.
#[tauri::command]
pub fn get_link_app(state: State<'_, AppState>, url: String) -> Option<InstalledApp> {
    let app = {
        let settings = state.settings.lock().unwrap();
        let (url, prefix) = listed(&settings, &url)?;
        platform::scheme_app(url.scheme(), prefix.app.as_deref())?
    };
    Some(InstalledApp {
        name: platform::scheme_app_name(&app),
        profile: None,
        profile_name: None,
        hotkey: None,
        icon: platform::scheme_app_icon(&app).map(|png| png_data_url(&png)),
        is_hidden: false,
    })
}

/// A listed prefix, for Preferences.
#[derive(Debug, Serialize)]
pub struct LinkPrefixView {
    scheme: String,
    /// The app here that opens these links, if any.
    app_name: Option<String>,
    /// The system sends these links to LinkLane. False: the user still has to
    /// choose it.
    active: bool,
}

#[tauri::command]
pub fn get_link_prefixes(state: State<'_, AppState>) -> Vec<LinkPrefixView> {
    let prefixes = state.settings.lock().unwrap().link_prefixes.clone();
    prefixes
        .into_iter()
        .map(|p| LinkPrefixView {
            active: platform::scheme_is_ours(&p.scheme),
            app_name: platform::scheme_app(&p.scheme, p.app.as_deref()).map(|app| platform::scheme_app_name(&app)),
            scheme: p.scheme,
        })
        .collect()
}

#[tauri::command]
pub fn add_link_prefix(app: tauri::AppHandle, state: State<'_, AppState>, prefix: String) -> Result<(), String> {
    let scheme = parse_prefix(&prefix)?;
    let mut settings = state.settings.lock().unwrap();
    if settings.link_prefixes.iter().any(|p| p.scheme == scheme) {
        return Err(format!("{scheme}: is already on the list."));
    }
    let before = platform::take_scheme(&scheme)?;
    settings.link_prefixes.push(LinkPrefix { scheme, app: before });
    save_settings(&settings);
    app.emit("link-prefixes-changed", ()).ok();
    Ok(())
}

#[tauri::command]
pub fn remove_link_prefix(app: tauri::AppHandle, state: State<'_, AppState>, scheme: String) {
    let mut settings = state.settings.lock().unwrap();
    if let Some(i) = settings.link_prefixes.iter().position(|p| p.scheme == scheme) {
        let prefix = settings.link_prefixes.remove(i);
        platform::give_back_scheme(&prefix.scheme, prefix.app.as_deref());
        save_settings(&settings);
    }
    app.emit("link-prefixes-changed", ()).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_prefix_however_it_is_typed() {
        for text in ["slack", " Slack: ", "slack://", "slack://open?team=T1"] {
            assert_eq!(parse_prefix(text).unwrap(), "slack", "{text}");
        }
        assert_eq!(parse_prefix("x-github-client").unwrap(), "x-github-client");
        assert_eq!(parse_prefix("com.example.app:/cb").unwrap(), "com.example.app");
        let google = "com.googleusercontent.apps.123456789012-abcdefghijklmnopqrstuvwxyz012345";
        assert_eq!(parse_prefix(google).unwrap(), google);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_sign_in_cant_wait_for_the_web_or_the_system() {
        for scheme in ["slack", "ms-example", "microsoft-example"] {
            assert!(is_callback_scheme(scheme), "{scheme}");
        }
        for scheme in ["", "https", "file", "mailto", "x-apple.systempreferences", "com.apple.example", "a/b", "../x"] {
            assert!(!is_callback_scheme(scheme), "{scheme}");
        }
    }

    #[test]
    fn refuses_the_web_and_the_system() {
        for text in ["", "://", "https://example.com", "file:", "mailto:", "javascript:", "ms-settings:", "search-ms:", "C:\\x", "a b", "a\\b", "1app", ".exe"] {
            assert!(parse_prefix(text).is_err(), "{text}");
        }
    }

    #[test]
    fn only_listed_prefixes_open() {
        let settings = Settings {
            link_prefixes: vec![LinkPrefix { scheme: "slack".into(), app: None }],
            ..Settings::default()
        };
        assert_eq!(listed(&settings, "SLACK://open?a=1").unwrap().0.as_str(), "slack://open?a=1");
        for other in ["figma://open", "https://slack.com", "ms-settings:about", "slack", ""] {
            assert!(listed(&settings, other).is_none(), "{other}");
        }
    }

    #[test]
    fn a_link_cant_leave_its_quotes() {
        assert_eq!(app_url("myapp:a\" --flag \\").unwrap().as_str(), "myapp:a%22%20--flag%20%5C");
        assert_eq!(app_url("myapp://cb?code=a%2Fb&x=1#y").unwrap().as_str(), "myapp://cb?code=a%2Fb&x=1#y");
    }
}
