//! App links as a login's callback. Some apps sign in through the browser and
//! are then opened by a link of their own (`slack://...`) instead of one to
//! localhost. When such a login is sent to another device, that device's
//! LinkLane takes the app's links for a while (`Hooks::capture_scheme`) and
//! sends the one that comes in back here, where the app opens it.
//!
//! As with ports, the sender hands out a grant per device and scheme: a
//! linked device can only open links of the app it was asked about, and only
//! for a while (`Lifetime`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use url::Url;

use super::forward::{links_in, new_grant, valid_grant, Kind, Lifetime};
use super::wire::{recv, send, Msg};
use super::{friendly, peer_text, Hooks, Service, NO_ANSWER, STEP_TIMEOUT};

/// Most apps whose links are taken for one link.
const MAX_APPS: usize = 4;

/// Schemes that aren't an app's login callback: the web, files, mail, and
/// ones the system handles, which a web page mustn't reach through LinkLane.
const NOT_APPS: [&str; 34] = [
    "http", "https", "ws", "wss", "ftp", "file", "data", "blob", "about", "javascript", "vbscript", "view-source", "res",
    "mailto", "tel", "sms", "facetime", "webcal", "webcals", "urn", "ldap", "ldaps", "ssh", "sftp", "telnet", "smb", "afp",
    "vnc", "rdp", "shell", "search", "read", "help", "applescript",
];
const NOT_APP_PREFIXES: [&str; 7] = ["ms-", "microsoft", "windows", "search-", "web+", "x-apple", "com.apple"];

/// Whether `scheme` (lowercase) can be an app's own link scheme.
pub fn is_app_scheme(scheme: &str) -> bool {
    // One letter is a Windows drive (`C:\...`).
    (2..=64).contains(&scheme.len())
        && scheme.starts_with(|c: char| c.is_ascii_lowercase())
        && scheme.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
        && !NOT_APPS.contains(&scheme)
        && !NOT_APP_PREFIXES.iter().any(|p| scheme.starts_with(p))
}

/// `raw` as an app link that is safe on a command line: apps are started with
/// it between quotes, and `Url` leaves these characters in `app:text`.
fn app_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok().filter(|u| is_app_scheme(u.scheme()))?;
    let safe = url.as_str().replace('"', "%22").replace(' ', "%20").replace('\\', "%5C");
    Url::parse(&safe).ok()
}

/// The app links in `url`'s query or fragment, by scheme.
fn schemes_in(url: &Url) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    links_in(url, &mut |link| {
        if is_app_scheme(link.scheme()) && !found.iter().any(|s| s == link.scheme()) {
            found.push(link.scheme().to_string());
        }
    });
    found
}

/// An app whose links the sender wants back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppOffer {
    pub scheme: String,
    pub grant: String,
    /// The user asked for it: don't open the link without it.
    #[serde(default)]
    pub required: bool,
}

/// An app here that another device may open links in (sender side).
struct Grant {
    device: String,
    scheme: String,
    life: Lifetime,
}

/// An app whose links this device takes for another device (receiver side).
/// Dropping it gives them back.
struct Capture {
    device: String,
    grant: String,
    life: Lifetime,
    scheme: String,
    hooks: Arc<dyn Hooks>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.hooks.release_scheme(&self.scheme);
    }
}

/// Both sides, under one lock.
#[derive(Default)]
pub struct AppLinks {
    grants: HashMap<String, Grant>,
    captures: HashMap<String, Capture>,
}

impl AppLinks {
    /// Keeps what `keep` says (by device, grant and lifetime). Returns
    /// whether any went.
    fn retain(&mut self, keep: impl Fn(&str, &str, &Lifetime) -> bool) -> bool {
        let before = self.grants.len() + self.captures.len();
        self.grants.retain(|id, g| keep(&g.device, id, &g.life));
        self.captures.retain(|_, c| keep(&c.device, &c.grant, &c.life));
        before != self.grants.len() + self.captures.len()
    }

    pub fn drop_device(&mut self, device: &str) -> bool {
        self.retain(|d, _, _| d != device)
    }

