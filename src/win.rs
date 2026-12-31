//! Everything that talks to Windows: tray icon, notifications, firewall, hotspot, Explorer.

use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io,
    mem::offset_of,
    net::Ipv4Addr,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{FileExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicIsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::sleep,
    time::Duration,
};
use windows::{
    core::{w, Error, Interface, Result, HSTRING, PCWSTR},
    Networking::{
        Connectivity::NetworkInformation,
        NetworkOperators::{NetworkOperatorTetheringManager, TetheringOperationStatus, TetheringOperationalState},
    },
    Win32::{
        Foundation::{E_FAIL, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
        Storage::FileSystem::{
            FileRenameInfo, GetDiskFreeSpaceExW, SetFileAttributesW, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_HIDDEN,
            FILE_RENAME_INFO, FILE_WRITE_ATTRIBUTES,
        },
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            DataExchange::COPYDATASTRUCT,
            Ioctl::{FILE_SET_SPARSE_BUFFER, FSCTL_SET_SPARSE},
            IO::DeviceIoControl,
            LibraryLoader::GetModuleHandleW,
            Power::{GetSystemPowerStatus, SetThreadExecutionState, ES_SYSTEM_REQUIRED, SYSTEM_POWER_STATUS},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

use crate::app::App;

/// Address Windows gives itself on its own hotspot.
pub const HOTSPOT_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 137, 1);
/// Class of our hidden window. It owns the tray icon, and a second start finds the first by it.
const CLASS: PCWSTR = w!("BrimfulTray");
const ICON_EVENT: u32 = WM_APP + 1;

static APP: OnceLock<Arc<App>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The file a click on the latest notification should show.
static NEWS: Mutex<Option<PathBuf>> = Mutex::new(None);

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn system32(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(program)
}

// ---- Files ----

pub fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(Into::into)
}

/// Where Brimful remembers things.
pub fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Brimful")
}

pub fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<usize> {
    file.seek_read(into, at)
}

pub fn write_at(file: &File, data: &[u8], at: u64) -> io::Result<usize> {
    file.seek_write(data, at)
}

/// Marks a file as coming from another computer, so Windows checks programs before it runs them.
pub fn from_elsewhere(path: &Path) {
    let mut zone = path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let _ = std::fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

pub fn hide(path: &Path) {
    let _ = unsafe { SetFileAttributesW(&HSTRING::from(path), FILE_ATTRIBUTE_HIDDEN) };
}

/// Opens a new file so that it can be written, read, and in the end renamed, all without opening it again.
pub fn create(path: &Path) -> io::Result<File> {
    let everything = GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0;
    OpenOptions::new().write(true).create(true).truncate(false).access_mode(everything).open(path)
}

/// Gives an open file another name on the same drive. Fails if that name is taken.
pub fn rename(file: &File, to: &Path) -> io::Result<()> {
    let name: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
    let size = offset_of!(FILE_RENAME_INFO, FileName) + size_of_val(&name[..]);
    // Zeros mean "don't replace". Made of u64, because the structure has to start at a multiple of 8.
    let mut buffer = vec![0u64; size.max(size_of::<FILE_RENAME_INFO>()).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = (name.len() as u32 - 1) * 2;
        (&raw mut (*info).FileName).cast::<u16>().copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileRenameInfo, info.cast(), size as u32)?;
    }
    Ok(())
}

/// Lets a file be written in several places at once. Normally Windows fills every gap with zeros
/// first, so most bytes are written twice. Drives that can't do this just stay slower.
pub fn sparse(file: &File, on: bool) {
    let set = FILE_SET_SPARSE_BUFFER { SetSparse: on.into() };
    let (from, size) = (&set as *const _ as *const _, size_of_val(&set) as u32);
    let _ = unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), FSCTL_SET_SPARSE, Some(from), size, None, 0, None, None) };
}

