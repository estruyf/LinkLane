use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;

use objc2_core_foundation::{CFArray, CFBundle, CFRetained, CFString, CFURL};

const BUNDLE_ID: &str = "com.eliostruyf.linklane";

/// Names of the apps in /Applications and ~/Applications, without `.app`.
pub fn installed_app_names() -> Vec<String> {
    let output = Command::new("sh")
        .arg("-c")
        .arg(r#"find ~/Applications /Applications -maxdepth 1 -iname "*.app" -prune -not -path "*/.*" 2>/dev/null || true"#)
        .output();

    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout
                .lines()
                .filter_map(|line| {
                    let path = std::path::Path::new(line.trim());
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string())
                })
                .collect()
        }
        Err(_) => Vec::new(),
    }
}

/// The Mac's hardware UUID (`IOPlatformUUID`), to tell computers apart.
/// Migration Assistant copies files, not this.
pub fn machine_id() -> Option<String> {
    let out = Command::new("ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|line| line.contains("\"IOPlatformUUID\""))
        .and_then(|line| line.split('"').nth(3))
        .map(str::to_string)
        .filter(|id| !id.is_empty())
}

/// The computer's name as set in System Settings → General → Sharing.
/// Asked once: it is shown often, and `scutil` is a process start. So a
/// rename in System Settings shows (and is announced) only after LinkLane
/// restarts; a name set in the Devices tab applies at once.
pub fn computer_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Mac".to_string())
    })
    .clone()
}

/// `/Applications` holds every app, so the names are filtered by the known
/// browsers.
pub fn lists_only_browsers() -> bool {
    false
}

/// The app's icon as a 64x64 PNG.
pub fn app_icon_png(app_name: &str) -> Option<Vec<u8>> {
    let app_path = format!("/Applications/{}.app", app_name);
    let home_app_path = format!(
        "{}/Applications/{}.app",
        std::env::var("HOME").unwrap_or_default(),
        app_name
    );

    let path = if std::path::Path::new(&app_path).exists() {
        app_path
    } else if std::path::Path::new(&home_app_path).exists() {
        home_app_path
    } else {
        return None;
    };
    scheme_app_icon(&path)
}

/// The icon of the app at `path` as a 64x64 PNG.
pub fn scheme_app_icon(path: &str) -> Option<Vec<u8>> {
    // Use sips to extract icon as PNG via the app's icon file
    let icon_path = format!("{}/Contents/Resources", path);
    let plist_output = Command::new("defaults")
        .arg("read")
        .arg(format!("{}/Contents/Info", path))
        .arg("CFBundleIconFile")
        .output()
        .ok()?;

    let icon_name = String::from_utf8_lossy(&plist_output.stdout)
        .trim()
        .to_string();

    if icon_name.is_empty() {
        return None;
    }

    let icon_file = if icon_name.ends_with(".icns") {
        format!("{}/{}", icon_path, icon_name)
    } else {
        format!("{}/{}.icns", icon_path, icon_name)
    };

    if !std::path::Path::new(&icon_file).exists() {
        return None;
    }

    let tmp_png = format!("/tmp/linklane_icon_{}.png", scheme_app_name(path).replace(' ', "_"));

    let sips_result = Command::new("sips")
        .args(["-s", "format", "png", "-z", "64", "64", &icon_file, "--out", &tmp_png])
        .output()
        .ok()?;

    if !sips_result.status.success() {
        return None;
    }

    let png_data = std::fs::read(&tmp_png).ok()?;
    std::fs::remove_file(&tmp_png).ok();
    Some(png_data)
}

/// Opens `url` in the app. `browser_args` are flags for the browser itself:
/// a profile, a private window.
pub fn launch(app_name: &str, url: &str, browser_args: &[String], background: bool) {
    Command::new("open")
        .args(open_args(app_name, url, browser_args, background))
        .spawn()
        .ok();
}

