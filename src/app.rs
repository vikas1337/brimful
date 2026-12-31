//! State: who is paired, what is moving, what has arrived.
//!
//! A transfer is one continuous stream of bytes: all its files back to back, in order.
//! Senders may upload pieces of that stream in any order and in parallel, so many small
//! files cost no more than one big one, and resuming is just "which ranges are missing?".

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io,
    net::Ipv4Addr,
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

use crate::win;

/// The id of the computer Brimful runs on. Every other device has a random id.
pub const PC: &str = "pc";
/// Folder for unfinished files and copies on their way to a phone. Lives inside the save
/// folder so that finishing a file is an instant rename, never a copy.
const PARTS: &str = ".brimful";
const HISTORY: usize = 100;
/// The page lists this many files per transfer; the rest are reachable through the ZIP or folder.
const LISTED: usize = 60;
/// Files from this size on arrive in several places at once.
const LARGE: u64 = 16 << 20;
const HUES: [u16; 8] = [75, 12, 262, 160, 45, 305, 125, 220];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fail {
    /// Unknown transfer, file or device.
    Missing,
    /// The transfer was stopped, so there is nothing left to do.
    Stopped,
    /// The request makes no sense, for example more bytes than were announced.
    Bad,
    DiskFull,
    /// Too many wrong codes.
    Locked,
    Disk,
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull => Fail::DiskFull,
            _ => Fail::Disk,
        }
    }
}

/// Sorted byte ranges that never touch or overlap.
#[derive(Default, Clone, Debug)]
pub struct Ranges(Vec<(u64, u64)>);

impl Ranges {
    /// Marks `start..end` as present and returns how many of those bytes are new.
    pub fn add(&mut self, start: u64, end: u64) -> u64 {
        if start >= end {
            return 0;
        }
        let before = self.total();
        let from = self.0.partition_point(|r| r.1 < start);
        let (mut to, mut merged) = (from, (start, end));
        while to < self.0.len() && self.0[to].0 <= end {
            merged = (merged.0.min(self.0[to].0), merged.1.max(self.0[to].1));
            to += 1;
        }
        self.0.splice(from..to, [merged]);
        self.total() - before
    }

    pub fn total(&self) -> u64 {
        self.0.iter().map(|r| r.1 - r.0).sum()
    }

