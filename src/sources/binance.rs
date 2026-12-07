//! Keyless, bounded, one-attempt Binance public market acquisition.
use super::{
    facts::{ExactDecimal, MARKET_URL},
    market::{MarketError, MarketFields, MarketObservation, MarketReply, MarketSource, Pair},
    opportunities::InputError,
};
use crate::{
    clock::Clock,
    domain::{evidence::EvidenceSnapshot, ids::content_hash},
    providers::{DeliveryCertainty, PrivateBytes},
    retry::{Failure, FailureKind},
};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{blocking::Client, redirect::Policy};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    sync::Arc,
    time::Duration,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticker {
    symbol: String,
    last_price: String,
    price_change_percent: String,
    volume: String,
    quote_volume: String,
    open_time: i64,
    close_time: i64,
    high_price: String,
    low_price: String,
    open_price: String,
    count: u64,
}
/// Durable snapshot loading reconstructs and checks every normalized value.
pub fn decode(raw: &[u8], pairs: &[Pair]) -> Result<Vec<MarketObservation>, InputError> {
    if pairs.is_empty() || pairs.len() > 10 || raw.len() > 1048576 {
        return Err(InputError::new(
            "market",
            "Require 1-10 configured pairs and a bounded body.",
        ));
    }
    let requested: BTreeMap<_, _> = pairs.iter().map(|p| (p.symbol.as_str(), p)).collect();
    if requested.len() != pairs.len() {
        return Err(InputError::new("market", "Duplicate configured pair."));
    }
    let tickers: Vec<Ticker> = serde_json::from_slice(raw).map_err(|_| {
        InputError::new(
            "market",
            "Expected a complete ticker array with all required fields.",
        )
    })?;
    let mut seen = BTreeSet::new();
    let mut observations = Vec::new();
    for t in tickers {
        let pair = requested
            .get(t.symbol.as_str())
            .ok_or_else(|| InputError::new("market", "Unexpected pair."))?;
        if !seen.insert(t.symbol) {
            return Err(InputError::new("market", "Duplicate returned pair."));
        }
        let fields = MarketFields {
            last_price: ExactDecimal::parse(&t.last_price)?,
            price_change_percent: ExactDecimal::parse(&t.price_change_percent)?,
            volume: ExactDecimal::parse(&t.volume)?,
            quote_volume: ExactDecimal::parse(&t.quote_volume)?,
            high_price: ExactDecimal::parse(&t.high_price)?,
            low_price: ExactDecimal::parse(&t.low_price)?,
            open_price: ExactDecimal::parse(&t.open_price)?,
            count: t.count,
        };
        let open = DateTime::from_timestamp_millis(t.open_time)
            .ok_or_else(|| InputError::new("market", "Invalid open timestamp."))?;
        let close = DateTime::from_timestamp_millis(t.close_time)
            .ok_or_else(|| InputError::new("market", "Invalid close timestamp."))?;
        observations.push(MarketObservation::new(
            (*pair).clone(),
            fields,
            open,
            close,
        )?);
    }
    if seen.len() != requested.len() {
        return Err(InputError::new("market", "A requested pair is missing."));
    }
    observations.sort_by(|a, b| a.pair().symbol.cmp(&b.pair().symbol));
    Ok(observations)
}
pub fn fresh(observations: &[MarketObservation], now: DateTime<Utc>) -> bool {
    observations.iter().all(|o| {
        o.close_time() >= now - TimeDelta::minutes(15)
            && o.close_time() <= now + TimeDelta::minutes(5)
    })
}
fn error(kind: FailureKind, code: &'static str) -> MarketError {
    MarketError {
        failure: Failure {
            kind,
            certainty: DeliveryCertainty::NotDispatched,
            retry_after: None,
            reset_at: None,
        },
        code,
        raw: PrivateBytes::new(vec![]),
        body_complete: false,
        bytes_observed: 0,
        retry_after_invalid: false,
    }
}
pub struct Binance {
    client: Client,
    endpoint: String,
    clock: Arc<dyn Clock>,
    last_start: Option<Duration>,
    cache: Option<(Vec<Pair>, Duration, EvidenceSnapshot)>,
    max_bytes: usize,
}
impl Binance {
    pub fn new(clock: Arc<dyn Clock>) -> Result<Self, MarketError> {
        Self::build(clock, MARKET_URL, 1048576)
    }
    fn build(clock: Arc<dyn Clock>, endpoint: &str, max_bytes: usize) -> Result<Self, MarketError> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| error(FailureKind::Transport, "MARKET_CLIENT"))?;
        Ok(Self {
            client,
            endpoint: endpoint.into(),
            clock,
            last_start: None,
            cache: None,
            max_bytes,
        })
    }
    #[cfg(test)]
    pub(crate) fn loopback(clock: Arc<dyn Clock>, endpoint: &str) -> Self {
        let url = reqwest::Url::parse(endpoint).unwrap();
        assert_eq!(url.scheme(), "http");
        assert!(url
            .host_str()
            .is_some_and(|h| h == "127.0.0.1" || h == "localhost"));
        Self::build(clock, endpoint, 1048576).unwrap()
    }
}
impl MarketSource for Binance {
    fn fetch(&mut self, pairs: &[Pair]) -> Result<MarketReply, MarketError> {
        if pairs.is_empty() || pairs.len() > 10 {
            return Err(error(FailureKind::InvalidInput, "MARKET_SYMBOLS_REQUIRED"));
        }
        let mut pairs = pairs.to_vec();
        pairs.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        let now = self.clock.now_utc();
        let mono = self.clock.monotonic();
        if let Some((cached, at, snapshot)) = &self.cache {
            if cached == &pairs
                && mono
                    .checked_sub(*at)
                    .is_some_and(|age| age < Duration::from_secs(60))
            {
                if let crate::domain::evidence::EvidenceData::Market(observations) = snapshot.data()
                {
                    if fresh(observations, now) {
                        return Ok(MarketReply {
                            snapshot: snapshot.clone(),
                            cache_hit: true,
                        });
                    }
                }
            }
        }
        if let Some(last) = self.last_start {
            if mono.saturating_sub(last) < Duration::from_secs(60) {
                let mut e = error(FailureKind::AdmissionDelay, "MARKET_SPACING");
                e.failure.retry_after = Some(
                    now + TimeDelta::from_std(Duration::from_secs(60) - mono.saturating_sub(last))
                        .unwrap(),
                );
                return Err(e);
            }
        }
        let symbols =
            serde_json::to_string(&pairs.iter().map(|p| p.symbol.as_str()).collect::<Vec<_>>())
                .map_err(|_| error(FailureKind::InvalidInput, "MARKET_SYMBOLS_REQUIRED"))?;
        if pairs
            .iter()
            .map(|p| &p.symbol)
            .collect::<BTreeSet<_>>()
            .len()
            != pairs.len()
            || pairs
                .iter()
                .any(|p| p.quote != "USDT" || p.symbol.is_empty())
        {
            return Err(error(FailureKind::InvalidInput, "MARKET_SYMBOLS_REQUIRED"));
        }
        let mut url = reqwest::Url::parse(&self.endpoint)
            .map_err(|_| error(FailureKind::InvalidInput, "MARKET_ENDPOINT"))?;
        url.query_pairs_mut()
            .append_pair("symbols", &symbols)
            .append_pair("type", "FULL");
        self.last_start = Some(mono);
        let mut response = self.client.get(url).send().map_err(|e| {
            let mut failure = error(
                if e.is_timeout() {
                    FailureKind::Timeout
                } else {
                    FailureKind::Transport
                },
                "MARKET_TRANSPORT",
            );
            failure.failure.certainty = DeliveryCertainty::OutcomeUnknown;
            failure
        })?;
        let status = response.status().as_u16();
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned);
        let mut raw = Vec::new();
        let complete = response
            .by_ref()
            .take(self.max_bytes as u64 + 1)
            .read_to_end(&mut raw)
            .is_ok();
        let observed = raw.len();
        let oversize = observed > self.max_bytes;
        raw.truncate(self.max_bytes);
        let mut failed = error(
            if !complete {
                FailureKind::Transport
            } else if oversize {
                FailureKind::InvalidInput
            } else {
                FailureKind::Http(status)
            },
            if oversize {
                "MARKET_RESPONSE_TOO_LARGE"
            } else {
                "MARKET_RESPONSE_REJECTED"
            },
        );
        failed.failure.certainty = DeliveryCertainty::ResponseReceived;
        failed.raw = PrivateBytes::new(raw.clone());
        failed.bytes_observed = observed;
        failed.body_complete = complete && !oversize;
        failed.failure.retry_after = retry
            .as_deref()
            .and_then(|h| crate::retry::parse_retry_after(h, now));
        failed.retry_after_invalid = retry.is_some() && failed.failure.retry_after.is_none();
        if status != 200 || !complete || oversize {
            return Err(failed);
        }
        let observations = decode(&raw, &pairs).map_err(|_| {
            failed.failure.kind = FailureKind::InvalidInput;
            failed.clone()
        })?;
        if !fresh(&observations, self.clock.now_utc()) {
            failed.failure.kind = FailureKind::InvalidInput;
            failed.code = "MARKET_STALE";
            return Err(failed);
        }
        let fetched = self.clock.now_utc();
        let key = format!("{}-{}", fetched.timestamp_millis(), content_hash(&raw));
        let snapshot =
            EvidenceSnapshot::market(&key, fetched, raw, observations).map_err(|_| failed)?;
        self.cache = Some((pairs, mono, snapshot.clone()));
        Ok(MarketReply {
            snapshot,
            cache_hit: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{clock::TestClock, editorial::fixtures};
    use serde_json::{json, Value};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
    };
    fn pairs() -> Vec<Pair> {
        vec![
            Pair {
                symbol: "BTCUSDT".into(),
                label: "BTC/USDT".into(),
                quote: "USDT".into(),
            },
            Pair {
                symbol: "ETHUSDT".into(),
                label: "ETH/USDT".into(),
                quote: "USDT".into(),
            },
        ]
    }
    pub(crate) fn body() -> Value {
        json!([{"symbol":"BTCUSDT","lastPrice":"97000.1200","priceChangePercent":"-1.2500","volume":"200.000","quoteVolume":"12000000.0000","openTime":fixtures::now().timestamp_millis()-86400000,"closeTime":fixtures::now().timestamp_millis(),"highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200},
        {"symbol":"ETHUSDT","lastPrice":"3000.0100","priceChangePercent":"-1.2500","volume":"200.000","quoteVolume":"12000000.0000","openTime":fixtures::now().timestamp_millis()-86400000,"closeTime":fixtures::now().timestamp_millis(),"highPrice":"100000","lowPrice":"1000","openPrice":"5000","count":200}])
    }
    fn server(
        responses: Vec<(u16, String, String)>,
    ) -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!(
            "http://{}/api/v3/ticker/24hr",
            listener.local_addr().unwrap()
        );
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            for (status, headers, body) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 1024];
                loop {
                    let n = socket.read(&mut buffer).unwrap();
                    bytes.extend_from_slice(&buffer[..n]);
                    if n == 0 || bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8(bytes).unwrap());
                write!(socket,"HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",body.len()).unwrap();
            }
        });
        (address, rx, handle)
    }
    #[test]
    fn valid_multi_symbol_explicit_query_cache_and_minute_spacing() {
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let (url, requests, handle) = server(vec![(200, String::new(), body().to_string()); 2]);
        let mut source = Binance::loopback(clock.clone(), &url);
        let response = source.fetch(&pairs()).unwrap();
        assert!(!response.cache_hit);
        let EvidenceData::Market(observations) = response.snapshot.data() else {
            panic!()
        };
        assert_eq!(observations[0].fields().last_price.exact(), "97000.12");
        assert!(source.fetch(&pairs()).unwrap().cache_hit);
        assert_eq!(
            source.fetch(&pairs()[..1]).unwrap_err().code,
            "MARKET_SPACING"
        );
        clock.advance(Duration::from_secs(60));
        assert!(!source.fetch(&pairs()).unwrap().cache_hit);
        handle.join().unwrap();
        for request in requests {
            let target = request.split_whitespace().nth(1).unwrap();
            let url = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
            let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
            assert_eq!(query["symbols"], "[\"BTCUSDT\",\"ETHUSDT\"]");
            assert_eq!(query["type"], "FULL");
            assert!(!request.to_ascii_lowercase().contains("authorization"));
        }
    }
    use crate::domain::evidence::EvidenceData;
    #[test]
    fn malformed_missing_duplicate_and_error_envelopes_are_permanent() {
        let mut cases = vec![
            json!({"code":-1121,"msg":"Invalid symbol"}),
            json!({}),
            json!(null),
            json!([]),
            json!([body()[0].clone()]),
            json!([body()[0].clone(), body()[0].clone()]),
        ];
        for (field, value) in [
            ("lastPrice", json!("NaN")),
            ("lastPrice", json!("-1")),
            ("lastPrice", json!("79228162514264337593543950336")),
            ("lastPrice", json!("0.00000000000000000000000000001")),
            ("volume", json!("-1")),
            ("count", json!(0)),
            ("lowPrice", json!("98000")),
            ("openTime", json!(i64::MAX)),
            ("closeTime", json!(1)),
        ] {
            let mut value_body = body();
            value_body[0][field] = value;
            cases.push(value_body);
        }
        let mut missing = body();
        missing[0].as_object_mut().unwrap().remove("quoteVolume");
        cases.push(missing);
        for value in cases {
            let clock = Arc::new(TestClock::new(fixtures::now()));
            let (url, _, handle) = server(vec![(200, String::new(), value.to_string())]);
            let failure = Binance::loopback(clock, &url).fetch(&pairs()).unwrap_err();
            handle.join().unwrap();
            assert_eq!(
                crate::retry::classify(crate::retry::Operation::MarketGet, failure.failure),
                crate::retry::Classification::Permanent
            );
        }
    }
    #[test]
    fn source_close_freshness_is_checked_even_for_cache_hits() {
        let clock = Arc::new(TestClock::new(fixtures::now()));
        let (url, _, handle) = server(vec![(200, String::new(), body().to_string())]);
        let mut source = Binance::loopback(clock.clone(), &url);
        source.fetch(&pairs()).unwrap();
        clock.shift_utc(TimeDelta::minutes(16));
        assert_eq!(source.fetch(&pairs()).unwrap_err().code, "MARKET_SPACING");
        handle.join().unwrap();
        let (url, _, handle) = server(vec![(200, String::new(), body().to_string())]);
        assert_eq!(
            Binance::loopback(clock, &url)
                .fetch(&pairs())
                .unwrap_err()
                .code,
            "MARKET_STALE"
        );
        handle.join().unwrap();
    }
    #[test]
    fn http_failures_are_single_attempts_and_server_minimum_is_preserved() {
        for status in [429, 503, 418] {
            let clock = Arc::new(TestClock::new(fixtures::now()));
            let (url, _, handle) =
                server(vec![(status, "Retry-After: 900\r\n".into(), "{}".into())]);
            let mut source = Binance::loopback(clock, &url);
            let failure = source.fetch(&pairs()).unwrap_err();
            handle.join().unwrap();
            assert_eq!(
                failure.failure.retry_after,
                Some(fixtures::now() + TimeDelta::seconds(900))
            );
            let decision = crate::retry::decide(
                crate::retry::Operation::MarketGet,
                failure.failure,
                &crate::retry::RetryContext {
                    operation_id: "test",
                    now: fixtures::now(),
                    expires_at: fixtures::now() + TimeDelta::hours(6),
                    dispatched_attempts: 1,
                    candidate_responses: 0,
                    repairs_used: 0,
                    request_spacing_until: None,
                    breaker_until: None,
                },
            );
            if status == 418 {
                assert_eq!(decision, crate::retry::RetryDecision::Blocked);
            } else {
                assert_eq!(
                    decision,
                    crate::retry::RetryDecision::RetryAt(fixtures::now() + TimeDelta::seconds(900))
                );
            }
        }
    }
}