/// Makes a complete file an ordinary one again. Slow, because Windows first writes all of it to
/// the disk, so it happens on the side, with a handle that doesn't keep anyone from the file.
pub fn unsparse(path: PathBuf) {
    std::thread::spawn(move || {
        if let Ok(file) = OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES.0).open(path) {
            sparse(&file, false);
        }
    });
}

pub fn free_space(path: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(path), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

fn launch(verb: PCWSTR, file: &HSTRING, args: &str, how: SHOW_WINDOW_CMD) -> bool {
    // Anything above 32 means it started.
    unsafe { ShellExecuteW(None, verb, file, &HSTRING::from(args), None, how) }.0 as isize > 32
}

/// Opens a file with its usual program, or a folder in Explorer.
pub fn open(path: &Path) -> bool {
    launch(w!("open"), &HSTRING::from(path), "", SW_SHOWNORMAL)
}

/// Shows a file in Explorer.
pub fn reveal(path: &Path) {
    let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Lets the person pick a folder. None if they changed their mind.
pub fn pick_folder(now: &Path) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        if let Ok(start) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(now), None) {
            let _ = dialog.SetFolder(&start);
        }
        dialog.Show(page()).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let picked = OsString::from_wide(path.as_wide()).into();
        CoTaskMemFree(Some(path.0.cast()));
        Some(picked)
    }
}

/// Files dropped on "Send to > Brimful" in Explorer. Reads or changes whether that entry exists.
pub fn send_to(set: Option<bool>) -> bool {
    let Some(roaming) = std::env::var_os("APPDATA") else { return false };
    let link = PathBuf::from(roaming).join(r"Microsoft\Windows\SendTo\Brimful.lnk");
    let made = match set {
        Some(true) => unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER).and_then(|s| {
                s.SetPath(&HSTRING::from(exe().as_path()))?;
                s.cast::<IPersistFile>()?.Save(&HSTRING::from(link.as_path()), true)
            })
        }
        .is_ok(),
        Some(false) => std::fs::remove_file(&link).is_ok(),
        None => true,
    };
    made && link.exists()
}

/// Reads or changes whether Brimful starts with Windows.
pub fn startup(set: Option<bool>) -> bool {
    let Ok(key) = CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run") else { return false };
    let _ = match set {
        Some(true) => key.set_string("Brimful", format!("\"{}\" --quiet", exe().display())),
        Some(false) => key.remove_value("Brimful"),
        None => Ok(()),
    };
    key.get_string("Brimful").is_ok()
}

// ---- This PC ----

pub fn host_name() -> String {
    LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters")
        .and_then(|k| k.get_string("Hostname"))
        .unwrap_or_else(|_| "This PC".into())
}

/// The name to show on phones. Windows invents ones like DESKTOP-4F7K2QX. Nobody knows their PC by that.
pub fn nice_name() -> String {
    Some(host_name()).filter(|n| !n.starts_with("DESKTOP-") && !n.starts_with("LAPTOP-")).unwrap_or_else(|| "My PC".into())
}

pub fn is_laptop() -> bool {
    let mut power = SYSTEM_POWER_STATUS::default();
    // 128 means "no battery".
    unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.BatteryFlag & 128 == 0
}

/// Puts off sleep for a while. Called again and again while bytes move.
pub fn stay_awake() {
    unsafe { SetThreadExecutionState(ES_SYSTEM_REQUIRED) };
}

// ---- Network ----

