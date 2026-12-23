//! Raw-JSON guards that `serde_json::Value` cannot provide (A1–A4):
//! a recursive, iterative scan of the whole wire body for charge-shaped
//! fields, and duplicate-key detection. `Value` deduplicates object
//! keys (last wins) and refuses nesting past its recursion limit, so a
//! cost hiding behind a duplicate key, a renamed field, an array, an
//! error object, or a 200-deep unknown field was invisible to the old
//! two-location scan. This scanner tokenizes the raw bytes with an
//! explicit stack (no recursion, bounded depth), decodes string
//! escapes in keys (`cost\u005fusd` is `cost_usd`), and reports
//! `unscannable` for any body it cannot fully account for: parse
//! failure, truncation, duplicate keys, or nesting past the bound.
//! Callers fail closed on `unscannable` whenever a candidate was
//! retained, so an unscannable body is never treated as free.
//!
//! Charge-key judgement (false positives arm the billing block, an
//! availability cost, so catalogue/limit shapes are excluded):
//! - Charge: any key containing `cost`/`billed`/`charge`/`spent`/
//!   `spend`, `billing_amount|total|cost`, `amount_due`, `total_due`,
//!   `amount_usd`, `used_usd`, fee-shaped keys, and (completion wire
//!   only) `price`-shaped keys. Amount/value/total/usd/input/output
//!   count only inside a billing/cost/charge/price parent object.
//! - Not charge: limits/caps/budgets/allowances, estimates/forecasts,
//!   per-token/per-million/unit rates, `pricing` catalogue subtrees,
//!   balances/credits, `cost_free`-style flags. A positive catalogue
//!   price in model metadata must not arm the block (the live
//!   `/models` body carries `pricing:{input,output}`), which is why
//!   the metadata scan passes `include_price = false` and the
//!   `pricing` subtree is suppressed in both scans.
use rust_decimal::Decimal;
use std::collections::HashSet;
use std::str::FromStr;

const MAX_DEPTH: usize = 1024;
const MONEY_MAX: i64 = 1_000_000;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CostScan {
    /// Largest parseable positive charge anywhere in the body.
    pub positive: Option<Decimal>,
    /// A charge-shaped field held a value that cannot prove free:
    /// non-numeric, negative, out of magnitude, or a bool/container
    /// where money was expected.
    pub unparseable: bool,
    /// The body could not be fully accounted for (truncated,
    /// malformed, duplicate keys, nesting past the bound).
    pub unscannable: bool,
    /// An explicit zero charge was seen (reported as zero, not absent).
    pub zero_seen: bool,
}
impl CostScan {
    pub(crate) fn is_billing(&self) -> bool {
        self.positive.is_some() || self.unparseable
    }
    fn merge(&mut self, other: CostScan) {
        self.positive = match (self.positive, other.positive) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.unparseable |= other.unparseable;
        self.unscannable |= other.unscannable;
        self.zero_seen |= other.zero_seen;
    }
    fn eval_money(&mut self, raw: &str) {
        match parse_money(raw) {
            Money::Positive(amount) => {
                if self.positive.is_none_or(|existing| amount > existing) {
                    self.positive = Some(amount);
                }
            }
            Money::Zero => self.zero_seen = true,
            Money::Unparseable => self.unparseable = true,
        }
    }
}

enum Money {
    Positive(Decimal),
    Zero,
    Unparseable,
}
fn parse_money(raw: &str) -> Money {
    let text = raw.trim().trim_start_matches('$').trim().replace(',', "");
    if let Ok(decimal) = Decimal::from_str(&text) {
        if decimal < Decimal::ZERO || decimal > Decimal::from(MONEY_MAX) {
            return Money::Unparseable;
        }
        return if decimal == Decimal::ZERO {
            Money::Zero
        } else {
            Money::Positive(decimal)
        };
    }
    // Decimal refuses exponents past its scale; a tiny positive like
    // 1e-30 is still a charge, and a huge one is out of magnitude.
    // Both must not read as free.
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().unwrap_or(i64::MAX)),
        None => (text.as_str(), 0),
    };
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let numeric = !digits.is_empty()
        && mantissa
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'));
    if !numeric || digits.bytes().all(|b| b == b'0') {
        return if numeric {
            Money::Zero
        } else {
            Money::Unparseable
        };
    }
    if mantissa.trim_start().starts_with('-') || exponent > 6 {
        return Money::Unparseable;
    }
    if exponent < -28 {
        return Money::Positive(Decimal::new(1, 28));
    }
    Money::Unparseable
}

