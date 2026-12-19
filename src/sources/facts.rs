//! Checked decimals and the versioned whole-clause factual catalog.
use super::opportunities::InputError;
use crate::domain::evidence::{EvidenceData, EvidenceSnapshot};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use std::{collections::BTreeMap, ops::Range};

pub const FRAME_VERSION: &str = "id-facts-v1";
pub const MARKET_URL: &str = "https://data-api.binance.vision/api/v3/ticker/24hr";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactDecimal {
    source: String,
    value: Decimal,
}
impl serde::Serialize for ExactDecimal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.exact())
    }
}
impl ExactDecimal {
    pub fn parse(source: &str) -> Result<Self, InputError> {
        let unsigned = source.strip_prefix(['+', '-']).unwrap_or(source);
        let parts: Vec<_> = unsigned.split('.').collect();
        if source.len() > 80
            || parts.is_empty()
            || parts.len() > 2
            || parts
                .iter()
                .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(InputError::new(
                "decimal",
                "Use a finite base-10 decimal without exponent notation or whitespace.",
            ));
        }
        let value = Decimal::from_str_exact(source).map_err(|_| {
            InputError::new(
                "decimal",
                "Decimal exceeds checked precision or range; rounding is forbidden.",
            )
        })?;
        Ok(Self {
            source: source.to_owned(),
            value,
        })
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn value(&self) -> Decimal {
        self.value
    }
    pub fn positive(&self) -> bool {
        self.value > Decimal::ZERO
    }
    pub fn negative(&self) -> bool {
        self.value < Decimal::ZERO
    }
    pub fn exact(&self) -> String {
        let value = self.value.normalize().to_string();
        if self.source.starts_with('+') && !value.starts_with('-') {
            format!("+{value}")
        } else if self.source.starts_with('-') && self.value.is_zero() {
            format!("-{value}")
        } else {
            value
        }
    }
}

pub fn decimal_spans(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut spans = Vec::new();
    for word in text.split_inclusive(char::is_whitespace) {
        let token = word.trim_end_matches(char::is_whitespace);
        let token = token
            .strip_suffix('.')
            .unwrap_or(token)
            .trim_end_matches([',', ';', '%']);
        if token.contains('.') && ExactDecimal::parse(token).is_ok() {
            spans.push(start..start + token.len());
        }
        start += word.len();
    }
    spans
}

