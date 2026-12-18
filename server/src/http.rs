//! The HTTP API: POST /v1/transcribe (files, uploads, URLs), GET /v1/stream (WebSocket, live audio),
//! GET /v1/languages, /healthz, /metrics.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::audio::{self, Decoder, Pcm, TempFile};
use crate::engine::{Engine, Error, FileOpts, StreamEvent, StreamOpts};
use crate::models;
use crate::text;

pub struct Settings {
    pub api_keys: Vec<String>,
    pub max_upload: u64,
    pub max_audio_secs: u64,
    pub max_stream_secs: u64,
    pub max_jobs: usize,
    pub max_streams: usize,
    pub queue_timeout: Duration,
    pub allow_private_urls: bool,
    pub cors: Option<String>,
}

#[derive(Clone)]
struct App {
    engine: Arc<Engine>,
    s: Arc<Settings>,
    jobs: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    m: Arc<Metrics>,
}

#[derive(Default)]
struct Metrics {
    transcriptions: AtomicU64,
    errors: AtomicU64,
    audio_ms: AtomicU64,
    busy_ms: AtomicU64,
    waiting: AtomicI64,
    running: AtomicI64,
    streams_total: AtomicU64,
    streams_active: AtomicI64,
    stream_audio_ms: AtomicU64,
}

struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let st = StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (st, Json(json!({"error": {"code": self.0.code, "message": self.0.message}}))).into_response()
    }
}

fn bad(code: &'static str, msg: impl ToString) -> ApiError {
    ApiError(Error::bad(code, msg.to_string()))
}

fn internal(msg: impl ToString) -> ApiError {
    ApiError(Error::internal(msg.to_string()))
}

pub async fn serve(addr: SocketAddr, engine: Arc<Engine>, s: Settings) -> std::io::Result<()> {
    let app = App {
        engine,
        jobs: Arc::new(Semaphore::new(s.max_jobs.max(1))),
        streams: Arc::new(Semaphore::new(s.max_streams.max(1))),
        m: Arc::new(Metrics::default()),
        s: Arc::new(s),
    };
    let limit = app.s.max_upload as usize + (1 << 20);
    let router = Router::new()
        .route("/", get(index))
        .route("/healthz", get(|| async { "ok\n" }))
        .route("/metrics", get(metrics))
        .route("/v1/languages", get(languages))
        .route("/v1/transcribe", post(transcribe))
        .route("/v1/stream", get(stream))
        .layer(middleware::from_fn_with_state(app.clone(), auth))
        .layer(middleware::from_fn_with_state(app.clone(), cors))
        .layer(DefaultBodyLimit::max(limit))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("sado: listening on http://{addr}");
    axum::serve(listener, router).with_graceful_shutdown(shutdown()).await
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    eprintln!("sado: shutting down");
}

// ---------- middleware ----------

/// Constant-time comparison: how long it takes says nothing about how much of a key was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(State(app): State<App>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if app.s.api_keys.is_empty() || path == "/" || path == "/healthz" {
        return next.run(req).await;
    }
    let h = req.headers();
    let header_key = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .or_else(|| h.get("x-api-key").and_then(|v| v.to_str().ok()))
        .map(|s| s.trim().to_string());
    // browsers cannot set headers on a WebSocket: ?token=
    let query_key = req.uri().query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("token=").map(str::to_string)));
    let key = header_key.or(query_key).unwrap_or_default();
    if app.s.api_keys.iter().any(|k| same(k, &key)) {
        return next.run(req).await;
    }
    let mut r = (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": {"code": "unauthorized", "message": "missing or wrong API key (Authorization: Bearer <key>)"}})),
    )
        .into_response();
    r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    r
}

async fn cors(State(app): State<App>, req: Request, next: Next) -> Response {
    let Some(origin) = app.s.cors.clone() else {
        return next.run(req).await;
    };
    let mut r = if req.method() == Method::OPTIONS { StatusCode::NO_CONTENT.into_response() } else { next.run(req).await };
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&origin) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type, x-api-key"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
    h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("86400"));
    r
}

// ---------- small routes ----------

async fn index() -> Json<serde_json::Value> {
    Json(json!({
        "name": "sado",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": ["POST /v1/transcribe", "GET /v1/stream (WebSocket)", "GET /v1/languages", "GET /healthz", "GET /metrics"],
    }))
}

