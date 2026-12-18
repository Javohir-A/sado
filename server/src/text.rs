//! Turning recognized words into text: spacing, Uzbek spelling, timed lines and the output formats.

use tinyasr::Word;

/// A "\n" / "\n\n" word: tinypar's line or paragraph break.
pub fn is_break(w: &Word) -> bool {
    !w.text.is_empty() && w.text.chars().all(|c| c == '\n')
}

/// Appends a word the way tinyasr means it: a space before it unless `join`; break words end the line / paragraph.
pub fn push_word(s: &mut String, w: &Word) {
    if is_break(w) {
        if !s.is_empty() {
            s.push_str(&w.text);
        }
        return;
    }
    if !s.is_empty() && !s.ends_with('\n') && !w.join {
        s.push(' ');
    }
    s.push_str(&w.text);
}

/// The text of `words`; without `paragraphs` everything on one line.
pub fn join(words: &[Word], paragraphs: bool) -> String {
    let mut t = String::new();
    for w in words {
        if paragraphs || !is_break(w) {
            push_word(&mut t, w);
        }
    }
    t.trim_end().to_string()
}

/// The model writes Uzbek Latin with one letter per sound (ö ğ ş ç, Turkish style); the official alphabet writes
/// o' g' sh ch. Apostrophes (ʻ ʼ ‘ ’) become the plain ' everyone types, or the official ʻ / ʼ with `official`.
pub fn uz_latin(s: &str, official: bool) -> String {
    let (q, tutuq) = if official { ("ʻ", "ʼ") } else { ("'", "'") };
    let cs: Vec<char> = s.chars().collect();
    let mut o = String::with_capacity(s.len() + 4);
    for (i, &c) in cs.iter().enumerate() {
        // Ş / Ç in a word in capitals: SH / CH, else Sh / Ch
        let caps = cs.get(i + 1).is_some_and(|n| n.is_uppercase())
            || (i > 0 && cs[i - 1].is_uppercase() && !cs.get(i + 1).is_some_and(|n| n.is_lowercase()));
        match c {
            'ö' => {
                o.push('o');
                o.push_str(q)
            }
            'Ö' => {
                o.push('O');
                o.push_str(q)
            }
            'ğ' => {
                o.push('g');
                o.push_str(q)
            }
            'Ğ' => {
                o.push('G');
                o.push_str(q)
            }
            'ş' => o.push_str("sh"),
            'Ş' => o.push_str(if caps { "SH" } else { "Sh" }),
            'ç' => o.push_str("ch"),
            'Ç' => o.push_str(if caps { "CH" } else { "Ch" }),
            'ʻ' | '‘' => o.push_str(q),
            'ʼ' | '’' => o.push_str(tutuq),
            c => o.push(c),
        }
    }
    o
}

pub fn fix_uz(ws: &mut [Word], official: bool) {
    for w in ws {
        w.text = uz_latin(&w.text, official);
    }
}

fn ends_sentence(t: &str) -> bool {
    t.trim_end_matches(['"', '»', ')', '\'']).ends_with(['.', '?', '!', '…', '。', '？', '！', '।', '؟', '។'])
}

/// A timed line of text.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Words grouped into timed lines: at most `max_chars` / `max_dur` s each, cut at a pause or a paragraph, and at a
/// sentence end once a line has `min_sentence` characters.
pub fn cues(words: &[Word], max_chars: usize, max_dur: f32, min_sentence: usize) -> Vec<Cue> {
    let mut out = Vec::new();
    let (mut cur, mut s, mut e) = (String::new(), 0.0f32, 0.0f32);
    let mut flush = |cur: &mut String, s: f32, e: f32| {
        if !cur.trim().is_empty() {
            out.push(Cue { start: round2(s), end: round2(e), text: cur.trim().to_string() });
        }
        cur.clear();
    };
    for w in words {
        if is_break(w) {
            flush(&mut cur, s, e);
            continue;
        }
        let n = cur.chars().count();
        if n > 0 && (n + 1 + w.text.chars().count() > max_chars || w.end - s > max_dur || w.start - e > 1.5) {
            flush(&mut cur, s, e);
        }
        if cur.is_empty() {
            s = w.start;
        } else if !w.join {
            cur.push(' ');
        }
        cur.push_str(&w.text);
        e = w.end;
        if ends_sentence(&w.text) && cur.chars().count() >= min_sentence {
            flush(&mut cur, s, e);
        }
    }
    flush(&mut cur, s, e);
    out
}

/// Subtitle-sized lines: what `segments`, SRT and VTT use.
pub fn subtitle_cues(words: &[Word]) -> Vec<Cue> {
    cues(words, 84, 6.0, 30)
}

/// Seconds to two decimals, as f64 (an f32 shows in JSON as 5.769999980926514).
pub fn round2(x: f32) -> f64 {
    (x as f64 * 100.0).round() / 100.0
}

pub fn srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(i, c)| format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(c.start, ','), stamp(c.end, ','), c.text))
        .collect()
}

pub fn vtt(cues: &[Cue]) -> String {
    let body: String = cues.iter().map(|c| format!("{} --> {}\n{}\n\n", stamp(c.start, '.'), stamp(c.end, '.'), c.text)).collect();
    format!("WEBVTT\n\n{body}")
}

/// "[00:12] text" lines, one per pause or long sentence group.
pub fn timed(words: &[Word]) -> String {
    cues(words, 300, 30.0, 1).iter().map(|c| format!("[{}] {}\n", clock(c.start as f32), c.text)).collect()
}

fn stamp(t: f64, sep: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn clock(t: f32) -> String {
    let s = t.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, s: f32, e: f32) -> Word {
        Word { text: t.into(), start: s, end: e, join: false }
    }

    #[test]
    fn uzbek_spelling() {
        assert_eq!(uz_latin("ödam ğişt şahar çiroq", false), "o'dam g'isht shahar chiroq");
        assert_eq!(uz_latin("ŞAHAR Şahar", false), "SHAHAR Shahar");
        assert_eq!(uz_latin("ödam ma’no", true), "oʻdam maʼno");
    }

    #[test]
    fn text_and_cues() {
        let ws = vec![w("Salom.", 0.0, 0.5), w("\n\n", 0.5, 0.5), w("Qalay?", 3.0, 3.4)];
        assert_eq!(join(&ws, true), "Salom.\n\nQalay?");
        assert_eq!(join(&ws, false), "Salom. Qalay?");
        let c = subtitle_cues(&ws);
        assert_eq!(c.len(), 2);
        assert!(srt(&c).starts_with("1\n00:00:00,000 --> 00:00:00,500\nSalom.\n"));
        assert!(vtt(&c).starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:00.500\n"));
    }
}