pub fn timestamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M UTC").to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum FactValue {
    Decimal(ExactDecimal),
    Integer(u64),
    Text(String),
    Timestamp(#[serde(with = "chrono::serde::ts_milliseconds")] DateTime<Utc>),
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Fact {
    pub id: String,
    pub subject: String,
    pub kind: String,
    pub value: FactValue,
    pub unit: String,
    pub window: String,
    pub source_path: String,
    pub evidence_url: Option<String>,
    pub permitted_frames: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum FrameKind {
    Price(String),
    Change(String),
    QuoteVolume(String),
    OpportunitySummary,
    Supply,
    Verification,
    Note(usize),
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Frame {
    pub id: String,
    pub kind: FrameKind,
    pub fact_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FactLedger {
    pub facts: BTreeMap<String, Fact>,
    pub frames: BTreeMap<String, Frame>,
}

impl FactLedger {
    pub(crate) fn build(data: &EvidenceData) -> Self {
        let mut ledger = Self {
            facts: BTreeMap::new(),
            frames: BTreeMap::new(),
        };
        match data {
            EvidenceData::Market(observations) => {
                for o in observations {
                    let subject = &o.pair().label;
                    let symbol = &o.pair().symbol;
                    let f = o.fields();
                    let frame_ids = [
                        format!("{symbol}.price"),
                        format!("{symbol}.change"),
                        format!("{symbol}.volume"),
                    ];
                    let values = [
                        ("label", FactValue::Text(subject.clone()), "entity"),
                        ("quote", FactValue::Text(o.pair().quote.clone()), "quote"),
                        ("venue", FactValue::Text("Binance".into()), "exchange"),
                        (
                            "lastPrice",
                            FactValue::Decimal(f.last_price.clone()),
                            "USDT",
                        ),
                        (
                            "priceChangePercent",
                            FactValue::Decimal(f.price_change_percent.clone()),
                            "%",
                        ),
                        (
                            "quoteVolume",
                            FactValue::Decimal(f.quote_volume.clone()),
                            "USDT",
                        ),
                        ("openTime", FactValue::Timestamp(o.open_time()), "UTC"),
                        ("closeTime", FactValue::Timestamp(o.close_time()), "UTC"),
                        ("window", FactValue::Integer(24), "hours"),
                    ];
                    for (kind, value, unit) in values {
                        let id = format!("{symbol}.{kind}");
                        ledger.facts.insert(
                            id.clone(),
                            Fact {
                                id,
                                subject: subject.clone(),
                                kind: kind.into(),
                                value,
                                unit: unit.into(),
                                window: "rolling-24h".into(),
                                source_path: format!("ticker[{symbol}].{kind}"),
                                evidence_url: Some(MARKET_URL.into()),
                                permitted_frames: frame_ids.to_vec(),
                            },
                        );
                    }
                    for (id, kind, keys) in [
                        (
                            &frame_ids[0],
                            FrameKind::Price(symbol.clone()),
                            vec!["label", "quote", "venue", "lastPrice", "closeTime"],
                        ),
                        (
                            &frame_ids[1],
                            FrameKind::Change(symbol.clone()),
                            vec![
                                "label",
                                "venue",
                                "priceChangePercent",
                                "window",
                                "openTime",
                                "closeTime",
                            ],
                        ),
                        (
                            &frame_ids[2],
                            FrameKind::QuoteVolume(symbol.clone()),
                            vec![
                                "label",
                                "quote",
                                "venue",
                                "quoteVolume",
                                "window",
                                "openTime",
                                "closeTime",
                            ],
                        ),
                    ] {
                        ledger.frames.insert(
                            id.clone(),
                            Frame {
                                id: id.clone(),
                                kind,
                                fact_ids: keys.iter().map(|k| format!("{symbol}.{k}")).collect(),
                            },
                        );
                    }
                }
            }
            EvidenceData::Opportunity(o) => {
                let mut values = vec![
                    (
                        "project".to_owned(),
                        FactValue::Text(o.display_name().into()),
                        "entity",
                    ),
                    (
                        "free".into(),
                        FactValue::Text(o.what_is_free().into()),
                        "item",
                    ),
                    (
                        "costs".into(),
                        FactValue::Text(o.costs().qualifier().into()),
                        "costs",
                    ),
                    (
                        "deadline".into(),
                        o.deadline()
                            .map(FactValue::Timestamp)
                            .unwrap_or(FactValue::Unknown),
                        "UTC",
                    ),
                    (
                        "supply".into(),
                        o.supply()
                            .map(FactValue::Integer)
                            .unwrap_or(FactValue::Unknown),
                        "total announced",
                    ),
                    (
                        "verified_at".into(),
                        FactValue::Timestamp(o.verified_at()),
                        "UTC",
                    ),
                    (
                        "official_url".into(),
                        FactValue::Text(o.official_url().into()),
                        "URL",
                    ),
                    (
                        "verification_url".into(),
                        FactValue::Text(o.verification_url().into()),
                        "URL",
                    ),
                ];
                for (i, note) in o.verified_notes().iter().enumerate() {
                    values.push((
                        format!("note{i}"),
                        FactValue::Text(note.clone()),
                        "verified note",
                    ));
                }
                let mut frames = vec![
                    (
                        "op.summary".to_owned(),
                        FrameKind::OpportunitySummary,
                        vec![
                            "project".to_owned(),
                            "free".into(),
                            "costs".into(),
                            "deadline".into(),
                        ],
                    ),
                    (
                        "op.supply".into(),
                        FrameKind::Supply,
                        vec!["project".into(), "supply".into()],
                    ),
                    (
                        "op.verification".into(),
                        FrameKind::Verification,
                        vec!["verified_at".into(), "verification_url".into()],
                    ),
                ];
                for i in 0..o.verified_notes().len() {
                    frames.push((
                        format!("op.note{i}"),
                        FrameKind::Note(i),
                        vec![format!("note{i}")],
                    ));
                }
                for (key, value, unit) in values {
                    let id = format!("op.{key}");
                    ledger.facts.insert(
                        id.clone(),
                        Fact {
                            id,
                            subject: o.display_name().into(),
                            kind: key.clone(),
                            value,
                            unit: unit.into(),
                            window: "human-verified".into(),
                            source_path: format!("opportunities[{}].{key}", o.id()),
                            evidence_url: Some(o.verification_url().into()),
                            permitted_frames: frames
                                .iter()
                                .filter(|(_, _, keys)| keys.contains(&key))
                                .map(|(id, _, _)| id.clone())
                                .collect(),
                        },
                    );
                }
                for (id, kind, keys) in frames {
                    ledger.frames.insert(
                        id.clone(),
                        Frame {
                            id,
                            kind,
                            fact_ids: keys.iter().map(|k| format!("op.{k}")).collect(),
                        },
                    );
                }
            }
        }
        ledger
    }
}

/// Re-render from immutable typed evidence, never from candidate text or a cached attribution.
pub fn render_frame(snapshot: &EvidenceSnapshot, id: &str) -> Option<String> {
    let frame = snapshot.ledger().frames.get(id)?;
    match (&frame.kind, snapshot.data()) {
        (FrameKind::Price(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!("{} di Binance tercatat {} {} pada {}.", o.pair().label, o.fields().last_price.exact(), o.pair().quote, timestamp(o.close_time())))
        },
        (FrameKind::Change(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!("Perubahan {} di Binance {}% dalam jendela 24 jam dari {} sampai {}.", o.pair().label, o.fields().price_change_percent.exact(), timestamp(o.open_time()), timestamp(o.close_time())))
        },
        (FrameKind::QuoteVolume(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!("Volume {} di Binance {} {} dalam jendela 24 jam dari {} sampai {}.", o.pair().label, o.fields().quote_volume.exact(), o.pair().quote, timestamp(o.open_time()), timestamp(o.close_time())))
        },
        (FrameKind::OpportunitySummary, EvidenceData::Opportunity(o)) => Some(format!("{}: {} gratis, {}, {}.", o.display_name(), o.what_is_free(), o.costs().qualifier(), o.deadline().map(|t| format!("tenggat {}", timestamp(t))).unwrap_or_else(|| "tenggat belum diketahui".into()))),
        (FrameKind::Supply, EvidenceData::Opportunity(o)) => Some(format!("{}: {}.", o.display_name(), o.supply().map(|n| format!("total pasokan diumumkan {n}, bukan sisa pasokan")).unwrap_or_else(|| "total pasokan belum diketahui, sisa pasokan tidak disimpulkan".into()))),
        (FrameKind::Verification, EvidenceData::Opportunity(o)) => Some(format!("Pernyataan diverifikasi manusia pada {}; sumber tidak menjamin keamanan, kelayakan, alokasi, atau hasil klaim.", timestamp(o.verified_at()))),
        (FrameKind::Note(i), EvidenceData::Opportunity(o)) => Some(o.verified_notes().get(*i)?.clone()),
        _ => None,
    }
}

/// English whole-frame rendering for the Persona Engine. Renderer-owned and
/// deterministic, like `render_frame`; the model never writes these bytes.
/// Covers the market frames (price, change, quote volume). Opportunity
/// frames have no English rendering in Phase A: opportunity briefs are
/// commentary-only plus the renderer-owned official URL, so this returns
/// `None` for them. The Indonesian `render_frame` is unchanged.
pub fn render_frame_en(snapshot: &EvidenceSnapshot, id: &str) -> Option<String> {
    let frame = snapshot.ledger().frames.get(id)?;
    match (&frame.kind, snapshot.data()) {
        (FrameKind::Price(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!(
                "{} on Binance was recorded at {} {} at {}.",
                o.pair().label,
                o.fields().last_price.exact(),
                o.pair().quote,
                timestamp(o.close_time())
            ))
        }
        (FrameKind::Change(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!(
                "The change for {} on Binance was {}% over the 24 hour window from {} to {}.",
                o.pair().label,
                o.fields().price_change_percent.exact(),
                timestamp(o.open_time()),
                timestamp(o.close_time())
            ))
        }
        (FrameKind::QuoteVolume(symbol), EvidenceData::Market(observations)) => {
            let o = observations.iter().find(|o| &o.pair().symbol == symbol)?;
            Some(format!(
                "The volume for {} on Binance was {} {} over the 24 hour window from {} to {}.",
                o.pair().label,
                o.fields().quote_volume.exact(),
                o.pair().quote,
                timestamp(o.open_time()),
                timestamp(o.close_time())
            ))
        }
        _ => None,
    }
}

pub fn source_references(snapshot: &EvidenceSnapshot) -> Vec<String> {
    match snapshot.data() {
        EvidenceData::Market(observations) => {
            let mut lines = vec![format!("Sumber: Binance {MARKET_URL}")];
            for o in observations { lines.push(format!("{}: pengamatan {}, hanya pasangan di Binance dengan kuotasi {}.", o.pair().label, timestamp(o.close_time()), o.pair().quote)); }
            lines.push("Data bursa ini tidak mewakili seluruh pasar dan tidak menjelaskan penyebab perubahan harga.".into()); lines
        },
        EvidenceData::Opportunity(o) => vec![format!("Sumber resmi: {}", o.official_url()), format!("Sumber verifikasi: {}", o.verification_url()),
            format!("Verifikasi manusia: {}; sumber tidak menjamin keamanan, kelayakan, alokasi, atau hasil klaim.", timestamp(o.verified_at()))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_decimals_never_round_or_abbreviate() {
        for (raw, expected) in [
            ("1.2300", "1.23"),
            ("+2.000", "+2"),
            ("-0.00100", "-0.001"),
            ("-0.00", "-0"),
            (
                "0.0000000000000000000000000001",
                "0.0000000000000000000000000001",
            ),
            (
                "79228162514264337593543950335",
                "79228162514264337593543950335",
            ),
        ] {
            let d = ExactDecimal::parse(raw).unwrap();
            assert_eq!(d.source(), raw);
            assert_eq!(d.exact(), expected);
        }
        for raw in [
            "NaN",
            "Infinity",
            "1e3",
            "1.00000000000000000000000000001",
            "79228162514264337593543950336",
            " 1",
            "1.",
            ".1",
            "1.2.3",
        ] {
            assert!(ExactDecimal::parse(raw).is_err(), "{raw}");
        }
    }
}
