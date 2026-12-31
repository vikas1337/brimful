//! The web server: the page itself, a small JSON API, and the byte streams.

use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequestParts, Multipart, Path, Query, Request, State},
    http::{
        header::{self, HeaderMap, HeaderName, HeaderValue},
        request::Parts,
        StatusCode, Uri,
    },
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post, put},
    Extension, Json, Router,
};
use futures_util::stream::{self, Stream, StreamExt};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    fs::File,
    io,
    net::IpAddr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::{mpsc, watch},
    task::spawn_blocking,
    time::{interval, sleep, sleep_until, timeout, Instant},
};
use tokio_rustls::{rustls, TlsAcceptor};
use tower_service::Service;

use crate::{
    app::{App, Fail, Item, NewFile, Presence, PC},
    os,
    zip::{self, SIP},
};

/// "BRIM" on a phone keypad. If something else uses it, one of the next nine will do.
const PORT: u16 = 2746;
/// Encrypted visitors knock this many doors further.
const PRIVATE: u16 = 10;
/// Files are written in pieces of this size.
const BLOCK: usize = 1 << 20;

const WHO_MAY_LOAD: HeaderName = HeaderName::from_static("cross-origin-resource-policy");

type Shared = State<Arc<App>>;

// ---- Listening ----

/// Loads everything and starts answering, on this PC only until the person lets phones in.
pub async fn start(data: PathBuf) -> io::Result<Arc<App>> {
    let mut found = Err(io::ErrorKind::AddrInUse.into());
    for port in PORT..PORT + 10 {
        found = TcpListener::bind(("127.0.0.1", port)).await;
        if found.is_ok() {
            break;
        }
    }
    let listener = found?;
    let app = App::load(data, listener.local_addr()?.port());
    app.look_around();
    tokio::spawn(accept(app.clone(), listener, None));
    if os::phones_allowed() {
        let_phones_in(&app).await;
    }
    let caretaker = app.clone();
    tokio::spawn(async move {
        let mut every = interval(Duration::from_secs(5));
        for n in 0u64.. {
            every.tick().await;
            let app = caretaker.clone();
            let _ = spawn_blocking(move || {
                app.look_around();
                if n % 720 == 0 {
                    app.sweep();
                }
            })
            .await;
        }
    });
    Ok(app)
}

/// Starts answering other devices. Only done once the firewall allows it: otherwise Windows
/// asks a scarier question by itself, and remembers a "no" forever.
async fn let_phones_in(app: &Arc<App>) {
    if app.lock().reachable {
        return;
    }
    let reachable = listen(app, app.port, None).await;
    // Not on the same port: browsers that try encryption first would meet our home-made
    // certificate there and warn people, instead of quietly going on without it.
    let door = app.port + PRIVATE;
    let private = match secure(&app.data) {
        Some(tls) => listen(app, door, Some(tls)).await,
        None => false,
    };
    let mut st = app.lock();
    (st.reachable, st.private) = (reachable, private.then_some(door));
    drop(st);
    app.tick.send_modify(|n| *n += 1);
}

/// Starts answering on all networks, for both kinds of addresses.
async fn listen(app: &Arc<App>, port: u16, tls: Option<TlsAcceptor>) -> bool {
    let mut any = false;
    for all in ["0.0.0.0", "::"] {
        if let Ok(listener) = TcpListener::bind((all, port)).await {
            tokio::spawn(accept(app.clone(), listener, tls.clone()));
            any = true;
        }
    }
    any
}

/// Whether a request comes from this very PC.
#[derive(Clone, Copy)]
pub struct Local(pub bool);