async fn metrics(State(app): State<App>) -> impl IntoResponse {
    let m = &app.m;
    let secs = |a: &AtomicU64| a.load(Relaxed) as f64 / 1000.0;
    let body = format!(
        "# HELP sado_transcriptions_total Files transcribed.\n# TYPE sado_transcriptions_total counter\nsado_transcriptions_total {}\n\
         # HELP sado_errors_total Failed transcriptions.\n# TYPE sado_errors_total counter\nsado_errors_total {}\n\
         # HELP sado_audio_seconds_total Seconds of audio transcribed from files.\n# TYPE sado_audio_seconds_total counter\nsado_audio_seconds_total {}\n\
         # HELP sado_processing_seconds_total Seconds spent transcribing files.\n# TYPE sado_processing_seconds_total counter\nsado_processing_seconds_total {}\n\
         # HELP sado_jobs_running Files being transcribed now.\n# TYPE sado_jobs_running gauge\nsado_jobs_running {}\n\
         # HELP sado_jobs_waiting Files waiting for a free slot.\n# TYPE sado_jobs_waiting gauge\nsado_jobs_waiting {}\n\
         # HELP sado_streams_total Live streams opened.\n# TYPE sado_streams_total counter\nsado_streams_total {}\n\
         # HELP sado_streams_active Live streams open now.\n# TYPE sado_streams_active gauge\nsado_streams_active {}\n\
         # HELP sado_stream_audio_seconds_total Seconds of live audio heard.\n# TYPE sado_stream_audio_seconds_total counter\nsado_stream_audio_seconds_total {}\n",
        m.transcriptions.load(Relaxed),
        m.errors.load(Relaxed),
        secs(&m.audio_ms),
        secs(&m.busy_ms),
        m.running.load(Relaxed),
        m.waiting.load(Relaxed),
        m.streams_total.load(Relaxed),
        m.streams_active.load(Relaxed),
        secs(&m.stream_audio_ms),
    );
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], body)
}

#[derive(Serialize)]
struct LangInfo {
    code: &'static str,
    name: &'static str,
    model: &'static str,
    installed: bool,
    auto_detect: bool,
}

#[derive(Serialize)]
struct ModelInfo {
    id: &'static str,
    languages: Vec<&'static str>,
    installed: bool,
    loaded: bool,
    download_mb: f64,
}

async fn languages(State(app): State<App>) -> Json<serde_json::Value> {
    let e = &app.engine;
    let dir = &e.cfg.dir;
    let mut langs: Vec<LangInfo> = Vec::new();
    let mut packs: Vec<ModelInfo> = Vec::new();
    for p in &models::manifest().packs {
        packs.push(ModelInfo {
            id: &p.id,
            languages: p.languages.iter().map(|l| l.code.as_str()).collect(),
            installed: models::installed(dir, p),
            loaded: e.loaded(p),
            download_mb: (p.gz_size as f64 / 1e5).round() / 10.0,
        });
        for l in &p.languages {
            if langs.iter().any(|x| x.code == l.code) {
                continue;
            }
            let with = models::packs_with(&l.code);
            let best = with.iter().find(|q| models::installed(dir, q)).or(with.first()).unwrap();
            langs.push(LangInfo {
                code: &l.code,
                name: &l.name,
                model: &best.id,
                installed: models::installed(dir, best),
                auto_detect: e.cfg.langs.contains(&l.code.as_str()),
            });
        }
    }
    Json(json!({
        "default": "auto",
        "auto_detect": e.cfg.langs,
        "uzbek_variant": e.cfg.uz_variant,
        "languages": langs,
        "models": packs,
    }))
}

// ---------- files ----------

#[derive(Deserialize, Default)]
struct Params {
    lang: Option<String>,
    language: Option<String>,
    format: Option<String>,
    uz: Option<String>,
    apostrophe: Option<String>,
    beam: Option<usize>,
    paragraphs: Option<bool>,
    words: Option<bool>,
    url: Option<String>,
}

fn truthy(v: &str) -> Result<bool, ApiError> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" | "" => Ok(false),
        _ => Err(bad("bad_parameter", format!("expected true or false, not {v}"))),
    }
}

impl Params {
    /// A multipart text field.
    fn set(&mut self, k: &str, v: String) -> Result<(), ApiError> {
        match k {
            "lang" | "language" => self.lang = Some(v),
            "format" => self.format = Some(v),
            "uz" => self.uz = Some(v),
            "apostrophe" => self.apostrophe = Some(v),
            "beam" => self.beam = Some(v.trim().parse().map_err(|_| bad("bad_parameter", format!("beam: a number, not {v}")))?),
            "paragraphs" => self.paragraphs = Some(truthy(&v)?),
            "words" => self.words = Some(truthy(&v)?),
            "url" => self.url = Some(v),
            _ => {}
        }
        Ok(())
    }

