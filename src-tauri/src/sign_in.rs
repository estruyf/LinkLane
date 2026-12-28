//! macOS sign-in windows (`ASWebAuthenticationSession`): an app asks the
//! default browser to open a sign-in page, and waits for the link that page
//! ends with (the callback). LinkLane shows the picker for the page, and gives
//! the callback to the app when it comes in, from a browser here or from a
//! linked device.
//!
//! macOS only hands these over to a build with a provisioning profile, see
//! `macos/sign-in-build.sh`. It keeps private sign-ins, and those that end on a
//! web page, in Safari: LinkLane couldn't finish them, as it doesn't see the
//! pages a browser opens.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_foundation::{NSString, NSURL};
use tauri::{AppHandle, Manager};

use crate::{app_links, devices, platform};
use crate::state::AppState;

/// As long as a forwarded sign-in port stays open. macOS hands over one sign-in
/// at a time, so one that is never finished holds up the next.
const TIME_LIMIT: Duration = Duration::from_secs(10 * 60);

static APP: OnceLock<AppHandle> = OnceLock::new();
static WAITING: Mutex<Vec<Waiting<Request>>> = Mutex::new(Vec::new());

/// An app that waits for a link with `scheme`.
struct Waiting<R> {
    id: String,
    /// The sign-in page.
    url: String,
    scheme: String,
    /// The user opened the page somewhere. Until then, closing the picker
    /// cancels the sign-in.
    opened: bool,
    /// Sends of the page to linked devices that are still going on.
    sending: u32,
    since: Instant,
    request: R,
}

impl<R> Waiting<R> {
    fn sent(&mut self, ok: bool) {
        self.sending = self.sending.saturating_sub(1);
        // A failed send changes nothing: the page can be open elsewhere.
        self.opened |= ok;
    }
}

struct Request(Retained<AnyObject>);
// Made on macOS' own queue for sign-ins, then only used on the main thread.
unsafe impl Send for Request {}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    struct Handler;

    // macOS calls these on a queue of its own. The rest happens on the main
    // thread, one after the other: a sign-in can't end halfway its start.
    impl Handler {
        #[unsafe(method(beginHandlingWebAuthenticationSessionRequest:))]
        fn begin(&self, request: &AnyObject) {
            let Some(app) = APP.get() else { return };
            let request = Request(unsafe { Retained::retain(request as *const _ as *mut AnyObject) }.unwrap());
            app.run_on_main_thread(move || begin(app, request)).ok();
        }

        #[unsafe(method(cancelWebAuthenticationSessionRequest:))]
        fn cancel(&self, request: &AnyObject) {
            let Some(app) = APP.get() else { return };
            let id = id_of(request);
            app.run_on_main_thread(move || stopped(app, &id)).ok();
        }
    }
);

/// Tells macOS that LinkLane takes sign-ins. Call once, at startup.
pub fn start(app: &AppHandle) {
    // Still taken when LinkLane crashed during a sign-in.
    give_back_links(app);

    extern "C" {
        fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut std::ffi::c_void;
    }
    // Not linked: it isn't there before macOS 10.15.
    unsafe { dlopen(c"/System/Library/Frameworks/AuthenticationServices.framework/AuthenticationServices".as_ptr(), 1) };
    let Some(class) = AnyClass::get(c"ASWebAuthenticationSessionWebBrowserSessionManager") else { return };
    APP.set(app.clone()).ok();
    unsafe {
        let handler: Retained<Handler> = msg_send![Handler::alloc(), init];
        let manager: Retained<AnyObject> = msg_send![class, sharedManager];
        // The manager keeps it.
        let _: () = msg_send![&manager, setSessionHandler: &*handler];
    }
}

fn id_of(request: &AnyObject) -> String {
    unsafe {
        let uuid: Retained<AnyObject> = msg_send![request, UUID];
        let id: Retained<NSString> = msg_send![&uuid, UUIDString];
        id.to_string()
    }
}

/// The app no longer waits for the sign-in `id`.
fn stopped(app: &AppHandle, id: &str) {
    log::info!("sign-in: the app stopped waiting");
    for w in take(|w| w.id == id) {
        // macOS waits for this, and hands over no other sign-in before.
        cancel(&w.request);
        // The picker still asks where to open its page.
        let asks = !w.opened && *app.state::<AppState>().current_url.lock().unwrap() == w.url;
        if let Some(picker) = app.get_webview_window("picker").filter(|_| asks) {
            picker.hide().ok();
        }
    }
    tidy_up();
}