pub async fn accept(app: Arc<App>, listener: TcpListener, tls: Option<TlsAcceptor>) {
    let router = router(app);
    loop {
        let Ok((tcp, peer)) = listener.accept().await else {
            sleep(Duration::from_millis(50)).await;
            continue;
        };
        let _ = tcp.set_nodelay(true);
        let (tls, router, local) = (tls.clone(), router.clone(), Local(peer.ip().to_canonical().is_loopback()));
        tokio::spawn(async move {
            let Some(tls) = tls else { return serve(tcp, router, local).await };
            if let Ok(Ok(tls)) = timeout(Duration::from_secs(20), tls.accept(tcp)).await {
                serve(tls, router, local).await;
            }
        });
    }
}

async fn serve(io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static, router: Router, local: Local) {
    let service = service_fn(move |mut req: Request<Incoming>| {
        req.extensions_mut().insert(local);
        router.clone().call(req)
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(60))
        .max_buf_size(BLOCK)
        .serve_connection(TokioIo::new(io), service)
        .await;
}

/// A certificate this PC makes for itself. Phones warn about it once, then traffic is private.
pub fn secure(data: &std::path::Path) -> Option<TlsAcceptor> {
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    let (cert, key) = (data.join("cert.pem"), data.join("key.pem"));
    let load = || Some((CertificateDer::from_pem_file(&cert).ok()?, PrivateKeyDer::from_pem_file(&key).ok()?));
    let day = Duration::from_secs(24 * 3600);
    // iPhones refuse certificates that are valid for much longer than a year.
    let fresh = std::fs::metadata(&cert).and_then(|m| m.modified()).is_ok_and(|m| m.elapsed().is_ok_and(|age| age < day * 360));
    let pair = load().filter(|_| fresh).or_else(|| {
        let names = vec![format!("{}.local", os::host_name()), "localhost".into(), "127.0.0.1".into(), os::HOTSPOT_IP.to_string()];
        let mut params = rcgen::CertificateParams::new(names).ok()?;
        params.distinguished_name.push(rcgen::DnType::CommonName, "Brimful");
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        params.not_before = (SystemTime::now() - day).into();
        params.not_after = (SystemTime::now() + day * 390).into();
        let made = rcgen::KeyPair::generate().ok()?;
        std::fs::create_dir_all(data).ok()?;
        std::fs::write(&cert, params.self_signed(&made).ok()?.pem()).ok()?;
        std::fs::write(&key, made.serialize_pem()).ok()?;
        load()
    })?;
    // The alternative needs a C toolchain to build. Fine for a link inside one home.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .ok()?
        .with_no_client_auth()
        .with_single_cert(vec![pair.0], pair.1)
        .ok()?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Some(TlsAcceptor::from(Arc::new(config)))
}

// ---- Routes ----

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/hello", get(hello))
        .route("/api/join", post(join))
        .route("/api/events", get(events))
        .route("/api/send", post(send).layer(DefaultBodyLimit::max(32 << 20)))
        .route("/api/up/{id}", put(upload).get(arrived))
        .route("/api/thumb/{id}", put(set_thumb).layer(DefaultBodyLimit::max(512 << 10)))
        .route("/api/stop/{id}", post(stop))
        .route("/api/me", post(edit_me))
        .route("/api/pc/{action}", post(pc))
        .route("/f/{id}", get(file))
        .route("/t/{id}", get(thumb))
        .route("/z/{id}", get(bundle))
        .route("/drop", post(drop_files).layer(DefaultBodyLimit::disable()))
        .fallback(page)
        .layer(middleware::from_fn(guard))
        .with_state(app)
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let (status, why) = match self {
            Fail::Missing => (StatusCode::NOT_FOUND, "missing"),
            Fail::Stopped => (StatusCode::GONE, "stopped"),
            Fail::Bad => (StatusCode::BAD_REQUEST, "bad"),
            Fail::DiskFull => (StatusCode::INSUFFICIENT_STORAGE, "full"),
            Fail::Locked => (StatusCode::TOO_MANY_REQUESTS, "locked"),
            Fail::Disk => (StatusCode::INTERNAL_SERVER_ERROR, "disk"),
        };
        (status, Json(json!({ "why": why }))).into_response()
    }
}

