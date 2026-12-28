//! Tauri commands and events for linked devices.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{DevicesView, Hooks, Service};

/// Why linked devices didn't start, for the Devices tab.
pub struct StartError(pub String);

/// Connects the device service to the app's windows.
pub struct AppHooks(pub AppHandle);

#[derive(Clone, Serialize)]
struct LinkCode<'a> {
    from: &'a str,
    code: &'a str,
}

impl Hooks for AppHooks {
    fn open_link(&self, url: &str) {
        crate::handle_incoming_url(&self.0, url);
    }

    fn show_code(&self, from: &str, code: &str) {
        // No focus change: the code shows in the Devices tab, which is open
        // (linking is only allowed from there).
        self.0.emit("device-link-code", LinkCode { from, code }).ok();
    }

    fn code_done(&self) {
        self.0.emit("device-link-code-done", ()).ok();
    }

    fn changed(&self) {
        self.0.emit("devices-changed", ()).ok();
    }

    fn opens_scheme(&self, scheme: &str) -> bool {
        crate::platform::opens_scheme(scheme)
    }

    fn open_app_link(&self, url: &str) -> Result<(), String> {
        crate::platform::open_app_link(url)
    }

    fn capture_scheme(&self, scheme: &str) -> Result<(), String> {
        crate::platform::capture_scheme(scheme)
    }

    fn release_scheme(&self, scheme: &str) {
        crate::platform::release_scheme(scheme);
    }

    fn app_link_failed(&self, message: &str) {
        self.0.emit("app-link-failed", message).ok();
        crate::show_picker(&self.0);
    }
}

/// Sends `url` to the device waiting for that app's links, if any.
pub fn take_app_link(app: &AppHandle, url: &str) -> bool {
    app.try_state::<Arc<Service>>().is_some_and(|service| service.take_app_link(url))
}

#[tauri::command]
pub fn get_devices(app: AppHandle) -> Result<DevicesView, String> {
    match app.try_state::<Arc<Service>>() {
        Some(service) => Ok(service.view()),
        None => Err(app
            .try_state::<StartError>()
            .map(|e| e.0.clone())
            .unwrap_or_else(|| "Linked devices didn't start.".into())),
    }
}

#[tauri::command]
pub fn set_device_name(service: State<'_, Arc<Service>>, name: String) -> Result<(), String> {
    service.set_name(&name)
}

#[tauri::command]
pub fn set_device_port(service: State<'_, Arc<Service>>, port: Option<u16>) -> Result<(), String> {
    service.set_port(port)
}

#[tauri::command]
pub async fn start_device_link(service: State<'_, Arc<Service>>, id: String) -> Result<(), String> {
    let service = service.inner().clone();
    service.start_link(&id).await
}

#[tauri::command]
pub async fn finish_device_link(service: State<'_, Arc<Service>>, code: String) -> Result<(), String> {
    let service = service.inner().clone();
    service.finish_link(&code).await
}

#[tauri::command]
pub fn cancel_device_link(service: State<'_, Arc<Service>>) {
    service.cancel_link();
}

/// The Devices tab opened or closed. Only counts as open while its window
/// is shown.
#[tauri::command]
pub fn set_devices_tab_open(window: tauri::WebviewWindow, service: State<'_, Arc<Service>>, open: bool) {
    service.set_devices_tab(open && window.is_visible().unwrap_or(false));
}

#[tauri::command]
pub fn allow_device_linking(service: State<'_, Arc<Service>>, on: bool) -> Result<(), String> {
    service.allow_linking(on)
}

/// Stops showing the code for another device that asked to link.
#[tauri::command]
pub fn cancel_incoming_device_link(service: State<'_, Arc<Service>>) {
    service.cancel_incoming();
}

#[tauri::command]
pub async fn unlink_device(service: State<'_, Arc<Service>>, id: String) -> Result<(), String> {
    let service = service.inner().clone();
    service.unlink(&id).await
}

/// The app a login on `url`'s site probably opens afterwards (`slack`).
#[tauri::command]
pub fn suggest_callback_app(service: State<'_, Arc<Service>>, url: String) -> Option<String> {
    service.suggest_app(&url)
}

/// Sends `url` to a linked device. `ports` and `apps`: extra ports to forward
/// and apps to send links back for, for a login whose callback isn't in the
/// link.
#[tauri::command]
pub async fn send_to_device(
    service: State<'_, Arc<Service>>,
    id: String,
    url: String,
    ports: Option<Vec<u16>>,
    apps: Option<Vec<String>>,
) -> Result<(), String> {
    let service = service.inner().clone();
    service.send_link_with(&id, &url, &ports.unwrap_or_default(), &apps.unwrap_or_default()).await
}

/// Stops a forwarded port, or an app's links (Devices tab).
#[tauri::command]
pub fn stop_forward(service: State<'_, Arc<Service>>, key: String) {
    service.stop_forward(&key);
}
