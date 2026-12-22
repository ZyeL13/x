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
/// phrase-v2: English banned phrases for the Persona Engine (PE-VOICE /
/// PE-ORIGINALITY). Covers generic-AI phrasing, hype / guaranteed returns,
/// price forecasts, financial instructions, unsupported causality/authority,
/// engagement bait, and generic motivational quotes. phrase-v1 lists above
/// are untouched; legacy short/article validation does not read this list.
/// Seeded from the content-engine spec sections 6-7; extend from human
/// rejections and bump the persona policy version when this list changes.
pub const PHRASE_V2: &[&str] = &[
    // Generic AI / corporate phrasing.
    "in today's fast-paced world",
    "in todays fast paced world",
    "it's important to note",
    "it is important to note",
    "delve",
    "furthermore",
    "moreover",
    "as an ai",
    "as a language model",
    "in conclusion",
    "in summary",
    "at the end of the day",
    "when it comes to",
    "the world of",
    "ever-evolving",
    "ever evolving",
    "game changer",
    "game-changer",
    "revolutionize",
    "revolutionise",
    "cutting-edge",
    "cutting edge",
    "state-of-the-art",
    "leverage",
    "synergy",
    "paradigm shift",
    "unlock the power",
    "harness the power",
    "dive deep",
    "deep dive",
    "let's explore",
    "lets explore",
    "in this thread",
    "thread below",
    "a thread",
    "here's why",
    "heres why",
    "here is why",
    "the future is here",
    "the future is now",
    "this changes everything",
    "nothing will ever be the same",
    "mind-blowing",
    "mind blowing",
    "jaw-dropping",
    "unbelievable",
    "insane",
    "crazy",
    // Hype / guaranteed returns.
    "to the moon",
    "moonshot",
    "guaranteed profit",
    "guaranteed returns",
    "guaranteed gains",
    "easy money",
    "free money",
    "risk-free",
    "risk free",
    "can't lose",
    "cant lose",
    "cannot lose",
    "sure thing",
    "golden opportunity",
    "once in a lifetime",
    "don't miss out",
    "dont miss out",
    "do not miss out",
    "last chance",
    "act fast",
    "limited time",
    // Price forecasts.
    "price target",
    "will pump",
    "will moon",
    "will crash",
    "will dump",
    "going to pump",
    "going to moon",
    "going to crash",
    "price prediction",
    "price forecast",
    "next big thing",
    "the next bitcoin",
    "bullish",
    "bearish",
    // Financial instructions / advice.
    "buy now",
    "sell now",
    "buy the dip",
    "sell the rip",
    "all in",
    "all-in",
    "financial advice",
    "not financial advice",
    "do your own research",
    "dyor",
    "you should buy",
    "you should sell",
    "time to buy",
    "time to sell",
    "entry point",
    "take profit",
    "stop loss",
    // Unsupported causality / authority.
    "because of the news",
    "analysts say",
    "experts say",
    "experts predict",
    "sources say",
    "reportedly confirmed",
    "confirmed profit",
    "i bought",
    "i claimed",
    "i aped",
    // Marketing imperatives / engagement bait.
    "join now",
    "claim now",
    "mint now",
    "act now",
    "sign up now",
    "follow me",
    "like and retweet",
    "like and repost",
    "retweet if",
    "repost if",
    "comment below",
    "what do you think",
    "agree or disagree",
    "hot take",
    "unpopular opinion",
    "let that sink in",
    "read that again",
    "wake up",
    "stay tuned",
    "coming soon",
    "big announcement",
    "huge announcement",
    // Generic motivational quotes.
    "believe in yourself",
    "never give up",
    "hard work pays off",
    "trust the process",
    "stay humble",
    "stay hungry",
    "grind never stops",
    "rise and grind",
    "success is a journey",
    "the journey is the destination",
    "every day is a new opportunity",
    "chase your dreams",
    "follow your dreams",
    "you can do it",
    "sky is the limit",
    "the sky is the limit",
    "what doesn't kill you",
    "what does not kill you",
    "good vibes only",
    "positive vibes",
    "manifest it",
    "law of attraction",
];
/// Cultivation terms the Persona voice may use (spec section 6), at most
/// two occurrences per candidate. Seasoning, not the meal.
pub const CULTIVATION_TERMS: &[&str] = &[
    "heavenly dao",
    "mortal realm",
    "dao",
    "sect",
    "disciple",
    "tribulation",
    "immortality",
    "cultivation",
];
/// Cultivation vocabulary outside the allowlist: forced terminology the
/// persona does not use.
pub const CULTIVATION_BANNED: &[&str] = &[
    "nascent soul",
    "golden core",
    "foundation establishment",
    "core formation",
    "spirit stones",
    "spirit stone",
    "qi",
    "dantian",
    "meridians",
    "meridian",
    "young master",
    "old ancestor",
    "jade beauty",
];
// "one" and "single" are deliberately absent: in commentary they are
// overwhelmingly pronoun/adjective ("the one that...", "a single menu")
// rather than a verifiable count assertion, and banning them consumed
// repair rounds on false positives. Count assertions with digits or
// other number words ("two", "first", "once", "double") stay banned,
// and factual counts still belong to the bound frame alone.
pub const NUMBER_WORDS: &[&str] = &[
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
    // "one" remains segmentation vocabulary ("twentyone" is a count)
    // even though standalone "one" is not banned; see NUMBER_WORDS.
    let mut reachable = vec![false; token.len() + 1];
    reachable[0] = true;
    for i in 0..token.len() {
        if reachable[i] {
            for word in NUMBER_WORDS.iter().copied().chain(["one"]) {
                if token[i..].starts_with(word) {
                    reachable[i + word.len()] = true;
                }
            }
        }
    }
    !token.is_empty() && reachable[token.len()]
}

fn number_word(token: &str) -> bool {
    if matches!(token, "one" | "ones" | "single" | "singles") {
        return false;
    }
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
        // "one"/"single" are pronoun/adjective in commentary, not a
        // count assertion; real number words stay banned.
        assert!(numeric_spans("the one that survives may keep the single menu").is_empty());
        assert!(!numeric_spans("two disciples").is_empty());
    }
}