    /// End of the unbroken run containing byte `at`, or `at` itself if that byte is missing.
    pub fn until(&self, at: u64) -> u64 {
        let i = self.0.partition_point(|r| r.1 <= at);
        self.0.get(i).filter(|r| r.0 <= at).map_or(at, |r| r.1)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Device {
    pub id: String,
    key: String,
    pub name: String,
    kind: String,
    hue: u16,
    /// Open pages. A device with none is asleep.
    #[serde(skip)]
    live: u32,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Item {
    /// Unguessable, so knowing it is the permission to download the file.
    pub id: String,
    pub name: String,
    pub size: u64,
    /// Milliseconds since 1970, or 0 if unknown.
    pub modified: u64,
    pub path: Option<PathBuf>,
    /// `path` holds the whole file.
    pub ready: bool,
    thumb: bool,
    /// Where this file starts in the transfer's stream.
    #[serde(skip)]
    base: u64,
    #[serde(skip)]
    got: u64,
    /// Bytes the receiving device has fetched.
    #[serde(skip)]
    out: Ranges,
    /// Open from the first byte on, see [`begin`]. Large copies for phones stay open until they are gone.
    #[serde(skip)]
    pub file: Option<Arc<File>>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// For another device: ready to be saved there, nothing fetched yet.
    Waiting,
    Moving,
    Done,
    Stopped,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Transfer {
    pub id: String,
    pub from: String,
    pub to: String,
    at: u64,
    /// How long the bytes took to move, in milliseconds.
    ms: u64,
    text: Option<String>,
    pub items: Vec<Item>,
    pub stage: Stage,
    /// Why it stopped, if not because someone wanted it to: "full", "disk" or "closed".
    #[serde(default)]
    problem: Option<String>,
    #[serde(skip)]
    arrived: Ranges,
    #[serde(skip)]
    began: Option<Instant>,
    /// When the receiving device last fetched some of it.
    #[serde(skip)]
    fetched: Option<Instant>,
}

impl Transfer {
    fn new(from: &str, to: &str, text: Option<String>, items: Vec<Item>, stage: Stage) -> Transfer {
        let (id, from, to) = (random(16), from.into(), to.into());
        Transfer { id, from, to, at: now(), ms: 0, text, items, stage, problem: None, arrived: Ranges::default(), began: None, fetched: None }
    }

    fn total(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }

    /// Bytes that reached the destination, which is what people see as progress.
    fn moved(&self) -> u64 {
        match (self.stage, self.to.as_str()) {
            (Stage::Done, _) => self.total(),
            (_, PC) => self.arrived.total(),
            _ => self.items.iter().map(|i| i.out.total()).sum(),
        }
    }

    fn settle(&mut self) {
        self.stage = Stage::Done;
        self.ms = self.began.map_or(0, |b| b.elapsed().as_millis() as u64);
    }
}

#[derive(Deserialize)]
pub struct NewFile {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub modified: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub host_key: String,
    name: String,
    pub dir: PathBuf,
    /// Name of the network whose address goes into the QR code, if someone picked one.
    network: String,
    hue: u16,
    devices: Vec<Device>,
    pub history: Vec<Transfer>,
    #[serde(skip)]
    pub invite: String,
    #[serde(skip)]
    code: String,
    #[serde(skip)]
    wrong: u32,
    #[serde(skip)]
    locked: Option<Instant>,
    /// Open pages on this PC.
    #[serde(skip)]
    live: u32,
    /// Files handed over by Explorer, waiting for someone to pick a device.
    #[serde(skip)]
    held: Vec<Item>,
    /// Phones can reach us: the network port is open.
    #[serde(skip)]
    pub reachable: bool,
    /// The port for encrypted visitors, if there is one.
    #[serde(skip)]
    pub private: Option<u16>,
    #[serde(skip)]
    pub addresses: Vec<(String, Ipv4Addr)>,
    /// Name and password of the direct link, while it is on.
    #[serde(skip)]
    pub link: Option<(String, String)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            host_key: random(20),
            // Windows invents names like DESKTOP-4F7K2QX. Nobody knows their PC by that.
            name: Some(win::host_name()).filter(|n| !n.starts_with("DESKTOP-") && !n.starts_with("LAPTOP-")).unwrap_or_else(|| "My PC".into()),
            dir: std::env::var_os("USERPROFILE")
                .map(|home| PathBuf::from(home).join("Downloads").join("Brimful"))
                .unwrap_or_else(|| "Brimful".into()),
            network: String::new(),
            hue: 215,
            devices: vec![],
            history: vec![],
            invite: String::new(),
            code: String::new(),
            wrong: 0,
            locked: None,
            live: 0,
            held: vec![],
            reachable: false,
            private: None,
            addresses: vec![],
            link: None,
        }
    }
}

pub struct App {
    pub port: u16,
    pub data: PathBuf,
    kind: &'static str,
    state: Mutex<State>,
    saving: Mutex<()>,
    /// Changes when anything but progress does. Pages then get a fresh snapshot.
    pub tick: watch::Sender<u64>,
    /// Changes when bytes move.
    pub moved: watch::Sender<u64>,
}

impl App {
    pub fn load(data: PathBuf, port: u16) -> Arc<App> {
        let saved = |name: &str| fs::read(data.join(name)).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok());
        // A power cut can leave the newest file empty. The copy from the last start is safely on the disk.
        let known = saved("state.json").or_else(|| saved("state.old"));
        let used_before = known.is_some();
        let mut st = known.unwrap_or_default();
        for t in &mut st.history {
            let open = matches!(t.stage, Stage::Moving | Stage::Waiting);
            // What was half here when we last closed can't continue. What was all here can be fetched.
            let half = open && t.items.iter().any(|i| !i.ready);
            for i in &mut t.items {
                i.path = i.path.take().filter(|p| i.ready && p.exists() && !(half && ours(p)));
            }
            if half {
                (t.stage, t.problem) = (Stage::Stopped, Some("closed".into()));
            } else if open {
                let gone = t.items.iter().all(|i| i.path.is_none());
                t.stage = if gone { Stage::Stopped } else { Stage::Waiting };
                t.arrived.add(0, t.items.iter().map(|i| i.size).sum());
            }
        }
        let kept: Vec<&PathBuf> = st.history.iter().flat_map(|t| &t.items).filter_map(|i| i.path.as_ref()).collect();
        for e in fs::read_dir(st.dir.join(PARTS)).into_iter().flatten().flatten() {
            let named_by_us = e.file_name().to_str().is_some_and(|n| n.len() == 32 && n.bytes().all(|b| DIGITS.contains(&b)));
            if used_before && named_by_us && !kept.contains(&&e.path()) {
                let _ = fs::remove_file(e.path());
            }
        }
        let app = Arc::new(App {
            port,
            kind: if win::is_laptop() { "laptop" } else { "desktop" },
            data,
            state: Mutex::new(st),
            saving: Mutex::new(()),
            tick: watch::channel(0).0,
            moved: watch::channel(0).0,
        });
        app.new_codes(&mut app.lock());
        app.save();
        let _ = fs::copy(app.data.join("state.json"), app.data.join("state.old"));
        app
    }

    #[cfg(test)]
    pub fn lock_code(&self) -> String {
        self.lock().code.clone()
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Tells every page to redraw, and remembers the change.
    pub fn changed(&self) {
        self.save();
        self.tick.send_modify(|n| *n += 1);
    }

    fn save(&self) {
        let _one_at_a_time = self.saving.lock();
        let Ok(bytes) = serde_json::to_vec(&*self.lock()) else { return };
        let (tmp, file) = (self.data.join("state.tmp"), self.data.join("state.json"));
        let _ = fs::create_dir_all(&self.data);
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(tmp, file);
        }
    }

    // ---- People ----

    /// Every code works once, so a photo of the screen is worthless afterwards.
    fn new_codes(&self, st: &mut State) {
        st.invite = random(8);
        let mut n = [0u8; 4];
        fill(&mut n);
        st.code = format!("{:06}", u32::from_le_bytes(n) % 1_000_000);
    }

    /// Pairs a device that knows the QR invite or the six digits on screen. Returns its key.
    pub fn join(&self, secret: &str, name: &str, kind: &str) -> Result<String, Fail> {
        let mut st = self.lock();
        let secret: String = secret.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        // Six digits can be guessed, so they only count while the PC shows them, and only a few tries
        // are free. The invite can't be guessed, so nobody can lock out people who scan the code.
        if !same(&secret, &st.invite) {
            if st.locked.is_some_and(|until| until > Instant::now()) {
                return Err(Fail::Locked);
            }
            if st.live == 0 || !same(&secret, &st.code) {
                st.wrong += 1;
                if st.wrong.is_multiple_of(5) {
                    // 1 minute, then 2, 4, ... up to an hour.
                    let minutes = 1 << (st.wrong / 5 - 1).min(6);
                    st.locked = Some(Instant::now() + Duration::from_secs(60 * minutes.min(60)));
                    self.new_codes(&mut st);
                    drop(st);
                    self.changed();
                }
                return Err(Fail::Missing);
            }
        }
        st.wrong = 0;
        let kind = match kind {
            "tablet" | "laptop" | "desktop" => kind,
            _ => "phone",
        };
        let base = tidy(name, "Phone");
        let taken = |n: &str| st.devices.iter().any(|d| d.name == n);
        let name = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") }).find(|n| !taken(n)).unwrap();
        // The colour used least, so neighbours are easy to tell apart.
        let hue = HUES.into_iter().min_by_key(|h| st.devices.iter().filter(|d| d.hue == *h).count()).unwrap();
        let key = random(20);
        st.devices.push(Device { id: random(6), key: key.clone(), name, kind: kind.into(), hue, live: 0 });
        self.new_codes(&mut st);
        drop(st);
        self.changed();
        Ok(key)
    }

    /// Whose key is this? The PC's own key only counts on the PC itself.
    pub fn who(&self, key: &str, local: bool) -> Option<String> {
        let st = self.lock();
        if same(key, &st.host_key) {
            return local.then(|| PC.into());
        }
        st.devices.iter().find(|d| same(key, &d.key)).map(|d| d.id.clone())
    }

    pub fn rename(&self, id: &str, name: &str) {
        let mut st = self.lock();
        if id == PC {
            st.name = tidy(name, &st.name);
        } else if let Some(d) = st.devices.iter_mut().find(|d| d.id == id) {
            d.name = tidy(name, &d.name);
        }
        drop(st);
        self.changed();
    }

    pub fn forget(&self, id: &str) {
        let open: Vec<String> = {
            let mut st = self.lock();
            st.devices.retain(|d| d.id != id);
            let involved = |t: &&Transfer| (t.from == id || t.to == id) && matches!(t.stage, Stage::Moving | Stage::Waiting);
            st.history.iter().filter(involved).map(|t| t.id.clone()).collect()
        };
        for t in open {
            let _ = self.stop(PC, &t);
        }
        self.changed();
    }

    /// Counts an open page until the returned guard is dropped.
    pub fn arrive(self: &Arc<Self>, id: &str) -> Presence {
        self.count(id, 1);
        Presence(self.clone(), id.into())
    }

    fn count(&self, id: &str, by: i32) {
        let mut st = self.lock();
        let live = match id {
            PC => Some(&mut st.live),
            _ => st.devices.iter_mut().find(|d| d.id == id).map(|d| &mut d.live),
        };
        if let Some(n) = live {
            *n = n.saturating_add_signed(by);
        }
        drop(st);
        self.tick.send_modify(|n| *n += 1);
    }

    pub fn configure(&self, dir: Option<PathBuf>, network: Option<String>) -> Result<(), Fail> {
        if let Some(dir) = &dir {
            if !dir.is_absolute() {
                return Err(Fail::Bad);
            }
            fs::create_dir_all(dir)?;
        }
        let mut st = self.lock();
        st.dir = dir.unwrap_or_else(|| st.dir.clone());
        st.network = network.unwrap_or_else(|| st.network.clone());
        drop(st);
        self.changed();
        Ok(())
    }

    pub fn open_folder(&self) {
        let dir = self.lock().dir.clone();
        let _ = fs::create_dir_all(&dir);
        win::open(&dir);
    }

    /// Notices when the PC changes networks, or Windows switched the direct link off.
    pub fn look_around(&self) {
        let found = win::addresses();
        let linked = self.lock().link.is_some() && !win::link_is_on();
        let mut st = self.lock();
        if found != st.addresses || linked {
            st.addresses = found;
            if linked {
                st.link = None;
            }
            drop(st);
            self.tick.send_modify(|n| *n += 1);
        }
    }

    // ---- Sending ----

    /// Announces a transfer. The bytes follow through [`App::write`].
    pub fn send(&self, from: &str, to: &str, text: Option<String>, files: Vec<NewFile>, held: bool) -> Result<Value, Fail> {
        let text = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let mut st = self.lock();
        if from == to || (to != PC && !st.devices.iter().any(|d| d.id == to)) {
            return Err(Fail::Missing);
        }
        // Same files from the same device to the same place: carry on where it broke off.
        let again = st.history.iter().find(|t| {
            t.stage != Stage::Stopped && t.from == from && t.to == to && !files.is_empty()
                && t.items.iter().any(|i| !i.ready) && t.items.len() == files.len()
                && t.items.iter().zip(&files).all(|(i, f)| i.name == clean_path(&f.name) && i.size == f.size && i.modified == f.modified)
        });
        if let Some(t) = again {
            return Ok(ticket(t));
        }

        let parts = st.dir.join(PARTS);
        if !files.is_empty() {
            fs::create_dir_all(&parts)?;
            win::hide(&parts);
            let need = files.iter().try_fold(0u64, |sum, f| sum.checked_add(f.size)).ok_or(Fail::Bad)?;
            if win::free_space(&parts).is_some_and(|free| free < need) {
                return Err(Fail::DiskFull);
            }
        }
        let mut items: Vec<Item> = if held && from == PC { std::mem::take(&mut st.held) } else { vec![] };
        items.extend(files.into_iter().map(|f| Item {
            id: random(16),
            name: clean_path(&f.name),
            size: f.size,
            modified: f.modified,
            ..Item::default()
        }));
        if items.is_empty() && text.is_none() {
            return Err(Fail::Bad);
        }
        let stage = match (items.is_empty(), to) {
            (true, _) => Stage::Done,
            (_, PC) => Stage::Moving,
            _ => Stage::Waiting,
        };
        let mut t = Transfer::new(from, to, text, items, stage);
        let mut base = 0u64;
        for i in &mut t.items {
            i.base = base;
            base = base.checked_add(i.size).ok_or(Fail::Bad)?;
            match i.ready {
                true => _ = t.arrived.add(i.base, base),
                false => i.path = Some(parts.join(&i.id)),
            }
        }
        let answer = ticket(&t);
        let id = t.id.clone();
        let empty: Vec<usize> = (0..t.items.len()).filter(|&n| t.items[n].size == 0 && !t.items[n].ready).collect();
        st.history.insert(0, t);
        let old = trim(&mut st.history);
        drop(st);
        self.discard(old);
        for n in empty {
            self.finish(&id, n, None)?;
        }
        self.changed();
        if to == PC && stage == Stage::Done {
            self.announce(&id);
        }
        Ok(answer)
    }

    /// Which bytes of a transfer are here already? Only its sender may ask.
    pub fn arrived(&self, from: &str, id: &str) -> Result<Vec<(u64, u64)>, Fail> {
        let st = self.lock();
        let t = st.history.iter().find(|t| t.id == id && t.from == from).ok_or(Fail::Missing)?;
        match t.stage {
            Stage::Stopped => Err(Fail::Stopped),
            _ => Ok(t.arrived.0.clone()),
        }
    }

    /// Stores one block of the transfer's stream, starting at `at`. Blocking; call it off the async threads.
    pub fn write(&self, from: &str, id: &str, at: u64, data: &[u8]) -> Result<(), Fail> {
        let result = self.store(from, id, at, data);
        if let Err(e @ (Fail::DiskFull | Fail::Disk)) = result {
            self.end(id, Some(if e == Fail::DiskFull { "full" } else { "disk" }));
        }
        result
    }

    fn store(&self, from: &str, id: &str, at: u64, data: &[u8]) -> Result<(), Fail> {
        let end = at.checked_add(data.len() as u64).ok_or(Fail::Bad)?;
        // (item, its open file, offset inside it, bytes)
        let mut pieces: Vec<(usize, Arc<File>, u64, &[u8])> = vec![];
        {
            let mut st = self.lock();
            let t = st.history.iter_mut().find(|t| t.id == id && t.from == from).ok_or(Fail::Missing)?;
            if t.stage == Stage::Stopped {
                return Err(Fail::Stopped);
            }
            if end > t.total() {
                return Err(Fail::Bad);
            }
            t.began.get_or_insert_with(Instant::now);
            let for_pc = t.to == PC;
            let first = t.items.partition_point(|i| i.base + i.size <= at);
            for (n, i) in t.items.iter_mut().enumerate().skip(first) {
                if i.base >= end {
                    break;
                }
                if i.ready || i.size == 0 {
                    continue;
                }
                let (lo, hi) = (at.max(i.base), end.min(i.base + i.size));
                let file = match &i.file {
                    Some(f) => f.clone(),
                    None => i.file.insert(begin(i.path.as_ref().ok_or(Fail::Missing)?, i.size, for_pc)?).clone(),
                };
                pieces.push((n, file, lo - i.base, &data[(lo - at) as usize..(hi - at) as usize]));
            }
        }
        for (_, file, offset, bytes) in &pieces {
            write_at(file, bytes, *offset)?;
        }
        let mut full = vec![];
        {
            let mut st = self.lock();
            let t = st.history.iter_mut().find(|t| t.id == id).ok_or(Fail::Missing)?;
            if t.stage == Stage::Stopped {
                return Err(Fail::Stopped);
            }
            for (n, _, offset, bytes) in &pieces {
                let start = t.items[*n].base + offset;
                let new = t.arrived.add(start, start + bytes.len() as u64);
                let i = &mut t.items[*n];
                i.got += new;
                if new > 0 && i.got == i.size {
                    full.push((*n, i.file.clone()));
                }
            }
        }
        drop(pieces);
        for (n, file) in full {
            self.finish(id, n, file)?;
        }
        self.moved.send_modify(|n| *n += 1);
        win::stay_awake();
        Ok(())
    }

    /// A file is complete: give it its real name, and close the transfer if it was the last one.
    fn finish(&self, id: &str, n: usize, file: Option<Arc<File>>) -> Result<(), Fail> {
        let (mut path, name, size, modified, to) = {
            let st = self.lock();
            let t = st.history.iter().find(|t| t.id == id).ok_or(Fail::Missing)?;
            let i = &t.items[n];
            (i.path.clone().ok_or(Fail::Missing)?, i.name.clone(), i.size, i.modified, t.to.clone())
        };
        // Nothing was written to an empty file, so it doesn't exist yet.
        let file = file.map_or_else(|| begin(&path, size, to == PC), Ok)?;
        if to == PC {
            let dir = path.parent().and_then(Path::parent).ok_or(Fail::Disk)?;
            path = settle_file(&file, dir, &name, modified)?;
        }
        let large = size >= LARGE;
        let mut st = self.lock();
        let t = st.history.iter_mut().find(|t| t.id == id).ok_or(Fail::Missing)?;
        let i = &mut t.items[n];
        i.path = Some(path.clone());
        i.ready = true;
        i.file = (large && to != PC).then(|| file.clone());
        let everything = t.items.iter().all(|i| i.ready);
        let arrived = to == PC && everything;
        if arrived {
            t.settle();
        }
        drop(st);
        drop(file);
        if large && to == PC {
            win::unsparse(path);
        }
        if everything {
            self.changed();
        }
        if arrived {
            self.announce(id);
        }
        Ok(())
    }

    /// A Windows notification about something that arrived on this PC.
    fn announce(&self, id: &str) {
        let st = self.lock();
        let Some(t) = st.history.iter().find(|t| t.id == id) else { return };
        let who = st.devices.iter().find(|d| d.id == t.from).map_or("a device", |d| &d.name);
        let what = match (&t.text, t.items.len()) {
            (Some(text), 0) => text.chars().take(120).collect(),
            (_, 1) => t.items[0].name.clone(),
            (_, n) => format!("{n} files"),
        };
        let (title, file) = (format!("From {who}"), t.items.first().and_then(|i| i.path.clone()));
        drop(st);
        win::toast(&title, &what, file);
    }

    /// Files that came in one go through `/drop`, already complete at `parts`.
    pub fn dropped(&self, from: &str, text: Option<String>, parts: Vec<Part>) -> Result<(), Fail> {
        let dir = self.lock().dir.clone();
        let mut items = vec![];
        for (_, file, name, size) in parts {
            let name = clean_path(&name);
            let path = settle_file(&file, &dir, &name, 0)?;
            items.push(Item { id: random(16), name, size, path: Some(path), ready: true, ..Item::default() });
        }
        let mut st = self.lock();
        // A phone sharing twenty photos sends them one by one. Show them as one arrival.
        let last = st.history.first_mut().filter(|t| {
            t.from == from && t.to == PC && t.stage == Stage::Done && t.text.is_none() && text.is_none() && now() < t.at + 60_000
        });
        match last {
            Some(t) => {
                t.items.append(&mut items);
                t.at = now();
            }
            None => st.history.insert(0, Transfer::new(from, PC, text, items, Stage::Done)),
        }
        let id = st.history[0].id.clone();
        let old = trim(&mut st.history);
        drop(st);
        self.discard(old);
        self.changed();
        self.announce(&id);
        Ok(())
    }

    /// A fresh place to write an incoming file of unknown size.
    pub fn part(&self, name: String) -> io::Result<Part> {
        let parts = self.lock().dir.join(PARTS);
        fs::create_dir_all(&parts)?;
        win::hide(&parts);
        let path = parts.join(random(16));
        let file = begin(&path, 0, true)?;
        Ok((path, file, name, 0))
    }

    pub fn stop(&self, me: &str, id: &str) -> Result<(), Fail> {
        let involved = |t: &Transfer| t.id == id && (me == PC || t.from == me || t.to == me);
        if !self.lock().history.iter().any(involved) {
            return Err(Fail::Missing);
        }
        self.end(id, None);
        Ok(())
    }

    fn end(&self, id: &str, problem: Option<&str>) {
        let mut st = self.lock();
        let Some(t) = st.history.iter_mut().find(|t| t.id == id && matches!(t.stage, Stage::Moving | Stage::Waiting)) else { return };
        t.stage = Stage::Stopped;
        t.problem = problem.map(Into::into);
        let mut parts = vec![];
        for i in &mut t.items {
            let file = i.file.take();
            if let Some(p) = i.path.take_if(|p| ours(p)) {
                parts.push((p, file));
            }
        }
        drop(st);
        for (p, file) in parts {
            drop(file);
            let _ = fs::remove_file(p);
        }
        self.changed();
        self.moved.send_modify(|n| *n += 1);
    }

    /// Explorer handed us files. Nothing is copied: they are read from where they are.
    pub fn hold(&self, paths: Vec<PathBuf>) {
        let mut items = vec![];
        for p in paths {
            let Some(root) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            gather(&p, root, &mut items);
        }
        self.lock().held.append(&mut items);
        self.changed();
    }

    pub fn let_go(&self) {
        self.lock().held.clear();
        self.changed();
    }

    // ---- Receiving ----

    /// Finds a file by its secret id.
    pub fn item(&self, id: &str) -> Option<Item> {
        let st = self.lock();
        let mut all = st.history.iter().flat_map(|t| &t.items).chain(&st.held);
        all.find(|i| i.id == id && i.path.is_some()).cloned()
    }

    /// How far can `id` be read from `at` right now? `None` once it is gone.
    pub fn readable(&self, id: &str, at: u64) -> Option<u64> {
        let st = self.lock();
        if let Some(i) = st.held.iter().find(|i| i.id == id) {
            return Some(i.size);
        }
        let (t, i) = st.history.iter().find_map(|t| t.items.iter().find(|i| i.id == id).map(|i| (t, i)))?;
        i.path.as_ref()?;
        Some(if i.ready { i.size } else { (t.arrived.until(i.base + at) - i.base).min(i.size) })
    }

    /// The receiving device fetched `start..end` of a file.
    pub fn delivered(&self, id: &str, start: u64, end: u64) {
        let mut st = self.lock();
        let Some((t, n)) = st.history.iter_mut().find_map(|t| t.items.iter().position(|i| i.id == id).map(|n| (t, n))) else { return };
        t.fetched = Some(Instant::now());
        if t.to == PC || matches!(t.stage, Stage::Done | Stage::Stopped) {
            return;
        }
        let first = t.stage == Stage::Waiting;
        if first {
            t.stage = Stage::Moving;
            t.began = Some(Instant::now());
        }
        t.items[n].out.add(start, end);
        let all = t.items.iter().all(|i| i.out.total() >= i.size);
        if all {
            t.settle();
        }
        drop(st);
        if first || all {
            self.changed();
        }
        self.moved.send_modify(|n| *n += 1);
        win::stay_awake();
    }

    /// Everything in a transfer, once all of it is here.
    pub fn bundle(&self, id: &str) -> Option<Vec<Item>> {
        let st = self.lock();
        let t = st.history.iter().find(|t| t.id == id)?;
        t.items.iter().all(|i| i.ready && i.path.is_some()).then(|| t.items.clone())
    }

    // ---- Previews ----

    pub fn thumb_path(&self, id: &str) -> Option<PathBuf> {
        let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric());
        plain.then(|| self.data.join("thumbs").join(format!("{id}.jpg")))
    }

