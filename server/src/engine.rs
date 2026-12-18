//! Recognition: the loaded models (shared by every request), picking the language, files and live streams.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tinyasr::{Event, Files, Models, Options, Session, Transcription, Word, lid};

use crate::models::{self, Pack};
use crate::text::{self, Cue};

pub const SR: usize = 16_000;

/// A failure with what an API client needs: HTTP status, a stable code and a message for people.
#[derive(Debug)]
pub struct Error {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn bad(code: &'static str, message: impl Into<String>) -> Error {
        Error { status: 400, code, message: message.into() }
    }
    pub fn internal(message: impl Into<String>) -> Error {
        Error { status: 500, code: "internal", message: message.into() }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub struct Config {
    pub dir: PathBuf,
    /// The languages auto-detection chooses among (canonical codes, in order).
    pub langs: Vec<&'static str>,
    /// What auto-detection falls back to when it is unsure (a word or two of speech).
    pub default_lang: &'static str,
    /// How auto-detected Uzbek is written: uz-Latn, uz-Cyrl or uz-Latin-Russian (Russian words in Cyrillic).
    pub uz_variant: &'static str,
    /// CPU threads one recognition may use.
    pub threads: usize,
}

/// What to recognize in: one model and one or more of its languages (with several the recognizer picks the surest
/// for every piece, at that many times the cost).
#[derive(Clone)]
pub struct Choice {
    pub pack: &'static Pack,
    pub codes: Vec<&'static str>,
}

impl Choice {
    pub fn name(&self) -> String {
        self.codes.iter().map(|c| models::lang_name(c)).collect::<Vec<_>>().join(" / ")
    }

    /// The model writes Uzbek Latin Turkish style; we spell it the official way.
    fn uz_fix(&self) -> bool {
        self.pack.id == "uz" && self.codes.iter().any(|c| *c != "uz-Cyrl" && *c != "en")
    }
}

pub struct Engine {
    pub cfg: Config,
    packs: Mutex<HashMap<&'static str, Arc<Models>>>,
    lid: Mutex<Option<Arc<lid::Model>>>,
    loading: Mutex<()>,
}

pub struct FileOpts {
    pub choice: Option<Choice>,
    pub uz: &'static str,
    pub beam: usize,
    pub paragraphs: bool,
    pub official: bool,
}

pub struct Transcript {
    pub text: String,
    pub language: &'static str,
    pub duration: f32,
    pub processing_time: f32,
    pub words: Vec<Word>,
    pub segments: Vec<Cue>,
}

pub struct StreamOpts {
    pub choice: Option<Choice>,
    pub uz: &'static str,
    pub beam: usize,
    pub official: bool,
}

pub enum StreamEvent {
    Language(Choice),
    /// The words not final yet (they replace the previous Partial), and everything so far.
    Partial { open: String, all: String },
    /// A sentence became final.
    Sentence { text: String, start: f64, end: f64 },
    /// A pause: P(the speaker has finished).
    Eou(f32),
    Final { text: String, duration: f32 },
}

impl Engine {
    pub fn new(cfg: Config) -> Engine {
        Engine { cfg, packs: Mutex::new(HashMap::new()), lid: Mutex::new(None), loading: Mutex::new(()) }
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, Error> {
        let p = self.cfg.dir.join(name);
        fs::read(&p).map_err(|e| Error::internal(format!("model file missing: {}: {e} (run: sado pull)", p.display())))
    }

    /// The recognizer of `pack`, loaded on first use and shared from then on.
    pub fn models(&self, pack: &'static Pack) -> Result<Arc<Models>, Error> {
        if let Some(m) = self.packs.lock().unwrap().get(pack.id.as_str()) {
            return Ok(m.clone());
        }
        let _one = self.loading.lock().unwrap();
        if let Some(m) = self.packs.lock().unwrap().get(pack.id.as_str()) {
            return Ok(m.clone());
        }
        let asr = self.read(&pack.file)?;
        let vad = self.read("silero_vad.onnx")?;
        let mut m = Models::load(Files { asr: &asr, vad: &vad }).map_err(|e| Error::internal(format!("{}: {e}", pack.file)))?;
        let para = self.read("tinypar.tpar")?;
        m.set_para(Some(&para)).map_err(|e| Error::internal(format!("tinypar.tpar: {e}")))?;
        m.set_threads(self.cfg.threads);
        let m = Arc::new(m);
        self.packs.lock().unwrap().insert(pack.id.as_str(), m.clone());
        Ok(m)
    }

    pub fn loaded(&self, pack: &Pack) -> bool {
        self.packs.lock().unwrap().contains_key(pack.id.as_str())
    }

    fn lid(&self) -> Result<Arc<lid::Model>, Error> {
        let mut g = self.lid.lock().unwrap();
        if let Some(l) = g.as_ref() {
            return Ok(l.clone());
        }
        let mut l = lid::Model::from_bytes(&self.read("tinylid.bin")?).map_err(|e| Error::internal(format!("tinylid.bin: {e}")))?;
        l.set_vad(&self.read("silero_vad.onnx")?).map_err(|e| Error::internal(format!("silero_vad.onnx: {e}")))?;
        l.set_threads(self.cfg.threads);
        let l = Arc::new(l);
        *g = Some(l.clone());
        Ok(l)
    }

    /// Loads the language detector and the recognizers of the configured languages, so the first request is fast.
    pub fn preload(&self) -> Result<(), Error> {
        self.lid()?;
        for c in &self.cfg.langs {
            self.models(self.pack_for(c)?)?;
        }
        Ok(())
    }

    /// The installed pack to recognize `code` with.
    fn pack_for(&self, code: &'static str) -> Result<&'static Pack, Error> {
        let all = models::packs_with(code);
        all.iter().find(|p| models::installed(&self.cfg.dir, p)).copied().ok_or_else(|| Error {
            status: 400,
            code: "language_not_installed",
            message: format!(
                "{code} is not installed on this server; add it to SADO_LANGS or run: sado pull {}",
                all.first().map_or(code, |p| p.id.as_str())
            ),
        })
    }

    /// "auto" (None), or one or more languages of one model: "uz", "ru", "de", "ru,en".
    pub fn choice(&self, lang: &str) -> Result<Option<Choice>, Error> {
        let l = lang.trim();
        if l.is_empty() || l.eq_ignore_ascii_case("auto") {
            return Ok(None);
        }
        let codes = l
            .split(',')
            .map(|c| {
                models::canonical(c)
                    .ok_or_else(|| Error::bad("unknown_language", format!("unknown language: {c} (GET /v1/languages lists them)")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.pack_for(codes[0])?; // installed at all?
        let pack = models::packs_with(codes[0])
            .into_iter()
            .filter(|p| models::installed(&self.cfg.dir, p))
            .find(|p| codes.iter().all(|c| p.languages.iter().any(|x| x.code == *c)))
            .ok_or_else(|| Error::bad("languages_in_different_models", format!("{l}: these languages are in different models; pick one, or auto")))?;
        Ok(Some(Choice { pack, codes }))
    }

    /// How Uzbek is written when auto-detection finds it: "uz", "uz-cyrl", "uz-mix" (empty: the server's default).
    pub fn uz_variant(&self, v: &str) -> Result<&'static str, Error> {
        if v.trim().is_empty() {
            return Ok(self.cfg.uz_variant);
        }
        models::canonical(v)
            .filter(|c| c.starts_with("uz-"))
            .ok_or_else(|| Error::bad("bad_uz_variant", format!("uz: uz, uz-cyrl or uz-mix, not {v}")))
    }

    /// What to recognize in once `code` (canonical) is heard: Uzbek as asked, Russian with English and English with
    /// Russian when both are on (people mix them), else just it.
    fn auto_choice(&self, code: &'static str, uz: &'static str) -> Result<Choice, Error> {
        let code = if code.starts_with("uz-") { uz } else { code };
        let pack = self.pack_for(code)?;
        let mut codes = vec![code];
        if pack.id != "uz" {
            let on = |c: &str| self.cfg.langs.contains(&c) && pack.languages.iter().any(|l| l.code == c);
            if code != "en" && on("en") {
                codes.push("en");
            } else if code == "en" {
                if let Some(other) = self.cfg.langs.iter().find(|c| **c != "en" && on(c)) {
                    codes.push(other);
                }
            }
        }
        Ok(Choice { pack, codes })
    }

    /// The detector's code for a language: its base ("uz-Latn" -> "uz", "sr_latn" -> "sr"), if the detector knows it.
    fn lid_code(l: &lid::Model, code: &str) -> Option<String> {
        let base = code.split(['-', '_']).next().unwrap_or(code).to_ascii_lowercase();
        let tries: Vec<String> = match base.as_str() {
            "no" => vec!["no".into(), "nb".into(), "nn".into()],
            "yue" => vec!["yue".into(), "zh".into()],
            _ => vec![base],
        };
        tries.into_iter().find(|t| l.languages().iter().any(|x| x == t))
    }

    /// Which of `codes` is spoken in `audio`, and how sure the detector is
    /// (None when the detector knows fewer than two of them, or hears nothing).
    fn lid_pick(&self, audio: &[f32], codes: &[&'static str]) -> Result<Option<(&'static str, f32)>, Error> {
        let l = self.lid()?;
        let mut cands: Vec<(String, &'static str)> = Vec::new();
        for c in codes {
            if let Some(k) = Self::lid_code(&l, c) {
                if !cands.iter().any(|(x, _)| *x == k) {
                    cands.push((k, c));
                }
            }
        }
        if cands.len() < 2 {
            return Ok(None);
        }
        let speech = l.speech(audio).unwrap_or_default();
        let clip: &[f32] = if speech.len() >= SR { &speech } else { audio };
        let clip = &clip[..clip.len().min(30 * SR)];
        let probs = l.predict_parallel(clip, lid::Mode::Exact);
        let allowed: Vec<&str> = cands.iter().map(|(k, _)| k.as_str()).collect();
        let r = l.restrict(&probs, &allowed);
        Ok(l.top(&r, 1).into_iter().next().and_then(|(code, p)| cands.iter().find(|(k, _)| k == code).map(|(_, c)| (*c, p))))
    }

    /// The language of the speech in `audio` among the configured ones, and how sure the detector is.
    pub fn detect(&self, audio: &[f32], uz: &'static str) -> Result<(Choice, f32), Error> {
        match self.lid_pick(audio, &self.cfg.langs)? {
            // unsure (a word or two of speech): the default language
            Some((c, p)) if p >= 0.45 => Ok((self.auto_choice(c, uz)?, p)),
            Some((_, p)) => Ok((self.auto_choice(self.cfg.default_lang, uz)?, p)),
            None => Ok((self.auto_choice(self.cfg.default_lang, uz)?, 1.0)),
        }
    }

    /// A whole recording (16 kHz mono) to text.
    pub fn transcribe(&self, mut audio: Vec<f32>, o: &FileOpts) -> Result<Transcript, Error> {
        let t0 = Instant::now();
        if audio.len() < SR / 10 {
            return Err(Error::bad("empty_audio", "no audio in the file (or shorter than 0.1 s)"));
        }
        let duration = audio.len() as f32 / SR as f32;
        // 1 s of silence after the end: without it the last sentence may be taken as cut off
        audio.resize(audio.len() + SR, 0.0);
        let (choice, detected) = match &o.choice {
            Some(c) => (c.clone(), false),
            None => (self.detect(&audio, o.uz)?.0, true),
        };
        // the language to report: with several allowed, the detector's word (the recognizer may decode
        // English under the "ru" mark and still write English, so its own pick is no answer)
        let language = if choice.codes.len() == 1 || detected {
            choice.codes[0]
        } else {
            self.lid_pick(&audio, &choice.codes)?.map_or(choice.codes[0], |(c, _)| c)
        };
        let m = self.models(choice.pack)?;
        let mut tr = Transcription::new(&m, &audio, &choice.codes, o.beam.max(1));
        let fix = choice.uz_fix();
        let mut words: Vec<Word> = Vec::new();
        while let Some(mut piece) = tr.next() {
            if fix {
                text::fix_uz(&mut piece, o.official);
            }
            words.extend(piece);
        }
        drop(tr);
        let text = text::join(&words, o.paragraphs);
        let segments = text::subtitle_cues(&words);
        words.retain(|w| !text::is_break(w));
        Ok(Transcript { text, language, duration, processing_time: t0.elapsed().as_secs_f32(), words, segments })
    }

    /// A live stream: 16 kHz mono chunks from `rx` until it closes (or `max` of audio), events to `emit`.
    pub fn stream(&self, o: StreamOpts, rx: Receiver<Vec<f32>>, max: Duration, emit: &mut dyn FnMut(StreamEvent)) -> Result<(), Error> {
        let max_samples = (max.as_secs_f64() * SR as f64) as usize;
        let mut samples = 0usize;
        let next = |samples: &mut usize| -> Option<Vec<f32>> {
            if *samples >= max_samples {
                return None;
            }
            loop {
                match rx.recv_timeout(Duration::from_secs(30)) {
                    Ok(x) => {
                        *samples += x.len();
                        return Some(x);
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return None,
                }
            }
        };
        // which language: given, or heard from the first ~1.5 s of speech (at most 10 s of waiting)
        let (choice, early) = match o.choice {
            Some(c) => (c, Vec::new()),
            None => {
                let l = self.lid()?;
                let mut buf: Vec<f32> = Vec::new();
                let mut checked = 0;
                let mut ended = true;
                while let Some(x) = next(&mut samples) {
                    buf.extend(x);
                    if buf.len() - checked >= SR / 4 {
                        checked = buf.len();
                        if l.speech(&buf).map_or(0, |s| s.len()) >= SR * 3 / 2 || buf.len() >= 10 * SR {
                            ended = false;
                            break;
                        }
                    }
                }
                let speech = l.speech(&buf).map_or(0, |s| s.len());
                if ended && speech < SR / 3 {
                    emit(StreamEvent::Final { text: String::new(), duration: samples as f32 / SR as f32 });
                    return Ok(());
                }
                let c = if speech < SR / 3 { self.auto_choice(self.cfg.default_lang, o.uz)? } else { self.detect(&buf, o.uz)?.0 };
                (c, buf)
            }
        };
        emit(StreamEvent::Language(choice.clone()));
        let m = self.models(choice.pack)?;
        let t0 = Instant::now();
        let opt = Options {
            start_lang: choice.codes[0].to_string(),
            clock: Some(Box::new(move || t0.elapsed().as_secs_f64())),
            beam: o.beam.max(1),
            ..Default::default()
        };
        let mut s = Session::new(&m, &choice.codes, opt);
        let fix = choice.uz_fix();
        let mut st = Live { committed: Vec::new(), open: Vec::new(), tail: Vec::new(), shown: String::new() };
        let feed = |evs: Vec<Event>, st: &mut Live, emit: &mut dyn FnMut(StreamEvent)| {
            for e in evs {
                match e {
                    Event::Commit(mut ws) => {
                        if fix {
                            text::fix_uz(&mut ws, o.official);
                        }
                        let ws: Vec<Word> = ws.into_iter().filter(|w| !text::is_break(w)).collect();
                        if let (Some(a), Some(b)) = (ws.first(), ws.last()) {
                            emit(StreamEvent::Sentence { text: text::join(&ws, false), start: text::round2(a.start), end: text::round2(b.end) });
                        }
                        st.committed.extend(ws);
                        st.open.clear();
                        st.tail.clear();
                    }
                    Event::Partial { open: mut a, tail: mut b } => {
                        if fix {
                            text::fix_uz(&mut a, o.official);
                            text::fix_uz(&mut b, o.official);
                        }
                        st.open = a;
                        st.tail = b;
                    }
                    Event::Eou { p, .. } => emit(StreamEvent::Eou(p)),
                    _ => {}
                }
            }
            let t = st.text();
            if t != st.shown {
                let open: Vec<Word> = st.open.iter().chain(&st.tail).cloned().collect();
                emit(StreamEvent::Partial { open: text::join(&open, false), all: t.clone() });
                st.shown = t;
            }
        };
        if !early.is_empty() {
            feed(s.push(&early), &mut st, emit);
        }
        while let Some(x) = next(&mut samples) {
            feed(s.push(&x), &mut st, emit);
        }
        // 1 s of silence before the end: the last word is written only once the model has heard some
        feed(s.push(&vec![0.0; SR]), &mut st, emit);
        feed(s.finish(), &mut st, emit);
        // what finish leaves open is final too
        let mut all = std::mem::take(&mut st.committed);
        all.append(&mut st.open);
        all.append(&mut st.tail);
        emit(StreamEvent::Final { text: text::join(&all, false), duration: samples as f32 / SR as f32 });
        Ok(())
    }
}

struct Live {
    committed: Vec<Word>,
    open: Vec<Word>,
    tail: Vec<Word>,
    shown: String,
}

impl Live {
    fn text(&self) -> String {
        let all: Vec<Word> = self.committed.iter().chain(&self.open).chain(&self.tail).filter(|w| !text::is_break(w)).cloned().collect();
        text::join(&all, false)
    }
}
