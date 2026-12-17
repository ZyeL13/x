//! Validated observations and the single-operation blocking market-source contract.
use super::{
    facts::ExactDecimal,
    opportunities::{literal_copy, InputError},
};
use chrono::{DateTime, TimeDelta, Utc};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pair {
    pub symbol: String,
    pub label: String,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MarketFields {
    pub last_price: ExactDecimal,
    pub price_change_percent: ExactDecimal,
    pub volume: ExactDecimal,
    pub quote_volume: ExactDecimal,
    pub high_price: ExactDecimal,
    pub low_price: ExactDecimal,
    pub open_price: ExactDecimal,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MarketObservation {
    pair: Pair,
    fields: MarketFields,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    open_time: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    close_time: DateTime<Utc>,
}

pub trait MarketSource: Send {
    fn fetch(&mut self, pairs: &[Pair]) -> Result<MarketReply, MarketError>;
}
#[derive(Debug, Clone)]
pub struct MarketReply {
    pub snapshot: crate::domain::evidence::EvidenceSnapshot,
    pub cache_hit: bool,
}
#[derive(Debug, Clone)]
pub struct MarketError {
    pub failure: crate::retry::Failure,
    pub code: &'static str,
    pub raw: crate::providers::PrivateBytes,
    pub body_complete: bool,
    pub bytes_observed: usize,
    pub retry_after_invalid: bool,
}
impl MarketObservation {
    pub fn new(
        pair: Pair,
        fields: MarketFields,
        open_time: DateTime<Utc>,
        close_time: DateTime<Utc>,
    ) -> Result<Self, InputError> {
        literal_copy(&pair.label, 40, "pair.label")?;
        if pair.symbol.is_empty()
            || pair.symbol.len() > 32
            || !pair
                .symbol
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            || pair.quote != "USDT"
            || pair.label.contains(['.', '?', '!'])
        {
            return Err(InputError::new(
                "pair",
                "Use a configured trusted pair label and the exact USDT quote unit.",
            ));
        }
        let f = &fields;
        if !f.last_price.positive()
            || !f.high_price.positive()
            || !f.low_price.positive()
            || !f.open_price.positive()
            || f.volume.negative()
            || f.quote_volume.negative()
            || f.count == 0
            || f.low_price.value() > f.last_price.value()
            || f.last_price.value() > f.high_price.value()
            || f.low_price.value() > f.open_price.value()
            || f.open_price.value() > f.high_price.value()
            || close_time <= open_time
            || ((close_time - open_time) - TimeDelta::hours(24))
                .num_milliseconds()
                .unsigned_abs()
                > 600_000
        {
            return Err(InputError::new("market", "Require positive consistent prices, nonnegative volumes, trades, and an ordered rolling daily window within ten minutes."));
        }
        // Open/close persist as milliseconds and enter the snapshot content
        // hash; canonicalize so the hash survives store/reload.
        let open_time =
            DateTime::from_timestamp_millis(open_time.timestamp_millis()).unwrap_or(open_time);
        let close_time =
            DateTime::from_timestamp_millis(close_time.timestamp_millis()).unwrap_or(close_time);
        Ok(Self {
            pair,
            fields,
            open_time,
            close_time,
        })
    }
    pub fn pair(&self) -> &Pair {
        &self.pair
    }
    pub fn fields(&self) -> &MarketFields {
        &self.fields
    }
    pub fn open_time(&self) -> DateTime<Utc> {
        self.open_time
    }
    pub fn close_time(&self) -> DateTime<Utc> {
        self.close_time
    }
}