    pub fn sweep(&mut self, now: Instant) -> bool {
        self.retain(|_, _, life| !life.ended(now))
    }

    pub fn clear(&mut self) {
        self.retain(|_, _, _| false);
    }

    /// The other device stopped `grant`.
    pub fn stopped_by(&mut self, device: &str, grant: &str) -> bool {
        self.retain(|d, g, _| !(d == device && g == grant))
    }

    /// Stops one from the Devices tab. Returns its device.
    pub fn stop(&mut self, grant: &str) -> Option<String> {
        let device = self
            .grants
            .get(grant)
            .map(|g| g.device.clone())
            .or_else(|| self.captures.values().find(|c| c.grant == grant).map(|c| c.device.clone()))?;
        self.stopped_by(&device, grant);
        Some(device)
    }
}

/// An app's links going to another device, for the Devices tab.
#[derive(Debug, Clone, Serialize)]
pub struct AppLinkView {
    /// For `stop_forward`.
    pub key: String,
    pub scheme: String,
    /// The other device's name.
    pub device: String,
    /// True: this device takes the links for `device`. False: `device` sends
    /// them here.
    pub capturing: bool,
}

impl Service {
    // ---- Sender ----

    /// The apps whose links `url`'s login comes back with: those in the link
    /// that an app here opens, and the ones the user typed.
    pub(super) fn callback_apps(&self, url: &Url, typed: &[String]) -> Result<Vec<(String, bool)>, String> {
        let mut apps: Vec<(String, bool)> = Vec::new();
        for scheme in typed {
            let scheme = scheme.to_ascii_lowercase();
            if !is_app_scheme(&scheme) || !self.hooks.opens_scheme(&scheme) {
                return Err(format!("No app on this computer opens {scheme}: links."));
            }
            if !apps.iter().any(|(s, _)| *s == scheme) {
                apps.push((scheme, true));
            }
        }
        if apps.len() > MAX_APPS {
            return Err(format!("At most {MAX_APPS} apps can be sent with a link."));
        }
        for scheme in schemes_in(url) {
            if apps.len() < MAX_APPS && !apps.iter().any(|(s, _)| *s == scheme) && self.hooks.opens_scheme(&scheme) {
                apps.push((scheme, false));
            }
        }
        Ok(apps)
    }

    /// The app here that a login on `url`'s site probably opens: one whose
    /// scheme is part of the host name (`app.slack.com`, `slack:`).
    pub fn suggest_app(&self, url: &str) -> Option<String> {
        let url = Url::parse(url).ok()?;
        let labels: Vec<&str> = url.domain()?.split('.').collect();
        let (_tld, names) = labels.split_last()?;
        names
            .iter()
            .rev()
            .find(|name| name.len() > 2 && is_app_scheme(name) && self.hooks.opens_scheme(name))
            .map(|name| name.to_string())
    }

    /// Grants `device` the `apps` for a link. Returns the offers to send and
    /// the grants made new here, as `grant_ports` does.
    pub(super) fn grant_apps(&self, device: &str, apps: &[(String, bool)]) -> (Vec<AppOffer>, Vec<String>) {
        let now = Instant::now();
        let mut links = self.app_links.lock().unwrap();
        let mut new = Vec::new();
        let offers = apps
            .iter()
            .map(|(scheme, required)| {
                let existing = links.grants.iter_mut().find(|(_, g)| g.device == device && g.scheme == *scheme);
                let grant = match existing {
                    Some((id, g)) => {
                        g.life.renew(Kind::Callback, now);
                        id.clone()
                    }
                    None => {
                        let id = new_grant();
                        let life = Lifetime::new(Kind::Callback, now);
                        links.grants.insert(id.clone(), Grant { device: device.to_string(), scheme: scheme.clone(), life });
                        new.push(id.clone());
                        id
                    }
                };
                AppOffer { scheme: scheme.clone(), grant, required: *required }
            })
            .collect();
        (offers, new)
    }

    pub(super) fn revoke_apps(&self, grants: &[String]) {
        self.app_links.lock().unwrap().grants.retain(|id, _| !grants.contains(id));
    }

