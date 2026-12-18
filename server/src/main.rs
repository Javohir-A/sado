//! sado: self-hosted speech-to-text on top of tinyasr (https://github.com/dkaraush/tinyasr).
//! `sado serve` is the HTTP / WebSocket server; the other commands manage models and transcribe files locally.

mod audio;
mod engine;
mod http;
mod models;
mod text;

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use engine::{Config, Engine, FileOpts, StreamEvent, StreamOpts};

const HELP: &str = "\
sado: self-hosted speech-to-text (Uzbek, Russian, English and 70+ more languages), offline, on top of tinyasr

Usage:
  sado serve [--addr HOST:PORT]     run the HTTP/WebSocket API (default 0.0.0.0:7272)
  sado pull [LANG|MODEL|all ...]    download models (default: SADO_LANGS, else uz,ru,en)
  sado langs                        languages, their models and what is installed
  sado FILE...                      transcribe audio/video files (ogg, mp3, m4a, wav, mp4, ...)
  sado stream                       16 kHz mono f32le on stdin -> JSON lines on stdout (for apps)
  sado key                          print a new random API key (for SADO_API_KEYS)
  sado health [URL]                 exit 0 if the server answers (for Docker HEALTHCHECK)
  sado version

Options for FILE and stream:
  -l, --lang LANG       auto (default) | uz | uz-cyrl | uz-mix | ru | en | de | ... | ru,en (languages of one model)
      --uz VARIANT      how auto-detected Uzbek is written: uz-mix (default: Latin, Russian words in Cyrillic) | uz | uz-cyrl
  -f, --format F        text (default) | json | srt | vtt | time
  -o, --out FILE        write the result to a file
  -b, --beam N          accuracy vs speed: 4 (default), 1 = fastest
      --no-para         no paragraphs (one line)
      --apostrophe official   Uzbek oʻ gʻ with U+02BB (default: plain ')
  -t, --threads N       CPU threads per transcription
  -q, --quiet           no progress messages

Environment (server):
  SADO_LANGS=uz,ru,en         languages to download, load and auto-detect among
  SADO_MODELS=DIR             model folder (default ~/.local/share/sado/models; Docker: /models)
  SADO_API_KEYS=k1,k2         require one of these keys (Authorization: Bearer KEY); empty = open
  SADO_ADDR=0.0.0.0:7272      listen address
  more: see the README (SADO_MAX_JOBS, SADO_MAX_STREAMS, SADO_MAX_UPLOAD_MB, ...)
";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run(args) {
        eprintln!("sado: {e}");
        std::process::exit(1);
    }
}