fn begin(app: &'static AppHandle, request: Request) {
    let (url, scheme) = unsafe {
        let url: Retained<NSURL> = msg_send![&request.0, URL];
        let scheme: Option<Retained<NSString>> = msg_send![&request.0, callbackURLScheme];
        (url.absoluteString(), callback_scheme(scheme.map(|s| s.to_string())))
    };
    let id = id_of(&request.0);
    let (Some(url), Some(scheme)) = (url, scheme) else {
        log::warn!("sign-in: refused, LinkLane can't catch the link it ends with");
        cancel(&request);
        return;
    };
    // The link itself is never logged: a sign-in's holds a secret.
    log::info!("sign-in: an app waits for a {scheme}: link");
    let url = url.to_string();
    let first = {
        let mut waiting = WAITING.lock().unwrap();
        waiting.push(Waiting { id, url: url.clone(), scheme, opened: false, sending: 0, since: Instant::now(), request });
        waiting.len() == 1
    };
    crate::tray::show_cancel_sign_in(true);
    crate::handle_incoming_url(app, &url);
    if first {
        std::thread::spawn(move || watch(app));
    }
}

/// The prefix of the link a sign-in ends with. None: LinkLane can't catch it.
fn callback_scheme(asked: Option<String>) -> Option<String> {
    asked.map(|s| s.to_ascii_lowercase()).filter(|s| app_links::is_callback_scheme(s))
}

/// Cancels the sign-ins nobody finishes, until none is left.
fn watch(app: &'static AppHandle) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        // What the picker shows is asked there too: before, it could be old by
        // the time a new sign-in is looked at.
        app.run_on_main_thread(move || {
            let shown = app
                .get_webview_window("picker")
                .is_some_and(|w| w.is_visible().unwrap_or(true))
                .then(|| app.state::<AppState>().current_url.lock().unwrap().clone());
            let now = Instant::now();
            cancel_where(app, move |w| is_over(w, shown.as_deref(), now));
        })
        .ok();
        // `begin` starts a new watch once the list was empty.
        if WAITING.lock().unwrap().is_empty() {
            return;
        }
    }
}

/// Whether nobody will finish this sign-in: the picker closed or shows another
/// link (`shown`) before the page was opened, or it took too long.
fn is_over<R>(w: &Waiting<R>, shown: Option<&str>, now: Instant) -> bool {
    (!w.opened && w.sending == 0 && shown != Some(w.url.as_str())) || now.duration_since(w.since) > TIME_LIMIT
}

/// The user opens `url` in a browser on this Mac. When it is a sign-in page,
/// LinkLane takes the links it ends with from their app until the sign-in is
/// over: the browser would open the app with it, which waits for it here.
pub fn opened_here(url: &str) -> Result<(), String> {
    let Some(scheme) = WAITING.lock().unwrap().iter().rev().find(|w| w.url == url).map(|w| w.scheme.clone()) else {
        return Ok(());
    };
    if !platform::scheme_is_ours(&scheme) {
        let taken = platform::take_scheme(&scheme).and_then(|before| {
            remember(&taken_dir(), &scheme, before.as_deref()).map_err(|e| {
                platform::give_back_scheme(&scheme, before.as_deref());
                e.to_string()
            })
        });
        if let Err(e) = taken {
            log::warn!("sign-in: couldn't take {scheme}: links: {e}");
            return Err(format!("LinkLane couldn't give the sign-in back to the app. {e}"));
        }
    }
    each(url, |w| w.opened = true);
    Ok(())
}

/// The user sends `url` to a linked device. Call `sent` after.
pub fn sending(url: &str) {
    each(url, |w| w.sending += 1);
}

pub fn sent(url: &str, ok: bool) {
    each(url, |w| w.sent(ok));
}

fn each(url: &str, change: impl Fn(&mut Waiting<Request>)) {
    WAITING.lock().unwrap().iter_mut().filter(|w| w.url == url).for_each(change);
}

