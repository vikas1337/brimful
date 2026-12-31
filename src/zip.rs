//! A ZIP file, written while it is being downloaded. Nothing is compressed: photos and videos
//! already are, and this way the final size is known up front, so browsers can show progress.

use std::{collections::HashSet, fs::File, io, path::PathBuf, sync::Arc};

use crate::os;

pub struct Entry {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    /// If it is open already.
    pub file: Option<Arc<File>>,
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: u64,
}

/// Values from here on don't fit the classic format and go into a "ZIP64" field.
const BIG: u64 = u32::MAX as u64;
/// Files are read in pieces that fit into the processor's cache. Pieces of 1 MB are 40% slower.
pub const SIP: usize = 1 << 18;

/// The header in front of a file, or (with `at`) its line in the table at the end.
fn head(e: &Entry, crc: u32, at: Option<u64>) -> Vec<u8> {
    let mut extra = vec![];
    let secs = (e.modified / 1000).min(i32::MAX as u64) as u32;
    // The classic date has no time zone, so also store seconds since 1970.
    put(&mut extra, &[0x5455, 5]);
    extra.push(1);
    extra.extend(secs.to_le_bytes());
    let mut big = vec![];
    if e.size >= BIG {
        big.extend([e.size, e.size].map(u64::to_le_bytes).concat());
    }
    if let Some(at) = at.filter(|at| *at >= BIG) {
        big.extend(at.to_le_bytes());
    }
    let version = if big.is_empty() { 20 } else { 45 };
    if !big.is_empty() {
        put(&mut extra, &[1, big.len() as u16]);
        extra.extend(big);
    }

    let mut h = vec![];
    h.extend(if at.is_some() { b"PK\x01\x02" } else { b"PK\x03\x04" });
    if at.is_some() {
        put(&mut h, &[version]);
    }
    let (date, time) = dos_time(secs as u64);
    // 0x0800: the name is UTF-8. 0: not compressed.
    put(&mut h, &[version, 0x0800, 0, time, date]);
    let size = e.size.min(BIG) as u32;
    h.extend([crc, size, size].map(u32::to_le_bytes).concat());
    put(&mut h, &[e.name.len() as u16, extra.len() as u16]);
    if let Some(at) = at {
        // No comment, first disk, no attributes.
        put(&mut h, &[0, 0, 0, 0, 0]);
        h.extend((at.min(BIG) as u32).to_le_bytes());
    }
    h.extend(e.name.as_bytes());
    h.extend(extra);
    h
}

/// The very end: where the table of files starts and how long it is.
fn tail(count: u64, at: u64, len: u64) -> Vec<u8> {
    let mut t = vec![];
    if count >= 0xFFFF || at >= BIG || len >= BIG {
        t.extend(b"PK\x06\x06");
        t.extend(44u64.to_le_bytes());
        put(&mut t, &[45, 45, 0, 0, 0, 0]);
        t.extend([count, count, len, at].map(u64::to_le_bytes).concat());
        t.extend(b"PK\x06\x07\0\0\0\0");
        t.extend((at + len).to_le_bytes());
        t.extend(1u32.to_le_bytes());
    }
    let count = count.min(0xFFFF) as u16;
    t.extend(b"PK\x05\x06");
    put(&mut t, &[0, 0, count, count]);
    t.extend([len.min(BIG) as u32, at.min(BIG) as u32].map(u32::to_le_bytes).concat());
    put(&mut t, &[0]);
    t
}

fn put(into: &mut Vec<u8>, values: &[u16]) {
    into.extend(values.iter().flat_map(|v| v.to_le_bytes()));
}

/// Size in bytes of the finished ZIP.
pub fn size(entries: &[Entry]) -> u64 {
    let (mut at, mut table) = (0, 0);
    for e in entries {
        table += head(e, 0, Some(at)).len() as u64;
        at += head(e, 0, None).len() as u64 + e.size;
    }
    at + table + tail(entries.len() as u64, at, table).len() as u64
}

/// Writes the ZIP through `send`. `sent(entry, from, to)` reports file bytes as they go out.
pub fn write(entries: &[Entry], mut send: impl FnMut(Vec<u8>) -> io::Result<()>, mut sent: impl FnMut(&Entry, u64, u64)) -> io::Result<()> {
    let (mut at, mut table) = (0, vec![]);
    for e in entries {
        let file = e.file.clone().map_or_else(|| File::open(&e.path).map(Arc::new), Ok)?;
        // Read twice: the checksum belongs in front of the data. Every unzip program copes with
        // that, which can't be said of a checksum that follows the data.
        // ponytail: the phone waits while a file is read the first time. If browsers give up on huge
        // ones, build the checksum from the pieces while they arrive.
        let mut crc = crc32fast::Hasher::new();
        read(&file, e.size, |_, block| {
            crc.update(&block);
            Ok(())
        })?;
        let crc = crc.finalize();
        let header = head(e, crc, None);
        table.extend(head(e, crc, Some(at)));
        at += header.len() as u64 + e.size;
        send(header)?;
        read(&file, e.size, |from, block| {
            let to = from + block.len() as u64;
            send(block)?;
            sent(e, from, to);
            Ok(())
        })?;
        if e.size == 0 {
            sent(e, 0, 0);
        }
    }
    let end = tail(entries.len() as u64, at, table.len() as u64);
    send(table)?;
    send(end)
}