fn open_args(app_name: &str, url: &str, browser_args: &[String], background: bool) -> Vec<String> {
    let mut args: Vec<String> = vec!["-a".to_string(), app_name.to_string()];

    if background {
        args.push("--background".to_string());
    }

    // `--new`: a running app only gets the flags as a new instance, which
    // hands them to the running one (checked for Chrome, Edge and Zen).
    if !browser_args.is_empty() {
        args.push("--new".to_string());
        args.push("--args".to_string());
        args.extend(browser_args.iter().cloned());
    }

    // URL must come last (after the browser's flags)
    args.push(url.to_string());
    args
}

/// Where the browser `app_name` keeps its profiles, under
/// `~/Library/Application Support`.
pub fn profile_source(app_name: &str) -> Option<crate::profiles::Source> {
    use crate::profiles::Family::{Chromium, Firefox};
    let (family, dir) = match app_name {
        "Google Chrome" => (Chromium, "Google/Chrome"),
        "Google Chrome Beta" => (Chromium, "Google/Chrome Beta"),
        "Google Chrome Dev" => (Chromium, "Google/Chrome Dev"),
        "Google Chrome Canary" => (Chromium, "Google/Chrome Canary"),
        "Chromium" => (Chromium, "Chromium"),
        "Microsoft Edge" => (Chromium, "Microsoft Edge"),
        "Microsoft Edge Beta" => (Chromium, "Microsoft Edge Beta"),
        "Microsoft Edge Dev" => (Chromium, "Microsoft Edge Dev"),
        "Microsoft Edge Canary" => (Chromium, "Microsoft Edge Canary"),
        "Brave Browser" => (Chromium, "BraveSoftware/Brave-Browser"),
        "Brave Browser Beta" => (Chromium, "BraveSoftware/Brave-Browser-Beta"),
        "Vivaldi" => (Chromium, "Vivaldi"),
        "Thorium" => (Chromium, "Thorium"),
        "Firefox" | "Firefox Developer Edition" | "Firefox Nightly" => (Firefox, "Firefox"),
        "Zen" | "Zen Browser" => (Firefox, "zen"),
        "LibreWolf" => (Firefox, "librewolf"),
        "Floorp" => (Firefox, "Floorp"),
        "Waterfox" => (Firefox, "Waterfox"),
        _ => return None,
    };
    Some(crate::profiles::Source { family, dir: dirs::data_dir()?.join(dir) })
}

/// Makes `scheme:` links open LinkLane. Returns the app that had them (its
/// path). macOS doesn't ask the user, and the scheme needn't be in LinkLane's
/// Info.plist.
pub fn take_scheme(scheme: &str) -> Result<Option<String>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // LinkLane.app/Contents/MacOS/linklane
    take_scheme_for(exe.ancestors().nth(3).unwrap_or(&exe), BUNDLE_ID, scheme)
}

fn take_scheme_for(app: &Path, ours: &str, scheme: &str) -> Result<Option<String>, String> {
    if bundle_id(app).as_deref() != Some(ours) {
        return Err("LinkLane can only catch app links as an installed app.".into());
    }
    let before = default_app(scheme).filter(|app| bundle_id(app).as_deref() != Some(ours));
    let real = |path: &Path| path.canonicalize().ok();
    if set_handler(scheme, ours, || default_app(scheme).is_some_and(|now| real(&now) == real(app))) {
        return Ok(before.map(|app| app.to_string_lossy().into_owned()));
    }
    let other_copy = handled_by(scheme, ours);
    // Also when the links don't reach LinkLane: macOS keeps the choice, and it
    // could start to count later.
    let id = before.as_deref().and_then(bundle_id).unwrap_or_default();
    set_handler(scheme, &id, || !handled_by(scheme, ours));
    Err(if other_copy {
        "macOS sends these links to another copy of LinkLane. Remove that copy first.".into()
    } else {
        "macOS keeps sending these links to their app.".into()
    })
}