/// Gives `raw` to the app that waits for it. False when none does.
pub fn finish(app: &AppHandle, raw: &str) -> bool {
    let Some(found) = ({
        let mut waiting = WAITING.lock().unwrap();
        waiting_for(&waiting, raw).map(|i| waiting.remove(i))
    }) else {
        return false;
    };
    let raw = raw.to_string();
    app.run_on_main_thread(move || {
        // The whole of it, so it is dropped here too.
        let found = found;
        answer(&found.request, &raw);
        log::info!("sign-in: answered the app that waited for a {}: link", found.scheme);
        tidy_up();
    })
    .ok();
    true
}

fn answer(request: &Request, raw: &str) {
    match NSURL::URLWithString(&NSString::from_str(raw)) {
        Some(url) => unsafe { msg_send![&request.0, completeWithCallbackURL: &*url] },
        None => cancel(request),
    }
}

/// The sign-in that `raw` finishes: the last one opened that asked for its
/// scheme.
fn waiting_for<R>(waiting: &[Waiting<R>], raw: &str) -> Option<usize> {
    let url = url::Url::parse(raw).ok()?;
    waiting.iter().rposition(|w| (w.opened || w.sending > 0) && w.scheme == url.scheme())
}

/// Cancels every sign-in: the user asked to, or LinkLane quits.
pub fn cancel_all(app: &AppHandle) {
    cancel_where(app, |_| true);
}

fn cancel_where(app: &AppHandle, over: impl Fn(&Waiting<Request>) -> bool + Send + 'static) {
    app.run_on_main_thread(move || {
        let ended = take(over);
        if ended.is_empty() {
            return;
        }
        log::info!("sign-in: cancelled {}", ended.len());
        ended.iter().for_each(|w| cancel(&w.request));
        tidy_up();
    })
    .ok();
}

/// Removes them from the list. Its lock is free again before macOS is called,
/// which may call back.
fn take(which: impl Fn(&Waiting<Request>) -> bool) -> Vec<Waiting<Request>> {
    WAITING.lock().unwrap().extract_if(.., |w| which(w)).collect()
}

/// Tells the app that the user stopped.
fn cancel(request: &Request) {
    let Some(class) = AnyClass::get(c"NSError") else { return };
    let domain = NSString::from_str("com.apple.AuthenticationServices.WebAuthenticationSession");
    unsafe {
        let info: *const AnyObject = std::ptr::null();
        // 1: ASWebAuthenticationSessionErrorCodeCanceledLogin
        let error: Retained<AnyObject> = msg_send![class, errorWithDomain: &*domain, code: 1isize, userInfo: info];
        let _: () = msg_send![&request.0, cancelWithError: &*error];
    }
}

/// After a sign-in ended.
fn tidy_up() {
    let Some(app) = APP.get() else { return };
    give_back_links(app);
    if WAITING.lock().unwrap().is_empty() {
        crate::tray::show_cancel_sign_in(false);
    }
}

/// Gives the links no sign-in waits for back to their app.
fn give_back_links(app: &AppHandle) {
    let dir = taken_dir();
    for (scheme, before) in remembered(&dir) {
        if WAITING.lock().unwrap().iter().any(|w| w.scheme == scheme) {
            continue;
        }
        // Put on the user's list meanwhile: LinkLane keeps them.
        let listed = app.state::<AppState>().settings.lock().unwrap().link_prefixes.iter().any(|p| p.scheme == scheme);
        if !listed {
            platform::give_back_scheme(&scheme, before.as_deref());
        }
        // Otherwise tried again after the next sign-in, or at the next start.
        if listed || !platform::scheme_is_ours(&scheme) {
            std::fs::remove_file(dir.join(&scheme)).ok();
        }
    }
}

/// A file per scheme taken for a sign-in, with the path of the app that had it
/// (empty: none), so it is given back after a crash too.
fn taken_dir() -> PathBuf {
    devices::default_dir().join("sign-in-links")
}

/// The app that had the links LinkLane took for a sign-in that is still open.
pub fn taken_from(scheme: &str) -> Option<String> {
    remembered(&taken_dir()).into_iter().find(|(s, _)| s == scheme)?.1
}

fn remember(dir: &Path, scheme: &str, before: Option<&str>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(scheme), before.unwrap_or_default())
}