/// Networks this PC is on, best guess first: a router beats none, real hardware beats virtual.
pub fn addresses() -> Vec<(String, Ipv4Addr)> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 32 * 1024;
    let mut buffer = vec![0u64; 4 * 1024];
    let mut found = vec![];
    unsafe {
        loop {
            let first = buffer.as_mut_ptr().cast();
            match GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(first), &mut size) {
                0 => break,
                // More adapters than fit. `size` now says how much is needed.
                111 => buffer.resize(size as usize / 8 + 1, 0),
                _ => return vec![],
            }
        }
        let mut next = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while let Some(a) = next.as_ref() {
            next = a.Next;
            if a.OperStatus != IfOperStatusUp || !matches!(a.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211) {
                continue;
            }
            let about = a.Description.to_string().unwrap_or_default().to_lowercase();
            let made_up = ["virtual", "hyper-v", "vmware", "tap-", "vpn"].iter().any(|v| about.contains(v));
            let routed = !a.FirstGatewayAddress.is_null();
            let mut unicast = a.FirstUnicastAddress as *const windows::Win32::NetworkManagement::IpHelper::IP_ADAPTER_UNICAST_ADDRESS_LH;
            while let Some(u) = unicast.as_ref() {
                unicast = u.Next;
                let Some(s) = (u.Address.lpSockaddr as *const SOCKADDR_IN).as_ref() else { continue };
                let ip = Ipv4Addr::from(u32::from_be(s.sin_addr.S_un.S_addr));
                if !ip.is_link_local() && (routed || !made_up || ip == HOTSPOT_IP) {
                    found.push((!routed, made_up, a.Ipv4Metric, a.FriendlyName.to_string().unwrap_or_default(), ip));
                }
            }
        }
    }
    found.sort();
    found.into_iter().map(|f| (f.3, f.4)).collect()
}

/// Does the Windows firewall let other devices reach this very program?
pub fn phones_allowed() -> bool {
    const RULES: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
    let ours = exe().display().to_string();
    let Ok(key) = LOCAL_MACHINE.open(RULES) else { return false };
    let Ok(mut rules) = key.values() else { return false };
    rules.any(|(_, v)| String::try_from(v).is_ok_and(|rule| lets_in(&rule, &ours)))
}

/// Does this firewall rule let others reach `program`? Rules may write its folder as %ProgramFiles%.
fn lets_in(rule: &str, program: &str) -> bool {
    let Some(app) = rule.split('|').find_map(|part| part.strip_prefix("App=")) else { return false };
    let variable = |(n, part): (usize, &str)| if n % 2 == 1 { std::env::var(part).unwrap_or_default() } else { part.into() };
    let written_out: String = app.split('%').enumerate().map(variable).collect();
    rule.contains("|Action=Allow|Active=TRUE|Dir=In|") && [app, &written_out].iter().any(|a| a.to_lowercase() == program.to_lowercase())
}

/// Asks Windows to let devices on the same network reach this program. Shows its permission prompt.
pub fn allow_phones() -> bool {
    let rule = format!(
        "advfirewall firewall add rule name=Brimful dir=in action=allow program=\"{}\" protocol=TCP profile=any remoteip=localsubnet",
        exe().display()
    );
    phones_allowed()
        || launch(w!("runas"), &HSTRING::from(system32("netsh.exe").as_path()), &rule, SW_HIDE)
            && (0..50).any(|_| {
                sleep(Duration::from_millis(100));
                phones_allowed()
            })
}

fn hotspot() -> Result<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile()
        .or_else(|_| NetworkInformation::GetConnectionProfiles()?.GetAt(0))?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile)
}

/// Turns on this PC's own Wi-Fi, for places without a usable one. Returns its name and password.
pub fn link_on() -> Result<(String, String)> {
    let hotspot = hotspot()?;
    if hotspot.TetheringOperationalState()? != TetheringOperationalState::On {
        let result = hotspot.StartTetheringAsync()?.join()?;
        if result.Status()? != TetheringOperationStatus::Success {
            return Err(Error::new(E_FAIL, result.AdditionalErrorMessage()?.to_string_lossy()));
        }
    }
    let wifi = hotspot.GetCurrentAccessPointConfiguration()?;
    Ok((wifi.Ssid()?.to_string_lossy(), wifi.Passphrase()?.to_string_lossy()))
}

pub fn link_off() -> Result<()> {
    hotspot()?.StopTetheringAsync()?.join().map(|_| ())
}