/// Takes back `take_scheme`: `app` opens these links again.
pub fn give_back_scheme(scheme: &str, app: Option<&str>) {
    give_back_scheme_from(BUNDLE_ID, scheme, app.map(Path::new));
}

fn give_back_scheme_from(ours: &str, scheme: &str, app: Option<&Path>) {
    // Otherwise the app, or the user, already took them back: that stays.
    if !handled_by(scheme, ours) {
        return;
    }
    // Without the app that had them, macOS picks one that declares them.
    let before = app.and_then(bundle_id).unwrap_or_default();
    if !set_handler(scheme, &before, || !handled_by(scheme, ours)) {
        log::warn!("couldn't give {scheme}: links back");
    }
}

/// Whether macOS sends `scheme:` links to LinkLane.
pub fn scheme_is_ours(scheme: &str) -> bool {
    handled_by(scheme, BUNDLE_ID)
}

/// The path of the app here that opens `scheme:` links: `before` (from
/// `take_scheme`), or another one that can.
pub fn scheme_app(scheme: &str, before: Option<&str>) -> Option<String> {
    scheme_app_besides(BUNDLE_ID, scheme, before)
}

fn scheme_app_besides(ours: &str, scheme: &str, before: Option<&str>) -> Option<String> {
    if let Some(path) = before.filter(|path| Path::new(path).exists()) {
        return Some(path.to_string());
    }
    let app = apps_for(scheme).into_iter().find(|app| bundle_id(app).as_deref() != Some(ours))?;
    Some(app.to_string_lossy().into_owned())
}

fn handled_by(scheme: &str, id: &str) -> bool {
    default_app(scheme).and_then(|app| bundle_id(&app)).as_deref() == Some(id)
}

fn bundle_id(app: &Path) -> Option<String> {
    let bundle = CFBundle::new(None, Some(&*CFURL::from_directory_path(app)?))?;
    Some(bundle.identifier()?.to_string())
}

// Launch Services, for which there is no crate in the lock file.
#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn LSCopyDefaultApplicationURLForURL(url: &CFURL, roles: u32, error: *mut c_void) -> Option<NonNull<CFURL>>;
    fn LSCopyApplicationURLsForURL(url: &CFURL, roles: u32) -> Option<NonNull<CFArray<CFURL>>>;
    fn LSSetDefaultHandlerForURLScheme(scheme: &CFString, bundle_id: &CFString) -> i32;
}
const ALL_ROLES: u32 = u32::MAX;

/// The app macOS opens `scheme:` links with.
fn default_app(scheme: &str) -> Option<PathBuf> {
    let url = CFURL::from_string(None, &CFString::from_str(&format!("{scheme}://x")), None)?;
    // "Copy" functions hand over a reference, which `from_raw` takes.
    let app = unsafe { CFRetained::from_raw(LSCopyDefaultApplicationURLForURL(&url, ALL_ROLES, std::ptr::null_mut())?) };
    app.to_file_path()
}

/// Every app that can open `scheme:` links.
fn apps_for(scheme: &str) -> Vec<PathBuf> {
    let Some(url) = CFURL::from_string(None, &CFString::from_str(&format!("{scheme}://x")), None) else {
        return Vec::new();
    };
    let Some(apps) = (unsafe { LSCopyApplicationURLsForURL(&url, ALL_ROLES) }) else {
        return Vec::new();
    };
    unsafe { CFRetained::from_raw(apps) }.iter().filter_map(|app| app.to_file_path()).collect()
}

/// Makes the app with bundle id `id` open `scheme:` links. An empty one clears
/// the choice, which leaves an app that declares the scheme, or none. Returns
/// whether `done` says it worked: now and then (about 1 in 150) macOS reports
/// success and changes nothing, so it is tried again.
///
/// Deprecated, but NSWorkspace's replacement can't clear.
fn set_handler(scheme: &str, id: &str, done: impl Fn() -> bool) -> bool {
    let (scheme, id) = (CFString::from_str(scheme), CFString::from_str(id));
    (0..10).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        unsafe { LSSetDefaultHandlerForURLScheme(&scheme, &id) };
        done()
    })
}

