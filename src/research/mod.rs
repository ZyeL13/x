//! Research Engine: deterministic discovery, verification, and
//! classification. It makes ZERO model calls — nothing in this module tree
//! imports the provider layer, so a wrong fact names Research and a wrong
//! voice names Persona (design sections 0, 2, 4).
pub mod brief;
pub mod classify;
pub mod cycle;
pub mod sources;
pub mod verify;

#[cfg(test)]
mod tests;

pub use brief::{
    BriefFact, Category, Claim, ClaimStatus, ContradictionKind, ContradictionNote, ResearchBrief,
    Saturation, SaturationStatus, SourceKind, TrendRadarEntry, VerificationMethod,
    RESEARCH_RULES_VERSION,
};
pub use cycle::{default_adapters, run_cycle, CycleOutcome, CycleStatus};
pub use sources::{
    CollectOutcome, MarketAdapter, OpportunityAdapter, ResearchConfig, SourceAdapter,
    SourceCandidate, SourceError,
};
pub use verify::{ReasonCode, Rejection};