/// Which paired device is asking. Proven by its key, never by cookies, so other websites open in
/// the same browser can't act in its name.
struct Me(String);

impl FromRequestParts<Arc<App>> for Me {
    type Rejection = StatusCode;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Me, StatusCode> {
        let header = parts.headers.get("x-key").and_then(|v| v.to_str().ok());
        // Event streams and iOS Shortcuts can't send headers.
        let query = parts.uri.query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("key=")));
        let local = parts.extensions.get::<Local>().is_some_and(|l| l.0);
        header.or(query).and_then(|key| app.who(key, local)).map(Me).ok_or(StatusCode::UNAUTHORIZED)
    }
}

/// Turns away websites that point their own name at this PC to get past the browser's rules,
/// and tells browsers to be strict with everything we answer.
async fn guard(req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !known_host(host) {
        return (StatusCode::MISDIRECTED_REQUEST, "Open Brimful with the address it shows on your computer.").into_response();
    }
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (WHO_MAY_LOAD, "same-origin"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        headers.entry(name).or_insert(HeaderValue::from_static(value));
    }
    res
}

fn known_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    !name.is_empty() && (name.parse::<IpAddr>().is_ok() || !name.contains('.') || name.ends_with(".local"))
}

/// Everything the browser needs, built into the program.
const PAGES: &[(&str, &str, &[u8])] = &[
    ("index.html", "text/html; charset=utf-8", include_bytes!("../web/index.html")),
    ("app.css", "text/css; charset=utf-8", include_bytes!("../web/app.css")),
    ("app.js", "text/javascript; charset=utf-8", include_bytes!("../web/app.js")),
    ("liquid.js", "text/javascript; charset=utf-8", include_bytes!("../web/liquid.js")),
    ("display.woff2", "font/woff2", include_bytes!("../web/display.woff2")),
    ("text.woff2", "font/woff2", include_bytes!("../web/text.woff2")),
    ("icon.svg", "image/svg+xml", include_bytes!("../web/icon.svg")),
    ("icon.png", "image/png", include_bytes!("../web/icon.png")),
    ("awake.mp4", "video/mp4", include_bytes!("../web/awake.mp4")),
    ("licenses.txt", "text/plain; charset=utf-8", include_bytes!("../web/licenses.txt")),
];

/// `connect-src` lets the page find out whether it also works by name, and encrypted.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
    img-src 'self' blob: data:; media-src 'self' blob:; base-uri 'none'; form-action 'none'; \
    frame-ancestors 'none'; connect-src 'self' http://*.local:*";

async fn page(State(app): Shared, uri: Uri) -> Response {
    let name = match uri.path() {
        "/" => "index.html",
        path => &path[1..],
    };
    let Some(&(_, kind, bytes)) = PAGES.iter().find(|p| p.0 == name) else { return StatusCode::NOT_FOUND.into_response() };
    // While developing, edits show up on refresh.
    #[cfg(debug_assertions)]
    let bytes = std::fs::read(format!("{}/web/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap_or(bytes.to_vec());
    #[cfg(target_os = "macos")]
    let bytes = for_mac(name, &bytes);
    let cache = if kind == "font/woff2" { "max-age=31536000, immutable" } else { "no-cache" };
    let policy = app.lock().private.map_or(POLICY.into(), |port| format!("{POLICY} https://*:{port}"));
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, cache), (header::CONTENT_SECURITY_POLICY, &policy)], bytes).into_response()
}

/// The page speaks of "your PC". On a Mac it says so, here and on the phones, and `data-mac` marks the few
/// places that need other words.
#[cfg(target_os = "macos")]
fn for_mac(name: &str, bytes: &[u8]) -> Vec<u8> {
    let swap = |list: &[(&str, &str)]| list.iter().fold(String::from_utf8_lossy(bytes).into_owned(), |t, (a, b)| t.replace(a, b)).into_bytes();
    match name {
        "index.html" => swap(&[("<html", "<html data-mac")]),
        "app.js" => swap(&[("our PC", "our Mac"), ("his PC", "his Mac"), ("he PC", "he Mac")]),
        _ => bytes.to_vec(),
    }
}