/// Windows switches an unused hotspot off by itself.
pub fn link_is_on() -> bool {
    hotspot().and_then(|h| h.TetheringOperationalState()).is_ok_and(|s| s == TetheringOperationalState::On)
}

// ---- Window, tray icon, notifications ----

/// If Brimful is already running, hands it these files and brings it to the front.
pub fn hand_over(files: &[PathBuf], quiet: bool) -> bool {
    let mut text: Vec<u16> = vec![];
    for f in files {
        text.extend(f.as_os_str().encode_wide().chain([b'\n' as u16]));
    }
    let data = COPYDATASTRUCT { dwData: 0, cbData: text.len() as u32 * 2, lpData: text.as_mut_ptr().cast() };
    unsafe {
        let Ok(window) = FindWindowW(CLASS, None) else { return false };
        if quiet && files.is_empty() {
            return true;
        }
        // We were started by the user, so we may put a window in front. Pass that right on.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        SendMessageW(window, WM_COPYDATA, None, Some(LPARAM(&data as *const _ as isize)));
    }
    true
}

/// The browser window that shows our page, if it is open.
fn page() -> Option<HWND> {
    unsafe { FindWindowW(w!("Chrome_WidgetWin_1"), w!("Brimful")) }.ok()
}

/// Brings the Brimful window to the front, or opens it.
pub fn show() {
    let Some(app) = APP.get() else { return };
    unsafe {
        if let Some(window) = page() {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            if SetForegroundWindow(window).as_bool() {
                return;
            }
        }
    }
    let url = format!("http://127.0.0.1:{}/#k={}", app.port, app.lock().host_key);
    // Edge ships with Windows and can show a page as a plain window, without tabs or address bar.
    if !launch(w!("open"), &"msedge".into(), &format!("--app={url}"), SW_SHOWNORMAL) {
        launch(w!("open"), &url.into(), "", SW_SHOWNORMAL);
    }
}

/// Is the person looking at Brimful right now?
fn watching() -> bool {
    let mut title = [0u16; 16];
    let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut title) };
    String::from_utf16_lossy(&title[..n as usize]).starts_with("Brimful")
}

pub fn alert(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Brimful"), MB_ICONWARNING) };
}

/// Shows the tray icon and stays until someone quits.
pub fn run(app: Arc<App>, quiet: bool) {
    let _ = APP.set(app);
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let window = CreateWindowExW(Default::default(), CLASS, None, Default::default(), 0, 0, 0, 0, None, None, Some(module.into()), None);
        let Ok(window) = window else { return };
        WINDOW.store(window.0 as isize, Ordering::Relaxed);
        add_icon();
        if !quiet {
            show();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

pub fn quit() {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as _);
    let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

fn icon(big: bool) -> HICON {
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let size = GetSystemMetrics(if big { SM_CXICON } else { SM_CXSMICON });
        // 1 is the id build.rs gives the program's icon.
        let id = PCWSTR(1 as _);
        LoadImageW(Some(module.into()), id, IMAGE_ICON, size, size, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default()
    }
}

fn tray(what: NOTIFY_ICON_MESSAGE, fill: impl FnOnce(&mut NOTIFYICONDATAW)) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(WINDOW.load(Ordering::Relaxed) as _),
        uID: 1,
        ..Default::default()
    };
    if !data.hWnd.is_invalid() {
        fill(&mut data);
        let _ = unsafe { Shell_NotifyIconW(what, &data) };
    }
}

fn add_icon() {
    tray(NIM_ADD, |d| {
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = ICON_EVENT;
        d.hIcon = icon(false);
        put(&mut d.szTip, "Brimful");
    });
    tray(NIM_SETVERSION, |d| d.Anonymous.uVersion = NOTIFYICON_VERSION_4);
}