    /// `device` sends back the app link `raw`: opens it here when `grant` is
    /// live, for that device and that app.
    pub(super) fn accept_app_link(&self, device: &str, grant: &str, raw: &str) -> Msg {
        let Some(url) = app_url(raw) else {
            return Msg::Error { message: "Only app links can be opened.".into() };
        };
        {
            let now = Instant::now();
            let mut links = self.app_links.lock().unwrap();
            let live = links.grants.get_mut(grant).filter(|g| g.device == device && !g.life.ended(now));
            let Some(g) = live else {
                return Msg::ForwardEnded;
            };
            if g.scheme != url.scheme() {
                return Msg::Error { message: format!("It didn't ask for {}: links.", url.scheme()) };
            }
            g.life.opened(now);
            g.life.closed(now);
            // Taking this app's links here too would send it right back.
            links.captures.remove(url.scheme());
        }
        log::info!("devices: opening a {}: link that came back from another device", url.scheme());
        match self.hooks.open_app_link(url.as_str()) {
            Ok(()) => Msg::Ok,
            Err(message) => Msg::Error { message },
        }
    }

    // ---- Receiver ----

    /// Takes the links of the apps `device` offered, before the login opens.
    /// Fails (and the login isn't opened) when one the user asked for can't
    /// be taken here.
    pub(super) fn capture_apps(&self, device: &str, offers: &[AppOffer]) -> Result<(), String> {
        if offers.len() > MAX_APPS || offers.iter().any(|o| !is_app_scheme(&o.scheme) || !valid_grant(&o.grant)) {
            return Err("It asked for app links in a way this LinkLane doesn't understand. Update LinkLane on both devices.".into());
        }
        if offers.is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        let mut links = self.app_links.lock().unwrap();
        for offer in offers {
            let scheme = &offer.scheme;
            let taken = match links.captures.get_mut(scheme) {
                Some(c) if c.device == device => {
                    c.grant = offer.grant.clone();
                    c.life.renew(Kind::Callback, now);
                    Ok(())
                }
                Some(_) => Err("they already go to another device".to_string()),
                None => self.hooks.capture_scheme(scheme).map(|()| {
                    log::info!("devices: taking {scheme}: links for another device");
                    let capture = Capture {
                        device: device.to_string(),
                        grant: offer.grant.clone(),
                        life: Lifetime::new(Kind::Callback, now),
                        scheme: scheme.clone(),
                        hooks: self.hooks.clone(),
                    };
                    links.captures.insert(scheme.clone(), capture);
                }),
            };
            if let Err(why) = taken {
                log::warn!("devices: can't take {scheme}: links: {why}");
                if offer.required {
                    return Err(format!("{} can't send {scheme}: links back: {why}.", self.name()));
                }
            }
        }
        drop(links);
        self.hooks.changed();
        Ok(())
    }

