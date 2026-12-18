//! Audio in: any file through ffmpeg, raw PCM from live streams, and downloads of audio by URL.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::engine::{Error, SR};

pub fn ffmpeg() -> String {
    if let Ok(p) = env::var("SADO_FFMPEG") {
        if !p.is_empty() {
            return p;
        }
    }
    for p in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
        if Path::new(p).exists() {
            return p.into();
        }
    }
    "ffmpeg".into()
}

/// Any audio or video file as 16 kHz mono f32 (at most `max_secs`), through ffmpeg.
pub fn decode_file(path: &Path, max_secs: u64) -> Result<Vec<f32>, Error> {
    let out = Command::new(ffmpeg())
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-t", &max_secs.to_string(), "-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::internal(format!("ffmpeg did not start ({e}); install ffmpeg or set SADO_FFMPEG")))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let msg = msg.trim().lines().last().unwrap_or("").to_string();
        return Err(Error::bad("unreadable_audio", format!("could not read the audio: {msg}")));
    }
    Ok(f32le(&out.stdout))
}

pub fn f32le(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

pub fn s16le(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
}

/// A temporary file, removed when dropped.
pub struct TempFile(pub PathBuf);

impl TempFile {
    pub fn new(ext: &str) -> TempFile {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = format!("sado-{}-{n}{ext}", std::process::id());
        TempFile(env::temp_dir().join(name))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Raw PCM bytes of a live stream to 16 kHz f32: 16-bit or 32-bit float little-endian, any sample rate, mono.
pub struct Pcm {
    float: bool,
    rate: u32,
    rem: Vec<u8>,
    // linear resampling: position of the next output sample in input samples, and the last input sample
    pos: f64,
    last: f32,
}

impl Pcm {
    pub fn new(float: bool, rate: u32) -> Pcm {
        Pcm { float, rate, rem: Vec::new(), pos: 0.0, last: 0.0 }
    }

    pub fn push(&mut self, b: &[u8]) -> Vec<f32> {
        self.rem.extend_from_slice(b);
        let w = if self.float { 4 } else { 2 };
        let whole = self.rem.len() / w * w;
        let x = if self.float { f32le(&self.rem[..whole]) } else { s16le(&self.rem[..whole]) };
        self.rem.drain(..whole);
        self.resample(x)
    }

    fn resample(&mut self, x: Vec<f32>) -> Vec<f32> {
        if self.rate == SR as u32 || x.is_empty() {
            return x;
        }
        let step = self.rate as f64 / SR as f64;
        let mut out = Vec::with_capacity((x.len() as f64 / step) as usize + 2);
        // input index -1 is `last` (the previous chunk's final sample)
        let at = |i: isize| if i < 0 { self.last } else { x[i as usize] };
        while self.pos <= x.len() as f64 - 1.0 {
            let i = self.pos.floor() as isize;
            let f = (self.pos - i as f64) as f32;
            let s0 = at(i);
            let s1 = if f == 0.0 { s0 } else { at(i + 1) };
            out.push(s0 + (s1 - s0) * f);
            self.pos += step;
        }
        self.pos -= x.len() as f64;
        self.last = *x.last().unwrap();
        out
    }
}

/// A live stream in a container (webm/opus from a browser, ogg, mp3, ...) decoded by an ffmpeg child: bytes go in
/// with `write`, 16 kHz f32 chunks come out on the reader thread.
pub struct Decoder {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Decoder {
    pub fn start(mut on_audio: impl FnMut(Vec<f32>) -> bool + Send + 'static) -> Result<Decoder, Error> {
        let mut child = Command::new(ffmpeg())
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-fflags", "nobuffer", "-i", "pipe:0"])
            .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::internal(format!("ffmpeg did not start ({e})")))?;
        let mut out = child.stdout.take().unwrap();
        let stdin = child.stdin.take();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 6400];
            let mut rem: Vec<u8> = Vec::new();
            loop {
                match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        rem.extend_from_slice(&buf[..n]);
                        let whole = rem.len() / 4 * 4;
                        if whole > 0 {
                            let x = f32le(&rem[..whole]);
                            rem.drain(..whole);
                            if !on_audio(x) {
                                break;
                            }
                        }
                    }
                }
            }
        });
        Ok(Decoder { child, stdin })
    }

    pub fn write(&mut self, b: &[u8]) -> io::Result<()> {
        match self.stdin.as_mut() {
            Some(s) => s.write_all(b),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// No more input: ffmpeg flushes what it has and exits, which ends the reader thread.
    pub fn end(&mut self) {
        self.stdin = None;
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Addresses a server-side download must not reach unless SADO_ALLOW_PRIVATE_URLS is on: loopback, private
/// networks, link-local (cloud metadata), and the like.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || o[0] >= 224
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let s = v.segments();
            v.is_loopback() || v.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || v.is_multicast()
        }
    }
}

/// Downloads `url` (http/https) into a temporary file, at most `max_bytes`.
pub fn fetch(url: &str, max_bytes: u64, allow_private: bool) -> Result<TempFile, Error> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(Error::bad("bad_url", "url must start with http:// or https://"));
    }
    let resolver = move |addr: &str| -> io::Result<Vec<SocketAddr>> {
        let all: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
        let ok: Vec<SocketAddr> = all.into_iter().filter(|a| allow_private || !is_private(a.ip())).collect();
        if ok.is_empty() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "address not allowed (private network)"));
        }
        Ok(ok)
    };
    let agent = ureq::AgentBuilder::new()
        .resolver(resolver)
        .redirects(5)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("sado/", env!("CARGO_PKG_VERSION")))
        .build();
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => Error::bad("url_failed", format!("the url answered HTTP {code}")),
        ureq::Error::Transport(t) if t.to_string().contains("not allowed") => Error::bad(
            "url_not_allowed",
            "the url points to a private or local network address; set SADO_ALLOW_PRIVATE_URLS=true to allow it",
        ),
        ureq::Error::Transport(t) => Error::bad("url_failed", format!("could not download the url: {t}")),
    })?;
    let ext = Path::new(resp.get_url().split(['?', '#']).next().unwrap_or(""))
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 5)
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let tmp = TempFile::new(&ext);
    let mut f = fs::File::create(&tmp.0).map_err(|e| Error::internal(e.to_string()))?;
    let n = io::copy(&mut resp.into_reader().take(max_bytes + 1), &mut f).map_err(|e| Error::bad("url_failed", e.to_string()))?;
    if n > max_bytes {
        return Err(Error { status: 413, code: "too_large", message: format!("the file is larger than {} MB", max_bytes / 1_000_000) });
    }
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm() {
        let mut p = Pcm::new(false, 16000);
        let b: Vec<u8> = [0i16, 16384, -32768].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(p.push(&b[..3]), vec![0.0]);
        assert_eq!(p.push(&b[3..]), vec![0.5, -1.0]);
        // 48 kHz -> 16 kHz: a third as many samples, also across chunks
        let mut p = Pcm::new(true, 48000);
        let x: Vec<u8> = (0..4800).flat_map(|i| (i as f32 / 4800.0).to_le_bytes()).collect();
        let n: usize = x.chunks(4 * 333).map(|c| p.push(c).len()).sum();
        assert!((1599..=1601).contains(&n), "{n}");
    }

    #[test]
    fn private() {
        for a in ["127.0.0.1", "10.1.2.3", "192.168.1.1", "169.254.169.254", "100.64.0.1", "::1", "fd00::1", "::ffff:10.0.0.1"] {
            assert!(is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "1.1.1.1", "2606:4700::1111"] {
            assert!(!is_private(a.parse().unwrap()), "{a}");
        }
    }
}