    /// Fields of `o` that are set win.
    fn merge(&mut self, o: Params) {
        macro_rules! take {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        take!(lang, language, format, uz, apostrophe, beam, paragraphs, words, url);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Json,
    Text,
    Srt,
    Vtt,
}

fn format_of(f: Option<&str>) -> Result<Format, ApiError> {
    Ok(match f.unwrap_or("json").to_ascii_lowercase().as_str() {
        "json" | "" => Format::Json,
        "text" | "txt" => Format::Text,
        "srt" => Format::Srt,
        "vtt" | "webvtt" => Format::Vtt,
        o => return Err(bad("bad_format", format!("format: json, text, srt or vtt, not {o}"))),
    })
}

fn ext_of(name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(|e| format!(".{e}"))
        .unwrap_or_default()
}

async fn save_stream(mut s: axum::body::BodyDataStream, ext: &str, max: u64) -> Result<TempFile, ApiError> {
    let tmp = TempFile::new(ext);
    let mut f = tokio::fs::File::create(&tmp.0).await.map_err(internal)?;
    let mut n = 0u64;
    while let Some(chunk) = s.next().await {
        let chunk = chunk.map_err(|e| bad("upload_failed", e))?;
        n += chunk.len() as u64;
        if n > max {
            return Err(too_large(max));
        }
        f.write_all(&chunk).await.map_err(internal)?;
    }
    f.flush().await.map_err(internal)?;
    if n == 0 {
        return Err(no_audio());
    }
    Ok(tmp)
}

fn too_large(max: u64) -> ApiError {
    ApiError(Error { status: 413, code: "too_large", message: format!("the file is larger than {} MB", max / 1_000_000) })
}

fn no_audio() -> ApiError {
    bad("no_audio", "send the audio as the request body, as a multipart field named file, or as JSON {\"url\": \"...\"}")
}

#[derive(Serialize)]
struct WordJson<'a> {
    text: &'a str,
    start: f64,
    end: f64,
}

async fn transcribe(State(app): State<App>, Query(q): Query<Params>, req: Request) -> Result<Response, ApiError> {
    let ct = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let mut p = q;
    let mut file: Option<TempFile> = None;
    let max = app.s.max_upload;
    if ct.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, &app).await.map_err(|e| bad("bad_multipart", e.body_text()))?;
        while let Some(mut field) = mp.next_field().await.map_err(|e| bad("bad_multipart", e.body_text()))? {
            let name = field.name().unwrap_or("").to_string();
            if let Some(fname) = field.file_name().map(str::to_string).or_else(|| (name == "file" || name == "audio").then(String::new)) {
                let tmp = TempFile::new(&ext_of(&fname));
                let mut f = tokio::fs::File::create(&tmp.0).await.map_err(internal)?;
                let mut n = 0u64;
                while let Some(chunk) = field.chunk().await.map_err(|e| bad("upload_failed", e.body_text()))? {
                    n += chunk.len() as u64;
                    if n > max {
                        return Err(too_large(max));
                    }
                    f.write_all(&chunk).await.map_err(internal)?;
                }
                f.flush().await.map_err(internal)?;
                if n > 0 {
                    file = Some(tmp);
                }
            } else {
                let v = field.text().await.map_err(|e| bad("bad_multipart", e.body_text()))?;
                p.set(&name, v)?;
            }
        }
    } else if ct.starts_with("application/json") {
        let b = axum::body::to_bytes(req.into_body(), 1 << 20).await.map_err(|e| bad("bad_json", e))?;
        let j: Params = serde_json::from_slice(&b).map_err(|e| bad("bad_json", e))?;
        p.merge(j);
    } else {
        let ext = match ct.split(';').next().unwrap_or("") {
            "audio/ogg" | "audio/opus" => ".ogg",
            "audio/mpeg" | "audio/mp3" => ".mp3",
            "audio/mp4" | "audio/m4a" | "audio/x-m4a" => ".m4a",
            "audio/wav" | "audio/x-wav" | "audio/wave" => ".wav",
            "audio/webm" | "video/webm" => ".webm",
            "video/mp4" => ".mp4",
            _ => "",
        };
        let s = req.into_body().into_data_stream();
        file = Some(save_stream(s, ext, max).await?);
    }

    // check everything before the slow part
    let format = format_of(p.format.as_deref())?;
    let engine = app.engine.clone();
    let lang = p.lang.clone().or(p.language.clone()).unwrap_or_default();
    let opts = FileOpts {
        choice: engine.choice(&lang)?,
        uz: engine.uz_variant(p.uz.as_deref().unwrap_or(""))?,
        beam: p.beam.unwrap_or(4).clamp(1, 8),
        paragraphs: p.paragraphs.unwrap_or(true),
        official: p.apostrophe.as_deref().is_some_and(|a| a.eq_ignore_ascii_case("official")),
    };
    let src = match (file, p.url.clone()) {
        (Some(f), _) => f,
        (None, Some(u)) if !u.trim().is_empty() => {
            let allow = app.s.allow_private_urls;
            tokio::task::spawn_blocking(move || audio::fetch(u.trim(), max, allow)).await.map_err(internal)??
        }
        _ => return Err(no_audio()),
    };

    app.m.waiting.fetch_add(1, Relaxed);
    let permit = tokio::time::timeout(app.s.queue_timeout, app.jobs.clone().acquire_owned()).await;
    app.m.waiting.fetch_sub(1, Relaxed);
    let permit: OwnedSemaphorePermit = match permit {
        Ok(Ok(p)) => p,
        _ => {
            return Err(ApiError(Error { status: 503, code: "busy", message: "the server is busy; try again in a moment".into() }));
        }
    };
    app.m.running.fetch_add(1, Relaxed);
    let max_secs = app.s.max_audio_secs;
    let res = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let audio = audio::decode_file(&src.0, max_secs)?;
        drop(src);
        engine.transcribe(audio, &opts)
    })
    .await;
    app.m.running.fetch_sub(1, Relaxed);
    let t = match res {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            app.m.errors.fetch_add(1, Relaxed);
            return Err(ApiError(e));
        }
        Err(e) => {
            app.m.errors.fetch_add(1, Relaxed);
            return Err(internal(e));
        }
    };
    app.m.transcriptions.fetch_add(1, Relaxed);
    app.m.audio_ms.fetch_add((t.duration * 1000.0) as u64, Relaxed);
    app.m.busy_ms.fetch_add((t.processing_time * 1000.0) as u64, Relaxed);

    Ok(match format {
        Format::Text => ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], format!("{}\n", t.text)).into_response(),
        Format::Srt => ([(header::CONTENT_TYPE, "application/x-subrip; charset=utf-8")], text::srt(&t.segments)).into_response(),
        Format::Vtt => ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8")], text::vtt(&t.segments)).into_response(),
        Format::Json => {
            let words: Vec<WordJson> = if p.words.unwrap_or(true) {
                t.words.iter().map(|w| WordJson { text: &w.text, start: text::round2(w.start), end: text::round2(w.end) }).collect()
            } else {
                Vec::new()
            };
            Json(json!({
                "text": t.text,
                "language": t.language,
                "language_name": models::lang_name(t.language),
                "duration": text::round2(t.duration),
                "processing_time": text::round2(t.processing_time),
                "segments": t.segments,
                "words": words,
            }))
            .into_response()
        }
    })
}

