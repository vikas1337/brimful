//! Drives the web routes the way phones and browsers do.

use axum::{
    body::{to_bytes, Body, Bytes},
    http::{Method, Request, Response, StatusCode},
    Router,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};
use tower_service::Service;

use crate::{
    app::{App, PC},
    web::{accept, router, secure, Local},
};

struct Bench {
    app: Arc<App>,
    web: Router,
    root: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn bench() -> Bench {
    static N: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!("brimful-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let app = App::load(root.join("data"), 2746);
    app.configure(Some(root.join("got")), None).unwrap();
    Bench { web: router(app.clone()), app, root }
}

impl Bench {
    async fn raw(&self, req: Request<Body>) -> Response<Body> {
        self.web.clone().call(req).await.unwrap()
    }

    /// A request from another device on the network.
    async fn ask(&self, key: &str, method: Method, path: &str, body: impl Into<Body>) -> (StatusCode, Bytes) {
        let req = Request::builder().method(method).uri(path).header("host", "192.168.1.2:2746").header("x-key", key);
        let res = self.raw(req.header("content-type", "application/json").body(body.into()).unwrap()).await;
        (res.status(), to_bytes(res.into_body(), usize::MAX).await.unwrap_or_default())
    }

    async fn post(&self, key: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let (status, body) = self.ask(key, Method::POST, path, body.to_string()).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn put(&self, key: &str, id: &str, at: usize, data: &[u8]) -> StatusCode {
        self.ask(key, Method::PUT, &format!("/api/up/{id}?at={at}"), data.to_vec()).await.0
    }

    /// Pairs a phone by scanning the code. Returns its key and id.
    async fn phone(&self, name: &str) -> (String, String) {
        let invite = self.app.lock().invite.clone();
        let (status, body) = self.post("", "/api/join", json!({ "secret": invite, "name": name, "kind": "phone" })).await;
        assert_eq!(status, 200);
        let key = body["key"].as_str().unwrap().to_string();
        let id = self.app.who(&key, false).unwrap();
        (key, id)
    }

    /// Announces files and returns the transfer's id and the files' ids.
    async fn send(&self, key: &str, to: &str, files: &[(&str, usize)]) -> (String, Vec<String>) {
        let files: Vec<_> = files.iter().map(|(name, size)| json!({ "name": name, "size": size, "modified": 1_700_000_000_000u64 })).collect();
        let (status, t) = self.post(key, "/api/send", json!({ "to": to, "files": files })).await;
        assert_eq!(status, 200, "{t}");
        (t["id"].as_str().unwrap().into(), t["items"].as_array().unwrap().iter().map(|i| i.as_str().unwrap().into()).collect())
    }

    fn stage(&self, id: &str) -> Value {
        let v = self.app.view(PC).unwrap();
        let t = v["transfers"].as_array().unwrap().iter().find(|t| t["id"] == id).cloned();
        // The PC only sees its own transfers, so ask every phone too.
        t.or_else(|| {
            let devices = v["devices"].as_array().unwrap();
            devices.iter().filter_map(|d| self.app.view(d["id"].as_str()?)).find_map(|v| v["transfers"].as_array()?.iter().find(|t| t["id"] == id).cloned())
        })
        .unwrap()["stage"]
            .clone()
    }

    fn host_key(&self) -> String {
        self.app.lock().host_key.clone()
    }
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x2545_F491u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

#[tokio::test]
async fn pairing() {
    let b = bench();
    let invite = b.app.lock().invite.clone();
    let join = |secret: String| b.post("", "/api/join", json!({ "secret": secret, "name": "iPhone", "kind": "phone" }));
    assert_eq!(join(invite.clone()).await.0, 200);
    assert_eq!(join(invite).await.0, 404, "a code works once");

    // Six digits only count while the PC shows them.
    let code = b.app.lock_code();
    assert_eq!(join(code.clone()).await.0, 404);
    let page = b.app.arrive(PC);
    assert_eq!(join(format!("{} {}", &code[..3], &code[3..])).await.0, 200, "people type spaces");

    let wrong = || if b.app.lock_code() == "000000" { "111111".to_string() } else { "000000".to_string() };
    for _ in 0..5 {
        assert_eq!(join(wrong()).await.0, 404);
    }
    assert_eq!(join(b.app.lock_code()).await.0, 429, "five wrong codes lock the digits");
    let (key, _) = b.phone("iPhone").await; // Scanning still works.
    drop(page);

    let names: Vec<String> = b.app.view(PC).unwrap()["devices"].as_array().unwrap()[1..].iter().map(|d| d["name"].as_str().unwrap().into()).collect();
    assert_eq!(names, ["iPhone", "iPhone 2", "iPhone 3"]);

    assert_eq!(b.ask("nonsense", Method::GET, "/api/events", "").await.0, 401);
    assert_eq!(b.ask("", Method::GET, "/api/events", "").await.0, 401);
    assert_eq!(b.post(&b.host_key(), "/api/pc/quit", json!({})).await.0, 401, "the PC's key is worthless on other devices");
    assert_eq!(b.post(&key, "/api/pc/folder", json!({})).await.0, 404, "phones can't control the PC");

    assert_eq!(b.post(&key, "/api/me", json!({ "leave": true })).await.0, 200);
    assert_eq!(b.post(&key, "/api/me", json!({ "name": "x" })).await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_visitors_have_their_own_door() {
    let b = bench();
    let data = b.root.join("data");
    let cert = || fs::read(data.join("cert.pem")).unwrap();
    let tls = secure(&data);
    let first = cert();
    assert!(secure(&data).is_some() && first == cert(), "a good certificate is kept");
    let mut doors = vec![];
    for tls in [None, tls] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        doors.push(listener.local_addr().unwrap());
        tokio::spawn(accept(b.app.clone(), listener, tls));
    }
    let visit = |url: String| async {
        let curl = move || std::process::Command::new("curl").args(["-sk", "--max-time", "5", &url]).output().unwrap();
        let out = tokio::task::spawn_blocking(curl).await.unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
    };
    assert!(visit(format!("http://{}/api/hello", doors[0])).await.1.contains(".local"));
    assert!(visit(format!("https://{}/api/hello", doors[1])).await.1.contains(".local"));
    // Browsers that try encryption at the plain door have to hear "no" at once, not time out (28).
    assert_eq!(visit(format!("https://{}/api/hello", doors[0])).await.0, 35);
}

#[tokio::test]
async fn the_page_may_only_talk_to_this_pc() {
    let b = bench();
    let policy = || async {
        let res = b.raw(Request::get("/").header("host", "192.168.1.2:2746").body(Body::empty()).unwrap()).await;
        res.headers()["content-security-policy"].to_str().unwrap().split("connect-src ").nth(1).unwrap().to_string()
    };
    assert_eq!(policy().await, "'self' http://*.local:*");
    b.app.lock().private = Some(2756);
    assert_eq!(policy().await, "'self' http://*.local:* https://*:2756");
}

#[tokio::test]
async fn other_websites_stay_out() {
    let b = bench();
    for (host, ok) in [
        ("192.168.1.2:2746", true),
        ("localhost:2746", true),
        ("[::1]:2746", true),
        ("desktop-1.local:2746", true),
        ("desktop-1", true),
        ("evil.com", false),
        ("evil.com:2746", false),
        ("local.evil.com", false),
        ("", false),
    ] {
        let res = b.raw(Request::builder().uri("/api/hello").header("host", host).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status() == 200, ok, "{host:?}");
        assert!(!res.headers().contains_key("access-control-allow-origin"));
    }
    // A phone's page may look for this PC under its other addresses. That is all other pages may do,
    // and nothing at all when they are open on the PC itself.
    let who = |path: &str, local: bool| {
        let mut req = Request::builder().uri(path).header("host", "192.168.1.2:2746").body(Body::empty()).unwrap();
        req.extensions_mut().insert(Local(local));
        let res = b.raw(req);
        async { res.await.headers()["cross-origin-resource-policy"].to_str().unwrap().to_string() }
    };
    assert_eq!(who("/api/hello", false).await, "cross-origin");
    assert_eq!(who("/api/hello", true).await, "same-origin");
    assert_eq!(who("/", false).await, "same-origin");
    // The PC's own key works on the PC.
    let mut req = Request::builder().uri("/api/hello").header("host", "127.0.0.1").header("x-key", b.host_key()).body(Body::empty()).unwrap();
    req.extensions_mut().insert(Local(true));
    let body = to_bytes(b.raw(req).await.into_body(), 9999).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["me"], PC);
}

#[tokio::test]
async fn phone_to_pc_in_any_order() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    let data = noise(2_500_000);
    // One stream: a photo, an empty file, a tiny one in a folder, and another photo with the same name.
    let files = [("image.jpg", 1_300_000), ("empty.txt", 0), ("Trip/day 1/note.txt", 5), ("image.jpg", 1_199_995)];
    let got = b.root.join("got");
    fs::create_dir_all(got.join("empty.txt")).unwrap(); // A folder can be in the way, too.
    let (id, _) = b.send(&key, PC, &files).await;

    assert_eq!(b.put(&key, &id, 2_000_000, &data[2_000_000..]).await, 204);
    assert_eq!(b.put(&key, &id, 0, &data[..700_000]).await, 204);
    assert_eq!(b.put(&key, &id, 0, &data[..700_000]).await, 204, "sending something twice is harmless");
    let (_, arrived) = b.ask(&key, Method::GET, &format!("/api/up/{id}"), "").await;
    assert_eq!(serde_json::from_slice::<Value>(&arrived).unwrap(), json!([[0, 700_000], [2_000_000, 2_500_000]]));
    assert_eq!(b.put(&key, &id, 2_400_000, &data[..200_000]).await, 400, "more than announced");
    assert_eq!(b.stage(&id), "moving");
    assert_eq!(b.put(&key, &id, 600_000, &data[600_000..2_100_000]).await, 204, "overlaps, and spans three files");
    assert_eq!(b.stage(&id), "done");

    assert_eq!(fs::read(got.join("image.jpg")).unwrap(), data[..1_300_000]);
    assert_eq!(fs::read(got.join("Trip/day 1/note.txt")).unwrap(), data[1_300_000..1_300_005]);
    assert_eq!(fs::read(got.join("image (2).jpg")).unwrap(), data[1_300_005..]);
    assert_eq!(fs::read(got.join("empty (2).txt")).unwrap(), b"");
    #[cfg(target_os = "macos")]
    {
        let mark = std::process::Command::new("/usr/bin/xattr").args(["-p", "com.apple.quarantine"]).arg(got.join("image.jpg")).output().unwrap();
        assert!(String::from_utf8_lossy(&mark.stdout).contains("Brimful"), "macOS should know it came from elsewhere");
    }
    #[cfg(windows)]
    assert!(fs::read_to_string(got.join("image.jpg:Zone.Identifier")).unwrap().contains("ZoneId=3"), "Windows should know it came from elsewhere");
    let when = fs::metadata(got.join("image.jpg")).unwrap().modified().unwrap();
    assert_eq!(when.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis(), 1_700_000_000_000);
    assert_eq!(fs::read_dir(got.join(".brimful")).unwrap().count(), 0, "nothing left behind");
}

#[tokio::test]
async fn parallel_pieces() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    let data = noise(20_000_000);
    let sizes = [9_000_001, 1, 7_999_998, 3_000_000];
    let (id, _) = b.send(&key, PC, &[("a", sizes[0]), ("b", sizes[1]), ("c", sizes[2]), ("d", sizes[3])]).await;
    let pieces = data.chunks(777_777).enumerate().map(|(n, piece)| b.put(&key, &id, n * 777_777, piece));
    assert!(futures_util::future::join_all(pieces).await.iter().all(|s| *s == 204));
    assert_eq!(b.stage(&id), "done");
    let mut at = 0;
    for (name, size) in ["a", "b", "c", "d"].iter().zip(sizes) {
        assert!(fs::read(b.root.join("got").join(name)).unwrap() == data[at..at + size], "{name}");
        at += size;
    }
}

#[tokio::test]
async fn large_files_arrive_back_to_front() {
    let b = bench();
    let (key, _) = b.phone("iPhone").await;
    let data = noise(20_000_000);
    let (id, _) = b.send(&key, PC, &[("film.mov", data.len())]).await;
    for (n, piece) in data.chunks(3_000_000).enumerate().collect::<Vec<_>>().into_iter().rev() {
        assert_eq!(b.put(&key, &id, n * 3_000_000, piece).await, 204);
    }
    assert_eq!(b.stage(&id), "done");
    let film = b.root.join("got/film.mov");
    assert!(fs::read(&film).unwrap() == data);
    // Some programs refuse sparse files, so a moment later it has to be an ordinary one.
    #[cfg(windows)]
    for _ in 0..200 {
        const SPARSE: u32 = 0x200;
        if std::os::windows::fs::MetadataExt::file_attributes(&fs::metadata(&film).unwrap()) & SPARSE == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    #[cfg(windows)]
    panic!("still sparse");
}

#[tokio::test]
async fn interrupted_transfers_continue() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    let (id, _) = b.send(&key, PC, &[("film.mov", 1000)]).await;
    b.put(&key, &id, 0, &[1; 400]).await;
    // The page was closed. Choosing the same file again picks up where it broke off.
    let (_, again) = b.post(&key, "/api/send", json!({ "to": PC, "files": [{ "name": "film.mov", "size": 1000, "modified": 1_700_000_000_000u64 }] })).await;
    assert_eq!((again["id"].as_str().unwrap(), &again["arrived"]), (id.as_str(), &json!([[0, 400]])));
    // An edited file is a different file.
    let (_, edited) = b.post(&key, "/api/send", json!({ "to": PC, "files": [{ "name": "film.mov", "size": 1000, "modified": 5 }] })).await;
    assert_ne!(edited["id"].as_str().unwrap(), id);
    // So is the same file from someone else.
    let (other, _) = b.phone("Noor").await;
    assert_ne!(b.send(&other, PC, &[("film.mov", 1000)]).await.0, id);

    let (_, ids) = b.send(&key, PC, &[("film.mov", 1000)]).await;
    assert_eq!(b.ask(&key, Method::POST, &format!("/api/stop/{id}"), "").await.0, 200);
    assert_eq!(b.put(&key, &id, 400, &[1; 600]).await, 410, "stopped");
    assert_eq!(b.ask("", Method::GET, &format!("/f/{}", ids[0]), "").await.0, 404);
}

#[tokio::test]
async fn phone_to_phone_while_it_arrives() {
    let b = bench();
    let ((maya, _), (noor, to), (nosy, _)) = (b.phone("Maya").await, b.phone("Noor").await, b.phone("Nosy").await);
    let data = noise(3_000_000);
    let (id, items) = b.send(&maya, &to, &[("a.jpg", 1_000_000), ("b.mov", 2_000_000)]).await;
    assert_eq!(b.stage(&id), "waiting");

    // Nobody else may add to it, stop it, or even see it.
    assert_eq!(b.put(&noor, &id, 0, &data[..10]).await, 404);
    assert_eq!(b.ask(&nosy, Method::POST, &format!("/api/stop/{id}"), "").await.0, 404);
    assert_eq!(b.app.view(&b.app.who(&nosy, false).unwrap()).unwrap()["transfers"], json!([]));

    let video = format!("/f/{}?save", items[1]);
    let (download, ()) = tokio::join!(b.ask("", Method::GET, &video, ""), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        for (n, piece) in data.chunks(500_000).enumerate().rev() {
            assert_eq!(b.put(&maya, &id, n * 500_000, piece).await, 204);
        }
    });
    assert_eq!(download.0, 200);
    assert!(download.1 == data[1_000_000..], "it had to wait for bytes and still got them all, in order");
    assert_eq!(b.stage(&id), "moving");
    assert_eq!(b.app.view(&to).unwrap()["transfers"][0]["moved"], 2_000_000);

    // A look doesn't count as fetched, a download does.
    b.ask("", Method::GET, &format!("/f/{}?view", items[0]), "").await;
    assert_eq!(b.stage(&id), "moving");
    b.ask("", Method::GET, &format!("/f/{}?save", items[0]), "").await;
    assert_eq!(b.stage(&id), "done");

    let (status, zip) = b.ask("", Method::GET, &format!("/z/{id}"), "").await;
    assert_eq!((status, &zip[..4]), (StatusCode::OK, &b"PK\x03\x04"[..]));
}

#[tokio::test]
async fn stopping_ends_a_waiting_download() {
    let b = bench();
    let ((maya, _), (noor, to)) = (b.phone("Maya").await, b.phone("Noor").await);
    let (id, items) = b.send(&maya, &to, &[("a.bin", 5000)]).await;
    b.put(&maya, &id, 0, &[7; 1000]).await;
    let res = b.raw(Request::builder().uri(format!("/f/{}", items[0])).header("host", "localhost").body(Body::empty()).unwrap()).await;
    let mut body = res.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap().len(), 1000);
    let stop = format!("/api/stop/{id}");
    let (end, _) = tokio::join!(tokio::time::timeout(Duration::from_secs(5), body.next()), b.ask(&noor, Method::POST, &stop, ""));
    assert!(end.expect("must not hang").unwrap().is_err(), "a broken download must not look complete");
}

