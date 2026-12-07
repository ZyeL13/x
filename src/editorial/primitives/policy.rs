//! Scanners return byte ranges; format validators own acceptance decisions.
use std::ops::Range;

pub const ALLOWED_EMOJI: [char; 6] = ['🙂', '🤔', '👀', '📝', '🔎', '🌱'];
pub const PROHIBITED_PHRASES: &[&str] = &[
    "to the moon",
    "moonshot",
    "100x",
    "cuan pasti",
    "pasti cuan",
    "profit dijamin",
    "dijamin profit",
    "auto cuan",
    "kesempatan emas",
    "jangan sampai ketinggalan",
    "buruan",
    "wajib ikutan",
    "pasti dapet",
    "bakal naik",
    "akan naik",
    "pasti naik",
    "bakal turun",
    "akan turun",
    "target harga",
    "prediksi harga",
    "harga berikutnya",
    "beli sekarang",
    "jual sekarang",
    "serok",
    "all in",
    "all-in",
    "entry sekarang",
    "buy the dip",
    "financial advice",
    "karena berita",
    "menurut analis",
    "confirmed profit",
    "gue udah beli",
    "gue sudah klaim",
];
pub const MARKETING_IMPERATIVES: &[&str] = &[
    "ayo",
    "yuk",
    "buruan",
    "segera",
    "jangan lewatkan",
    "daftar sekarang",
    "klaim sekarang",
    "mint sekarang",
    "join now",
    "claim now",
    "buy now",
    "act now",
    "ikuti sekarang",
];
pub const CLAIMING_STEPS: &[&str] = &[
    "hubungkan dompet",
    "sambungkan dompet",
    "connect wallet",
    "connect your wallet",
    "klik klaim",
    "tekan klaim",
    "klik mint",
    "pilih jaringan",
    "masukkan alamat dompet",
];
const NUMBER_WORDS: &[&str] = &[
    "zero",
    "nol",
    "kosong",
    "satu",
    "dua",
    "tiga",
    "empat",
    "lima",
    "enam",
    "tujuh",
    "delapan",
    "sembilan",
    "sepuluh",
    "sebelas",
    "puluh",
    "belas",
    "ratus",
    "seratus",
    "ribu",
    "seribu",
    "juta",
    "sejuta",
    "miliar",
    "milyar",
    "semiliar",
    "triliun",
    "pertama",
    "kedua",
    "ketiga",
    "keempat",
    "kelima",
    "keenam",
    "ketujuh",
    "kedelapan",
    "kesembilan",
    "kesepuluh",
    "kesebelas",
    "keseratus",
    "keseribu",
    "setengah",
    "separuh",
    "sepertiga",
    "seperempat",
    "seperlima",
    "seperenam",
    "sepertujuh",
    "seperdelapan",
    "sepersembilan",
    "sepersepuluh",
    "sepasang",
    "pasang",
    "lusin",
    "selusin",
    "kodi",
    "gross",
    "dozen",
    "pair",
    "couple",
    "cepek",
    "gopek",
    "seceng",
    "goceng",
    "ceban",
    "goban",
    "cetiao",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
    "thousand",
    "million",
    "billion",
    "trillion",
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
    "thirtieth",
    "fortieth",
    "fiftieth",
    "sixtieth",
    "seventieth",
    "eightieth",
    "ninetieth",
    "hundredth",
    "thousandth",
    "millionth",
    "billionth",
    "trillionth",
    "half",
    "quarter",
    "halves",
    "quarters",
    "thirds",
    "fourths",
    "fifths",
    "tenths",
    "seperdua",
    "seperduabelas",
    "sepersepuluh",
    "nought",
    "nil",
    "sebuah",
    "seorang",
    "seekor",
    "sebutir",
    "selembar",
    "single",
    "double",
    "triple",
    "once",
    "twice",
    "thrice",
    "persen",
    "percent",
    "percentage",
];

pub fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            start.get_or_insert(i);
        } else if let Some(begin) = start.take() {
            result.push(begin..i);
        }
    }
    if let Some(begin) = start {
        result.push(begin..text.len());
    }
    result
}