pub fn scheme_app_name(path: &str) -> String {
    std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or(path).to_string()
}

/// Opens `url` in the app at `path`.
pub fn open_with(path: &str, url: &str) -> Result<(), String> {
    match Command::new("open").args(["-a", path, url]).status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err("macOS couldn't open the app.".into()),
    }
}

pub fn is_default_browser() -> bool {
    log::debug!("is_default_browser: checking default HTTP handler via swift");

    let output = Command::new("swift")
        .args([
            "-e",
            r#"import AppKit; if let u = NSWorkspace.shared.urlForApplication(toOpen: URL(string: "http://eliostruyf.com")!), let b = Bundle(url: u)?.bundleIdentifier { print(b) } else { print("") }"#,
        ])
        .output();

    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let handler = stdout.trim();
            log::debug!("is_default_browser: current handler = {:?}", handler);
            let result = handler == "com.eliostruyf.linklane";
            log::debug!("is_default_browser: result = {}", result);
            result
        }
        Err(e) => {
            log::debug!("is_default_browser: swift command failed: {}", e);
            false
        }
    }
}

pub fn set_as_default_browser() {
    // Try the CoreServices API (works on older macOS, shows confirmation dialog on Ventura+)
    Command::new("swift")
        .args([
            "-e",
            r#"import CoreServices
LSSetDefaultHandlerForURLScheme("http" as CFString, "com.eliostruyf.linklane" as CFString)
LSSetDefaultHandlerForURLScheme("https" as CFString, "com.eliostruyf.linklane" as CFString)"#,
        ])
        .output()
        .ok();

    // Also open System Settings to the Desktop & Dock pane where "Default web browser" lives
    // This ensures the user can confirm the selection on modern macOS
    Command::new("open")
        .arg("x-apple.systempreferences:com.apple.Desktop-Settings.extension")
        .spawn()
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_flags_go_to_the_browser() {
        let args = ["--profile-directory=Profile 2".to_string()];
        assert_eq!(
            open_args("Google Chrome", "https://example.com", &args, false),
            ["-a", "Google Chrome", "--new", "--args", "--profile-directory=Profile 2", "https://example.com"]
        );
    }

    #[test]
    fn opens_the_url_in_the_app() {
        assert_eq!(
            open_args("Safari", "https://example.com", &[], false),
            ["-a", "Safari", "https://example.com"]
        );
    }

    #[test]
    fn private_and_background_flags_come_before_the_url() {
        assert_eq!(
            open_args("Google Chrome", "https://example.com", &["--incognito".to_string()], true),
            [
                "-a",
                "Google Chrome",
                "--background",
                "--new",
                "--args",
                "--incognito",
                "https://example.com"
            ]
        );
    }

    /// A small app that writes the link it gets to `link.txt`. The scheme's
    /// name is fixed: macOS keeps an empty entry for every one it was ever
    /// told about.
    struct TestApp {
        dir: PathBuf,
        app: PathBuf,
        id: String,
        scheme: &'static str,
    }

    const LSREGISTER: &str =
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

    fn run(program: &str, args: &[&str]) {
        let out = Command::new(program).args(args).output().unwrap();
        assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    impl TestApp {
        /// `declares`: whether it has the scheme in its Info.plist.
        fn new(name: &str, scheme: &'static str, declares: bool) -> TestApp {
            // Next to the test binary: macOS can refuse apps in the temp folder.
            let exe = std::env::current_exe().unwrap();
            let dir = exe.with_file_name(format!("linklane-test-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            let app = dir.join("Test.app");
            let id = format!("com.example.linklane-test.{name}");
            let script = format!(
                "on open location link\ndo shell script \"printf %s \" & quoted form of link & \" > '{}'\"\nend open location",
                dir.join("link.txt").display()
            );
            let (path, plist) = (app.to_str().unwrap(), app.join("Contents/Info.plist"));
            run("osacompile", &["-o", path, "-e", &script]);
            let set = |key: &str, kind: &str, value: &str| {
                run("plutil", &["-replace", key, kind, value, plist.to_str().unwrap()])
            };
            set("CFBundleIdentifier", "-string", &id);
            set("LSUIElement", "-bool", "true");
            if declares {
                let types = format!(r#"[{{"CFBundleURLName":"test","CFBundleURLSchemes":["{scheme}"]}}]"#);
                set("CFBundleURLTypes", "-json", &types);
            }
            run("codesign", &["--force", "--sign", "-", path]);
            run(LSREGISTER, &["-f", path]);
            TestApp { dir, app, id, scheme }
        }
        fn path(&self) -> &str {
            self.app.to_str().unwrap()
        }
        fn take(&self) -> Result<Option<String>, String> {
            take_scheme_for(&self.app, &self.id, self.scheme)
        }
        fn give_back(&self, app: Option<&str>) {
            give_back_scheme_from(&self.id, self.scheme, app.map(Path::new));
        }
        fn has_links(&self) -> bool {
            handled_by(self.scheme, &self.id)
        }
        fn waits_for(&self, link: &str) {
            let mut got = String::new();
            for _ in 0..200 {
                got = std::fs::read_to_string(self.dir.join("link.txt")).unwrap_or_default();
                if got == link {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert_eq!(got, link);
        }
    }

    impl Drop for TestApp {
        fn drop(&mut self) {
            self.give_back(None);
            Command::new(LSREGISTER).arg("-u").arg(&self.app).output().ok();
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    /// The whole way through macOS: a link opened by another program reaches
    /// the app that took it, though that doesn't declare the scheme.
    #[test]
    fn takes_links_no_app_opens() {
        let linklane = TestApp::new("free", "linklane-test-free", false);
        assert!(default_app(linklane.scheme).is_none());
        assert_eq!(linklane.take().unwrap(), None);
        assert!(linklane.has_links());
        assert!(scheme_app_besides(&linklane.id, linklane.scheme, None).is_none());
        let link = "linklane-test-free://callback/cb?code=1";
        run("open", &[link]);
        linklane.waits_for(link);
        linklane.give_back(None);
        assert!(default_app(linklane.scheme).is_none(), "nothing is left");
    }

    #[test]
    fn takes_an_apps_links_and_gives_them_back() {
        let scheme = "linklane-test-owned";
        let app = TestApp::new("owner", scheme, true);
        let linklane = TestApp::new("taker", scheme, false);
        assert_eq!(linklane.take().unwrap().as_deref(), Some(app.path()));
        assert!(linklane.has_links());
        // Also found when it isn't known, or gone.
        for before in [Some(app.path()), None, Some("/no/such.app")] {
            assert_eq!(scheme_app_besides(&linklane.id, scheme, before).as_deref(), Some(app.path()));
        }
        // Opened in the app, while LinkLane has its links.
        let link = "linklane-test-owned://callback/cb?code=1";
        open_with(app.path(), link).unwrap();
        app.waits_for(link);
        linklane.give_back(Some(app.path()));
        assert!(app.has_links());
        // The app took them back itself: that stays.
        linklane.take().unwrap();
        assert!(set_handler(scheme, &app.id, || app.has_links()));
        linklane.give_back(None);
        assert!(app.has_links());
    }

    #[test]
    fn takes_nothing_when_not_run_as_an_app() {
        assert!(take_scheme_for(Path::new("/usr/bin"), BUNDLE_ID, "linklane-test-noapp").is_err());
        assert!(default_app("linklane-test-noapp").is_none());
    }
}
