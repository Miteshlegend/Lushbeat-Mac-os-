//! Lyrics in English letters: writes a line of Hindi, Urdu, Punjabi, Korean, Japanese, Russian… the way it
//! sounds, so it can be read without knowing the script. Nothing is translated; the words stay the song's.
//!
//! `offline` works without a connection (rules per script). `online` asks Google Translate for its
//! romanisation, which also knows the vowels Urdu and Arabic leave unwritten and how Chinese and Japanese
//! characters are read; whatever it cannot give falls back to `offline`.

use serde_json::Value;
use std::time::Duration;

/// A letter that is not written in the Latin alphabet.
fn foreign(c: char) -> bool {
    let u = c as u32;
    c.is_alphabetic() && !(u < 0x250 || (0x1E00..=0x1EFF).contains(&u))
}

/// True when the text has letters outside the Latin alphabet.
pub fn needs(s: &str) -> bool {
    s.chars().any(foreign)
}

// ───────────── Indian scripts ─────────────
// Devanagari, Bengali, Gurmukhi, Gujarati, Odia, Tamil, Telugu, Kannada and Malayalam share one layout in
// Unicode: the same letter sits at the same place in each block.

#[derive(Clone, Copy, PartialEq, Debug)]
enum Script {
    Deva,
    Beng,
    Guru,
    Gujr,
    Orya,
    Taml,
    Telu,
    Knda,
    Mlym,
}

fn script(c: char) -> Option<(Script, u32)> {
    let u = c as u32;
    let s = match u {
        0x900..=0x97F => Script::Deva,
        0x980..=0x9FF => Script::Beng,
        0xA00..=0xA7F => Script::Guru,
        0xA80..=0xAFF => Script::Gujr,
        0xB00..=0xB7F => Script::Orya,
        0xB80..=0xBFF => Script::Taml,
        0xC00..=0xC7F => Script::Telu,
        0xC80..=0xCFF => Script::Knda,
        0xD00..=0xD7F => Script::Mlym,
        _ => return None,
    };
    Some((s, u & 0x7F))
}