    /// The sender makes the preview, so it shows before the file arrives and in formats Windows can't open.
    pub fn set_thumb(&self, me: &str, id: &str, jpeg: &[u8]) -> Result<(), Fail> {
        if !jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Err(Fail::Bad);
        }
        let mine = |t: &&mut Transfer| t.from == me;
        let mut st = self.lock();
        let item = st.history.iter_mut().filter(mine).flat_map(|t| &mut t.items).find(|i| i.id == id).ok_or(Fail::Missing)?;
        let path = self.thumb_path(id).ok_or(Fail::Bad)?;
        fs::create_dir_all(self.data.join("thumbs"))?;
        fs::write(path, jpeg)?;
        item.thumb = true;
        drop(st);
        self.changed();
        Ok(())
    }

    // ---- Housekeeping ----

    pub fn clear(&self) {
        let mut st = self.lock();
        let (keep, old) = std::mem::take(&mut st.history).into_iter().partition(|t| matches!(t.stage, Stage::Moving | Stage::Waiting));
        st.history = keep;
        drop(st);
        self.discard(old);
        self.changed();
    }

    /// Copies made for phones go an hour after they were fetched, or after a day of waiting.
    pub fn sweep(&self) {
        let over = |t: &Transfer| {
            let hours = if t.stage == Stage::Done { 1 } else { 24 };
            t.at + hours * 3_600_000 < now() && t.fetched.is_none_or(|last| last.elapsed() > Duration::from_secs(3600))
        };
        let mut old = vec![];
        for t in self.lock().history.iter_mut().filter(|t| over(t) && t.items.iter().all(|i| i.ready)) {
            for i in t.items.iter_mut().filter(|i| i.path.as_ref().is_some_and(|p| ours(p))) {
                i.file = None;
                old.extend(i.path.take());
            }
            if t.stage != Stage::Done && t.items.iter().all(|i| i.path.is_none()) {
                t.stage = Stage::Stopped;
            }
        }
        if !old.is_empty() {
            for p in old {
                let _ = fs::remove_file(p);
            }
            self.changed();
        }
    }

    /// Removes previews and phone copies of transfers that left the history. Received files stay.
    fn discard(&self, old: Vec<Transfer>) {
        for i in old.into_iter().flat_map(|t| t.items) {
            if let Some(p) = self.thumb_path(&i.id).filter(|_| i.thumb) {
                let _ = fs::remove_file(p);
            }
            if let Some(p) = i.path.filter(|p| ours(p)) {
                let _ = fs::remove_file(p);
            }
        }
    }

    // ---- What pages see ----

    /// Everything `me` may know, or `None` if that device was removed.
    pub fn view(&self, me: &str) -> Option<Value> {
        let st = self.lock();
        let host = me == PC;
        if !host && !st.devices.iter().any(|d| d.id == me) {
            return None;
        }
        let mut devices = vec![json!({ "id": PC, "name": st.name, "kind": self.kind, "hue": st.hue, "on": true })];
        devices.extend(st.devices.iter().map(|d| json!({ "id": d.id, "name": d.name, "kind": d.kind, "hue": d.hue, "on": d.live > 0 })));
        let item = |i: &Item| json!({ "id": i.id, "name": i.name, "size": i.size, "thumb": i.thumb, "here": i.path.is_some() });
        let transfers: Vec<Value> = st.history.iter().filter(|t| t.from == me || t.to == me).map(|t| {
            json!({
                "id": t.id, "from": t.from, "to": t.to, "at": t.at, "ms": t.ms, "text": t.text, "stage": t.stage,
                "files": t.items.iter().take(LISTED).map(item).collect::<Vec<_>>(),
                "count": t.items.len(), "total": t.total(), "moved": t.moved(), "problem": t.problem,
                "here": if t.stage == Stage::Done { t.total() } else { t.arrived.total() },
                "zip": t.items.len() > 1 && t.items.iter().all(|i| i.ready && i.path.is_some()),
            })
        }).collect();
        let mut v = json!({
            "me": me, "devices": devices, "transfers": transfers,
            "port": self.port, "private": st.private, "version": env!("CARGO_PKG_VERSION"),
        });
        if host {
            let ip = match st.link {
                Some(_) => Some(win::HOTSPOT_IP),
                None => st.addresses.iter().find(|a| a.0 == st.network).or(st.addresses.first()).map(|a| a.1),
            };
            let base = ip.map(|ip| format!("http://{ip}:{}", self.port));
            v["join"] = json!({
                "url": base, "code": st.code,
                "qr": base.as_ref().and_then(|b| qr(&format!("{b}/#{}", st.invite))),
            });
            v["reachable"] = json!(st.reachable);
            v["networks"] = st.addresses.iter().map(|a| json!({ "name": a.0, "on": Some(a.1) == ip })).collect();
            v["link"] = json!(st.link.as_ref().map(|(name, pass)| json!({
                "name": name, "pass": pass, "qr": qr(&format!("WIFI:T:WPA;S:{};P:{};;", wifi(name), wifi(pass))),
            })));
            v["held"] = st.held.iter().take(LISTED).map(item).collect();
            v["heldCount"] = json!(st.held.len());
            v["dir"] = json!(st.dir);
        }
        Some(v)
    }

    /// Progress of everything `me` is part of and that still moves.
    pub fn progress(&self, me: &str) -> Value {
        let st = self.lock();
        let live = st.history.iter().filter(|t| (t.from == me || t.to == me) && matches!(t.stage, Stage::Moving | Stage::Waiting));
        live.map(|t| (t.id.clone(), json!([t.moved(), t.arrived.total()]))).collect::<serde_json::Map<_, _>>().into()
    }
}