    /// A link opened on this computer. When it is of an app whose links are
    /// taken for another device, sends it there and returns true.
    pub fn take_app_link(self: &Arc<Self>, raw: &str) -> bool {
        let Some(url) = app_url(raw) else {
            return false;
        };
        let (device, grant) = {
            let mut links = self.app_links.lock().unwrap();
            let Some(c) = links.captures.get_mut(url.scheme()) else {
                return false;
            };
            // Counted as open while it is sent, so it isn't dropped meanwhile.
            c.life.opened(Instant::now());
            (c.device.clone(), c.grant.clone())
        };
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            let sent = this.send_app_link(&device, &grant, &url).await;
            if let Some(c) = this.app_links.lock().unwrap().captures.get_mut(url.scheme()) {
                c.life.closed(Instant::now());
            }
            match sent {
                Ok(()) => log::info!("devices: sent a {}: link back", url.scheme()),
                Err(e) => {
                    log::warn!("devices: couldn't send a {}: link back: {e}", url.scheme());
                    let name = this.device_name(&device);
                    this.hooks.app_link_failed(&format!("Couldn't send the sign-in back to {name}. {e}"));
                }
            }
        });
        true
    }

    async fn send_app_link(&self, device: &str, grant: &str, url: &Url) -> Result<(), String> {
        let (mut tls, _) = self.connect(device).await?;
        send(&mut tls, &Msg::AppLink { grant: grant.to_string(), url: url.to_string() })
            .await
            .map_err(|e| friendly(&e))?;
        match timeout(STEP_TIMEOUT, recv(&mut tls)).await {
            Ok(Ok(Msg::Ok)) => Ok(()),
            Ok(Ok(Msg::ForwardEnded)) => {
                if self.app_links.lock().unwrap().stopped_by(device, grant) {
                    self.hooks.changed();
                }
                Err("It no longer waits for it: start the sign-in again.".into())
            }
            Ok(Ok(Msg::Error { message })) => Err(peer_text(&message)),
            Ok(Ok(_)) => Err("Unexpected answer.".into()),
            Ok(Err(e)) => Err(friendly(&e)),
            Err(_) => Err(NO_ANSWER.into()),
        }
    }

    pub(super) fn app_link_views(&self) -> Vec<AppLinkView> {
        let now = Instant::now();
        let list: Vec<(String, String, String, bool)> = {
            let links = self.app_links.lock().unwrap();
            let grants = links.grants.iter().filter(|(_, g)| !g.life.ended(now));
            let captures = links.captures.iter().filter(|(_, c)| !c.life.ended(now));
            grants
                .map(|(id, g)| (id.clone(), g.scheme.clone(), g.device.clone(), false))
                .chain(captures.map(|(scheme, c)| (c.grant.clone(), scheme.clone(), c.device.clone(), true)))
                .collect()
        };
        let mut views: Vec<AppLinkView> = list
            .into_iter()
            .map(|(grant, scheme, device, capturing)| AppLinkView {
                key: format!("app:{grant}"),
                scheme,
                device: self.device_name(&device),
                capturing,
            })
            .collect();
        views.sort_by(|a, b| (&a.scheme, a.capturing).cmp(&(&b.scheme, b.capturing)));
        views
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schemes(url: &str) -> Vec<String> {
        schemes_in(&Url::parse(url).unwrap())
    }

    #[test]
    fn finds_an_app_link_in_the_login() {
        assert_eq!(schemes("https://idp.example.com/authorize?redirect_uri=myapp%3A%2F%2Fcallback"), ["myapp"]);
        // VS Code: a web redirect, with the app's link in the state.
        let vscode = "https://github.com/login/oauth/authorize?redirect_uri=https%3A%2F%2Fvscode.dev%2Fredirect&state=vscode%253A%252F%252Fvscode.github-authentication%252Fdid-authenticate%253Fnonce%253D1";
        assert_eq!(schemes(vscode), ["vscode"]);
        // Inside another link.
        assert_eq!(schemes("https://a.example.com/?next=https%3A%2F%2Fb.example.com%2F%3Fr%3Dmyapp%253A%252F%252Fx"), ["myapp"]);
    }

    #[test]
    fn leaves_the_web_and_the_system_alone() {
        let url = "https://a.example.com/?a=https://b.example.com&b=mailto:x@example.com&c=ms-settings:about&d=file:///c:/x&e=C:%5Cx&f=urn:ietf:wg:oauth:2.0:oob&g=javascript:alert(1)";
        assert!(schemes(url).is_empty(), "{:?}", schemes(url));
        for bad in ["", "c", "http", "ms-msdt", "search-ms", "a b", "a\\b", "Slack", "1app", ".exe"] {
            assert!(!is_app_scheme(bad), "{bad}");
        }
        assert!(is_app_scheme("slack") && is_app_scheme("x-github-client") && is_app_scheme("com.example.app"));
    }

    #[test]
    fn an_app_link_cant_leave_its_quotes() {
        assert_eq!(app_url("myapp:a\" --flag \\").unwrap().as_str(), "myapp:a%22%20--flag%20%5C");
        assert_eq!(app_url("myapp://cb?code=a%2Fb&x=1#y").unwrap().as_str(), "myapp://cb?code=a%2Fb&x=1#y");
        assert!(app_url("https://example.com").is_none());
    }
}