pub fn normalize_words(text: &str) -> String {
    text.split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub fn policy_hash(format_policy: &str) -> String {
    let mut fields = vec![
        format_policy.to_owned(),
        crate::sources::facts::FRAME_VERSION.to_owned(),
    ];
    fields.extend(PROHIBITED_PHRASES.iter().map(|s| format!("phrase:{s}")));
    fields.extend(
        MARKETING_IMPERATIVES
            .iter()
            .map(|s| format!("imperative:{s}")),
    );
    fields.extend(CLAIMING_STEPS.iter().map(|s| format!("step:{s}")));
    fields.extend(NUMBER_WORDS.iter().map(|s| format!("number:{s}")));
    fields.extend(ALLOWED_EMOJI.iter().map(|c| format!("emoji:{c}")));
    crate::domain::ids::ordered_hash(fields)
}

pub fn word_spans(text: &str, word: &str) -> Vec<Range<usize>> {
    tokens(text)
        .into_iter()
        .filter(|r| text[r.clone()].eq_ignore_ascii_case(word))
        .collect()
}

pub fn phrase_spans(text: &str, phrases: &[&str]) -> Vec<Range<usize>> {
    let mut normalized = Vec::new();
    let mut offsets = Vec::new();
    for (i, b) in text.bytes().enumerate() {
        if b.is_ascii_whitespace() || b.is_ascii_punctuation() {
            if normalized.last() != Some(&b' ') {
                normalized.push(b' ');
                offsets.push(i);
            }
        } else {
            normalized.push(b.to_ascii_lowercase());
            offsets.push(i);
        }
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut result = Vec::new();
    for phrase in phrases {
        let needle: Vec<u8> = phrase
            .bytes()
            .map(|b| {
                if b.is_ascii_punctuation() {
                    b' '
                } else {
                    b.to_ascii_lowercase()
                }
            })
            .collect();
        let needle = needle.as_slice();
        for (i, window) in normalized.windows(needle.len()).enumerate() {
            let end = i + needle.len();
            if window == needle
                && (i == 0 || !is_word(normalized[i - 1]))
                && (end == normalized.len() || !is_word(normalized[end]))
            {
                result.push(offsets[i]..offsets[end - 1] + 1);
            }
        }
    }
    result.sort_by_key(|r| (r.start, r.end));
    result.dedup();
    result
}

// Full-token segmentation catches concatenated cardinals/ordinals without
// matching number substrings in ordinary words such as someone or kesatuan.
fn segments(token: &str) -> bool {
    let mut reachable = vec![false; token.len() + 1];
    reachable[0] = true;
    for i in 0..token.len() {
        if reachable[i] {
            for word in NUMBER_WORDS {
                if token[i..].starts_with(word) {
                    reachable[i + word.len()] = true;
                }
            }
        }
    }
    !token.is_empty() && reachable[token.len()]
}

fn number_word(token: &str) -> bool {
    if NUMBER_WORDS.contains(&token)
        || token
            .strip_suffix('s')
            .is_some_and(|t| NUMBER_WORDS.contains(&t))
    {
        return true;
    }
    // D05: an Indonesian inflection on a number word still asserts a count
    // ("ketiganya" is all three of them, "seribuan" is around a thousand), so
    // the remainder after one suffix must itself be a number word. The "-nya"
    // strip applies only to ordinals from "ketiga" up: "ketiganya" names the
    // third one (a ranked count that needs ledger backing), while "duanya" /
    // "semuanya" are pronouns and "keduanya" is lexicalized as "both" (the
    // valid article fixture uses it as ordinary prose), so those stay
    // nonnumeric; "pertamanya" is likewise adverbial ("at first"). The "-an"
    // check does not consume the "ke-" ordinal prefix, so "kesatuan" (unity)
    // stays nonnumeric while approximate counts such as "seribuan" are caught.
    if let Some(base) = token.strip_suffix("nya") {
        if NUMBER_WORDS.contains(&base) && base.starts_with("ke") && base != "kedua" {
            return true;
        }
    }
    if let Some(base) = token.strip_suffix("an") {
        if NUMBER_WORDS.contains(&base) || segments(base) {
            return true;
        }
    }
    let token = token.strip_prefix("ke").unwrap_or(token);
    if !token.is_ascii() {
        return false;
    }
    segments(token)
}

pub fn numeric_spans(text: &str) -> Vec<Range<usize>> {
    let mut result: Vec<_> = tokens(text)
        .into_iter()
        .filter(|r| {
            let token = text[r.clone()].to_ascii_lowercase();
            token.bytes().any(|b| b.is_ascii_digit()) || number_word(&token)
        })
        .collect();
    result.extend(text.char_indices().filter_map(|(i, c)| {
        matches!(c, '%' | '$' | '€' | '£' | '¥').then_some(i..i + c.len_utf8())
    }));
    result.sort_by_key(|r| (r.start, r.end));
    result
}

pub fn punctuation_spans(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    bytes
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            (*b == b'!' || (b".!?,;:".contains(b) && i > 0 && b".!?,;:".contains(&bytes[i - 1])))
                .then_some(i..i + 1)
        })
        .collect()
}

