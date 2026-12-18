//! The model files: which exist (models.json, pinned to one tinyasr commit), which are on disk, and downloading them.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct Manifest {
    pub source: String,
    pub commit: String,
    pub url: String,
    pub aux: Vec<FileRef>,
    pub packs: Vec<Pack>,
}

#[derive(Deserialize)]
pub struct FileRef {
    pub file: String,
    pub gz_size: u64,
    pub git_sha1: String,
}

/// One recognizer file and the languages it knows.
#[derive(Deserialize)]
pub struct Pack {
    pub id: String,
    pub file: String,
    pub gz_size: u64,
    pub git_sha1: String,
    pub languages: Vec<LangRef>,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct LangRef {
    pub code: String,
    pub name: String,
}

pub fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(|| serde_json::from_str(include_str!("../models.json")).expect("models.json"))
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    manifest().packs.iter().find(|p| p.id.eq_ignore_ascii_case(id))
}

/// SADO_MODELS, else `models` next to the executable's folder (bin/sado -> models), else ~/.local/share/sado/models.
pub fn model_dir() -> PathBuf {
    if let Some(d) = env::var_os("SADO_MODELS").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(d) = env::current_exe().ok().and_then(|e| fs::canonicalize(e).ok()).and_then(|e| {
        let d = e.parent()?.parent()?.join("models");
        d.join("silero_vad.onnx").exists().then_some(d)
    }) {
        return d;
    }
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    data.join("sado/models")
}

/// Names people type for a model language (any case).
const ALIASES: &[(&str, &str)] = &[
    ("uz", "uz-Latn"),
    ("uz-latin", "uz-Latn"),
    ("lotin", "uz-Latn"),
    ("uzk", "uz-Cyrl"),
    ("kirill", "uz-Cyrl"),
    ("uz-mix", "uz-Latin-Russian"),
    ("uz-ru", "uz-Latin-Russian"),
    ("aralash", "uz-Latin-Russian"),
    ("sr-latn", "sr_latn"),
    ("sr-cyrl", "sr"),
    ("no", "no-Bokmål"),
    ("nb", "no-Bokmål"),
    ("no-bokmal", "no-Bokmål"),
    ("nn", "no-Nynorsk"),
    ("ku", "ku-Kurmanji"),
    ("kmr", "ku-Kurmanji"),
    ("ckb", "ku-Sorani"),
    ("zh", "zh-Hans"),
    ("zh-cn", "zh-Hans"),
    ("zh-tw", "zh-Hant"),
    ("zh-hk", "zh-Hant"),
];

/// The model's own code for what someone typed ("uz" -> "uz-Latn", "DE" -> "de"); None: no model has it.
pub fn canonical(code: &str) -> Option<&'static str> {
    let c = code.trim();
    if let Some((_, to)) = ALIASES.iter().find(|(a, _)| a.eq_ignore_ascii_case(c)) {
        return all_codes().find(|x| x == to);
    }
    all_codes().find(|x| x.eq_ignore_ascii_case(c))
}

fn all_codes() -> impl Iterator<Item = &'static str> {
    manifest().packs.iter().flat_map(|p| p.languages.iter().map(|l| l.code.as_str()))
}

pub fn lang_name(code: &str) -> &'static str {
    manifest().packs.iter().flat_map(|p| &p.languages).find(|l| l.code == code).map_or("", |l| l.name.as_str())
}

/// The packs with this (canonical) language, the preferred first: the pack named after it ("fa" before "en-fa"),
/// en-ru-uk for English, then the manifest's order.
pub fn packs_with(code: &str) -> Vec<&'static Pack> {
    let mut v: Vec<&Pack> = manifest().packs.iter().filter(|p| p.languages.iter().any(|l| l.code == code)).collect();
    let rank = |p: &Pack| {
        if p.id == code {
            0
        } else if p.id == "en-ru-uk" {
            1
        } else {
            2
        }
    };
    v.sort_by_key(|p| rank(p));
    v
}

pub fn installed(dir: &Path, p: &Pack) -> bool {
    dir.join(&p.file).is_file()
}

pub fn aux_installed(dir: &Path) -> bool {
    manifest().aux.iter().all(|a| dir.join(&a.file).is_file())
}