// ---- People ----

/// Also answers strangers, so a phone can find out whether this PC is reachable by name.
async fn hello(State(app): Shared, local: Option<Extension<Local>>, me: Result<Me, StatusCode>) -> impl IntoResponse {
    let host = format!("{}.local", os::host_name().to_lowercase());
    // Phones may knock at the PC's other addresses. Websites open on the PC itself learn nothing.
    let who = if local.is_some_and(|l| l.0 .0) { "same-origin" } else { "cross-origin" };
    ([(WHO_MAY_LOAD, who)], Json(json!({ "me": me.ok().map(|m| m.0), "host": host, "private": app.lock().private })))
}

#[derive(Deserialize)]
struct Join {
    secret: String,
    name: String,
    kind: String,
}

async fn join(State(app): Shared, Json(j): Json<Join>) -> Result<Json<Value>, Fail> {
    app.join(&j.secret, &j.name, &j.kind).map(|key| Json(json!({ "key": key })))
}

#[derive(Deserialize)]
struct Edit {
    name: Option<String>,
    #[serde(default)]
    leave: bool,
}

async fn edit_me(State(app): Shared, Me(me): Me, Json(e): Json<Edit>) {
    if let Some(name) = e.name {
        app.rename(&me, &name);
    }
    if e.leave && me != PC {
        app.forget(&me);
    }
}

// ---- Live updates ----

struct Feed {
    app: Arc<App>,
    me: String,
    tick: watch::Receiver<u64>,
    moved: watch::Receiver<u64>,
    /// No progress before this moment, so a fast transfer doesn't flood slow phones.
    next: Instant,
    _here: Presence,
}

async fn events(State(app): Shared, Me(me): Me) -> impl IntoResponse {
    let feed = Feed {
        me: me.clone(),
        tick: app.tick.subscribe(),
        moved: app.moved.subscribe(),
        next: Instant::now(),
        _here: app.arrive(&me),
        app,
    };
    let events = stream::unfold((feed, true), |(mut f, first)| async move {
        let what = if first { Some(()) } else {
            tokio::select! {
                biased;
                r = f.tick.changed() => { r.ok()?; Some(()) }
                r = async { let r = f.moved.changed().await; sleep_until(f.next).await; r } => { r.ok()?; None }
            }
        };
        let event = match what {
            Some(()) => {
                // Changes come in bursts. One snapshot covers them all.
                sleep(Duration::from_millis(15)).await;
                f.tick.borrow_and_update();
                Event::default().event("state").data(f.app.view(&f.me)?.to_string())
            }
            None => {
                f.next = Instant::now() + Duration::from_millis(80);
                f.moved.borrow_and_update();
                Event::default().event("progress").data(f.app.progress(&f.me).to_string())
            }
        };
        Some((Ok::<_, Infallible>(event), (f, false)))
    });
    // Regular signs of life let us notice a phone that went to sleep.
    Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(5)))
}

// ---- Sending ----

#[derive(Deserialize)]
struct Parcel {
    to: String,
    text: Option<String>,
    #[serde(default)]
    files: Vec<NewFile>,
    /// Also send what Explorer handed us.
    #[serde(default)]
    held: bool,
}

async fn send(State(app): Shared, Me(me): Me, Json(s): Json<Parcel>) -> Result<Json<Value>, Fail> {
    spawn_blocking(move || app.send(&me, &s.to, s.text, s.files, s.held)).await.map_err(|_| Fail::Disk)?.map(Json)
}