#[tokio::test]
async fn parts_of_files() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    let (id, items) = b.send(&key, PC, &[("a.mp4", 100), ("page.html", 20)]).await;
    let data = noise(120);
    b.put(&key, &id, 0, &data).await;
    for (range, status, want) in [
        ("bytes=0-1", 206, &data[..2]),
        ("bytes=90-", 206, &data[90..100]),
        ("bytes=-10", 206, &data[90..100]),
        ("bytes=50-5000", 206, &data[50..100]),
        ("bytes=100-", 416, &[]),
        ("bytes=1-2,5-6", 200, &data[..100]),
        ("cats", 200, &data[..100]),
    ] {
        let req = Request::builder().uri(format!("/f/{}", items[0])).header("host", "localhost").header("range", range);
        let res = b.raw(req.body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), status, "{range}");
        assert_eq!(to_bytes(res.into_body(), 9999).await.unwrap(), want, "{range}");
    }
    let page = b.raw(Request::builder().uri(format!("/f/{}", items[1])).header("host", "localhost").body(Body::empty()).unwrap()).await;
    assert_eq!(page.headers()["content-type"], "application/octet-stream");
    assert!(page.headers()["content-disposition"].to_str().unwrap().starts_with("attachment"), "web pages from phones must never run here");
}

#[tokio::test]
async fn files_from_explorer_are_not_copied() {
    let b = bench();
    let (key, to) = b.phone("Maya").await;
    let folder = b.root.join("Holiday");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("a.txt"), b"hello").unwrap();
    fs::write(folder.join("sub/b.txt"), b"world!").unwrap();
    b.app.hold(vec![folder.clone()]);
    let held = b.app.view(PC).unwrap()["held"].clone();
    let mut names: Vec<_> = held.as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["Holiday/a.txt", "Holiday/sub/b.txt"]);

    b.app.send(PC, &to, None, vec![], true).unwrap();
    let t = b.app.view(&to).unwrap()["transfers"][0].clone();
    assert_eq!((&t["zip"], &t["total"], &t["stage"]), (&json!(true), &json!(11), &json!("waiting")));
    let a = t["files"].as_array().unwrap().iter().find(|f| f["name"] == "Holiday/a.txt").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(b.ask(&key, Method::GET, &format!("/f/{a}"), "").await.1, "hello");
    fs::write(folder.join("a.txt"), b"hello, but longer").unwrap();
    assert_eq!(b.ask(&key, Method::GET, &format!("/f/{a}"), "").await.0, 410, "it changed after it was sent");
    // Forgetting history must never touch the originals.
    b.app.stop(PC, t["id"].as_str().unwrap()).unwrap();
    b.app.clear();
    assert!(folder.join("a.txt").exists() && folder.join("sub/b.txt").exists());
}

