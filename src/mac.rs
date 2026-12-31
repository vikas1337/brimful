//! Everything that talks to macOS: the window, menu bar icon, notifications, Finder. Offers the same as `win.rs`.

use block2::{DynBlock, RcBlock};
use dispatch2::DispatchQueue;
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel, AnyThread, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_user_notifications::*;
use objc2_web_kit::*;
use std::{
    cell::RefCell,
    ffi::{CStr, CString},
    fs::{File, OpenOptions},
    io,
    net::{Ipv4Addr, UdpSocket},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::FileExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::NonNull,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use crate::app::App;

/// The Mac's address when it shares its internet over Wi-Fi.
pub const HOTSPOT_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 2, 1);
/// Also in mac/Info.plist.
const ID: &str = "xyz.vikashegde.brimful";

static APP: OnceLock<Arc<App>> = OnceLock::new();
static QUIET: OnceLock<bool> = OnceLock::new();

thread_local! {
    /// The window, while it is open. Only the main thread may touch it.
    static WINDOW: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

/// Runs something on the main thread, soon.
fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || work(MainThreadMarker::new().expect("the main queue runs on the main thread")));
}

/// What a small system program prints, without the line end.
fn ask(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn c_path(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

fn ok(result: i32) -> io::Result<()> {
    if result == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

// ---- Files ----

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(Into::into)
}

/// Where Brimful remembers things.
pub fn data_dir() -> PathBuf {
    home().unwrap_or_default().join("Library/Application Support/Brimful")
}

/// Finder hides everything that starts with a dot.
pub fn hide(_: &Path) {}

pub fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<usize> {
    file.read_at(into, at)
}

pub fn write_at(file: &File, data: &[u8], at: u64) -> io::Result<usize> {
    file.write_at(data, at)
}

pub fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
}

/// Gives an open file another name on the same drive. Fails if that name is taken.
pub fn rename(file: &File, to: &Path) -> io::Result<()> {
    let mut now = [0; libc::PATH_MAX as usize];
    ok(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, now.as_mut_ptr()) })?;
    let now = unsafe { CStr::from_ptr(now.as_ptr()) };
    let name = c_path(to)?;
    match ok(unsafe { libc::renamex_np(now.as_ptr(), name.as_ptr(), libc::RENAME_EXCL) }) {
        // USB sticks and network drives may not know the careful way. Look first, then rename.
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => match std::fs::symlink_metadata(to) {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(_) => ok(unsafe { libc::rename(now.as_ptr(), name.as_ptr()) }),
        },
        result => result,
    }
}

/// A Mac's own file system does this by itself.
pub fn sparse(_: &File, _: bool) {}
pub fn unsparse(_: PathBuf) {}

/// Marks a file as coming from another computer, so macOS checks programs before it runs them.
pub fn from_elsewhere(path: &Path) {
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mark = format!("0081;{when:x};Brimful;");
    if let Ok(path) = c_path(path) {
        unsafe { libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), mark.as_ptr().cast(), mark.len(), 0, 0) };
    }
}

pub fn free_space(path: &Path) -> Option<u64> {
    let mut about = std::mem::MaybeUninit::<libc::statfs>::uninit();
    ok(unsafe { libc::statfs(c_path(path).ok()?.as_ptr(), about.as_mut_ptr()) }).ok()?;
    let about = unsafe { about.assume_init() };
    Some(about.f_bavail * about.f_bsize as u64)
}

/// Opens a file with its usual program, or a folder in Finder.
pub fn open(path: &Path) -> bool {
    Command::new("/usr/bin/open").arg(path).status().is_ok_and(|s| s.success())
}

/// Shows a file in Finder.
pub fn reveal(path: &Path) {
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).status();
}

/// Lets the person pick a folder. None if they changed their mind.
pub fn pick_folder(now: &Path) -> Option<PathBuf> {
    let (tell, answer) = std::sync::mpsc::channel();
    let now = now.display().to_string();
    on_main(move |mtm| {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setCanCreateDirectories(true);
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(&now))));
        let picked = panel.runModal() == NSModalResponseOK;
        let _ = tell.send(panel.URL().filter(|_| picked).and_then(|u| path_of(&u)));
    });
    answer.recv().ok()?
}

fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().filter(|_| url.isFileURL()).map(|p| p.to_string().into())
}

/// macOS lists "Send with Brimful" under Services by itself.
pub fn send_to(_: Option<bool>) -> bool {
    true
}

/// Reads or changes whether Brimful opens at login.
pub fn startup(set: Option<bool>) -> bool {
    let Some(file) = home().map(|h| h.join(format!("Library/LaunchAgents/{ID}.plist"))) else { return false };
    let app = NSBundle::mainBundle().bundlePath().to_string();
    match set {
        // Until someone moves it out of Downloads, macOS runs the app from a place that won't exist next time.
        Some(true) if app.ends_with(".app") && !app.contains("/AppTranslocation/") => {
            let app = app.replace('&', "&amp;").replace('<', "&lt;");
            let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
            let _ = std::fs::write(&file, format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{ID}</string>
  <key>ProgramArguments</key><array>
    <string>/usr/bin/open</string><string>-g</string><string>{app}</string><string>--args</string><string>--quiet</string>
  </array>
  <key>RunAtLoad</key><true/>
</dict></plist>
"#
            ));
        }
        Some(false) => _ = std::fs::remove_file(&file),
        _ => {}
    }
    file.exists()
}

// ---- This Mac ----

/// The name other devices find this Mac by, in front of ".local".
pub fn host_name() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| ask("/usr/sbin/scutil", &["--get", "LocalHostName"]).unwrap_or_else(|| "Mac".into())).clone()
}

/// The name to show on phones.
pub fn nice_name() -> String {
    ask("/usr/sbin/scutil", &["--get", "ComputerName"]).unwrap_or_else(|| "My Mac".into())
}

pub fn is_laptop() -> bool {
    ask("/usr/bin/pmset", &["-g", "batt"]).is_some_and(|t| t.contains("InternalBattery"))
}

/// Puts off sleep for a while. Called again and again while bytes move.
pub fn stay_awake() {
    static AWAKE: Mutex<Option<(Instant, Child)>> = Mutex::new(None);
    let mut awake = AWAKE.lock().unwrap_or_else(|e| e.into_inner());
    if awake.as_ref().is_none_or(|a| a.0.elapsed() > Duration::from_secs(30)) {
        let next = Command::new("/usr/bin/caffeinate").args(["-i", "-t", "60"]).spawn();
        if let Some((_, mut last)) = awake.take() {
            let _ = last.kill();
            let _ = last.wait();
        }
        *awake = next.ok().map(|child| (Instant::now(), child));
    }
}

// ---- Network ----

/// "Wi-Fi" instead of "en0".
fn plain_name(port: &str) -> String {
    static LIST: OnceLock<String> = OnceLock::new();
    let list = LIST.get_or_init(|| ask("/usr/sbin/networksetup", &["-listallhardwareports"]).unwrap_or_default());
    let mut name = "";
    for line in list.lines() {
        if let Some(n) = line.strip_prefix("Hardware Port: ") {
            name = n;
        } else if line.strip_prefix("Device: ") == Some(port) {
            return name.into();
        }
    }
    port.into()
}

/// Networks this Mac is on, best guess first.
pub fn addresses() -> Vec<(String, Ipv4Addr)> {
    // Which address would be used to leave this network? Connecting UDP only looks that up and sends nothing.
    let main = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr())).map(|a| a.ip()).ok();
    let mut found = vec![];
    unsafe {
        let mut first = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return vec![];
        }
        let mut next = first;
        while let Some(a) = next.as_ref() {
            next = a.ifa_next;
            let up = a.ifa_flags as i32 & (libc::IFF_UP | libc::IFF_RUNNING) == libc::IFF_UP | libc::IFF_RUNNING;
            if !up || a.ifa_addr.is_null() || (*a.ifa_addr).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let ip = Ipv4Addr::from(u32::from_be((*a.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr));
            let port = CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned();
            // "en" is Wi-Fi and cables, "bridge" the Mac's own Wi-Fi. The rest is VPNs and talk between Apple devices.
            let real = port.starts_with("en") || ip == HOTSPOT_IP;
            if real && !ip.is_link_local() && !ip.is_loopback() {
                found.push((main != Some(ip.into()), port, ip));
            }
        }
        libc::freeifaddrs(first);
    }
    found.sort();
    found.into_iter().map(|f| (plain_name(&f.1), f.2)).collect()
}

