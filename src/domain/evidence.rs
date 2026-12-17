//! Snapshots expose shared borrows only. A refresh creates a new snapshot.
use crate::{
    domain::ids::{content_hash, ordered_hash},
    providers::PrivateBytes,
    sources::{
        facts::{FactLedger, FRAME_VERSION},
        market::MarketObservation,
        opportunities::{InputError, Opportunity},
    },
};
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Market,
    Opportunity,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceData {
    Market(Vec<MarketObservation>),
    Opportunity(Box<Opportunity>),
}

#[derive(Debug, Clone)]
pub struct EvidenceSnapshot {
    id: String,
    source: String,
    parameters: String,
    fetched_at: DateTime<Utc>,
    raw: PrivateBytes,
    raw_hash: String,
    hash: String,
    data: EvidenceData,
    ledger: FactLedger,
}
impl EvidenceSnapshot {
    pub fn market(
        id: &str,
        fetched_at: DateTime<Utc>,
        raw: Vec<u8>,
        mut observations: Vec<MarketObservation>,
    ) -> Result<Self, InputError> {
        if observations.is_empty() || observations.len() > 10 || raw.len() > 1024 * 1024 {
            return Err(InputError::new(
                "snapshot",
                "A market snapshot needs 1-10 pairs and at most 1 MiB of raw evidence.",
            ));
        }
        let mut symbols = BTreeSet::new();
        if observations
            .iter()
            .any(|o| !symbols.insert(o.pair().symbol.clone()))
        {
            return Err(InputError::new("snapshot", "Duplicate market pair."));
        }
        observations.sort_by(|a, b| a.pair().symbol.cmp(&b.pair().symbol));
        let parameters = format!(
            "symbols={};type=FULL",
            symbols.into_iter().collect::<Vec<_>>().join(",")
        );
        Self::new(
            id,
            "Binance",
            parameters,
            fetched_at,
            raw,
            EvidenceData::Market(observations),
        )
    }
    pub fn opportunity(
        id: &str,
        imported_at: DateTime<Utc>,
        raw_file: Vec<u8>,
        opportunity: Opportunity,
    ) -> Result<Self, InputError> {
        if raw_file.len() > 128 * 1024 {
            return Err(InputError::new(
                "snapshot",
                "Opportunity raw file exceeds 128 KiB.",
            ));
        }
        let catalog = crate::sources::opportunities::parse_file(&raw_file, imported_at)?;
        if !catalog.entries().iter().any(|entry| {
            entry.id() == opportunity.id() && entry.version_hash() == opportunity.version_hash()
        }) {
            return Err(InputError::new(
                "snapshot",
                "Bind the opportunity version actually present in the validated raw file.",
            ));
        }
        Self::new(
            id,
            "human-verified-file",
            content_hash(&raw_file),
            imported_at,
            raw_file,
            EvidenceData::Opportunity(Box::new(opportunity)),
        )
    }
    fn new(
        id: &str,
        source: &str,
        parameters: String,
        fetched_at: DateTime<Utc>,
        raw: Vec<u8>,
        data: EvidenceData,
    ) -> Result<Self, InputError> {
        if id.is_empty() || id.len() > 128 {
            return Err(InputError::new(
                "snapshot.id",
                "Provide a stable snapshot ID up to 128 bytes.",
            ));
        }
        // Only milliseconds persist, and fetched_at enters the content hash:
        // canonicalize here so the hash is stable across store/reload. A live
        // clock stamp carries sub-millisecond digits that would otherwise
        // make every reloaded snapshot fail its hash check.
        let fetched_at =
            DateTime::from_timestamp_millis(fetched_at.timestamp_millis()).unwrap_or(fetched_at);
        let ledger = FactLedger::build(&data);
        let raw_hash = content_hash(&raw);
        let mut fields = vec![
            "snapshot-v1".into(),
            "normalization-v1".into(),
            FRAME_VERSION.into(),
            id.into(),
            source.into(),
            parameters.clone(),
            fetched_at.to_rfc3339(),
            raw_hash.clone(),
        ];
        match &data {
            EvidenceData::Market(observations) => {
                for o in observations {
                    let f = o.fields();
                    fields.extend([
                        o.pair().symbol.clone(),
                        o.pair().label.clone(),
                        o.pair().quote.clone(),
                        f.last_price.exact(),
                        f.price_change_percent.exact(),
                        f.volume.exact(),
                        f.quote_volume.exact(),
                        f.high_price.exact(),
                        f.low_price.exact(),
                        f.open_price.exact(),
                        f.count.to_string(),
                        o.open_time().to_rfc3339(),
                        o.close_time().to_rfc3339(),
                    ]);
                }
            }
            EvidenceData::Opportunity(o) => fields.push(o.version_hash().into()),
        }
        Ok(Self {
            id: id.into(),
            source: source.into(),
            parameters,
            fetched_at,
            raw: PrivateBytes::new(raw),
            raw_hash,
            hash: ordered_hash(fields),
            data,
            ledger,
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn schema_version(&self) -> u32 {
        1
    }
    pub fn normalization_version(&self) -> &str {
        "normalization-v1"
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn parameters(&self) -> &str {
        &self.parameters
    }
    pub fn fetched_at(&self) -> DateTime<Utc> {
        self.fetched_at
    }
    pub fn raw(&self) -> &PrivateBytes {
        &self.raw
    }
    pub fn raw_hash(&self) -> &str {
        &self.raw_hash
    }
    pub fn hash(&self) -> &str {
        &self.hash
    }
    pub fn data(&self) -> &EvidenceData {
        &self.data
    }
    pub fn ledger(&self) -> &FactLedger {
        &self.ledger
    }
    pub fn lane(&self) -> Lane {
        match self.data {
            EvidenceData::Market(_) => Lane::Market,
            EvidenceData::Opportunity(_) => Lane::Opportunity,
        }
    }
}