#[tokio::test]
async fn too_big_for_the_disk() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    let send = |sizes: &[u64]| {
        let files: Vec<_> = sizes.iter().map(|s| json!({ "name": "a", "size": s })).collect();
        b.post(&key, "/api/send", json!({ "to": PC, "files": files }))
    };
    assert_eq!(send(&[1 << 60]).await.0, 507);
    assert_eq!(send(&[u64::MAX, 2]).await.0, 400);
    assert_eq!(send(&[]).await.0, 400);
    assert_eq!(b.post(&key, "/api/send", json!({ "to": "nobody", "text": "hi" })).await.0, 404);
}

#[tokio::test]
async fn plain_form_posts() {
    let b = bench();
    let (key, _) = b.phone("Maya").await;
    for n in 1..=2 {
        let form = format!("--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"photo.heic\"\r\n\r\nbytes {n}\r\n--X--\r\n");
        let req = Request::builder().method("POST").uri(format!("/drop?key={key}")).header("host", "10.0.0.2").header("content-type", "multipart/form-data; boundary=X");
        assert_eq!(b.raw(req.body(form.into()).unwrap()).await.status(), 200);
    }
    assert_eq!(fs::read(b.root.join("got/photo (2).heic")).unwrap(), b"bytes 2");
    let v = b.app.view(PC).unwrap();
    assert_eq!((v["transfers"].as_array().unwrap().len(), &v["transfers"][0]["count"]), (1, &json!(2)), "shared one by one, shown as one");
    // A post that breaks off leaves nothing behind.
    let req = Request::builder().method("POST").uri(format!("/drop?key={key}")).header("host", "10.0.0.2").header("content-type", "multipart/form-data; boundary=X");
    let half = "--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x\"\r\n\r\nhalf";
    assert_eq!(b.raw(req.body(half.into()).unwrap()).await.status(), 400);
    assert_eq!(fs::read_dir(b.root.join("got/.brimful")).unwrap().count(), 0);
}

