//! Bounded blocking workers. Only the controller owns live domain writes.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use crate::domain::errors::{AppError, ErrorCode};

/// Install once when the controller starts. The signal handler only sets a flag;
/// the controller owns stopping dispatch, persisting results, and joining workers.
pub fn install_shutdown_flag() -> Result<Arc<AtomicBool>, AppError> {
    let requested = Arc::new(AtomicBool::new(false));
    let signal_flag = requested.clone();
    ctrlc::set_handler(move || signal_flag.store(true, Ordering::Relaxed)).map_err(|_| {
        AppError::new(
            ErrorCode::ShutdownFailed,
            "Cannot install the shutdown signal handler.",
        )
    })?;
    Ok(requested)
}

use crate::{
    domain::evidence::EvidenceSnapshot,
    editorial::journal::ReceivedAttempt,
    providers::{
        CompletionRequest, ModelProvider, ProviderCapabilities, ProviderError, QuotaStatus,
    },
    research::{
        brief::ResearchBrief,
        cycle::{default_adapters, run_cycle, CycleOutcome},
        sources::ResearchConfig,
    },
    sources::{
        market::{MarketError, MarketReply, MarketSource, Pair},
        opportunities::Opportunity,
    },
    storage::backup::{self, BackupReceipt},
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    thread::{self, JoinHandle},
};

pub const DISPATCH_CAPACITY: usize = 1;
pub const EVENT_CAPACITY: usize = 8;
pub fn dispatch_channel<T>() -> (SyncSender<T>, Receiver<T>) {
    mpsc::sync_channel(DISPATCH_CAPACITY)
}
pub fn event_channel<T>() -> (SyncSender<T>, Receiver<T>) {
    mpsc::sync_channel(EVENT_CAPACITY)
}
pub fn acknowledgment_channel<T>() -> (SyncSender<T>, Receiver<T>) {
    mpsc::sync_channel(1)
}

/// One research cycle collection. The controller reads prior briefs
/// (saturation window) and active opportunity entries from the database
/// and passes them in as data; the worker owns all fetching (market via
/// the existing MarketSource, Reddit/news/files via Research adapters).
/// It rides the existing MarketGet attempt: the attempts.operation CHECK
/// has no 'research' value and v1 adds no migration.
pub struct ResearchRequest {
    pub config: ResearchConfig,
    pub cycle_id: String,
    pub pairs: Vec<Pair>,
    pub prior_briefs: Vec<ResearchBrief>,
    pub opportunities: Vec<Opportunity>,
    pub now: i64,
}

/// What one research collection produced. `market_snapshot` is the fresh
/// market evidence when the market fetch succeeded (the cycle's anchor);
/// on market failure the cycle still ran on the other sources and the
/// controller binds the latest stored snapshot as anchor, or ends the
/// job `no_anchor_snapshot` when none exists at all.
pub struct ResearchOutcome {
    pub cycle: CycleOutcome,
    pub market_snapshot: Option<EvidenceSnapshot>,
    pub market_error: Option<String>,
    pub market_failure: Option<crate::retry::Failure>,
}