/// If the Mac's firewall is on, macOS asks by itself, once, when Brimful starts listening.
pub fn phones_allowed() -> bool {
    true
}

pub fn allow_phones() -> bool {
    true
}

/// macOS lets no program switch on its internet sharing, so the page doesn't offer it.
pub struct NoLink;

impl NoLink {
    pub fn message(&self) -> &'static str {
        "macOS doesn’t let programs do that."
    }
}

pub fn link_on() -> Result<(String, String), NoLink> {
    Err(NoLink)
}

pub fn link_off() -> Result<(), NoLink> {
    Err(NoLink)
}

pub fn link_is_on() -> bool {
    false
}

// ---- Window, menu bar icon, notifications ----

/// Is Brimful running already? macOS itself hands files to the running one.
pub fn hand_over(_: &[PathBuf], _: bool) -> bool {
    // Programs on a Mac may only open 256 files and connections at first.
    unsafe {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur = limit.rlim_max.min(10_240);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
    let me = std::process::id() as i32;
    let others = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(ID));
    let other = others.iter().find(|a| a.processIdentifier() != me && in_bundle());
    other.is_some_and(|a| {
        // Asking to open it again also brings back a closed window.
        a.bundleURL().and_then(|u| path_of(&u)).is_some_and(|p| open(&p))
    })
}

/// Notifications only work for a real app, and end a bare program.
fn in_bundle() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Brings the Brimful window to the front, or opens it.
pub fn show() {
    on_main(|mtm| {
        let Some(app) = APP.get() else { return };
        let ns = NSApplication::sharedApplication(mtm);
        // In the Dock while there is a window, only in the menu bar otherwise.
        ns.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let window = WINDOW.with_borrow_mut(|w| w.get_or_insert_with(|| window(app, mtm)).clone());
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)] // Its successor needs macOS 14.
        ns.activateIgnoringOtherApps(true);
    });
}

/// The page's wall, so that the title bar blends in. Same colours as `--wall` in app.css.
fn wall() -> Retained<NSColor> {
    let pick = RcBlock::new(|look: NonNull<NSAppearance>| {
        let names = unsafe { NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
        let dark = unsafe { look.as_ref() }.bestMatchFromAppearancesWithNames(&names).is_some_and(|n| &*n == unsafe { NSAppearanceNameDarkAqua });
        let (r, g, b) = if dark { (0x1d, 0x12, 0x0d) } else { (0xf6, 0xe8, 0xcd) };
        let part = |n: i32| n as f64 / 255.;
        NonNull::new(Retained::autorelease_return(NSColor::colorWithSRGBRed_green_blue_alpha(part(r), part(g), part(b), 1.))).expect("a colour")
    });
    unsafe { NSColor::colorWithName_dynamicProvider(None, &pick) }
}

fn window(app: &App, mtm: MainThreadMarker) -> Retained<NSWindow> {
    let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1180., 820.));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false)
    };
    // We keep count of it ourselves.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("Brimful"));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setBackgroundColor(Some(&wall()));
    window.setContentMinSize(NSSize::new(360., 480.));
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
    window.center();
    window.setFrameAutosaveName(&NSString::from_str("Brimful"));

    let web = unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::None);
        let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
        web.setUnderPageBackgroundColor(Some(&wall()));
        web
    };
    DELEGATE.with_borrow(|d| {
        let Some(d) = d else { return };
        window.setDelegate(Some(ProtocolObject::from_ref(&**d)));
        unsafe {
            web.setUIDelegate(Some(ProtocolObject::from_ref(&**d)));
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&**d)));
        }
    });
    let url = format!("http://127.0.0.1:{}/#k={}", app.port, app.lock().host_key);
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) {
        unsafe { web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
    }
    window.setContentView(Some(&web));
    window
}

pub fn alert(text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let ns = NSApplication::sharedApplication(mtm);
    ns.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(text));
    alert.runModal();
}