fn env_str(k: &str) -> Option<String> {
    env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn env_num<T: std::str::FromStr>(k: &str, default: T) -> Result<T, String> {
    match env_str(k) {
        Some(v) => v.parse().map_err(|_| format!("{k}: a number, not {v}")),
        None => Ok(default),
    }
}

fn env_bool(k: &str, default: bool) -> bool {
    match env_str(k).map(|v| v.to_ascii_lowercase()) {
        Some(v) => matches!(v.as_str(), "1" | "true" | "yes" | "on"),
        None => default,
    }
}

fn cpus() -> usize {
    // Apple silicon: the performance cores (the efficiency ones only slow a pass down)
    if cfg!(target_os = "macos") {
        if let Some(n) = Command::new("sysctl")
            .args(["-n", "hw.perflevel0.physicalcpu"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
        {
            return n;
        }
    }
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// SADO_LANGS: language codes and model ids.
fn lang_spec() -> String {
    env_str("SADO_LANGS").unwrap_or_else(|| "uz,ru,en".into())
}

/// The languages auto-detection chooses among: every language named, and every language of a model named.
fn enabled_langs(spec: &str) -> Result<Vec<&'static str>, String> {
    let mut out: Vec<&'static str> = Vec::new();
    for t in spec.split([',', ' ']).map(str::trim).filter(|t| !t.is_empty()) {
        let codes: Vec<&'static str> = if t.eq_ignore_ascii_case("all") {
            models::manifest().packs.iter().flat_map(|p| p.languages.iter().map(|l| l.code.as_str())).collect()
        } else if let Some(c) = models::canonical(t) {
            vec![c]
        } else if let Some(p) = models::pack(t) {
            p.languages.iter().map(|l| l.code.as_str()).collect()
        } else {
            return Err(format!("SADO_LANGS: unknown language or model: {t} (sado langs)"));
        };
        for c in codes {
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    if out.is_empty() {
        return Err("SADO_LANGS is empty".into());
    }
    Ok(out)
}

fn config(threads: Option<usize>) -> Result<Config, String> {
    let langs = enabled_langs(&lang_spec())?;
    let default_lang = match env_str("SADO_DEFAULT_LANG") {
        Some(d) => models::canonical(&d).ok_or_else(|| format!("SADO_DEFAULT_LANG: unknown language {d}"))?,
        None => langs[0],
    };
    let uz_variant = match env_str("SADO_UZ") {
        Some(v) => models::canonical(&v).filter(|c| c.starts_with("uz-")).ok_or_else(|| format!("SADO_UZ: uz, uz-cyrl or uz-mix, not {v}"))?,
        None => "uz-Latin-Russian",
    };
    let threads = match threads {
        Some(t) => t,
        None => env_num("SADO_THREADS", cpus().min(4))?,
    };
    Ok(Config { dir: models::model_dir(), langs, default_lang, uz_variant, threads: threads.max(1) })
}

fn log(msg: &str) {
    eprintln!("sado: {msg}");
}

/// Downloads the models SADO_LANGS needs that are not on disk yet.
fn ensure_models(dir: &std::path::Path, auto: bool) -> Result<(), String> {
    let packs = models::resolve(&[lang_spec()])?;
    let missing = !models::aux_installed(dir) || packs.iter().any(|p| !models::installed(dir, p));
    if !missing {
        return Ok(());
    }
    if !auto {
        return Err(format!("models missing in {} (run: sado pull, or set SADO_AUTO_PULL=true)", dir.display()));
    }
    log(&format!("downloading models into {}", dir.display()));
    models::pull(dir, &packs, &log)
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut it = args.into_iter().peekable();
    match it.peek().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        Some("version" | "--version" | "-V") => {
            let m = models::manifest();
            println!("sado {} (models: {} @ {})", env!("CARGO_PKG_VERSION"), m.source, &m.commit[..12]);
            Ok(())
        }
        Some("serve") => {
            it.next();
            serve(it.collect())
        }
        Some("pull") => {
            it.next();
            let names: Vec<String> = it.collect();
            let names = if names.is_empty() { vec![lang_spec()] } else { names };
            let packs = models::resolve(&names)?;
            let dir = models::model_dir();
            models::pull(&dir, &packs, &log)?;
            log(&format!("ready: {} in {}", packs.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", "), dir.display()));
            Ok(())
        }
        Some("langs" | "languages" | "models") => {
            langs();
            Ok(())
        }
        Some("key") => {
            println!("sado_{}", random_hex(24)?);
            Ok(())
        }
        Some("health") => {
            it.next();
            let url = it.next().unwrap_or_else(|| {
                let addr = env_str("SADO_ADDR").unwrap_or_else(|| "0.0.0.0:7272".into());
                let port = addr.rsplit(':').next().unwrap_or("7272").to_string();
                format!("http://127.0.0.1:{port}/healthz")
            });
            let r = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build().get(&url).call();
            match r {
                Ok(_) => Ok(()),
                Err(e) => Err(format!("{url}: {e}")),
            }
        }
        _ => files(it.collect()),
    }
}

fn random_hex(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn langs() {
    let dir = models::model_dir();
    let enabled = enabled_langs(&lang_spec()).unwrap_or_default();
    println!("{:<18} {:<52} {:<20} {}", "LANG", "NAME", "MODEL", "STATUS");
    let mut seen: Vec<&str> = Vec::new();
    for p in &models::manifest().packs {
        for l in &p.languages {
            if seen.contains(&l.code.as_str()) {
                continue;
            }
            seen.push(&l.code);
            let with = models::packs_with(&l.code);
            let best = with.iter().find(|q| models::installed(&dir, q)).or(with.first()).unwrap();
            let st = match (models::installed(&dir, best), enabled.contains(&l.code.as_str())) {
                (true, true) => "installed, auto-detect",
                (true, false) => "installed",
                (false, _) => "-",
            };
            println!("{:<18} {:<52} {:<20} {}", l.code, l.name, best.id, st);
        }
    }
    println!("\nShort names: uz (= uz-Latn), uz-cyrl, uz-mix (= uz-Latin-Russian), zh, no, ku, sr-latn.");
    println!("Install more: sado pull de tr   (or SADO_LANGS=uz,ru,en,de,tr for the server)");
    println!("Models: {}", dir.display());
}

// ---------- server ----------

fn serve(args: Vec<String>) -> Result<(), String> {
    let mut addr = env_str("SADO_ADDR").unwrap_or_else(|| "0.0.0.0:7272".into());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--addr" | "-a" => addr = it.next().ok_or("--addr needs HOST:PORT")?,
            o => return Err(format!("serve: unknown option {o}")),
        }
    }
    let addr: SocketAddr = addr.parse().map_err(|_| format!("bad address {addr} (HOST:PORT, e.g. 0.0.0.0:7272)"))?;
    let cfg = config(None)?;
    ensure_models(&cfg.dir, env_bool("SADO_AUTO_PULL", true))?;
    let cpus = cpus();
    let threads = cfg.threads;
    let keys: Vec<String> = env_str("SADO_API_KEYS").map(|k| k.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    let s = http::Settings {
        max_jobs: env_num("SADO_MAX_JOBS", (cpus / threads).max(1))?,
        max_streams: env_num("SADO_MAX_STREAMS", cpus * 2)?,
        max_upload: env_num::<u64>("SADO_MAX_UPLOAD_MB", 500)? * 1_000_000,
        max_audio_secs: env_num::<u64>("SADO_MAX_AUDIO_MINUTES", 240)? * 60,
        max_stream_secs: env_num::<u64>("SADO_MAX_STREAM_MINUTES", 120)? * 60,
        queue_timeout: Duration::from_secs(env_num("SADO_QUEUE_TIMEOUT", 120)?),
        allow_private_urls: env_bool("SADO_ALLOW_PRIVATE_URLS", false),
        cors: match env_str("SADO_CORS_ORIGIN").as_deref() {
            Some("off" | "none" | "false") => None,
            Some(o) => Some(o.to_string()),
            None => Some("*".into()),
        },
        api_keys: keys,
    };
    if s.api_keys.is_empty() {
        log("WARNING: SADO_API_KEYS is not set, anyone who can reach this port can use it");
    }
    log(&format!(
        "languages: {} (auto-detect), default {}; {} thread(s) per job, {} job(s) at once, {} live stream(s)",
        cfg.langs.join(", "),
        cfg.default_lang,
        threads,
        s.max_jobs,
        s.max_streams
    ));
    let engine = Arc::new(Engine::new(cfg));
    engine.preload().map_err(|e| e.message)?;
    log("models loaded");
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(http::serve(addr, engine, s))
        .map_err(|e| format!("{addr}: {e}"))
}

// ---------- files and stdin streams ----------

struct Cli {
    lang: String,
    uz: String,
    format: String,
    out: Option<PathBuf>,
    beam: usize,
    para: bool,
    official: bool,
    threads: Option<usize>,
    quiet: bool,
    stream: bool,
    files: Vec<PathBuf>,
}

fn files(args: Vec<String>) -> Result<(), String> {
    let mut o = Cli {
        lang: "auto".into(),
        uz: String::new(),
        format: "text".into(),
        out: None,
        beam: 4,
        para: true,
        official: false,
        threads: None,
        quiet: false,
        stream: false,
        files: Vec::new(),
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match a.as_str() {
            "-l" | "--lang" => o.lang = val("--lang")?,
            "--uz" => o.uz = val("--uz")?,
            "-f" | "--format" => o.format = val("--format")?,
            "-o" | "--out" => o.out = Some(PathBuf::from(val("--out")?)),
            "-b" | "--beam" => o.beam = val("--beam")?.parse().map_err(|_| "--beam: a number")?,
            "--no-para" => o.para = false,
            "--apostrophe" | "--uz-apos" => o.official = val("--apostrophe")?.eq_ignore_ascii_case("official"),
            "-t" | "--threads" => o.threads = Some(val("--threads")?.parse().map_err(|_| "--threads: a number")?),
            "-q" | "--quiet" => o.quiet = true,
            "stream" if o.files.is_empty() => o.stream = true,
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("unknown option {s} (sado --help)")),
            _ => o.files.push(PathBuf::from(a)),
        }
    }
    let cfg = config(o.threads)?;
    ensure_models(&cfg.dir, true)?;
    let engine = Engine::new(cfg);
    let choice = engine.choice(&o.lang).map_err(|e| e.message)?;
    let uz = engine.uz_variant(&o.uz).map_err(|e| e.message)?;
    if o.stream {
        return stdin_stream(&engine, StreamOpts { choice, uz, beam: o.beam, official: o.official });
    }
    if o.files.is_empty() {
        print!("{HELP}");
        return Ok(());
    }
    if o.out.is_some() && o.files.len() > 1 {
        return Err("--out takes one file".into());
    }
    let opts = FileOpts { choice, uz, beam: o.beam, paragraphs: o.para, official: o.official };
    let mut failed = 0;
    for f in &o.files {
        let res = audio::decode_file(f, 24 * 3600).and_then(|a| engine.transcribe(a, &opts));
        let t = match res {
            Ok(t) => t,
            Err(e) => {
                eprintln!("sado: {}: {}", f.display(), e.message);
                failed += 1;
                continue;
            }
        };
        if !o.quiet {
            eprintln!(
                "sado: {}: {}, {} audio in {:.1} s ({:.0}x real time)",
                f.display(),
                models::lang_name(t.language),
                text::clock(t.duration),
                t.processing_time,
                t.duration / t.processing_time.max(1e-3)
            );
        }
        let out = match o.format.as_str() {
            "text" | "txt" => format!("{}\n", t.text),
            "time" => text::timed(&t.words),
            "srt" => text::srt(&t.segments),
            "vtt" => text::vtt(&t.segments),
            "json" => {
                let words: Vec<serde_json::Value> =
                    t.words.iter().map(|w| serde_json::json!({"text": w.text, "start": text::round2(w.start), "end": text::round2(w.end)})).collect();
                format!(
                    "{}\n",
                    serde_json::json!({"text": t.text, "language": t.language, "duration": text::round2(t.duration), "segments": t.segments, "words": words})
                )
            }
            f => return Err(format!("unknown format {f}: text, json, srt, vtt or time")),
        };
        match &o.out {
            Some(dest) => fs::write(dest, &out).map_err(|e| format!("{}: {e}", dest.display()))?,
            None => {
                if o.files.len() > 1 && o.format != "json" {
                    println!("── {} ──", f.display());
                }
                print!("{out}");
            }
        }
    }
    if failed > 0 {
        return Err(format!("{failed} file(s) failed"));
    }
    Ok(())
}

/// For desktop apps: audio on stdin as it is recorded; a JSON line on stdout each time the text changes:
/// {"lang":"name"} once, {"t":"text so far"}, {"eou":"0.83"} at a pause, {"final":"..."} after stdin ends.
fn stdin_stream(engine: &Engine, opts: StreamOpts) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 6400];
        let mut rem: Vec<u8> = Vec::new();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    rem.extend_from_slice(&buf[..n]);
                    let whole = rem.len() / 4 * 4;
                    if whole > 0 {
                        if tx.send(audio::f32le(&rem[..whole])).is_err() {
                            break;
                        }
                        rem.drain(..whole);
                    }
                }
            }
        }
    });
    let mut out = io::stdout();
    let mut line = |k: &str, v: serde_json::Value| {
        let _ = writeln!(out, "{}", serde_json::json!({ k: v }));
        let _ = out.flush();
    };
    let mut emit = |e: StreamEvent| match e {
        StreamEvent::Language(c) => line("lang", c.name().into()),
        StreamEvent::Partial { all, .. } => line("t", all.into()),
        StreamEvent::Eou(p) => line("eou", format!("{p:.2}").into()),
        StreamEvent::Final { text, .. } => line("final", text.into()),
        StreamEvent::Sentence { .. } => {}
    };
    engine.stream(opts, rx, Duration::from_secs(24 * 3600), &mut emit).map_err(|e| e.message)
}