async fn arrived(State(app): Shared, Me(me): Me, Path(id): Path<String>) -> Result<Json<Value>, Fail> {
    app.arrived(&me, &id).map(|a| Json(json!(a)))
}

#[derive(Deserialize)]
struct At {
    at: u64,
}

/// Takes part of a transfer's byte stream. Everything that got here counts, even if the
/// connection breaks halfway.
async fn upload(State(app): Shared, Me(me): Me, Path(id): Path<String>, Query(q): Query<At>, body: Body) -> Result<StatusCode, Fail> {
    let mut frames = body.into_data_stream();
    let mut at = q.at;
    let mut block: Vec<u8> = Vec::with_capacity(BLOCK);
    let mut last = Instant::now();
    loop {
        let frame = frames.next().await;
        if let Some(Ok(bytes)) = &frame {
            block.extend_from_slice(bytes);
        }
        // On slow networks a block takes seconds to fill. Progress shouldn't stand still that long.
        let over = !matches!(frame, Some(Ok(_))) || last.elapsed() > Duration::from_millis(100);
        if block.len() >= BLOCK || (over && !block.is_empty()) {
            let (app, me, id, len) = (app.clone(), me.clone(), id.clone(), block.len() as u64);
            block = spawn_blocking(move || app.write(&me, &id, at, &block).map(|()| block)).await.map_err(|_| Fail::Disk)??;
            block.clear();
            at += len;
            last = Instant::now();
        }
        match frame {
            None => return Ok(StatusCode::NO_CONTENT),
            Some(Err(_)) => return Err(Fail::Bad),
            _ => {}
        }
    }
}

async fn stop(State(app): Shared, Me(me): Me, Path(id): Path<String>) -> Result<(), Fail> {
    app.stop(&me, &id)
}

async fn set_thumb(State(app): Shared, Me(me): Me, Path(id): Path<String>, jpeg: Bytes) -> Result<(), Fail> {
    app.set_thumb(&me, &id, &jpeg)
}