/// Tells the person about an arrival, unless they are looking at Brimful, which shows it anyway.
pub fn toast(title: &str, text: &str, file: Option<PathBuf>) {
    let (title, text) = (title.to_owned(), text.to_owned());
    // Unit tests have no main loop, and nobody to tell.
    if APP.get().is_none() || !in_bundle() {
        return;
    }
    on_main(move |mtm| {
        let ns = NSApplication::sharedApplication(mtm);
        if ns.isActive() && ns.keyWindow().is_some() {
            return;
        }
        let news = UNMutableNotificationContent::new();
        news.setTitle(&NSString::from_str(&title));
        news.setBody(&NSString::from_str(&text));
        // The name of a notification comes back when it is clicked, so it can carry the path.
        let name = file.map_or_else(|| crate::app::random(8), |f| f.display().to_string());
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&name), &news, None);
        UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, None);
    });
}

thread_local! {
    static DELEGATE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) };
    static ICON: RefCell<Option<Retained<NSStatusItem>>> = const { RefCell::new(None) };
}

/// Shows the menu bar icon and stays until someone quits.
pub fn run(app: Arc<App>, quiet: bool) {
    let _ = (APP.set(app), QUIET.set(quiet));
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    // Without this, macOS slows down programs whose window is hidden, in the middle of a transfer.
    let busy = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Phones may send files at any time"),
    );
    let ns = NSApplication::sharedApplication(mtm);
    ns.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    ns.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    DELEGATE.set(Some(delegate));
    ns.run();
    drop(busy);
}

pub fn quit() {
    on_main(|mtm| NSApplication::sharedApplication(mtm).terminate(None));
}

fn take(files: Vec<PathBuf>) {
    let Some(app) = APP.get().cloned() else { return };
    // Listing a big folder takes a moment.
    std::thread::spawn(move || {
        if !files.is_empty() {
            app.hold(files);
        }
        show();
    });
}

/// An entry of a menu. Without a target, it goes to whatever has the focus.
fn entry(title: &str, action: Sel, key: &str, target: Option<&AnyObject>, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let text = NSString::from_str(title);
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &text, Some(action), &NSString::from_str(key)) };
    unsafe { item.setTarget(target) };
    item
}

/// The menus at the top of the screen. Copy and paste only work because they are in there.
fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let bar = NSMenu::new(mtm);
    let menus: [(&str, &[(&str, Sel, &str)]); 3] = [
        ("Brimful", &[
            ("About Brimful", sel!(orderFrontStandardAboutPanel:), ""),
            ("Hide Brimful", sel!(hide:), "h"),
            ("Quit Brimful", sel!(terminate:), "q"),
        ]),
        ("Edit", &[
            ("Undo", sel!(undo:), "z"),
            ("Redo", sel!(redo:), "Z"),
            ("Cut", sel!(cut:), "x"),
            ("Copy", sel!(copy:), "c"),
            ("Paste", sel!(paste:), "v"),
            ("Select All", sel!(selectAll:), "a"),
        ]),
        ("Window", &[("Minimize", sel!(performMiniaturize:), "m"), ("Close", sel!(performClose:), "w")]),
    ];
    for (title, entries) in menus {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        for (title, action, key) in entries {
            menu.addItem(&entry(title, *action, key, None, mtm));
        }
        let top = NSMenuItem::new(mtm);
        top.setSubmenu(Some(&menu));
        bar.addItem(&top);
    }
    bar
}

fn add_icon(delegate: &Delegate, mtm: MainThreadMarker) {
    let icon = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = icon.button(mtm) {
        let picture = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(include_bytes!("../mac/menubar.png")));
        if let Some(picture) = picture {
            picture.setSize(NSSize::new(18., 18.));
            // Black on light, white on dark, whatever the menu bar needs.
            picture.setTemplate(true);
            picture.setAccessibilityDescription(Some(&NSString::from_str("Brimful")));
            button.setImage(Some(&picture));
        }
    }
    let menu = NSMenu::new(mtm);
    let me: Option<&AnyObject> = Some(delegate);
    menu.addItem(&entry("Open Brimful", sel!(openWindow:), "", me, mtm));
    menu.addItem(&entry("Show received files", sel!(openFolder:), "", me, mtm));
    menu.addItem(&entry("Open at login", sel!(toggleLogin:), "", me, mtm));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&entry("Quit", sel!(terminate:), "", None, mtm));
    menu.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    icon.setMenu(Some(&menu));
    ICON.set(Some(icon));
}