fn remembered(dir: &Path) -> Vec<(String, Option<String>)> {
    let Ok(files) = std::fs::read_dir(dir) else { return Vec::new() };
    files
        .flatten()
        .filter_map(|f| {
            let scheme = f.file_name().into_string().ok().filter(|s| app_links::is_callback_scheme(s))?;
            let before = std::fs::read_to_string(f.path()).ok()?;
            Some((scheme, Some(before).filter(|b| !b.is_empty())))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::DefinedClass;

    fn waiting(url: &str, scheme: &str, opened: bool) -> Waiting<()> {
        Waiting { id: url.into(), url: url.into(), scheme: scheme.into(), opened, sending: 0, since: Instant::now(), request: () }
    }

    #[test]
    fn only_the_link_an_app_waits_for_finishes_a_sign_in() {
        let list = [
            waiting("https://a/1", "one", true),
            waiting("https://a/2", "one", true),
            waiting("https://b/", "two", true),
            waiting("https://a/3", "one", false),
        ];
        assert_eq!(waiting_for(&list, "ONE://cb?code=1"), Some(1), "the last one opened");
        assert_eq!(waiting_for(&list, "two:/cb"), Some(2));
        for other in ["three://cb", "https://a/1", "one", ""] {
            assert_eq!(waiting_for(&list, other), None, "{other}");
        }
    }

    #[test]
    fn a_sign_in_ends_when_nobody_will_finish_it() {
        let now = Instant::now();
        let asked = waiting("https://a/", "one", false);
        assert!(!is_over(&asked, Some("https://a/"), now), "the picker shows it");
        assert!(is_over(&asked, None, now), "the picker closed");
        assert!(is_over(&asked, Some("https://b/"), now), "the picker shows another link");

        let opened = waiting("https://a/", "one", true);
        assert!(!is_over(&opened, None, now));
        assert!(!is_over(&opened, None, opened.since + Duration::from_secs(9 * 60)));

        let mut sending = waiting("https://a/", "one", false);
        sending.sending = 1;
        assert!(!is_over(&sending, None, now), "on its way to a device");
        assert_eq!(waiting_for(std::slice::from_ref(&sending), "one://cb"), Some(0), "its answer can be late");
        sending.sent(false);
        assert!(is_over(&sending, None, now), "that failed");
        // Opened in a browser here while the send still failed.
        (sending.sending, sending.opened) = (1, true);
        sending.sent(false);
        assert!(!is_over(&sending, None, now));
        assert!(is_over(&opened, None, opened.since + TIME_LIMIT + Duration::from_secs(1)));
    }

    #[test]
    fn only_takes_a_prefix_an_app_can_have() {
        assert_eq!(callback_scheme(Some("Slack".into())).as_deref(), Some("slack"));
        for refused in [None, Some("https"), Some("com.apple.x")] {
            assert_eq!(callback_scheme(refused.map(String::from)), None, "{refused:?}");
        }
    }

    define_class!(
        // SAFETY: NSObject has no rules for subclasses, and this has no Drop.
        #[unsafe(super(NSObject))]
        #[ivars = std::cell::RefCell<Vec<String>>]
        struct FakeRequest;

        impl FakeRequest {
            #[unsafe(method(completeWithCallbackURL:))]
            fn complete(&self, url: &NSURL) {
                self.ivars().borrow_mut().push(url.absoluteString().unwrap().to_string());
            }

            #[unsafe(method(cancelWithError:))]
            fn cancel(&self, error: &AnyObject) {
                let code: isize = unsafe { msg_send![error, code] };
                self.ivars().borrow_mut().push(format!("error {code}"));
            }
        }
    );

    #[test]
    fn the_app_hears_how_its_sign_in_ended() {
        let fake = FakeRequest::alloc().set_ivars(Default::default());
        let fake: Retained<FakeRequest> = unsafe { msg_send![super(fake), init] };
        let request = Request(unsafe { Retained::cast_unchecked(fake.clone()) });
        answer(&request, "one://cb?code=1");
        cancel(&request);
        assert_eq!(*fake.ivars().borrow(), ["one://cb?code=1", "error 1"]);
    }

    #[test]
    fn remembers_whose_links_it_took() {
        let dir = std::env::temp_dir().join(format!("linklane-sign-in-{}", std::process::id()));
        assert!(remembered(&dir).is_empty());
        remember(&dir, "one", Some("/Applications/One.app")).unwrap();
        remember(&dir, "two", None).unwrap();
        std::fs::write(dir.join(".DS_Store"), "x").unwrap();
        let mut found = remembered(&dir);
        found.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [("one".into(), Some("/Applications/One.app".into())), ("two".into(), None)]);
    }
}