/// What `sado pull` / SADO_LANGS name: language codes, pack ids or "all", comma or space separated.
pub fn resolve(names: &[String]) -> Result<Vec<&'static Pack>, String> {
    let mut out: Vec<&Pack> = Vec::new();
    for n in names.iter().flat_map(|n| n.split([',', ' '])).map(str::trim).filter(|n| !n.is_empty()) {
        let found: Vec<&Pack> = if n.eq_ignore_ascii_case("all") {
            manifest().packs.iter().collect()
        } else if let Some(p) = pack(n) {
            vec![p]
        } else if let Some(c) = canonical(n) {
            packs_with(c).into_iter().take(1).collect()
        } else {
            return Err(format!("unknown language or model: {n} (see: sado langs)"));
        };
        for p in found {
            if !out.iter().any(|q| q.id == p.id) {
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// Downloads what is missing of the helper files and `packs` into `dir`, checking each against the manifest.
pub fn pull(dir: &Path, packs: &[&Pack], log: &dyn Fn(&str)) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let m = manifest();
    let mut todo: Vec<(&str, u64, &str)> = Vec::new();
    for a in &m.aux {
        todo.push((&a.file, a.gz_size, &a.git_sha1));
    }
    for p in packs {
        todo.push((&p.file, p.gz_size, &p.git_sha1));
    }
    let base = env::var("SADO_MODELS_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| m.url.clone());
    let base = if base.ends_with('/') { base } else { format!("{base}/") };
    for (file, size, sha) in todo {
        let dest = dir.join(file);
        if dest.is_file() {
            continue;
        }
        log(&format!("downloading {file} ({:.1} MB)", size as f64 / 1e6));
        let url = format!("{base}{file}.gz");
        let mut tries = 0;
        loop {
            match download(&url, size, sha, &dest) {
                Ok(()) => break,
                Err(e) if tries < 4 => {
                    tries += 1;
                    log(&format!("{file}: {e}; retrying ({tries}/4)"));
                    std::thread::sleep(std::time::Duration::from_secs(2 * tries));
                }
                Err(e) => return Err(format!("{file}: {e}")),
            }
        }
    }
    Ok(())
}

/// Reads through to the hasher: the git blob id of the compressed file is checked once it has all been read.
struct Hashing<R> {
    inner: R,
    sha: sha1_smol::Sha1,
    n: u64,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.sha.update(&buf[..k]);
        self.n += k as u64;
        Ok(k)
    }
}

fn download(url: &str, size: u64, git_sha1: &str, dest: &Path) -> Result<(), String> {
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(20))
        .timeout_read(std::time::Duration::from_secs(60))
        .user_agent(concat!("sado/", env!("CARGO_PKG_VERSION")))
        .build()
        .get(url)
        .call()
        .map_err(|e| e.to_string())?;
    let mut sha = sha1_smol::Sha1::new();
    sha.update(format!("blob {size}\0").as_bytes());
    let mut src = Hashing { inner: resp.into_reader(), sha, n: 0 };
    let tmp = dest.with_extension("part");
    let res = (|| -> Result<(), String> {
        let mut out = io::BufWriter::new(fs::File::create(&tmp).map_err(|e| e.to_string())?);
        {
            let mut gz = flate2::read::GzDecoder::new(&mut src);
            io::copy(&mut gz, &mut out).map_err(|e| format!("download or unpack: {e}"))?;
        }
        io::copy(&mut src, &mut io::sink()).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
        if src.n != size {
            return Err(format!("got {} bytes, expected {size}", src.n));
        }
        let got = src.sha.digest().to_string();
        if got != git_sha1 {
            return Err(format!("checksum mismatch ({got}, expected {git_sha1})"));
        }
        fs::rename(&tmp, dest).map_err(|e| e.to_string())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(canonical("UZ"), Some("uz-Latn"));
        assert_eq!(canonical("uz-mix"), Some("uz-Latin-Russian"));
        assert_eq!(canonical("de"), Some("de"));
        assert_eq!(canonical("no"), Some("no-Bokmål"));
        assert_eq!(canonical("xx"), None);
        assert_eq!(packs_with("en")[0].id, "en-ru-uk");
        assert_eq!(packs_with("fa")[0].id, "fa");
        let r = resolve(&["uz,ru".into(), "en".into(), "de".into()]).unwrap();
        assert_eq!(r.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["uz", "en-ru-uk", "fr-de"]);
        assert!(resolve(&["klingon".into()]).is_err());
    }
}