pub enum ContentOperation {
    Market(Vec<Pair>),
    Research(Box<ResearchRequest>),
    Model(Box<CompletionRequest>),
    Capabilities(String),
    Quota,
    Backup {
        directory: PathBuf,
        kind: &'static str,
        now: i64,
    },
}
pub struct Dispatch {
    pub job: Option<i64>,
    pub attempt: i64,
    pub expected_version: i64,
    pub operation: ContentOperation,
}
pub enum Outcome {
    Market(Result<MarketReply, MarketError>),
    Research(Box<ResearchOutcome>),
    Model(Box<ReceivedAttempt>),
    Capabilities(Result<ProviderCapabilities, ProviderError>),
    Quota(Result<QuotaStatus, ProviderError>),
    Backup(Result<BackupReceipt, crate::storage::sqlite::StoreError>),
    Panic,
}
pub struct ContentEvent {
    pub job: Option<i64>,
    pub attempt: i64,
    pub expected_version: i64,
    pub outcome: Outcome,
}
pub struct ContentWorker {
    dispatch: Option<SyncSender<Dispatch>>,
    pub events: Receiver<ContentEvent>,
    handle: Option<JoinHandle<()>>,
}
fn unavailable() -> ProviderError {
    ProviderError::new(
        crate::providers::ProviderCategory::Authentication,
        crate::providers::ProviderCode::Authentication,
        crate::providers::DeliveryCertainty::NotDispatched,
    )
}
fn bounded_received(received: ReceivedAttempt) -> ReceivedAttempt {
    use crate::providers::{
        BodyCapture, DeliveryCertainty, PrivateBytes, ProviderCategory, ProviderCode,
    };
    // An oversize retained candidate is truncated, but the original
    // provider error is preserved verbatim (category/code/status/
    // retry_after/reset_at/certainty): replacing it with a synthetic
    // MalformedResponse would change retry handling and could re-dispatch
    // into the same quota/billing state. Only an oversize success gets
    // the synthetic too-large error.
    let (mut response, original_error) = match received {
        ReceivedAttempt::Response(response) => (response, None),
        ReceivedAttempt::Error(mut error) => {
            if error.diagnostic.as_bytes().len() > 4096 {
                error.diagnostic = PrivateBytes::new(error.diagnostic.as_bytes()[..4096].to_vec());
            }
            let Some(response) = error.received.take() else {
                return ReceivedAttempt::Error(error);
            };
            if response.raw_response.as_bytes().len() <= 2097152
                && response.assistant_content.len() <= 65536
            {
                error.received = Some(response);
                return ReceivedAttempt::Error(error);
            }
            (response, Some(error))
        }
    };
    let raw_len = response.raw_response.as_bytes().len();
    let content_len = response.assistant_content.len();
    if raw_len <= 2097152 && content_len <= 65536 {
        return ReceivedAttempt::Response(response);
    }
    let prefix = response.raw_response.as_bytes()[..raw_len.min(2097152)].to_vec();
    let mut end = content_len.min(65536);
    while !response.assistant_content.is_char_boundary(end) {
        end -= 1;
    }
    response.assistant_content.truncate(end);
    response.raw_response = PrivateBytes::new(prefix);
    response.metadata.body_capture = Some(BodyCapture {
        complete: false,
        bytes_observed: raw_len,
        byte_limit: 2097152,
        captured_sha256: crate::domain::ids::content_hash(response.raw_response.as_bytes()),
    });
    let mut error = original_error.unwrap_or_else(|| {
        ProviderError::new(
            ProviderCategory::MalformedResponse,
            if raw_len > 2097152 {
                ProviderCode::ResponseTooLarge
            } else {
                ProviderCode::ContentTooLarge
            },
            DeliveryCertainty::ResponseReceived,
        )
    });
    error.received = Some(response);
    ReceivedAttempt::Error(error)
}
impl ContentWorker {
    pub fn start(
        mut market: Box<dyn MarketSource>,
        mut provider: Option<Box<dyn ModelProvider>>,
    ) -> Result<Self, AppError> {
        let (dispatch, operations) = dispatch_channel::<Dispatch>();
        let (results, events) = event_channel();
        let handle = thread::Builder::new()
            .name("content-io".into())
            .spawn(move || {
                while let Ok(task) = operations.recv() {
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        match task.operation {
                            ContentOperation::Market(pairs) => {
                                Outcome::Market(market.fetch(&pairs))
                            }
                            ContentOperation::Research(request) => {
                                let ResearchRequest {
                                    config,
                                    cycle_id,
                                    pairs,
                                    prior_briefs,
                                    opportunities,
                                    now,
                                } = *request;
                                // Market failure degrades the cycle; it
                                // never kills it and never fabricates a
                                // market brief.
                                let (snapshot, market_error, market_failure) = match market
                                    .fetch(&pairs)
                                {
                                    Ok(reply) => (Some(reply.snapshot), None, None),
                                    Err(error) => {
                                        (None, Some(error.code.to_string()), Some(error.failure))
                                    }
                                };
                                let shared = snapshot.clone().map(Arc::new);
                                let adapters = default_adapters(&config, shared, opportunities);
                                let at = chrono::DateTime::from_timestamp_millis(now)
                                    .unwrap_or(chrono::DateTime::UNIX_EPOCH);
                                let cycle =
                                    run_cycle(&config, &cycle_id, adapters, &prior_briefs, at);
                                Outcome::Research(Box::new(ResearchOutcome {
                                    cycle,
                                    market_snapshot: snapshot,
                                    market_error,
                                    market_failure,
                                }))
                            }
                            ContentOperation::Model(request) => {
                                Outcome::Model(Box::new(bounded_received(
                                    match provider.as_mut().map_or_else(
                                        || Err(unavailable()),
                                        |p| p.complete(&request),
                                    ) {
                                        Ok(r) => ReceivedAttempt::Response(Box::new(r)),
                                        Err(e) => ReceivedAttempt::Error(e),
                                    },
                                )))
                            }
                            ContentOperation::Capabilities(model) => Outcome::Capabilities(
                                provider
                                    .as_mut()
                                    .map_or_else(|| Err(unavailable()), |p| p.capabilities(&model)),
                            ),
                            ContentOperation::Quota => Outcome::Quota(
                                provider
                                    .as_mut()
                                    .map_or_else(|| Err(unavailable()), |p| p.quota_status()),
                            ),
                            ContentOperation::Backup {
                                directory,
                                kind,
                                now,
                            } => Outcome::Backup(backup::create(&directory, kind, now)),
                        }
                    }))
                    .unwrap_or(Outcome::Panic);
                    let panicked = matches!(outcome, Outcome::Panic);
                    if results
                        .send(ContentEvent {
                            job: task.job,
                            attempt: task.attempt,
                            expected_version: task.expected_version,
                            outcome,
                        })
                        .is_err()
                        || panicked
                    {
                        break;
                    }
                }
            })
            .map_err(|_| {
                AppError::new(
                    ErrorCode::NotReady,
                    "Cannot start the bounded content worker.",
                )
            })?;
        Ok(Self {
            dispatch: Some(dispatch),
            events,
            handle: Some(handle),
        })
    }
    pub fn try_dispatch(&self, task: Dispatch) -> Result<(), Box<Dispatch>> {
        let valid = match &task.operation {
            ContentOperation::Model(request) => {
                request.system_instruction.len() + request.user_evidence.len() <= 24576
                    && request.attempt_id.len() <= 128
                    && request.selected_model.len() <= 128
            }
            ContentOperation::Market(pairs) => {
                !pairs.is_empty()
                    && pairs.len() <= 10
                    && pairs
                        .iter()
                        .all(|p| p.symbol.len() <= 32 && p.label.len() <= 80 && p.quote == "USDT")
            }
            ContentOperation::Capabilities(model) => model.len() <= 128,
            ContentOperation::Research(request) => {
                !request.pairs.is_empty()
                    && request.pairs.len() <= 10
                    && request
                        .pairs
                        .iter()
                        .all(|p| p.symbol.len() <= 32 && p.label.len() <= 80 && p.quote == "USDT")
                    && !request.cycle_id.is_empty()
                    && request.cycle_id.len() <= 128
                    && request.prior_briefs.len() <= 500
                    && request.opportunities.len() <= 100
            }
            _ => true,
        };
        if !valid {
            return Err(Box::new(task));
        }
        match self
            .dispatch
            .as_ref()
            .expect("dispatch is live")
            .try_send(task)
        {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(task) | TrySendError::Disconnected(task)) => Err(Box::new(task)),
        }
    }
    pub fn try_event(&self) -> Result<Option<ContentEvent>, AppError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(AppError::new(
                ErrorCode::NotReady,
                "Content worker disconnected; admission stopped.",
            )),
        }
    }
    pub fn join(mut self) -> Result<(), AppError> {
        self.dispatch.take();
        if self.handle.take().is_some_and(|h| h.join().is_err()) {
            return Err(AppError::new(
                ErrorCode::NotReady,
                "Content worker panicked; admission stopped.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        CompletionResponse, DeliveryCertainty, FinishCategory, PrivateBytes, ProviderCategory,
        ProviderCode, ResponseMetadata, TokenUsage,
    };
    use std::time::Duration;

    fn oversize_response() -> Box<CompletionResponse> {
        Box::new(CompletionResponse {
            raw_response: PrivateBytes::new(b"{}".to_vec()),
            assistant_content: "x".repeat(65_537),
            returned_model: "model".into(),
            provider_request_id: Some("req-1".into()),
            finish: FinishCategory::Complete,
            usage: TokenUsage::default(),
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::from_millis(1),
            effective_output_tokens: 4000,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        })
    }

    #[test]
    fn bounded_received_preserves_original_error_on_oversize() {
        let retry_after: chrono::DateTime<chrono::Utc> = "2026-12-23T00:00:00Z".parse().unwrap();
        let mut error = ProviderError::new(
            ProviderCategory::DailyQuota,
            ProviderCode::DailyQuota,
            DeliveryCertainty::ResponseReceived,
        );
        error.http_status = Some(429);
        error.retry_after = Some(retry_after);
        error.reset_at = Some(retry_after);
        error.provider_request_id = Some("req-1".into());
        error.received = Some(oversize_response());
        let ReceivedAttempt::Error(error) = bounded_received(ReceivedAttempt::Error(error)) else {
            panic!("expected error");
        };
        // Original classification and timing survive truncation.
        assert_eq!(error.category, ProviderCategory::DailyQuota);
        assert_eq!(error.code, ProviderCode::DailyQuota);
        assert_eq!(error.http_status, Some(429));
        assert_eq!(error.retry_after, Some(retry_after));
        assert_eq!(error.reset_at, Some(retry_after));
        assert_eq!(error.certainty, DeliveryCertainty::ResponseReceived);
        assert_eq!(error.provider_request_id.as_deref(), Some("req-1"));
        let received = error.received.unwrap();
        assert_eq!(received.assistant_content.len(), 65_536);
        assert!(!received.metadata.body_capture.unwrap().complete);
    }

    #[test]
    fn bounded_received_oversize_success_still_synthesizes_too_large() {
        let ReceivedAttempt::Error(error) =
            bounded_received(ReceivedAttempt::Response(oversize_response()))
        else {
            panic!("expected error");
        };
        assert_eq!(error.category, ProviderCategory::MalformedResponse);
        assert_eq!(error.code, ProviderCode::ContentTooLarge);
        assert_eq!(error.certainty, DeliveryCertainty::ResponseReceived);
    }
}