pub fn uppercase_spans(text: &str) -> Vec<Range<usize>> {
    tokens(text)
        .into_iter()
        .filter(|r| {
            let word = &text[r.clone()];
            word.len() > 4 && word.bytes().all(|b| b.is_ascii_uppercase())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn d06_punctuation_variants_are_rejected_in_both_formats() {
        use crate::editorial::{
            article::{render as article, validate::ArticleValidator},
            fixtures,
            short::{render as short, validate::ShortPostValidator},
        };
        for phrase in [
            "Gue yakin harga bakal-naik.",
            "Gue mencatat profit,dijamin.",
            "Gue mencatat harga akan;turun.",
        ] {
            let brief = fixtures::short_brief(false);
            let mut plan = fixtures::short_plan(&brief);
            plan.commentary = vec![phrase.into()];
            let rendered = short::render(&plan, &brief).unwrap();
            let report = ShortPostValidator::validate(
                &plan,
                &rendered,
                &brief,
                &fixtures::context(brief.snapshot()),
            );
            assert!(
                report.violations.iter().any(|v| v.rule_id == "SP-VOICE"),
                "{phrase}"
            );
            let brief = fixtures::article_brief(false);
            let mut plan = fixtures::article_plan(&brief);
            plan.closing.push(' ');
            plan.closing.push_str(phrase);
            let rendered = article::render(&plan, &brief).unwrap();
            let report = ArticleValidator::validate(
                &plan,
                &rendered,
                &brief,
                &fixtures::context(brief.snapshot()),
            );
            assert!(
                report.violations.iter().any(|v| v.rule_id == "AR-VOICE"),
                "{phrase}"
            );
        }
        let text = "Gue mencatat profit,dijamin.";
        let spans = phrase_spans(text, PROHIBITED_PHRASES);
        assert!(spans
            .iter()
            .any(|range| &text[range.clone()] == "profit,dijamin"));
        assert!(phrase_spans("profitable dijaminkan bakalnaik", PROHIBITED_PHRASES).is_empty());
    }
    #[test]
    fn every_prohibited_phrase_is_case_and_whitespace_insensitive() {
        for phrase in PROHIBITED_PHRASES {
            let text = format!("Gue {}.", phrase.to_uppercase().replace(' ', " \t "));
            assert!(
                !phrase_spans(&text, PROHIBITED_PHRASES).is_empty(),
                "{text}"
            );
        }
        assert!(phrase_spans("moonshotter menyerok", PROHIBITED_PHRASES).is_empty());
    }
    #[test]
    fn numeric_words_and_compounds_in_both_languages() {
        for word in NUMBER_WORDS {
            assert!(!numeric_spans(&format!("{word}.")).is_empty(), "{word}");
        }
        for text in [
            "dua-puluh",
            "twenty-one",
            "one hundred",
            "kedua belas",
            "seperempat",
            "keempatpuluh",
            "Layer2",
            "0",
            "-0.001",
            "100x",
            "goceng",
        ] {
            assert!(!numeric_spans(text).is_empty(), "{text}");
        }
        assert!(numeric_spans("kesatuan duanya pertamaX someone stone").is_empty());
    }
}