const CONS: [&str; 37] = [
    "k", "kh", "g", "gh", "ng", "ch", "chh", "j", "jh", "ny", "t", "th", "d", "dh", "n", "t", "th", "d", "dh", "n", "n", "p", "ph", "b", "bh",
    "m", "y", "r", "r", "l", "l", "zh", "v", "sh", "sh", "s", "h",
];
/// The letters with a dot below (0x58..=0x5F): sounds borrowed from Persian and Arabic.
const NUKTA: [&str; 8] = ["q", "kh", "gh", "z", "r", "rh", "f", "y"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum V {
    /// No vowel: the consonant joins the next one.
    Cut,
    /// The short "a" every consonant carries unless something else is written.
    Schwa,
    /// A written vowel; the number marks the long ones (1 aa, 2 ee, 3 oo).
    Full(&'static str, u8),
}

/// Vowel for an independent vowel letter (0x05..=0x14); a vowel sign is the same list 0x38 further on.
fn vowel(off: u32) -> Option<V> {
    Some(match off {
        0x05 => V::Full("a", 0),
        0x06 => V::Full("aa", 1),
        0x07 => V::Full("i", 0),
        0x08 => V::Full("ee", 2),
        0x09 => V::Full("u", 0),
        0x0A => V::Full("oo", 3),
        0x0B => V::Full("ri", 0),
        0x0C => V::Full("li", 0),
        0x0D | 0x0E | 0x0F => V::Full("e", 0),
        0x10 => V::Full("ai", 0),
        0x11 | 0x12 | 0x13 => V::Full("o", 0),
        0x14 => V::Full("au", 0),
        _ => return None,
    })
}

struct Unit {
    cons: String,
    off: u32,
    vowel: V,
    nasal: bool,
    breath: bool,
}

fn indic_word(sc: Script, offs: &[u32]) -> String {
    let mut u: Vec<Unit> = Vec::new();
    let mut double = false;
    let cons = |name: &str, off: u32, vowel: V, double: &mut bool| {
        let mut c = String::new();
        if std::mem::take(double) {
            c.extend(name.chars().next());
        }
        c.push_str(name);
        Unit { cons: c, off, vowel, nasal: false, breath: false }
    };
    for &o in offs {
        match o {
            0x01 | 0x02 => {
                if let Some(l) = u.last_mut() {
                    l.nasal = true;
                }
            }
            0x70 if sc == Script::Guru => {
                if let Some(l) = u.last_mut() {
                    l.nasal = true;
                }
            }
            0x71 if sc == Script::Guru => double = true,
            0x03 => {
                if let Some(l) = u.last_mut() {
                    l.breath = sc != Script::Taml;
                }
            }
            0x05..=0x14 => {
                if let Some(v) = vowel(o) {
                    u.push(Unit { cons: String::new(), off: o, vowel: v, nasal: false, breath: false });
                }
            }
            0x15..=0x39 => {
                let mut name = CONS[(o - 0x15) as usize];
                // ज्ञ is said "gya"
                if o == 0x1E && sc == Script::Deva {
                    if let Some(l) = u.last_mut().filter(|l| l.off == 0x1C && l.vowel == V::Cut) {
                        l.cons = "g".into();
                        name = "y";
                    }
                }
                if sc == Script::Beng && o == 0x2F {
                    name = "j";
                }
                let n = cons(name, o, V::Schwa, &mut double);
                u.push(n);
            }
            0x3C => {
                if let Some(l) = u.last_mut() {
                    let n = match l.off {
                        0x15 => "q",
                        0x17 => "gh",
                        0x1C => "z",
                        0x21 => "r",
                        0x22 => "rh",
                        0x2B => "f",
                        0x38 => "sh",
                        _ => "",
                    };
                    if !n.is_empty() {
                        l.cons = n.into();
                    }
                }
            }
            0x3E..=0x4C => {
                if let Some(v) = vowel(o - 0x38) {
                    match u.last_mut().filter(|l| !l.cons.is_empty()) {
                        Some(l) => l.vowel = v,
                        None => u.push(Unit { cons: String::new(), off: o, vowel: v, nasal: false, breath: false }),
                    }
                }
            }
            0x4D => {
                if let Some(l) = u.last_mut() {
                    l.vowel = V::Cut;
                }
            }
            0x4E if sc == Script::Beng => {
                let n = cons("t", o, V::Cut, &mut double);
                u.push(n);
            }
            0x50 if sc == Script::Deva => {
                let n = cons("om", o, V::Cut, &mut double);
                u.push(n);
            }
            0x58..=0x5F if matches!(sc, Script::Deva | Script::Beng | Script::Guru) => {
                let n = cons(NUKTA[(o - 0x58) as usize], o, V::Schwa, &mut double);
                u.push(n);
            }
            0x7A..=0x7F if sc == Script::Mlym => {
                let n = cons(["n", "n", "r", "l", "l", "k"][(o - 0x7A) as usize], o, V::Cut, &mut double);
                u.push(n);
            }
            _ => {}
        }
    }
    let n = u.len();
    if n == 0 {
        return String::new();
    }
    // Hindi, Punjabi, Gujarati (and Bengali at the end of a word) drop the unwritten "a" where it is not said:
    // करना is "karna", not "karana".
    let drops = matches!(sc, Script::Deva | Script::Guru | Script::Gujr | Script::Beng);
    if drops {
        if n > 1 && u[n - 1].vowel == V::Schwa && !u[n - 1].nasal {
            // मित्र, सत्य, कृष्ण keep it; दर्द, दोस्त, इश्क़ don't
            let keeps = u[n - 2].vowel == V::Cut && matches!(u[n - 1].off, 0x23 | 0x2E | 0x2F | 0x30 | 0x32 | 0x35);
            if !keeps {
                u[n - 1].vowel = V::Cut;
            }
        }
        if sc != Script::Beng {
            for i in (1..n.saturating_sub(1)).rev() {
                let said = |x: &Unit| x.vowel != V::Cut;
                if u[i].vowel == V::Schwa
                    && !u[i].nasal
                    && !u[i].cons.is_empty()
                    && said(&u[i - 1])
                    && !u[i - 1].nasal
                    && said(&u[i + 1])
                    && !u[i + 1].cons.is_empty()
                {
                    u[i].vowel = V::Cut;
                }
            }
        }
    }
    let north = matches!(sc, Script::Deva | Script::Guru | Script::Gujr);
    let mut out = String::new();
    for i in 0..n {
        let x = &u[i];
        let last = i + 1 == n;
        let mut c = x.cons.as_str();
        // हवा "hawa", ख़्वाब "khwaab", but वो "vo"
        if north && x.off == 0x35 && c == "v" && i > 0 && x.vowel != V::Cut {
            c = "w";
        }
        out.push_str(c);
        match x.vowel {
            V::Cut => {}
            V::Schwa => out.push(if sc == Script::Beng { 'o' } else { 'a' }),
            V::Full(s, long) => {
                // the way people type it: "tera", "teri", "tu", but "pyaar", "deewana", "door"
                let s = match (north && last && (n > 1 || !x.cons.is_empty()), long, x.nasal) {
                    (true, 1, false) => "a",
                    (true, 2, _) => "i",
                    (true, 3, false) => "u",
                    _ => s,
                };
                out.push_str(s);
                if north && last && x.nasal && s == "e" {
                    out.push('i'); // में "mein"
                }
            }
        }
        if x.nasal {
            let lip = u.get(i + 1).map_or(false, |y| matches!(y.cons.chars().next(), Some('p' | 'b' | 'm')));
            out.push(if lip { 'm' } else { 'n' });
        }
        if x.breath {
            out.push('h');
        }
    }
    out
}

// ───────────── Arabic script (Urdu, Arabic, Persian) ─────────────
// Short vowels are usually not written, so this can only give the written letters; `online` does better.

fn is_arabic(c: char) -> bool {
    matches!(c as u32, 0x600..=0x6FF | 0x750..=0x77F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

fn arabic_word(w: &[char]) -> String {
    let mut out = String::new();
    let n = w.len();
    for (i, &c) in w.iter().enumerate() {
        let next = w.get(i + 1).copied();
        let s: &str = match c {
            'ا' | 'أ' | 'ٱ' | 'ى' | 'ع' => "a",
            'آ' => "aa",
            'إ' => "i",
            'ب' => "b",
            'پ' => "p",
            'ت' | 'ٹ' | 'ط' => "t",
            'ث' | 'س' | 'ص' => "s",
            'ج' => "j",
            'چ' => "ch",
            'ح' | 'ہ' | 'ه' | 'ھ' | 'ۂ' => "h",
            'خ' => "kh",
            'د' | 'ڈ' => "d",
            'ذ' | 'ز' | 'ض' | 'ظ' => "z",
            'ر' | 'ڑ' => "r",
            'ژ' => "zh",
            'ش' => "sh",
            'غ' => "gh",
            'ف' => "f",
            'ق' => "q",
            'ک' | 'ك' => "k",
            'گ' => "g",
            'ل' => "l",
            'م' => "m",
            'ن' | 'ں' => "n",
            'و' | 'ؤ' => {
                if i == 0 {
                    "w"
                } else {
                    "o"
                }
            }
            'ی' | 'ي' | 'ئ' => {
                if i == 0 || matches!(next, Some('ا' | 'و' | 'ے' | 'آ')) {
                    "y"
                } else {
                    "i"
                }
            }
            'ے' | 'ۓ' => "e",
            'ة' => "a",
            '\u{64E}' => "a",
            '\u{650}' => "i",
            '\u{64F}' => "u",
            '\u{64B}' => "an",
            '،' => ",",
            '؟' => "?",
            '\u{651}' => {
                // the doubling mark: say the consonant twice
                let last: String = out.chars().rev().take_while(|c| !"aeiou".contains(*c)).collect::<Vec<_>>().into_iter().rev().collect();
                out.push_str(&last);
                ""
            }
            '۰'..='۹' => {
                out.push(char::from(b'0' + (c as u32 - 0x6F0) as u8));
                ""
            }
            '٠'..='٩' => {
                out.push(char::from(b'0' + (c as u32 - 0x660) as u8));
                ""
            }
            _ => "",
        };
        out.push_str(s);
    }
    let _ = n;
    out
}

// ───────────── Korean, Japanese kana, Cyrillic, Greek ─────────────

fn hangul(c: char) -> Option<String> {
    let u = c as u32;
    if !(0xAC00..=0xD7A3).contains(&u) {
        return None;
    }
    const L: [&str; 19] = ["g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
    const VW: [&str; 21] =
        ["a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu", "ui", "i"];
    const T: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];
    let i = (u - 0xAC00) as usize;
    Some(format!("{}{}{}", L[i / 588], VW[(i % 588) / 28], T[i % 28]))
}

/// Hiragana from ぁ (0x3041) to ん (0x3093); katakana is the same list 0x60 further on.
const KANA: [&str; 83] = [
    "a", "a", "i", "i", "u", "u", "e", "e", "o", "o", "ka", "ga", "ki", "gi", "ku", "gu", "ke", "ge", "ko", "go", "sa", "za", "shi", "ji", "su",
    "zu", "se", "ze", "so", "zo", "ta", "da", "chi", "ji", "", "tsu", "zu", "te", "de", "to", "do", "na", "ni", "nu", "ne", "no", "ha", "ba",
    "pa", "hi", "bi", "pi", "fu", "bu", "pu", "he", "be", "pe", "ho", "bo", "po", "ma", "mi", "mu", "me", "mo", "ya", "ya", "yu", "yu", "yo",
    "yo", "ra", "ri", "ru", "re", "ro", "wa", "wa", "i", "e", "o", "n",
];

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3041..=0x3093 | 0x30A1..=0x30F3 | 0x30FC)
}

fn kana_run(w: &[char]) -> String {
    let mut out = String::new();
    let mut double = false;
    for &c in w {
        let mut u = c as u32;
        if u == 0x30FC {
            // long vowel mark
            if let Some(v) = out.chars().last().filter(|c| "aeiou".contains(*c)) {
                out.push(v);
            }
            continue;
        }
        if u >= 0x30A1 {
            u -= 0x60;
        }
        if u == 0x3063 {
            double = true;
            continue;
        }
        let r = KANA[(u - 0x3041) as usize];
        // small や ゆ よ after an "i" sound: きゃ "kya", しゃ "sha"
        if matches!(u, 0x3083 | 0x3085 | 0x3087) && out.ends_with('i') {
            out.pop();
            if out.ends_with("sh") || out.ends_with("ch") || out.ends_with('j') {
                out.push_str(&r[1..]);
            } else {
                out.push_str(r);
            }
            continue;
        }
        if std::mem::take(&mut double) {
            out.extend(r.chars().next());
        }
        out.push_str(r);
    }
    out
}

fn letter(c: char) -> Option<&'static str> {
    Some(match c {
        // Cyrillic
        'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' => "e", 'ё' => "yo", 'ж' => "zh", 'з' => "z", 'и' => "i",
        'й' => "y", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s", 'т' => "t",
        'у' => "u", 'ф' => "f", 'х' => "kh", 'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "shch", 'ъ' | 'ь' => "", 'ы' => "y",
        'э' => "e", 'ю' => "yu", 'я' => "ya", 'і' => "i", 'ї' => "yi", 'є' => "ye", 'ґ' => "g", 'ў' => "u",
        // Greek
        'α' | 'ά' => "a", 'β' => "v", 'γ' => "g", 'δ' => "d", 'ε' | 'έ' => "e", 'ζ' => "z", 'η' | 'ή' => "i", 'θ' => "th",
        'ι' | 'ί' | 'ϊ' => "i", 'κ' => "k", 'λ' => "l", 'μ' => "m", 'ν' => "n", 'ξ' => "x", 'ο' | 'ό' => "o", 'π' => "p",
        'ρ' => "r", 'σ' | 'ς' => "s", 'τ' => "t", 'υ' | 'ύ' => "y", 'φ' => "f", 'χ' => "ch", 'ψ' => "ps", 'ω' | 'ώ' => "o",
        _ => return None,
    })
}

/// The line in English letters, worked out on this computer. Scripts it does not know stay as they are.
pub fn offline(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < ch.len() {
        let c = ch[i];
        if let Some((sc, off)) = script(c) {
            match off {
                0x66..=0x6F => out.push(char::from(b'0' + (off - 0x66) as u8)),
                0x64 | 0x65 if sc == Script::Deva => {}
                _ => {
                    let mut offs = Vec::new();
                    while i < ch.len() {
                        match script(ch[i]) {
                            Some((s2, o)) if s2 == sc && !matches!(o, 0x64..=0x6F) => offs.push(o),
                            // the joiners inside a word
                            None if matches!(ch[i], '\u{200C}' | '\u{200D}') => {}
                            _ => break,
                        }
                        i += 1;
                    }
                    out.push_str(&indic_word(sc, &offs));
                    continue;
                }
            }
        } else if is_arabic(c) {
            let st = i;
            while i < ch.len() && is_arabic(ch[i]) {
                i += 1;
            }
            out.push_str(&arabic_word(&ch[st..i]));
            continue;
        } else if is_kana(c) {
            let st = i;
            while i < ch.len() && is_kana(ch[i]) {
                i += 1;
            }
            out.push_str(&kana_run(&ch[st..i]));
            continue;
        } else if let Some(h) = hangul(c) {
            out.push_str(&h);
        } else if let Some(l) = letter(c) {
            out.push_str(l);
        } else if let Some(l) = c.to_lowercase().next().filter(|l| *l != c).and_then(letter) {
            // a capital letter stays a capital
            let mut it = l.chars();
            if let Some(f) = it.next() {
                out.extend(f.to_uppercase());
                out.push_str(it.as_str());
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    capital(&out)
}

/// A line starts with a capital, like the lyrics that are already in English letters.
fn capital(s: &str) -> String {
    match s.char_indices().find(|(_, c)| c.is_alphabetic()) {
        Some((i, c)) if c.is_lowercase() => format!("{}{}{}", &s[..i], c.to_uppercase(), &s[i + c.len_utf8()..]),
        _ => s.to_string(),
    }
}

/// Every line in English letters without asking anyone: lines already in English letters stay untouched.
pub fn offline_all(lines: &[String]) -> Vec<String> {
    lines.iter().map(|l| if needs(l) { offline(l) } else { l.clone() }).collect()
}

// ───────────── online ─────────────

/// Reads Google Translate's answer: the romanised source text sits at index 3 of the pieces in the first list.
pub fn parse_reply(v: &Value) -> Option<String> {
    let mut out = String::new();
    for e in v.get(0)?.as_array()? {
        if let Some(s) = e.get(3).and_then(Value::as_str) {
            out.push_str(s);
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

fn ask(text: &str) -> Option<String> {
    let resp = crate::stream::agent()
        .post("https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl=en&dt=rm")
        .set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .timeout(Duration::from_secs(10))
        .send_form(&[("q", text)])
        .ok()?;
    parse_reply(&serde_json::from_str(&resp.into_string().ok()?).ok()?)
}

fn tidy(s: &str) -> String {
    capital(&s.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Every line in English letters, asking Google Translate for the ones in another script. A line it could
/// not give is worked out here instead. `None` when it could not be reached at all.
pub fn online(lines: &[String]) -> Option<Vec<String>> {
    let mut out: Vec<String> = lines.to_vec();
    let want: Vec<usize> = (0..lines.len()).filter(|&i| needs(&lines[i])).collect();
    let mut any = false;
    let mut failed = 0;
    // a few lines per question keeps each one short
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut size = 0;
    for i in want {
        let n = lines[i].chars().count() + 1;
        if groups.is_empty() || size + n > 900 {
            groups.push(Vec::new());
            size = 0;
        }
        size += n;
        groups.last_mut().unwrap().push(i);
    }
    for g in groups {
        let text = g.iter().map(|&i| lines[i].as_str()).collect::<Vec<_>>().join("\n");
        let got: Vec<String> = if failed >= 2 { Vec::new() } else { ask(&text).map(|r| r.lines().map(tidy).collect()).unwrap_or_default() };
        if got.len() == g.len() {
            for (&i, r) in g.iter().zip(got) {
                out[i] = if r.is_empty() || needs(&r) { offline(&lines[i]) } else { r };
            }
            any = true;
            continue;
        }
        // the answer did not keep the lines apart: ask line by line
        for &i in &g {
            let one = if failed >= 2 { None } else { ask(&lines[i]).map(|r| tidy(&r)).filter(|r| !r.is_empty() && !needs(r)) };
            match one {
                Some(r) => {
                    out[i] = r;
                    any = true;
                }
                None => {
                    failed += 1;
                    out[i] = offline(&lines[i]);
                }
            }
        }
    }
    any.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_scripts_apart() {
        assert!(!needs("Hello, it's me — café déjà vu"));
        assert!(needs("तुम ही हो"));
        assert!(needs("دل"));
        assert!(needs("Oh 사랑"));
    }

    #[test]
    fn hindi_reads_like_it_sounds() {
        for (a, b) in [
            ("तुम ही हो", "Tum hi ho"),
            ("करना", "Karna"),
            ("समझना", "Samajhna"),
            ("धड़कन", "Dharkan"),
            ("मोहब्बत", "Mohabbat"),
            ("ज़िंदगी", "Zindagi"),
            ("मैं नहीं हूँ", "Main nahin hoon"),
            ("दिल में", "Dil mein"),
            ("प्यार", "Pyaar"),
            ("दर्द", "Dard"),
            ("दोस्त", "Dost"),
            ("मित्र", "Mitra"),
            ("हवा", "Hawa"),
            ("वो", "Vo"),
            ("आदमी", "Aadmi"),
            ("हुआ", "Hua"),
            ("क्यों", "Kyon"),
            ("खूबसूरत", "Khoobsoorat"),
            ("ज्ञान", "Gyaan"),
            ("कहाँ", "Kahaan"),
            ("तेरा मेरा रिश्ता", "Tera mera rishta"),
            ("१२ बजे", "12 Baje"),
        ] {
            assert_eq!(offline(a), b, "{a}");
        }
    }

    #[test]
    fn other_scripts() {
        assert_eq!(offline("ਪੱਕਾ ਯਾਰ"), "Pakka yaar");
        assert_eq!(offline("ਤੇਰੇ ਨਾਲ"), "Tere naal");
        assert_eq!(offline("사랑해요"), "Saranghaeyo");
        assert_eq!(offline("きょう は がっこう"), "Kyou ha gakkou");
        assert_eq!(offline("コーヒー"), "Koohii");
        assert_eq!(offline("Привет, Москва"), "Privet, Moskva");
        assert_eq!(offline("καλημέρα"), "Kalimera");
        assert_eq!(offline("நீ வா"), "Nee vaa");
        assert_eq!(offline("پیار"), "Pyar");
    }

    #[test]
    fn english_lines_stay() {
        let l = vec!["Hello there".to_string(), "दिल".to_string(), String::new()];
        assert_eq!(offline_all(&l), vec!["Hello there".to_string(), "Dil".to_string(), String::new()]);
    }

    #[test]
    fn reads_the_reply() {
        let v: Value = serde_json::from_str(r#"[[[null,null,null,"tum hee ho\ndil ye"]],null,"hi"]"#).unwrap();
        assert_eq!(parse_reply(&v).as_deref(), Some("tum hee ho\ndil ye"));
        let v: Value = serde_json::from_str(r#"[[["you","तुम",null,null,1],[null,null,null,"tum"]],null,"hi"]"#).unwrap();
        assert_eq!(parse_reply(&v).as_deref(), Some("tum"));
        let v: Value = serde_json::from_str(r#"[[["hello","hello",null,null,1]],null,"en"]"#).unwrap();
        assert_eq!(parse_reply(&v), None);
    }
}