fn read(file: &File, size: u64, mut each: impl FnMut(u64, Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let mut at = 0;
    while at < size {
        let mut block = vec![0; SIP.min((size - at) as usize)];
        let n = os::read_at(&file, &mut block, at)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        block.truncate(n);
        each(at, block)?;
        at += n as u64;
    }
    Ok(())
}

/// Phones like to call every photo "image.jpg". Inside a ZIP, names must differ.
pub fn tell_apart(entries: &mut [Entry]) {
    let mut seen = HashSet::new();
    for e in entries {
        let (stem, ext) = match e.name.rsplit_once('.') {
            Some((s, x)) if !s.is_empty() && !x.contains('/') => (s.to_string(), format!(".{x}")),
            _ => (e.name.clone(), String::new()),
        };
        let mut n = 1;
        while !seen.insert(e.name.to_lowercase()) {
            n += 1;
            e.name = format!("{stem} ({n}){ext}");
        }
    }
}

/// Date and time the way ZIP stores them, from seconds since 1970 (UTC).
fn dos_time(secs: u64) -> (u16, u16) {
    let secs = secs.max(315_532_800); // 1980 is as early as it goes.
    // Days to calendar date, counting from March so that leap days come last.
    let days = secs / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + (month <= 2) as u64;
    let of_day = secs % 86_400;
    (
        ((year - 1980) << 9 | month << 5 | day) as u16,
        ((of_day / 3600) << 11 | (of_day / 60 % 60) << 5 | (of_day % 60 / 2)) as u16,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        // 2024-02-29 13:37:42 UTC
        let (date, time) = dos_time(1_709_213_862);
        assert_eq!((date >> 9, date >> 5 & 15, date & 31), (44, 2, 29));
        assert_eq!((time >> 11, time >> 5 & 63, (time & 31) * 2), (13, 37, 42));
        assert_eq!(dos_time(0), (1 << 5 | 1, 0));
    }

    /// Two unrelated programs have to read it back, and the size has to be the promised one.
    #[test]
    fn other_programs_can_read_it() {
        let dir = std::env::temp_dir().join(format!("brimful-zip-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("tar")).unwrap();
        let mut entries = vec![];
        for (n, (name, body)) in [("image.jpg", vec![7u8; 3_000_000]), ("image.jpg", vec![9; 10]), ("trip/日本.txt", vec![]), ("IMAGE.jpg", vec![1])].into_iter().enumerate() {
            let path = dir.join(n.to_string());
            std::fs::write(&path, &body).unwrap();
            entries.push(Entry { id: n.to_string(), name: name.into(), path, file: None, size: body.len() as u64, modified: 1_709_213_862_000 });
        }
        tell_apart(&mut entries);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["image.jpg", "image (2).jpg", "trip/日本.txt", "IMAGE (3).jpg"]);
        let mut zip = vec![];
        let keep = |b| {
            zip.extend(b);
            Ok(())
        };
        write(&entries, keep, |_, _, _| {}).unwrap();
        assert_eq!(zip.len() as u64, size(&entries));
        std::fs::write(dir.join("all.zip"), &zip).unwrap();
        // Started from PowerShell 7, the old PowerShell would look for its modules in the wrong place.
        let run = |program: &str, args: &[&str]| std::process::Command::new(program).current_dir(&dir).args(args).env_remove("PSModulePath").status().unwrap();
        #[cfg(target_os = "macos")]
        for (out, program, args) in [("tar", "/usr/bin/tar", &["-xf", "all.zip", "-C", "tar"][..]), ("net", "/usr/bin/ditto", &["-xk", "all.zip", "net"][..])] {
            assert!(run(program, args).success(), "{out}");
        }
        // Windows' tar can't write names outside the system language, whoever made the ZIP.
        #[cfg(windows)]
        run(r"C:\Windows\System32\tar.exe", &["-xf", "all.zip", "-C", "tar", "*.jpg"]);
        #[cfg(windows)]
        assert!(run("powershell", &["-NoProfile", "-Command", "Expand-Archive all.zip net -ErrorAction Stop"]).success());
        assert_eq!(std::fs::read(dir.join("net/trip/日本.txt")).unwrap(), b"");
        for out in ["tar", "net"] {
            assert_eq!(std::fs::read(dir.join(out).join("image.jpg")).unwrap(), vec![7; 3_000_000]);
            assert_eq!(std::fs::read(dir.join(out).join("image (2).jpg")).unwrap(), vec![9; 10]);
            assert_eq!(std::fs::read(dir.join(out).join("IMAGE (3).jpg")).unwrap(), [1]);
        }
        let when = std::fs::metadata(dir.join("tar/image.jpg")).unwrap().modified().unwrap();
        assert_eq!(when.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1_709_213_862);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Past 4 GB the numbers move into other fields. Check the bookkeeping without writing 4 GB.
    #[test]
    fn huge_files_use_the_large_format() {
        let e = |size| Entry { id: String::new(), name: "a".into(), path: PathBuf::new(), file: None, size, modified: 0 };
        let small = [e(10)];
        assert_eq!(size(&small), (30 + 1 + 9) + 10 + (46 + 1 + 9) + 22);
        let huge = [e(5_000_000_000), e(10)];
        // The first carries two large sizes, the second a large position, and the end grows too.
        assert_eq!(size(&huge), (40 + 20) + 5_000_000_000 + 40 + 10 + (56 + 20) + (56 + 12) + 56 + 20 + 22);
    }
}