#[tokio::test]
async fn live_updates_and_presence() {
    let b = bench();
    let (key, id) = b.phone("Maya").await;
    let on = |b: &Bench| b.app.view(PC).unwrap()["devices"][1]["on"].clone();
    assert_eq!(on(&b), false);
    let res = b.raw(Request::builder().uri(format!("/api/events?key={key}")).header("host", "10.0.0.2").body(Body::empty()).unwrap()).await;
    let mut feed = res.into_body().into_data_stream();
    let first = String::from_utf8(feed.next().await.unwrap().unwrap().to_vec()).unwrap();
    assert!(first.starts_with("event: state\ndata: {") && first.contains(&id));
    assert!(!first.contains("\"join\"") && !first.contains(&b.host_key()), "phones don't get to see the PC's secrets");
    assert_eq!(on(&b), true);

    b.app.send(PC, &id, Some(" hi ".into()), vec![], false).unwrap();
    let next = String::from_utf8(feed.next().await.unwrap().unwrap().to_vec()).unwrap();
    assert!(next.contains("\"text\":\"hi\""), "{next}");
    drop(feed);
    assert_eq!(on(&b), false);
}

#[tokio::test]
async fn a_restart_keeps_what_waits_for_a_phone() {
    let b = bench();
    let ((maya, _), (_, to)) = (b.phone("Maya").await, b.phone("Noor").await);
    let (whole, items) = b.send(&maya, &to, &[("a", 3)]).await;
    b.put(&maya, &whole, 0, b"abc").await;
    // One of its two files is complete, the other isn't.
    let (half, _) = b.send(&maya, &to, &[("b", 3), ("c", 9)]).await;
    b.put(&maya, &half, 0, b"abcabc").await;
    let (begun, fetching) = b.send(&maya, &to, &[("d", 3)]).await;
    b.put(&maya, &begun, 0, b"abc").await;
    b.app.delivered(&fetching[0], 0, 1);
    b.app.changed();
    assert_eq!(b.stage(&begun), "moving");
    fs::write(b.root.join("got/.brimful/not ours.txt"), b"x").unwrap();

    // A power cut may leave us with an empty file.
    let (state, spare) = (b.root.join("data/state.json"), b.root.join("data/state.old"));
    fs::copy(&state, &spare).unwrap();
    fs::write(&state, [0; 99]).unwrap();
    let app = App::load(b.root.join("data"), 2746);
    let v = app.view(&to).unwrap();
    let seen: Vec<_> = v["transfers"].as_array().unwrap().iter().map(|t| (t["id"].as_str().unwrap(), t["stage"].as_str().unwrap(), t["here"].as_u64().unwrap(), t["problem"].as_str())).collect();
    assert_eq!(seen, [(begun.as_str(), "waiting", 3, None), (half.as_str(), "stopped", 0, Some("closed")), (whole.as_str(), "waiting", 3, None)]);
    let again = |name: &str, size| crate::app::NewFile { name: name.into(), size, modified: 1_700_000_000_000 };
    let fresh = app.send(&app.who(&maya, false).unwrap(), &to, None, vec![again("b", 3), again("c", 9)], false).unwrap();
    assert!(fresh["id"] != half.as_str() && fresh["arrived"] == json!([]), "starts over instead of mixing old and new");
    app.stop(PC, fresh["id"].as_str().unwrap()).unwrap();
    assert!(app.who(&maya, false).is_some(), "phones stay paired");
    let mut left: Vec<_> = fs::read_dir(b.root.join("got/.brimful")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    let mut want = vec![items[0].clone(), fetching[0].clone(), "not ours.txt".into()];
    want.sort();
    assert_eq!(left, want, "only our own unfinished pieces are removed");
}
