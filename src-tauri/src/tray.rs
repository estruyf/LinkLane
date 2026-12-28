use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager,
};
use url::Url;

use crate::{handle_incoming_url, show_picker};
use crate::state::AppState;

/// "Cancel Sign-in", in the menu only while an app waits for one.
#[cfg(target_os = "macos")]
static CANCEL_SIGN_IN: std::sync::OnceLock<(Menu<tauri::Wry>, MenuItem<tauri::Wry>)> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
pub(crate) fn show_cancel_sign_in(show: bool) {
    let Some((menu, item)) = CANCEL_SIGN_IN.get() else { return };
    // Fails when it isn't in the menu.
    menu.remove(item).ok();
    if show {
        menu.prepend(item).ok();
    }
}

pub fn setup_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let quit = MenuItem::with_id(app, "quit", "Quit LinkLane", true, None::<&str>)?;
    let preferences = MenuItem::with_id(app, "preferences", "Preferences...", true, None::<&str>)?;
    let restore = MenuItem::with_id(app, "restore", "Restore Picker", true, None::<&str>)?;
    let open_from_clipboard =
        MenuItem::with_id(app, "open-from-clipboard", "Open Copied URL", true, None::<&str>)?;

    let check_updates =
        MenuItem::with_id(app, "check-updates", "Check for Updates...", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[&restore, &open_from_clipboard, &preferences, &check_updates, &quit],
    )?;

    #[cfg(target_os = "macos")]
    {
        let cancel = MenuItem::with_id(app, "cancel-sign-in", "Cancel Sign-in", true, None::<&str>)?;
        CANCEL_SIGN_IN.set((menu.clone(), cancel)).ok();
    }

    // The tray icon is a black template image: macOS tints it to fit the menu
    // bar, but on the Windows taskbar it would vanish, so Windows gets the
    // app icon.
    #[cfg(target_os = "macos")]
    let icon = Image::from_bytes(include_bytes!("../icons/tray-icon.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = match app.default_window_icon() {
        Some(icon) => icon.clone(),
        None => Image::from_bytes(include_bytes!("../icons/32x32.png"))?,
    };

    let _tray = TrayIconBuilder::new()
        .menu(&menu)
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("LinkLane")
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "quit" => {
                app.exit(0);
            }
            "preferences" => {
                show_preferences(app);
            }
            "check-updates" => {
                // The About tab runs the check, so the person sees its result
                // and chooses whether to install.
                show_preferences(app);
                app.emit_to("preferences", "check-for-updates", ()).ok();
            }
            #[cfg(target_os = "macos")]
            "cancel-sign-in" => crate::sign_in::cancel_all(app),
            "restore" => {
                restore_picker(app);
            }
            "open-from-clipboard" => {
                open_picker_from_clipboard_url(app);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                restore_picker(app);
            }
        })
        .build(app)?;

    Ok(())
}

pub(crate) fn show_preferences(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("preferences") {
        window.show().ok();
        window.set_focus().ok();
        // The window tells the devices service whether its Devices tab is
        // open, which depends on it being shown.
        app.emit_to("preferences", "preferences-shown", ()).ok();
    } else {
        create_preferences_window(app);
    }
}

fn restore_picker(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    let url = state.current_url.lock().unwrap().clone();

    if url.is_empty() {
        app.emit("no-url-to-restore", ()).ok();
        // Still show picker briefly so user sees the message
        show_picker(app);
        return;
    }

    // Re-emit the URL so the picker refreshes with it
    app.emit("url-opened", url).ok();

    show_picker(app);
}

fn open_picker_from_clipboard_url(app: &tauri::AppHandle) {
    let Some(raw_text) = read_clipboard_text(app) else {
        app.emit("invalid-copied-url", ()).ok();
        show_picker(app);
        return;
    };

    let url_text = raw_text.trim();

    if is_valid_url(url_text) {
        handle_incoming_url(app, url_text);
    } else {
        app.emit("invalid-copied-url", ()).ok();
        show_picker(app);
    }
}

fn read_clipboard_text(app: &tauri::AppHandle) -> Option<String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let text = app.clipboard().read_text().ok()?;
    if text.trim().is_empty() {
        return None;
    }

    Some(text)
}

fn is_valid_url(value: &str) -> bool {
    Url::parse(value)
        .map(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
        })
        .unwrap_or(false)
}

pub fn create_preferences_window(app: &tauri::AppHandle) {
    let _window = tauri::WebviewWindowBuilder::new(
        app,
        "preferences",
        tauri::WebviewUrl::App("/".into()),
    )
    .title("LinkLane Preferences")
    .inner_size(600.0, 680.0)
    .resizable(false)
    .visible(false)
    .center()
    .build()
    .ok();
}