pub struct Presence(Arc<App>, String);

impl Drop for Presence {
    fn drop(&mut self) {
        self.0.count(&self.1, -1);
    }
}

// ---- Small helpers ----

fn ticket(t: &Transfer) -> Value {
    json!({ "id": t.id, "items": t.items.iter().map(|i| &i.id).collect::<Vec<_>>(), "arrived": t.arrived.0 })
}

/// Drops the oldest finished transfers beyond the history limit.
fn trim(history: &mut Vec<Transfer>) -> Vec<Transfer> {
    let mut old = vec![];
    while history.len() > HISTORY || (history.len() > 1 && history.iter().map(|t| t.items.len()).sum::<usize>() > 20_000) {
        let Some(n) = history.iter().rposition(|t| matches!(t.stage, Stage::Done | Stage::Stopped)) else { break };
        old.push(history.remove(n));
    }
    old
}

fn ours(path: &Path) -> bool {
    path.parent().and_then(Path::file_name).is_some_and(|n| n == PARTS)
}

fn write_at(file: &File, mut data: &[u8], mut at: u64) -> io::Result<()> {
    while !data.is_empty() {
        let n = file.seek_write(data, at)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        (data, at) = (&data[n..], at + n as u64);
    }
    Ok(())
}

/// An incoming file of unknown size: where it is for now, open, its name, and how much is there.
pub type Part = (PathBuf, Arc<File>, String, u64);

