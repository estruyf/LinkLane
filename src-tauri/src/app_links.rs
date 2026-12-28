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
const NOT_APPS: &[&str] = &[
    "http", "https", "ws", "wss", "ftp", "file", "data", "blob", "about", "javascript", "vbscript", "view-source", "res",
    "mailto", "tel", "sms", "facetime", "webcal", "webcals", "urn", "ldap", "ldaps", "ssh", "sftp", "telnet", "smb", "afp",
    "cifs", "nfs", "vnc", "rdp", "shell", "search", "read", "help", "applescript", "message", "imessage", "workflow",
];
const NOT_APP_PREFIXES: &[&str] = &[
    "ms-", "microsoft", "windows", "search-", "web+", "x-apple", "com.apple", "facetime-", "itms", "shortcuts", "x-man",
];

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
        Err(format!("LinkLane can't catch {scheme}: links. Those of the web, files, mail and the system (such as ms-) stay where they are."))
    }
}

/// The user's entry for links with `scheme`.
fn listed<'a>(settings: &'a Settings, scheme: &str) -> Option<&'a LinkPrefix> {
    settings.link_prefixes.iter().find(|p| p.scheme == scheme)
}

/// The app on this computer that opens `scheme:` links. Also when the user
/// doesn't list them: the system can still send them here, such as after the
/// settings were lost.
fn app_here(state: &AppState, scheme: &str) -> Option<String> {
    let before = listed(&state.settings.lock().unwrap(), scheme).and_then(|p| p.app.clone());
    platform::scheme_app(scheme, before.as_deref())
}

/// Opens an app link in its app on this computer, and waits until that runs.
fn open_here(state: &AppState, url: &Url) -> Result<(), String> {
    // The link itself isn't logged: a sign-in's holds a secret.
    let scheme = url.scheme();
    match app_here(state, scheme) {
        Some(app) => {
            log::info!("opening a {scheme}: link in its app");
            platform::open_with(&app, url.as_str())
        }
        None => Err(format!("There is no app for {scheme}: links.")),
    }
}

const NOT_AN_APP_LINK: &str = "That isn't an app link.";

/// The picker opens the app link `url` here.
#[tauri::command(async)]
pub fn open_app_link(state: State<'_, AppState>, url: String) -> Result<(), String> {
    open_here(&state, &app_url(&url).ok_or(NOT_AN_APP_LINK)?)
}

/// Opens an app link a linked device sent.
pub fn open_from_device(app: &tauri::AppHandle, raw: &str) -> Result<(), String> {
    // Asked for by an app here that waits for exactly this kind of link.
    #[cfg(target_os = "macos")]
    if crate::sign_in::finish(app, raw) {
        return Ok(());
    }
    let state = app.state::<AppState>();
    let url = allowed_from_device(&state.settings.lock().unwrap(), raw)?;
    open_here(&state, &url)
}

/// Only with a prefix on this computer's own list (a sign-in that waits here
/// was looked at before), so a linked device can't
/// open just any app.
fn allowed_from_device(settings: &Settings, raw: &str) -> Result<Url, String> {
    let url = app_url(raw).ok_or(NOT_AN_APP_LINK)?;
    if listed(settings, url.scheme()).is_none() {
        return Err(format!("Add {}: to App links in its LinkLane first (Preferences, Devices).", url.scheme()));
    }
    Ok(url)
}

/// For the picker: the app on this computer that opens the app link `url`.
#[tauri::command(async)]
pub fn get_link_app(state: State<'_, AppState>, url: String) -> Option<InstalledApp> {
    let app = app_here(&state, app_url(&url)?.scheme())?;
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
    // LinkLane already had them, for a sign-in.
    #[cfg(target_os = "macos")]
    let before = before.or_else(|| crate::sign_in::taken_from(&scheme));
    settings.link_prefixes.push(LinkPrefix { scheme, app: before });
    save_settings(&settings);
    app.emit("link-prefixes-changed", ()).ok();
    Ok(())
}

#[tauri::command]
pub fn remove_link_prefix(app: tauri::AppHandle, state: State<'_, AppState>, scheme: String) -> Result<(), String> {
    let mut settings = state.settings.lock().unwrap();
    if let Some(i) = settings.link_prefixes.iter().position(|p| p.scheme == scheme) {
        if !give_back(&settings.link_prefixes[i]) {
            return Err(if cfg!(windows) {
                format!("Windows still opens {scheme}: links with LinkLane. Choose their app in Settings › Apps › Default apps, then remove it here.")
            } else {
                format!("macOS still sends {scheme}: links to LinkLane. Try again.")
            });
        }
        settings.link_prefixes.remove(i);
        save_settings(&settings);
    }
    app.emit("link-prefixes-changed", ()).ok();
    Ok(())
}

/// Gives these links back to their app. False: they still come here, so the
/// prefix must stay on the list, which knows the app. On Windows that is when
/// the user chose LinkLane for them, which only the user can change.
pub fn give_back(prefix: &LinkPrefix) -> bool {
    let (scheme, app) = (&prefix.scheme, prefix.app.as_deref());
    platform::give_back_scheme(scheme, app);
    let gone = !platform::scheme_is_ours(scheme) || platform::scheme_app(scheme, app).is_none();
    if !gone {
        // Registered again: on Windows giving back took that away.
        platform::take_scheme(scheme).ok();
    }
    gone
}

/// Takes the listed links that don't come here any more, at startup: some apps
/// take theirs back when they start, and Windows forgets LinkLane's when it is
/// uninstalled and installed again.
pub fn take_listed(state: &AppState) {
    let prefixes = state.settings.lock().unwrap().link_prefixes.clone();
    for scheme in prefixes.iter().map(|p| &p.scheme).filter(|s| !platform::scheme_is_ours(s)) {
        match platform::take_scheme(scheme) {
            Err(e) => log::warn!("couldn't take {scheme}: links again: {e}"),
            Ok(before) => {
                // The user removed it just now.
                if listed(&state.settings.lock().unwrap(), scheme).is_none() {
                    platform::give_back_scheme(scheme, before.as_deref());
                }
            }
        }
    }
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
        for text in ["", "://", "https://example.com", "file:", "mailto:", "javascript:", "ms-settings:", "search-ms:", "shortcuts://run", "itms-services:", "cifs:", "C:\\x", "a b", "a\\b", "1app", ".exe"] {
            assert!(parse_prefix(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_device_can_only_open_listed_prefixes() {
        let settings = Settings {
            link_prefixes: vec![LinkPrefix { scheme: "slack".into(), app: None }],
            ..Settings::default()
        };
        assert_eq!(allowed_from_device(&settings, "SLACK://open?a=1").unwrap().as_str(), "slack://open?a=1");
        for other in ["figma://open", "https://slack.com", "ms-settings:about", "slack", ""] {
            assert!(allowed_from_device(&settings, other).is_err(), "{other}");
        }
    }

    #[test]
    fn a_link_cant_leave_its_quotes() {
        assert_eq!(app_url("myapp:a\" --flag \\").unwrap().as_str(), "myapp:a%22%20--flag%20%5C");
        assert_eq!(app_url("myapp://cb?code=a%2Fb&x=1#y").unwrap().as_str(), "myapp://cb?code=a%2Fb&x=1#y");
    }
}