fn welcome_news() {
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let news: Retained<News> = unsafe { msg_send![News::alloc(), init] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*news)));
    // The center doesn't keep its delegate, and this one is needed until the end.
    std::mem::forget(news);
    let done = RcBlock::new(|_: Bool, _: *mut NSError| {});
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &done);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "BrimfulNews"]
    struct News;

    unsafe impl NSObjectProtocol for News {}

    unsafe impl UNUserNotificationCenterDelegate for News {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let file = PathBuf::from(response.notification().request().identifier().to_string());
            if file.is_absolute() && file.exists() { reveal(&file) } else { show() }
            done.call(());
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrimfulDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn started(&self, _: &NSNotification) {
            let ns = NSApplication::sharedApplication(self.mtm());
            ns.setMainMenu(Some(&main_menu(self.mtm())));
            unsafe { ns.setServicesProvider(Some(self)) };
            add_icon(self, self.mtm());
            if in_bundle() {
                welcome_news();
            }
            if QUIET.get() != Some(&true) {
                show();
            }
        }

        /// Someone clicked the app again.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn again(&self, _: &NSApplication, _: bool) -> bool {
            show();
            false
        }

        /// Files dropped on the icon in the Dock, or opened with Brimful.
        #[unsafe(method(application:openURLs:))]
        fn open_files(&self, _: &NSApplication, urls: &NSArray<NSURL>) {
            take(urls.iter().filter_map(|u| path_of(&u)).collect());
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _: &NSNotification) {
            // Letting go of the page also tells the server that nobody is watching the code any more.
            if let Some(window) = WINDOW.take() {
                window.setContentView(None);
                let _ = Retained::autorelease_ptr(window);
            }
            NSApplication::sharedApplication(self.mtm()).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        /// The settings page can change this too.
        #[unsafe(method(menuNeedsUpdate:))]
        fn about_to_show(&self, menu: &NSMenu) {
            if let Some(item) = menu.itemAtIndex(2) {
                item.setState(if startup(None) { NSControlStateValueOn } else { NSControlStateValueOff });
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn page_died(&self, web: &WKWebView) {
            unsafe { web.reload() };
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        /// The page wants files.
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn choose(&self, _: &WKWebView, how: &WKOpenPanelParameters, _: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            unsafe {
                panel.setAllowsMultipleSelection(how.allowsMultipleSelection());
                panel.setCanChooseDirectories(how.allowsDirectories());
            }
            let picked = panel.runModal() == NSModalResponseOK;
            let urls = panel.URLs();
            done.call((if picked { Retained::as_ptr(&urls).cast_mut() } else { std::ptr::null_mut() },));
        }

        /// Links that open a new window go to the usual browser.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn link(&self, _: &WKWebView, _: &WKWebViewConfiguration, action: &WKNavigationAction, _: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            if let Some(url) = unsafe { action.request() }.URL().filter(|u| !u.isFileURL()) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
            None
        }
    }

    impl Delegate {
        #[unsafe(method(openWindow:))]
        fn open_window(&self, _: Option<&AnyObject>) {
            show();
        }

        #[unsafe(method(openFolder:))]
        fn open_folder(&self, _: Option<&AnyObject>) {
            if let Some(app) = APP.get() {
                app.open_folder();
            }
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _: Option<&AnyObject>) {
            startup(Some(!startup(None)));
        }

        /// "Send with Brimful" in Finder. Announced in mac/Info.plist.
        #[unsafe(method(sendWithBrimful:userData:error:))]
        fn from_finder(&self, board: &NSPasteboard, _: Option<&NSString>, _: *mut *mut NSString) {
            let kind = unsafe { NSPasteboardTypeFileURL };
            let url = |i: Retained<NSPasteboardItem>| NSURL::URLWithString(&*i.stringForType(kind)?);
            take(board.pasteboardItems().iter().flatten().filter_map(|i| path_of(&*url(i)?)).collect());
        }
    }
);

#[cfg(test)]
mod tests {
    #[test]
    fn finds_its_way_around() {
        assert!(super::free_space(std::path::Path::new("/tmp")).unwrap() > 0);
        assert!(!super::host_name().contains(['.', ' ']));
        assert!(super::addresses().iter().all(|(name, ip)| !name.is_empty() && !ip.is_loopback()));
    }
}