/// Creates the file that takes an item's bytes, and leaves it open. Everything up to its final name
/// happens through this one handle. If a changed file is opened again, antivirus first reads it from
/// start to end, and whoever opened it has to wait. For a long video that can take longer than sending it.
fn begin(path: &Path, size: u64, for_pc: bool) -> io::Result<Arc<File>> {
    let file = win::create(path)?;
    if size >= LARGE {
        win::sparse(&file, true);
    }
    if for_pc {
        // It comes from another computer, so Windows should check it before running it.
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    Ok(Arc::new(file))
}

/// Gives a complete file its date and a free name in `dir`: its own, or `name (2)` and so on.
fn settle_file(file: &File, dir: &Path, name: &str, modified: u64) -> io::Result<PathBuf> {
    if modified > 0 {
        let _ = file.set_modified(UNIX_EPOCH + Duration::from_millis(modified));
    }
    let path = dir.join(name);
    let dir = path.parent().unwrap_or(dir);
    fs::create_dir_all(dir)?;
    // The full form of the folder's name allows paths of any length.
    let full = fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let (mut n, mut patience) = (1, 20);
    loop {
        let name = if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") };
        match win::rename(file, &full.join(&name)) {
            Ok(()) => return Ok(dir.join(name)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) if patience == 0 => return Err(e),
            // Another program may be looking at it. Don't lose a finished transfer over that.
            Err(_) => {
                patience -= 1;
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Turns a name chosen by another device into a safe relative path. Folders stay, tricks go.
pub fn clean_path(raw: &str) -> String {
    let parts: Vec<String> = raw.split(['/', '\\']).filter(|p| !matches!(p.trim(), "" | "." | "..")).map(clean_name).collect();
    if parts.is_empty() {
        return "file".into();
    }
    parts[parts.len().saturating_sub(12)..].join("/")
}

fn clean_name(raw: &str) -> String {
    let safe: String = raw
        .chars()
        // Characters that reverse text can make "exe.jpg" out of "gpj.exe".
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let safe = safe.trim().trim_end_matches(['.', ' ']);
    let (stem, ext) = match safe.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (safe, String::new()),
    };
    let stem: String = stem.chars().take(100).collect();
    // Cutting it may have left a space or a dot at the very end, which Windows can't handle.
    let stem = if ext.is_empty() { stem.trim_end_matches(['.', ' ']) } else { &stem };
    let device = safe.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let numbered = |p: &str| device.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT");
    match (stem.is_empty() && ext.is_empty(), reserved) {
        (true, _) => "file".into(),
        (_, true) => format!("_{stem}{ext}"),
        _ => format!("{stem}{ext}"),
    }
}

/// A device name fit to show: one line, not too long.
fn tidy(name: &str, fallback: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(32).collect();
    if n.trim().is_empty() { fallback.into() } else { n.trim().into() }
}

fn gather(path: &Path, name: String, into: &mut Vec<Item>) {
    let Ok(meta) = fs::symlink_metadata(path) else { return };
    if meta.is_dir() {
        for e in fs::read_dir(path).into_iter().flatten().flatten() {
            gather(&e.path(), format!("{name}/{}", e.file_name().to_string_lossy()), into);
        }
    } else if meta.is_file() {
        let modified = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
        into.push(Item { id: random(16), name, size: meta.len(), modified, path: Some(path.into()), ready: true, ..Item::default() });
    }
}

/// Rows of a QR code as text: '1' is dark.
fn qr(text: &str) -> Option<Vec<String>> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = code.size();
    Some((0..n).map(|y| (0..n).map(|x| if code.get_module(x, y) { '1' } else { '0' }).collect()).collect())
}

fn wifi(s: &str) -> String {
    s.chars().flat_map(|c| r#"\;,:""#.contains(c).then_some('\\').into_iter().chain([c])).collect()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn fill(buf: &mut [u8]) {
    getrandom::fill(buf).expect("Windows has no randomness");
}

const DIGITS: &[u8; 16] = b"abcdefghkmnpqrst";

/// `bytes` random bytes as text, two letters each.
pub fn random(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    fill(&mut b);
    b.iter().flat_map(|b| [b >> 4, b & 15]).map(|n| DIGITS[n as usize] as char).collect()
}

/// Compares secrets without leaking, through timing, how much of a guess was right.
fn same(a: &str, b: &str) -> bool {
    !b.is_empty() && a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_merge_and_count_only_new_bytes() {
        let mut r = Ranges::default();
        assert_eq!(r.add(10, 20), 10);
        assert_eq!(r.add(30, 40), 10);
        assert_eq!(r.add(15, 35), 10);
        assert_eq!(r.0, [(10, 40)]);
        assert_eq!(r.add(12, 18), 0);
        assert_eq!(r.add(40, 50), 10);
        assert_eq!(r.add(0, 5), 5);
        assert_eq!(r.0, [(0, 5), (10, 50)]);
        assert_eq!((r.until(0), r.until(5), r.until(10), r.until(49), r.until(50)), (5, 5, 50, 50, 50));
        assert_eq!(r.add(7, 7), 0);
    }

    #[test]
    fn copies_for_phones_outlive_their_download() {
        let root = std::env::temp_dir().join(format!("brimful-sweep-{}", std::process::id()));
        let app = App::load(root.join("data"), 0);
        let copy = root.join(PARTS).join("a");
        fs::create_dir_all(root.join(PARTS)).unwrap();
        fs::write(&copy, "xy").unwrap();
        let item = Item { id: "a".into(), size: 2, path: Some(copy.clone()), ready: true, ..Item::default() };
        let mut t = Transfer::new(PC, "phone", None, vec![item], Stage::Waiting);
        t.at -= 25 * 3_600_000;
        app.lock().history.push(t);
        for (upto, stage) in [(1, Stage::Moving), (2, Stage::Done)] {
            app.delivered("a", 0, upto);
            app.sweep();
            assert_eq!((app.lock().history[0].stage, copy.exists()), (stage, true), "it waited for a day, but is being fetched now");
        }
        app.lock().history[0].fetched = None;
        app.sweep();
        assert!(!copy.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_from_other_devices_are_made_safe() {
        for (raw, safe) in [
            ("photo.jpg", "photo.jpg"),
            ("Trip/day 1/a.jpg", "Trip/day 1/a.jpg"),
            ("../../Windows/System32/x.dll", "Windows/System32/x.dll"),
            ("C:\\evil.exe", "C_/evil.exe"),
            ("a:stream.txt", "a_stream.txt"),
            ("con.txt", "_con.txt"),
            ("COM1", "_COM1"),
            ("com¹.log", "_com¹.log"),
            ("console.log", "console.log"),
            ("dots...", "dots"),
            ("ann\u{202E}gpj.exe", "anngpj.exe"),
            ("line\nbreak", "line_break"),
            (".gitignore", ".gitignore"),
            ("  ", "file"),
            ("..", "file"),
            ("", "file"),
            ("写真.heic", "写真.heic"),
        ] {
            assert_eq!(clean_path(raw), safe, "for {raw:?}");
        }
        assert!(clean_path(&"x".repeat(5000)).len() <= 100);
        assert_eq!(clean_path(&format!("{} and more", "x".repeat(99))), "x".repeat(99));
    }
}