// ---------- live streams ----------

#[derive(Deserialize, Default)]
struct StreamParams {
    lang: Option<String>,
    language: Option<String>,
    uz: Option<String>,
    apostrophe: Option<String>,
    beam: Option<usize>,
    encoding: Option<String>,
    sample_rate: Option<u32>,
}

enum Encoding {
    Pcm { float: bool, rate: u32 },
    Container,
}

async fn stream(State(app): State<App>, Query(p): Query<StreamParams>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    let e = &app.engine;
    let lang = p.lang.clone().or(p.language.clone()).unwrap_or_default();
    let opts = StreamOpts {
        choice: e.choice(&lang)?,
        uz: e.uz_variant(p.uz.as_deref().unwrap_or(""))?,
        beam: p.beam.unwrap_or(4).clamp(1, 8),
        official: p.apostrophe.as_deref().is_some_and(|a| a.eq_ignore_ascii_case("official")),
    };
    let rate = p.sample_rate.unwrap_or(16000);
    if !(8000..=192000).contains(&rate) {
        return Err(bad("bad_sample_rate", "sample_rate: 8000 to 192000"));
    }
    let enc = match p.encoding.as_deref().unwrap_or("pcm_s16le").to_ascii_lowercase().as_str() {
        "pcm_s16le" | "s16le" | "pcm16" | "linear16" => Encoding::Pcm { float: false, rate },
        "pcm_f32le" | "f32le" | "float32" => Encoding::Pcm { float: true, rate },
        "webm" | "ogg" | "opus" | "mp3" | "mp4" | "aac" | "wav" | "container" | "auto" => Encoding::Container,
        o => return Err(bad("bad_encoding", format!("encoding: pcm_s16le, pcm_f32le or a container (webm, ogg, mp3, ...), not {o}"))),
    };
    let permit = app.streams.clone().try_acquire_owned().map_err(|_| {
        ApiError(Error { status: 503, code: "too_many_streams", message: "too many live streams on this server; try again later".into() })
    })?;
    Ok(ws.on_upgrade(move |socket| run_stream(app, socket, opts, enc, permit)))
}