/// Files in one plain form post: for iOS Shortcuts, scripts and curl.
async fn drop_files(State(app): Shared, Me(me): Me, mut form: Multipart) -> Result<&'static str, Fail> {
    let (mut text, mut parts) = (None, vec![]);
    let result = async {
        while let Some(mut field) = form.next_field().await.map_err(|_| Fail::Bad)? {
            let Some(name) = field.file_name().map(str::to_owned) else {
                text = Some(field.text().await.map_err(|_| Fail::Bad)?).filter(|t| !t.trim().is_empty()).or(text.take());
                continue;
            };
            let part = app.part(name)?;
            let mut file = tokio::fs::File::from_std(part.1.try_clone()?);
            parts.push(part);
            while let Some(bytes) = field.chunk().await.map_err(|_| Fail::Bad)? {
                file.write_all(&bytes).await?;
                parts.last_mut().unwrap().3 += bytes.len() as u64;
            }
            file.flush().await?;
        }
        if parts.is_empty() && text.is_none() { Err(Fail::Bad) } else { Ok(()) }
    }
    .await;
    if let Err(e) = result {
        for (path, file, ..) in parts {
            drop(file);
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    spawn_blocking(move || app.dropped(&me, text, parts)).await.map_err(|_| Fail::Disk)??;
    Ok("Sent")
}

// ---- Receiving ----

/// The type a browser may show directly. Anything that could run code is only ever downloaded.
fn harmless(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.').map_or("", |n| n.1).to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "heic" | "heif" => "image/heic",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" | "csv" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

fn attachment(name: &str) -> String {
    let name = name.rsplit('/').next().unwrap_or(name);
    let plain: String = name.chars().map(|c| if c.is_ascii_graphic() && !r#""\%"#.contains(c) || c == ' ' { c } else { '_' }).collect();
    let exact: String = name.bytes().map(|b| match b {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{exact}")
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` as start and end. `None` if the end lies before the start.
/// Anything fancier gets the whole file, which the standard allows.
fn wanted(headers: &HeaderMap, size: u64) -> (bool, Option<(u64, u64)>) {
    let parse = || {
        let (a, b) = headers.get(header::RANGE)?.to_str().ok()?.strip_prefix("bytes=")?.split_once('-')?;
        Some(match (a, b) {
            ("", n) => (size.saturating_sub(n.parse().ok()?), size),
            (a, "") => (a.parse().ok()?, size),
            (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.saturating_add(1).min(size)),
        })
    };
    match parse() {
        None => (false, Some((0, size))),
        Some((from, to)) => (true, (from < to).then_some((from, to))),
    }
}

/// `?save` downloads, `?view` is only a look and doesn't count as fetched.
async fn file(State(app): Shared, Path(id): Path<String>, uri: Uri, headers: HeaderMap) -> Result<Response, Fail> {
    let Item { path, size, name, file, ready, .. } = app.item(&id).ok_or(Fail::Missing)?;
    let path = path.ok_or(Fail::Missing)?;
    // A file sent straight from its folder may have been edited since. Half old, half new helps nobody.
    if ready && file.is_none() && tokio::fs::metadata(&path).await.map_or(true, |m| m.len() != size) {
        return Err(Fail::Stopped);
    }
    let (partial, range) = wanted(&headers, size);
    let Some((from, to)) = range else {
        return Ok((StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response());
    };
    let (save, view) = (uri.query() == Some("save"), uri.query() == Some("view"));
    let mut res = Response::new(Body::from_stream(read(Reader { app, id: id.clone(), path, file, at: from, to, count: !view })));
    let kind = harmless(&name);
    let head = res.headers_mut();
    head.insert(header::CONTENT_LENGTH, (to - from).into());
    head.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    head.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind.unwrap_or("application/octet-stream")));
    // The bytes behind an id never change, so browsers may resume a broken download.
    head.insert(header::ETAG, HeaderValue::from_str(&format!("\"{id}\"")).map_err(|_| Fail::Bad)?);
    head.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    if save || kind.is_none() {
        head.insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&attachment(&name)).map_err(|_| Fail::Bad)?);
    }
    if partial {
        head.insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes {from}-{}/{size}", to - 1)).map_err(|_| Fail::Bad)?);
        *res.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    Ok(res)
}

struct Reader {
    app: Arc<App>,
    id: String,
    path: PathBuf,
    file: Option<Arc<File>>,
    at: u64,
    to: u64,
    count: bool,
}

/// Reads a file, waiting for bytes that are still on their way from another device.
fn read(r: Reader) -> impl Stream<Item = io::Result<Bytes>> {
    if r.count && r.at == r.to {
        r.app.delivered(&r.id, 0, 0);
    }
    stream::try_unfold(r, |mut r| async move {
        if r.at >= r.to {
            return Ok(None);
        }
        let mut moved = r.app.moved.subscribe();
        let limit = loop {
            let limit = r.app.readable(&r.id, r.at).ok_or(io::ErrorKind::NotFound)?;
            if limit > r.at {
                break limit;
            }
            moved.changed().await.map_err(|_| io::ErrorKind::NotFound)?;
        };
        let (at, len) = (r.at, (limit.min(r.to) - r.at).min(SIP as u64) as usize);
        // Whoever asked before the first byte was here finds the file open by now.
        let (path, file) = (r.path.clone(), r.file.take().or_else(|| r.app.item(&r.id)?.file));
        let (file, block) = spawn_blocking(move || -> io::Result<_> {
            let file = file.map_or_else(|| File::open(path).map(Arc::new), Ok)?;
            let mut block = vec![0; len];
            let mut n = 0;
            while n < len {
                match os::read_at(&file, &mut block[n..], at + n as u64)? {
                    0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                    more => n += more,
                }
            }
            Ok((file, block))
        })
        .await
        .map_err(io::Error::other)??;
        r.file = Some(file);
        r.at += len as u64;
        if r.count {
            r.app.delivered(&r.id, at, r.at);
        }
        Ok(Some((block.into(), r)))
    })
}

async fn thumb(State(app): Shared, Path(id): Path<String>) -> Result<Response, Fail> {
    let jpeg = tokio::fs::read(app.thumb_path(&id).ok_or(Fail::Missing)?).await.map_err(|_| Fail::Missing)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")], jpeg).into_response())
}

/// All files of a transfer as one ZIP.
async fn bundle(State(app): Shared, Path(id): Path<String>) -> Result<Response, Fail> {
    let items = app.bundle(&id).ok_or(Fail::Missing)?;
    let entry = |i: Item| Some(zip::Entry { id: i.id, name: i.name, path: i.path?, file: i.file, size: i.size, modified: i.modified });
    let mut entries: Vec<_> = items.into_iter().filter_map(entry).collect();
    zip::tell_apart(&mut entries);
    let size = zip::size(&entries);
    let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
    spawn_blocking(move || {
        let send = |block: Vec<u8>| tx.blocking_send(Ok(block.into())).map_err(|_| io::ErrorKind::BrokenPipe.into());
        if let Err(e) = zip::write(&entries, send, |e, from, to| app.delivered(&e.id, from, to)) {
            let _ = tx.blocking_send(Err(e));
        }
    });
    let body = Body::from_stream(stream::unfold(rx, |mut rx| async { rx.recv().await.map(|block| (block, rx)) }));
    let head = [
        (header::CONTENT_TYPE, "application/zip".to_string()),
        (header::CONTENT_LENGTH, size.to_string()),
        (header::CONTENT_DISPOSITION, attachment("Brimful.zip")),
    ];
    Ok((head, body).into_response())
}

// ---- Only for the person at the PC ----

async fn pc(State(app): Shared, Me(me): Me, Path(action): Path<String>, Json(v): Json<Value>) -> Result<Json<Value>, Fail> {
    if me != PC {
        return Err(Fail::Missing);
    }
    if action == "phones" {
        let allowed = spawn_blocking(os::allow_phones).await.unwrap_or(false);
        if allowed {
            let_phones_in(&app).await;
        }
        return Ok(Json(json!({ "ok": allowed })));
    }
    spawn_blocking(move || {
        let text = |key: &str| v[key].as_str().map(str::to_owned);
        let id = text("id").unwrap_or_default();
        match action.as_str() {
            "network" => app.configure(None, text("name"))?,
            "choose" => {
                let now = app.lock().dir.clone();
                if let Some(dir) = os::pick_folder(&now) {
                    app.configure(Some(dir), None)?;
                }
            }
            "windows" => {
                return Ok(json!({ "startup": os::startup(v["startup"].as_bool()), "sendTo": os::send_to(v["sendTo"].as_bool()) }));
            }
            "link" => {
                let on = v["on"].as_bool() == Some(true);
                let result = if on { os::link_on().map(Some) } else { os::link_off().map(|()| None) };
                match result {
                    Ok(link) => app.lock().link = link,
                    Err(e) => return Ok(json!({ "why": e.message() })),
                }
                app.look_around();
                app.tick.send_modify(|n| *n += 1);
            }
            "forget" => app.forget(&id),
            "open" | "show" => {
                let path = app.item(&id).and_then(|i| i.path).filter(|p| p.exists()).ok_or(Fail::Missing)?;
                if action == "open" {
                    os::open(&path);
                } else {
                    os::reveal(&path);
                }
            }
            "folder" => app.open_folder(),
            "clear" => app.clear(),
            "release" => app.let_go(),
            "quit" => os::quit(),
            _ => return Err(Fail::Missing),
        }
        Ok(json!({}))
    })
    .await
    .map_err(|_| Fail::Disk)?
    .map(Json)
}