/// Normalized key: lowercase alphanumerics only, so `cost_usd`,
/// `costUsd`, `Cost-USD`, and `cost usd` are the same key.
fn normalize(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_catalogue_key(normalized: &str) -> bool {
    matches!(
        normalized,
        "pricing" | "prices" | "rates" | "ratecard" | "pricecard" | "tariff" | "tariffs"
    )
}

/// Excluded shapes: limits, estimates, rates, and flags are not charges.
fn excluded(normalized: &str) -> bool {
    // Hard exclusions win even over spend wording ("spending_limit").
    if ["limit", "cap", "budget", "allowance", "maximum"]
        .iter()
        .any(|needle| normalized.contains(needle))
    {
        return true;
    }
    // Spend wording is a charge even in daily shape
    // ("daily_cost_used"); bare "daily_cost_usd" is the quota-limit
    // field name and is not.
    if normalized.contains("used") || normalized.contains("spent") {
        return false;
    }
    [
        "dailycost",
        "estimated",
        "estimate",
        "forecast",
        "projected",
        "pertoken",
        "permillion",
        "per1k",
        "per1000",
        "perrequest",
        "perunit",
        "unitprice",
        "unitcost",
        "priceper",
        "costper",
        "costfree",
        "costless",
        "chargeable",
        "prepaid",
        "feedback",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
        || normalized.ends_with("rate")
        || normalized.starts_with("max")
}

fn is_charge_key(normalized: &str, include_price: bool) -> bool {
    if normalized.is_empty() || excluded(normalized) || is_catalogue_key(normalized) {
        return false;
    }
    if normalized.contains("cost")
        || normalized.contains("billed")
        || normalized.contains("charge")
        || normalized.contains("spent")
        || normalized.contains("spend")
        || normalized.contains("billingamount")
        || normalized.contains("billingtotal")
        || normalized.contains("amountdue")
        || normalized.contains("totaldue")
        || normalized.contains("balancedue")
        || normalized.contains("amountpaid")
        || normalized.contains("totalpaid")
        || normalized.contains("usedusd")
        || normalized.contains("usdused")
        || normalized == "amountusd"
        || normalized == "usdamount"
        || normalized == "fee"
        || normalized == "fees"
        || normalized.ends_with("fee")
        || normalized.ends_with("fees")
    {
        return true;
    }
    include_price && normalized.contains("price")
}

/// Exact strong keys: a bool or an empty/container value under one of
/// these is money-shaped and cannot prove free. A bool under a merely
/// charge-containing key (`billing_enabled`) is a flag, not money.
fn is_exact_charge_key(normalized: &str) -> bool {
    matches!(
        normalized,
        "cost"
            | "totalcost"
            | "costusd"
            | "usdcost"
            | "price"
            | "totalprice"
            | "priceusd"
            | "amountdue"
            | "totaldue"
            | "billed"
            | "charged"
            | "charge"
            | "fee"
            | "fees"
            | "amount"
            | "amountusd"
    )
}

/// Amount-shaped keys that count only inside a charge/billing parent.
fn is_context_amount_key(normalized: &str) -> bool {
    matches!(
        normalized,
        "amount" | "value" | "total" | "usd" | "subtotal" | "input" | "output" | "net" | "gross"
    )
}

/// Keys whose object value is a charge context for its children.
fn opens_charge_context(normalized: &str) -> bool {
    normalized.contains("billing")
        || normalized.contains("cost")
        || normalized.contains("charge")
        || normalized.contains("price")
        || normalized.contains("invoice")
        || normalized.contains("payment")
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Str(String),
    Num(String),
    True,
    False,
    Null,
    Invalid,
}

fn next_token(body: &[u8], pos: &mut usize) -> Option<Tok> {
    while *pos < body.len() && matches!(body[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
    let byte = *body.get(*pos)?;
    *pos += 1;
    Some(match byte {
        b'{' => Tok::LBrace,
        b'}' => Tok::RBrace,
        b'[' => Tok::LBracket,
        b']' => Tok::RBracket,
        b':' => Tok::Colon,
        b',' => Tok::Comma,
        b'"' => match scan_string(body, pos) {
            Some(text) => Tok::Str(text),
            None => Tok::Invalid,
        },
        b'-' | b'0'..=b'9' => {
            let start = *pos - 1;
            while *pos < body.len()
                && matches!(body[*pos], b'0'..=b'9' | b'.' | b'e' | b'E' | b'-' | b'+')
            {
                *pos += 1;
            }
            Tok::Num(String::from_utf8_lossy(&body[start..*pos]).into_owned())
        }
        b'a'..=b'z' | b'A'..=b'Z' => {
            let start = *pos - 1;
            while *pos < body.len() && body[*pos].is_ascii_alphabetic() {
                *pos += 1;
            }
            match &body[start..*pos] {
                b"true" => Tok::True,
                b"false" => Tok::False,
                b"null" => Tok::Null,
                _ => Tok::Invalid,
            }
        }
        _ => Tok::Invalid,
    })
}

/// Decode a JSON string starting just after the opening quote.
/// `None` on unterminated/invalid escape/control character.
fn scan_string(body: &[u8], pos: &mut usize) -> Option<String> {
    let mut out = String::new();
    loop {
        let byte = *body.get(*pos)?;
        *pos += 1;
        match byte {
            b'"' => return Some(out),
            b'\\' => {
                let escape = *body.get(*pos)?;
                *pos += 1;
                match escape {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{8}'),
                    b'f' => out.push('\u{c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let unit = scan_hex4(body, pos)?;
                        if (0xD800..0xDC00).contains(&unit) {
                            // High surrogate: pair with a following \uXXXX.
                            if body.get(*pos) == Some(&b'\\') && body.get(*pos + 1) == Some(&b'u') {
                                *pos += 2;
                                let low = scan_hex4(body, pos)?;
                                let combined =
                                    0x10000 + ((unit - 0xD800) << 10) + low.wrapping_sub(0xDC00);
                                out.push(char::from_u32(combined).unwrap_or('\u{fffd}'));
                            } else {
                                out.push('\u{fffd}');
                            }
                        } else {
                            out.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
                        }
                    }
                    _ => return None,
                }
            }
            0x00..=0x1F => return None,
            _ => {
                // Copy one UTF-8 sequence verbatim; invalid UTF-8 in a
                // key simply will not normalize to a charge key, and in
                // a value it is not money. Lossy is safe here.
                let start = *pos - 1;
                let width = utf8_width(byte);
                let end = (*pos + width - 1).min(body.len());
                out.push_str(&String::from_utf8_lossy(&body[start..end]));
                *pos = end;
            }
        }
    }
}
fn scan_hex4(body: &[u8], pos: &mut usize) -> Option<u32> {
    let slice = body.get(*pos..*pos + 4)?;
    let text = std::str::from_utf8(slice).ok()?;
    let value = u32::from_str_radix(text, 16).ok()?;
    *pos += 4;
    Some(value)
}
fn utf8_width(byte: u8) -> usize {
    match byte {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Normal,
    Charge,
    Catalogue,
}
#[derive(Clone, Copy, PartialEq)]
enum State {
    ObjKey,
    ObjColon,
    ObjValue,
    ObjComma,
    ArrValue,
    ArrComma,
}
struct Frame {
    state: State,
    keys: HashSet<String>,
    context: Context,
    /// This container is the value of an exact charge key.
    exact_charge: bool,
    /// Charge evaluations seen when the container opened; an exact
    /// charge container that closes with no charge value inside it
    /// (`cost:{}`, `cost:{"currency":"USD"}`) cannot prove free.
    evaluations_at_open: usize,
    pending: Option<Pending>,
}
#[derive(Clone)]
struct Pending {
    normalized: String,
    charge: bool,
    exact: bool,
}

/// Scan the whole body for charge-shaped fields at any depth, in
/// arrays and error/metadata objects included. Iterative and bounded;
/// anything it cannot account for sets `unscannable` and a flat
/// key:value pass still harvests visible charges from the remains
/// (truncated bodies with a visible cost must arm, A1).
pub(crate) fn scan_cost(body: &[u8], include_price: bool) -> CostScan {
    let mut scan = CostScan::default();
    let mut evaluations = 0usize;
    let mut frames: Vec<Frame> = Vec::new();
    let mut root_done = false;
    let mut pos = 0usize;
    let mut structural_ok = true;

    // Evaluate a scalar that sits in a charge position.
    macro_rules! eval_scalar {
        ($tok:expr, $exact:expr) => {
            match $tok {
                Tok::Num(raw) | Tok::Str(raw) => {
                    evaluations += 1;
                    scan.eval_money(raw);
                }
                Tok::True | Tok::False => {
                    evaluations += 1;
                    if $exact {
                        scan.unparseable = true;
                    }
                }
                Tok::Null => {
                    evaluations += 1;
                }
                _ => {}
            }
        };
    }

    while let Some(tok) = next_token(body, &mut pos) {
        if tok == Tok::Invalid {
            structural_ok = false;
            break;
        }
        if frames.is_empty() {
            if root_done {
                structural_ok = false; // trailing garbage
                break;
            }
            match tok {
                Tok::LBrace | Tok::LBracket => {
                    frames.push(Frame {
                        state: if tok == Tok::LBrace {
                            State::ObjKey
                        } else {
                            State::ArrValue
                        },
                        keys: HashSet::new(),
                        context: Context::Normal,
                        exact_charge: false,
                        evaluations_at_open: evaluations,
                        pending: None,
                    });
                }
                Tok::Str(_) | Tok::Num(_) | Tok::True | Tok::False | Tok::Null => {
                    root_done = true;
                }
                _ => {
                    structural_ok = false;
                    break;
                }
            }
            continue;
        }
        let depth = frames.len();
        let frame = frames.last_mut().unwrap();
        match frame.state {
            State::ObjKey => match tok {
                Tok::RBrace => {
                    let closed = frames.pop().unwrap();
                    close_frame(&mut scan, &closed, evaluations);
                    complete_value(&mut frames, &mut root_done);
                }
                Tok::Str(key) => {
                    if !frame.keys.insert(key.clone()) {
                        // Duplicate keys: Value would silently keep the
                        // last; the body is not fully accountable.
                        scan.unscannable = true;
                    }
                    let normalized = normalize(&key);
                    let charge = frame.context != Context::Catalogue
                        && (is_charge_key(&normalized, include_price)
                            || (frame.context == Context::Charge
                                && is_context_amount_key(&normalized)));
                    frame.pending = Some(Pending {
                        exact: is_exact_charge_key(&normalized)
                            || (frame.context == Context::Charge
                                && is_context_amount_key(&normalized)),
                        charge,
                        normalized,
                    });
                    frame.state = State::ObjColon;
                }
                _ => {
                    structural_ok = false;
                    break;
                }
            },
            State::ObjColon => {
                if tok == Tok::Colon {
                    frame.state = State::ObjValue;
                } else {
                    structural_ok = false;
                    break;
                }
            }
            State::ObjValue => {
                let pending = frame.pending.take().unwrap();
                let parent_context = frame.context;
                match tok {
                    Tok::LBrace | Tok::LBracket => {
                        if depth >= MAX_DEPTH {
                            structural_ok = false;
                            break;
                        }
                        let context = if parent_context == Context::Catalogue
                            || is_catalogue_key(&pending.normalized)
                        {
                            Context::Catalogue
                        } else if opens_charge_context(&pending.normalized) || pending.charge {
                            Context::Charge
                        } else {
                            Context::Normal
                        };
                        frame.state = State::ObjComma;
                        frames.push(Frame {
                            state: if tok == Tok::LBrace {
                                State::ObjKey
                            } else {
                                State::ArrValue
                            },
                            keys: HashSet::new(),
                            context,
                            exact_charge: pending.charge && pending.exact,
                            evaluations_at_open: evaluations,
                            pending: None,
                        });
                    }
                    Tok::Str(_) | Tok::Num(_) | Tok::True | Tok::False | Tok::Null => {
                        if pending.charge {
                            eval_scalar!(&tok, pending.exact);
                        }
                        frame.state = State::ObjComma;
                    }
                    _ => {
                        structural_ok = false;
                        break;
                    }
                }
            }
            State::ObjComma => match tok {
                Tok::Comma => frame.state = State::ObjKey,
                Tok::RBrace => {
                    let closed = frames.pop().unwrap();
                    close_frame(&mut scan, &closed, evaluations);
                    complete_value(&mut frames, &mut root_done);
                }
                _ => {
                    structural_ok = false;
                    break;
                }
            },
            State::ArrValue => match tok {
                Tok::RBracket => {
                    let closed = frames.pop().unwrap();
                    close_frame(&mut scan, &closed, evaluations);
                    complete_value(&mut frames, &mut root_done);
                }
                Tok::LBrace | Tok::LBracket => {
                    if depth >= MAX_DEPTH {
                        structural_ok = false;
                        break;
                    }
                    let context = frame.context;
                    frame.state = State::ArrComma;
                    frames.push(Frame {
                        state: if tok == Tok::LBrace {
                            State::ObjKey
                        } else {
                            State::ArrValue
                        },
                        keys: HashSet::new(),
                        context,
                        exact_charge: false,
                        evaluations_at_open: evaluations,
                        pending: None,
                    });
                }
                Tok::Str(_) | Tok::Num(_) | Tok::True | Tok::False | Tok::Null => {
                    // Direct elements of an exact-charge array are money.
                    if frame.exact_charge && frame.context != Context::Catalogue {
                        eval_scalar!(&tok, true);
                    }
                    frame.state = State::ArrComma;
                }
                _ => {
                    structural_ok = false;
                    break;
                }
            },
            State::ArrComma => match tok {
                Tok::Comma => frame.state = State::ArrValue,
                Tok::RBracket => {
                    let closed = frames.pop().unwrap();
                    close_frame(&mut scan, &closed, evaluations);
                    complete_value(&mut frames, &mut root_done);
                }
                _ => {
                    structural_ok = false;
                    break;
                }
            },
        }
    }
    if !structural_ok || !frames.is_empty() || !root_done {
        scan.unscannable = true;
        // Harvest visible charges from the remains: a truncated or
        // malformed body with a readable positive cost still arms.
        scan.merge(flat_scan(body, include_price));
    }
    scan
}

fn close_frame(scan: &mut CostScan, frame: &Frame, evaluations: usize) {
    if frame.exact_charge
        && frame.context != Context::Catalogue
        && evaluations == frame.evaluations_at_open
    {
        scan.unparseable = true;
    }
}
fn complete_value(frames: &mut [Frame], root_done: &mut bool) {
    match frames.last_mut() {
        None => *root_done = true,
        Some(parent) => {
            parent.state = match parent.state {
                State::ObjValue | State::ObjComma => State::ObjComma,
                _ => State::ArrComma,
            };
        }
    }
}

/// Flat `"key": value` harvest for bodies the structural pass could
/// not account for. String contents are single tokens, so a charge
/// pattern quoted inside message content never matches.
fn flat_scan(body: &[u8], include_price: bool) -> CostScan {
    let mut scan = CostScan {
        unscannable: true,
        ..CostScan::default()
    };
    let mut pos = 0usize;
    let mut previous: Option<Tok> = None;
    let mut pending: Option<Pending> = None;
    while let Some(tok) = next_token(body, &mut pos) {
        match (&previous, &tok) {
            (Some(Tok::Str(key)), Tok::Colon) => {
                let normalized = normalize(key);
                pending = Some(Pending {
                    charge: is_charge_key(&normalized, include_price),
                    exact: is_exact_charge_key(&normalized),
                    normalized,
                });
            }
            _ => {
                if let Some(pending) = pending.take() {
                    if pending.charge {
                        match &tok {
                            Tok::Num(raw) | Tok::Str(raw) => scan.eval_money(raw),
                            Tok::True | Tok::False if pending.exact => {
                                scan.unparseable = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if tok == Tok::Invalid {
            break;
        }
        previous = Some(tok);
    }
    scan
}

/// True when the raw JSON has duplicate object keys at any level, or
/// cannot be fully accounted for. `serde_json::Value` deduplicates
/// silently, so exact-shape persisted records must check the raw text
/// before trusting the parsed shape (A3/A4).
pub(crate) fn has_duplicate_or_unscannable(body: &[u8]) -> bool {
    scan_cost(body, false).unscannable
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(body: &str) -> CostScan {
        scan_cost(body.as_bytes(), true)
    }

    #[test]
    fn charge_keys_anywhere_and_variants() {
        for body in [
            r#"{"cost_usd":0.25}"#,
            r#"{"usage":{"cost":0.25}}"#,
            r#"{"usage":{"total_cost":"0.25"}}"#,
            r#"{"total_cost":2.5e-1}"#,
            r#"{"error":{"cost_usd":0.25}}"#,
            r#"{"choices":[{"cost_usd":0.25}]}"#,
            r#"{"usage":{"details":{"cost_usd":0.25}}}"#,
            r#"{"billing":{"cost_usd":0.25}}"#,
            r#"{"billing":{"amount":0.25}}"#,
            r#"{"cost":{"usd":0.25}}"#,
            r#"{"cost":{"input":0.1,"output":0.2}}"#,
            r#"{"data":[{"cost_usd":0.25}]}"#,
            r#"{"Cost_USD":0.25}"#,
            r#"{"costUsd":0.25}"#,
            r#"{"cost-usd":0.25}"#,
            "{\"cost\\u005fusd\":0.25}",
            r#"{"price":0.25}"#,
            r#"{"total_price":0.25}"#,
            r#"{"amount_due":0.25}"#,
            r#"{"billed_amount":0.25}"#,
            r#"{"charge":0.25}"#,
            r#"{"service_fee":0.25}"#,
            r#"{"amount_usd":0.25}"#,
            r#"{"cost":[0,0.25]}"#,
            r#"{"cost_usd":"$0.25"}"#,
            r#"{"cost_usd":1e-30}"#,
        ] {
            let result = scan(body);
            assert!(result.positive.is_some(), "{body}: {result:?}");
            assert!(!result.unscannable, "{body}: {result:?}");
        }
    }

    #[test]
    fn zero_absent_catalogue_and_limits_stay_free() {
        for body in [
            r#"{"cost_usd":0,"usage":{"cost":0.00}}"#,
            r#"{"usage":{"total_tokens":10}}"#,
            r#"{"pricing":{"input":0.048,"output":0.288}}"#,
            r#"{"data":[{"pricing":{"cost":0.5}}]}"#,
            r#"{"daily_cost_usd":1.0,"cost_limit":2}"#,
            r#"{"estimated_cost_usd":0.25}"#,
            r#"{"unit_price":0.25,"price_per_token":0.001}"#,
            r#"{"cost_free":true,"billing_enabled":true}"#,
            r#"{"balance":5,"credits":5}"#,
            r#"{"choices":[{"message":{"content":"\"cost_usd\": 0.25"}}]}"#,
            r#"{"cost":null,"billing":{"amount":0}}"#,
        ] {
            let result = scan(body);
            assert!(!result.is_billing(), "{body}: {result:?}");
            assert!(!result.unscannable, "{body}: {result:?}");
        }
        // Metadata scan: catalogue price shapes are not charges.
        let metadata = scan_cost(br#"{"price":0.25,"total_cost":0}"#, false);
        assert!(!metadata.is_billing(), "{metadata:?}");
        let metadata = scan_cost(br#"{"total_cost":0.25}"#, false);
        assert!(metadata.positive.is_some(), "{metadata:?}");
    }

    #[test]
    fn unparseable_and_unscannable_fail_closed() {
        for body in [
            r#"{"cost_usd":"not-money"}"#,
            r#"{"cost_usd":-1}"#,
            r#"{"cost_usd":true}"#,
            r#"{"cost":{}}"#,
            r#"{"cost":{"currency":"USD"}}"#,
            r#"{"cost_usd":10000000}"#,
        ] {
            assert!(scan(body).unparseable, "{body}");
        }
        // Truncated with visible cost: positive harvested + unscannable.
        let truncated = scan(r#"{"cost_usd":0.25,"choices":[{"message":"#);
        assert!(truncated.positive.is_some() && truncated.unscannable);
        // Truncated mid-value and at the value boundary.
        assert!(scan(r#"{"cost_usd":0.2"#).positive.is_some());
        assert!(scan(r#"{"cost_usd":"#).unscannable);
        // Duplicate keys: both values scanned, body unscannable.
        let dup = scan(r#"{"cost_usd":0,"cost_usd":0.25}"#);
        assert!(dup.positive.is_some() && dup.unscannable);
        let dup_zero = scan(r#"{"a":1,"a":2,"cost_usd":0}"#);
        assert!(!dup_zero.is_billing() && dup_zero.unscannable);
        // Deep nesting: iterative, no overflow; cost still found, and
        // past the depth bound the body is unscannable, never free.
        let deep = format!(
            "{{\"cost_usd\":0.25,\"x\":{}1{}}}",
            "[".repeat(200),
            "]".repeat(200)
        );
        let result = scan(&deep);
        assert!(
            result.positive.is_some() && !result.unscannable,
            "{result:?}"
        );
        let deeper = format!(
            "{{\"cost_usd\":0.25,\"x\":{}1{}}}",
            "[".repeat(5000),
            "]".repeat(5000)
        );
        let result = scan(&deeper);
        assert!(
            result.positive.is_some() && result.unscannable,
            "{result:?}"
        );
        // Duplicate detection at any level, escaped keys included.
        assert!(has_duplicate_or_unscannable(br#"{"a":{"b":1,"b":2}}"#));
        assert!(has_duplicate_or_unscannable(
            "{\"a\":1,\"\\u0061\":2}".as_bytes()
        ));
        assert!(!has_duplicate_or_unscannable(br#"{"a":{"b":1},"c":[1,2]}"#));
    }
}