fn event_json(e: StreamEvent) -> String {
    match e {
        StreamEvent::Language(c) => json!({"type": "language", "language": c.codes[0], "languages": c.codes, "name": c.name()}),
        StreamEvent::Partial { open, .. } => json!({"type": "partial", "text": open}),
        StreamEvent::Sentence { text, start, end } => json!({"type": "sentence", "text": text, "start": start, "end": end}),
        StreamEvent::Eou(p) => json!({"type": "eou", "p": text::round2(p)}),
        StreamEvent::Final { text, duration } => json!({"type": "final", "text": text, "duration": text::round2(duration)}),
    }
    .to_string()
}

async fn run_stream(app: App, mut socket: WebSocket, opts: StreamOpts, enc: Encoding, _permit: OwnedSemaphorePermit) {
    app.m.streams_total.fetch_add(1, Relaxed);
    app.m.streams_active.fetch_add(1, Relaxed);
    let (audio_tx, audio_rx) = std::sync::mpsc::channel::<Vec<f32>>();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let engine = app.engine.clone();
    let max = Duration::from_secs(app.s.max_stream_secs);
    let m = app.m.clone();
    std::thread::spawn(move || {
        let tx = ev_tx.clone();
        let mut emit = |e: StreamEvent| {
            if let StreamEvent::Final { duration, .. } = &e {
                m.stream_audio_ms.fetch_add((duration * 1000.0) as u64, Relaxed);
            }
            let _ = tx.send(event_json(e));
        };
        if let Err(e) = engine.stream(opts, audio_rx, max, &mut emit) {
            let _ = ev_tx.send(json!({"type": "error", "code": e.code, "message": e.message}).to_string());
        }
    });

    enum Input {
        Pcm(Pcm, std::sync::mpsc::Sender<Vec<f32>>),
        Container(Decoder),
    }
    let mut input = match enc {
        Encoding::Pcm { float, rate } => Some(Input::Pcm(Pcm::new(float, rate), audio_tx)),
        Encoding::Container => {
            let tx = audio_tx;
            match Decoder::start(move |x| tx.send(x).is_ok()) {
                Ok(d) => Some(Input::Container(d)),
                Err(e) => {
                    let _ = socket.send(Message::Text(json!({"type": "error", "code": e.code, "message": e.message}).to_string().into())).await;
                    app.m.streams_active.fetch_sub(1, Relaxed);
                    return;
                }
            }
        }
    };
    // kept until the end: dropping the decoder kills ffmpeg before it has flushed
    let mut ended: Option<Decoder> = None;
    let mut open = true;
    let _ = socket.send(Message::Text(json!({"type": "ready", "sample_rate": 16000}).to_string().into())).await;
    let end = |input: &mut Option<Input>, ended: &mut Option<Decoder>| {
        if let Some(Input::Container(mut d)) = input.take() {
            d.end();
            *ended = Some(d);
        }
    };
    loop {
        tokio::select! {
            msg = socket.recv(), if open && input.is_some() => match msg {
                Some(Ok(Message::Binary(b))) => match input.as_mut() {
                    Some(Input::Pcm(p, tx)) => {
                        let x = p.push(&b);
                        if !x.is_empty() {
                            let _ = tx.send(x);
                        }
                    }
                    Some(Input::Container(d)) => {
                        if d.write(&b).is_err() {
                            end(&mut input, &mut ended);
                        }
                    }
                    None => {}
                },
                Some(Ok(Message::Text(t))) => {
                    let kind = serde_json::from_str::<serde_json::Value>(t.as_str()).ok()
                        .and_then(|v| v.get("type").and_then(|k| k.as_str()).map(str::to_string));
                    if matches!(kind.as_deref(), Some("end") | Some("stop") | Some("finish")) {
                        end(&mut input, &mut ended);
                        input = None;
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => {
                    open = false;
                    end(&mut input, &mut ended);
                    input = None;
                }
            },
            ev = ev_rx.recv() => match ev {
                Some(s) => {
                    if open && socket.send(Message::Text(s.into())).await.is_err() {
                        open = false;
                        end(&mut input, &mut ended);
                        input = None;
                    }
                }
                None => break,
            },
        }
    }
    drop(ended);
    if open {
        let _ = socket.send(Message::Close(None)).await;
    }
    app.m.streams_active.fetch_sub(1, Relaxed);
}