/// Tells the person about an arrival, unless they are looking at Brimful, which shows it anyway.
pub fn toast(title: &str, text: &str, file: Option<PathBuf>) {
    if watching() {
        return;
    }
    *NEWS.lock().unwrap_or_else(|e| e.into_inner()) = file;
    tray(NIM_MODIFY, |d| {
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        d.hBalloonIcon = icon(true);
        put(&mut d.szInfoTitle, title);
        put(&mut d.szInfo, text);
    });
}

/// Copies text into one of Windows' fixed-size fields, cutting it to fit.
fn put<const N: usize>(field: &mut [u16; N], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if at + units.len() >= N {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
}

unsafe extern "system" fn on_message(window: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    static TASKBAR_RESTARTED: OnceLock<u32> = OnceLock::new();
    match msg {
        ICON_EVENT => match lp.0 as u32 & 0xFFFF {
            // 1025 is NIN_KEYSELECT: Enter or Space on the icon.
            NIN_SELECT | 1025 => show(),
            WM_CONTEXTMENU => menu(window),
            NIN_BALLOONUSERCLICK => match NEWS.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(file) => reveal(&file),
                None => show(),
            },
            _ => {}
        },
        WM_COPYDATA => {
            let data = &*(lp.0 as *const COPYDATASTRUCT);
            let text: &[u16] = match data.cbData {
                0 => &[],
                n => std::slice::from_raw_parts(data.lpData.cast(), n as usize / 2),
            };
            let files = text.split(|c| *c == b'\n' as u16).filter(|p| !p.is_empty()).map(|p| OsString::from_wide(p).into());
            take(files.collect());
            return LRESULT(1);
        }
        WM_CLOSE => {
            let _ = DestroyWindow(window);
        }
        WM_DESTROY => {
            tray(NIM_DELETE, |_| {});
            PostQuitMessage(0);
        }
        m if m == *TASKBAR_RESTARTED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated"))) => add_icon(),
        _ => return DefWindowProcW(window, msg, wp, lp),
    }
    LRESULT(0)
}

fn take(files: Vec<PathBuf>) {
    let Some(app) = APP.get().cloned() else { return };
    // Listing a big folder takes a moment, and the other program is waiting for us.
    std::thread::spawn(move || {
        if !files.is_empty() {
            app.hold(files);
        }
        show();
    });
}

unsafe fn menu(window: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let auto = startup(None);
    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open Brimful"));
    let _ = AppendMenuW(menu, MF_STRING, 2, w!("Show received files"));
    let _ = AppendMenuW(menu, if auto { MF_CHECKED } else { MF_UNCHECKED }, 3, w!("Start with Windows"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, 4, w!("Quit"));
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    // Without this, clicking elsewhere would not close the menu.
    let _ = SetForegroundWindow(window);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
    let _ = DestroyMenu(menu);
    match picked.0 {
        1 => show(),
        2 => {
            if let Some(app) = APP.get() {
                app.open_folder();
            }
        }
        3 => {
            startup(Some(!auto));
        }
        4 => quit(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn firewall_rules_are_understood() {
        let program = format!(r"{}\Brimful\brimful.exe", std::env::var("ProgramFiles").unwrap());
        let rule = |action: &str, app: &str| format!("v2.33|Action={action}|Active=TRUE|Dir=In|Protocol=6|App={app}|Name=Brimful|");
        for (action, app, ok) in [
            ("Allow", program.as_str(), true),
            ("Allow", &program.to_uppercase(), true),
            ("Allow", r"%PROGRAMFILES%\Brimful\brimful.exe", true),
            ("Block", &program, false),
            ("Allow", r"C:\Other\brimful.exe", false),
            ("Allow", "", false),
        ] {
            assert_eq!(super::lets_in(&rule(action, app), &program), ok, "{action} {app}");
        }
        let odd = r"D:\100% mine\brimful.exe";
        assert!(super::lets_in(&rule("Allow", odd), odd), "a percent sign may just be part of a name");
    }
}
