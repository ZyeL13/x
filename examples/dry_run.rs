//! Operator batch using the real editorial pipelines, renderers, and validators.
//!
//! This deliberately does not use the controller or its installation-wide daily
//! cap of eight. Each draft gets an injected test ModelBudget, whose own limit
//! remains eight; the previous reservation time is carried across drafts. The
//! batch is sequential, including scripted calls, with at least six seconds
//! between starts. MemoryJournal is used for this local export, not a live queue.
//!
//! Run with --trial to print one complete market draft/report without replacing
//! the batch exports. Otherwise write 33 records and SUMMARY.md. Missing source
//! evidence produces a clearly identified admission failure, never fabricated
//! copy or a claimed format-validator result. No environment file is loaded.
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sq_alpha::{
    clock::{Clock, SystemClock},
    config::{SecretString, Settings},
    domain::{
        draft::{CurrentnessStage, ValidationContext, ValidationReport},
        evidence::{EvidenceData, EvidenceSnapshot},
        ids::content_hash,
    },
    editorial::{
        article::pipeline::ArticlePipeline,
        journal::{self, AdmissionState, EditorialRuntime, JobRequest, MemoryJournal, ModelBudget},
        primitives::provenance::SourceSegment,
        short::pipeline::ShortPostPipeline,
    },
    providers::{
        coarena::Coarena, CompletionRequest, CompletionResponse, DeliveryCertainty, FinishCategory,
        ModelProvider, PrivateBytes, ProviderCapabilities, ProviderCategory, ProviderCode,
        ProviderError, ProviderIdentity, QuotaStatus, ResponseMetadata, Support, TokenUsage,
    },
    retry::{self, Operation, RetryContext, RetryDecision},
    sources::{
        binance::Binance,
        facts::{self, FrameKind},
        market::{MarketSource, Pair},
        opportunities::{self, ValidatedCatalog},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const SP_RULES: &[&str] = &[
    "SP-SCHEMA",
    "SP-CHARSET",
    "SP-LENGTH",
    "SP-SENTENCES",
    "SP-VOICE",
    "SP-EMOJI",
    "SP-FACTS",
    "SP-NUMBERS",
    "SP-LINKS",
    "SP-CURRENT",
    "SP-DUPLICATE",
];
const AR_RULES: &[&str] = &[
    "AR-SCHEMA",
    "AR-STRUCTURE",
    "AR-VOICE",
    "AR-CHARSET",
    "AR-EMOJI",
    "AR-COVERAGE",
    "AR-PROVENANCE",
    "AR-NUMBERS",
    "AR-REFERENCES",
    "AR-CURRENT",
    "AR-REPETITION",
    "AR-DUPLICATE",
];
const ANGLES: &[(&str, &str)] = &[
    (
        "Perhatikan batas pengamatan harga.",
        "Gue nyimak harga ini sesuai cakupan sumbernya.",
    ),
    (
        "Bedakan pengamatan dan keputusan pribadi.",
        "Gue baca catatan ini tanpa buru-buru menyimpulkan.",
    ),
    (
        "Perhatikan waktu pengamatan.",
        "Gue perhatiin waktu pencatatannya sebelum membaca konteksnya.",
    ),
    (
        "Pertahankan ruang untuk ketidakpastian.",
        "Gue sisain ruang buat hal yang belum diketahui.",
    ),
    (
        "Baca sumber secara tenang.",
        "Gue baca sumbernya pelan-pelan biar konteksnya tetap jelas.",
    ),
    (
        "Bedakan kutipan bursa dan keadaan pasar luas.",
        "Gue batasi bacaan ini pada sumber yang tercantum.",
    ),
    (
        "Jaga jarak dari dugaan penyebab.",
        "Gue nyatet pengamatannya tanpa nebak penyebabnya.",
    ),
    (
        "Periksa konteks sebelum membuat kesan.",
        "Gue cek konteksnya sebelum membentuk kesan pribadi.",
    ),
    (
        "Pertahankan makna fakta dalam komentar.",
        "Gue jaga komentarnya tetap dekat sama sumber.",
    ),
    (
        "Bedakan informasi tercatat dan hal yang belum jelas.",
        "Gue bedain catatan yang jelas dari hal yang masih terbuka.",
    ),
    (
        "Baca catatan sebagai pengamatan terbatas.",
        "Gue anggap ini catatan terbatas buat dibaca dengan tenang.",
    ),
    (
        "Perhatikan cakupan bursa.",
        "Gue perhatiin cakupan bursanya sebelum menarik kesan.",
    ),
    (
        "Jaga refleksi tetap proporsional.",
        "Gue pengin refleksinya tetap sebanding sama bukti.",
    ),
    (
        "Periksa kembali hubungan pernyataan dan sumber.",
        "Gue lihat lagi hubungan catatan ini sama sumbernya.",
    ),
    (
        "Beri ruang untuk pertanyaan terbuka.",
        "Gue masih nyimpen pertanyaan yang belum terjawab.",
    ),
    (
        "Hindari mengubah pengamatan menjadi kepastian.",
        "Gue baca pengamatan ini tanpa nambah kepastian sendiri.",
    ),
    (
        "Perhatikan batas penafsiran.",
        "Gue ingetin diri buat jaga batas penafsiran.",
    ),
    (
        "Jaga tulisan tetap bisa diperiksa.",
        "Gue suka catatan yang sumbernya bisa diperiksa lagi.",
    ),
    (
        "Pisahkan kesan pribadi dari kutipan sumber.",
        "Gue pisahin kesan pribadi dari kutipan sumbernya.",
    ),
    (
        "Baca ulang konteks yang menyertai fakta.",
        "Gue baca ulang konteksnya biar maknanya tetap utuh.",
    ),
];
const MINT_ANGLES: &[(&str, &str)] = &[
    (
        "Batasi makna gratis pada item yang diverifikasi.",
        "Gue baca bagian gratisnya sesuai catatan sumber.",
    ),
    (
        "Perhatikan kualifikasi biaya yang tercatat.",
        "Gue perhatiin keterangan biayanya sebelum menyimpulkan.",
    ),
    (
        "Pertahankan status tenggat yang diketahui atau belum diketahui.",
        "Gue ikutin keterangan tenggat yang memang tercatat.",
    ),
    (
        "Bedakan pasokan diumumkan dari sisa pasokan.",
        "Gue gak nyamain pasokan diumumkan sama sisa pasokan.",
    ),
    (
        "Jaga batas antara verifikasi sumber dan jaminan keamanan.",
        "Gue gak anggap catatan ini sebagai jaminan keamanan.",
    ),
    (
        "Beri ruang untuk kondisi yang belum diketahui.",
        "Gue tetap sisain ruang buat hal yang belum diketahui.",
    ),
    (
        "Pertahankan hubungan catatan dan sumber resmi.",
        "Gue perhatiin hubungan catatan ini sama sumber resminya.",
    ),
    (
        "Perhatikan waktu verifikasi sumber.",
        "Gue nyimak waktu verifikasi sebelum baca konteksnya.",
    ),
    (
        "Hindari menambah langkah klaim di luar sumber.",
        "Gue gak nambah langkah yang belum ada di sumber.",
    ),
    (
        "Pertahankan batas pengetahuan tentang kelayakan.",
        "Gue gak menganggap catatan ini sebagai jaminan kelayakan.",
    ),
];

fn wait_until(clock: &dyn Clock, due: DateTime<Utc>) {
    while let Ok(remaining) = (due - clock.now_utc()).to_std() {
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_secs(30)));
    }
}

fn bounded_read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Input exceeds its configured byte limit.".into());
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum Format {
    Short,
    Article,
}
impl Format {
    fn rules(self) -> &'static [&'static str] {
        match self {
            Self::Short => SP_RULES,
            Self::Article => AR_RULES,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Article => "article",
        }
    }
    fn policy_hash(self) -> String {
        journal::policy_hash(match self {
            Self::Short => sq_alpha::editorial::short::brief::SHORT_POLICY,
            Self::Article => sq_alpha::editorial::article::brief::ARTICLE_POLICY,
        })
    }
}

struct Slot {
    id: String,
    group: &'static str,
    format: Format,
    opportunity: bool,
    index: usize,
    angle: String,
}
fn slots(pairs: &[Pair]) -> Vec<Slot> {
    let mut slots = Vec::new();
    for (index, angle) in ANGLES.iter().enumerate().take(20) {
        slots.push(Slot {
            id: format!("market-short-{:02}", index + 1),
            group: "market short",
            format: Format::Short,
            opportunity: false,
            index,
            angle: angle.0.into(),
        });
    }
    for (index, angle) in MINT_ANGLES.iter().enumerate().take(10) {
        slots.push(Slot {
            id: format!("mint-short-{:02}", index + 1),
            group: "mint short",
            format: Format::Short,
            opportunity: true,
            index,
            angle: angle.0.into(),
        });
    }
    for (index, opportunity, angle) in [
        (0, false, "Weekly editorial format using only this current rolling-day snapshot. Explain source limits; there is no weekly time series and no evidence of weekly trends.".to_owned()),
        (1, true, "Mint catalog roundup focused on the selected verified entry. The current ArticlePipeline binds one opportunity per article; do not invent other projects or claiming steps.".to_owned()),
        (2, false, format!("Deep dive focused on {}. Use its price, change, and volume frames, with a price frame from another configured pair for required article coverage. Keep that other pair as context; do not calculate comparisons or infer causes.", pairs[0].symbol)),
    ] {
        slots.push(Slot {
            id: format!("article-{:02}", index + 1),
            group: "article",
            format: Format::Article,
            opportunity,
            index,
            angle,
        });
    }
    slots
}

/// A trait fake matching the existing provider tests. It supplies plans only;
/// the production pipelines still parse, render, and validate every candidate.
struct ScriptedProvider {
    index: usize,
    deep_dive: bool,
}
impl ModelProvider for ScriptedProvider {
    fn identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            name: "scripted",
            adapter_version: "dry-run-1",
        }
    }
    fn capabilities(
        &mut self,
        model: &str,
    ) -> std::result::Result<ProviderCapabilities, ProviderError> {
        Ok(ProviderCapabilities {
            model: model.into(),
            available: Some(true),
            context_tokens: None,
            max_output_tokens: Some(8192),
            structured_output: Support::Unsupported,
        })
    }
    fn quota_status(&mut self) -> std::result::Result<QuotaStatus, ProviderError> {
        Ok(QuotaStatus::unknown())
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> std::result::Result<CompletionResponse, ProviderError> {
        let evidence: Value = serde_json::from_str(&request.user_evidence).map_err(|_| {
            ProviderError::new(
                ProviderCategory::InvalidRequest,
                ProviderCode::InvalidRequest,
                DeliveryCertainty::NotDispatched,
            )
        })?;
        let plan = if request.expected_schema.name == "ShortPlan" {
            let commentary = if evidence["frame_id"] == "op.summary" {
                MINT_ANGLES[self.index % MINT_ANGLES.len()].1
            } else {
                ANGLES[self.index % ANGLES.len()].1
            };
            json!({"schema_version":1,"factual_frame_id":evidence["frame_id"],
                "commentary":[commentary],"emoji":null})
        } else {
            scripted_article(&evidence, self.deep_dive)
        };
        let content = plan.to_string();
        Ok(CompletionResponse {
            raw_response: PrivateBytes::new(content.as_bytes().to_vec()),
            assistant_content: content,
            returned_model: request.selected_model.clone(),
            provider_request_id: None,
            finish: FinishCategory::Complete,
            usage: TokenUsage::default(),
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::ZERO,
            effective_output_tokens: request.max_output_tokens,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        })
    }
}

fn scripted_article(evidence: &Value, deep_dive: bool) -> Value {
    let paragraphs = [
        "Catatan pengamatan perlu dibaca bersama keterangan yang menyertainya. Nama objek dan waktu pencatatan memberi konteks tentang apa yang sedang terlihat di sumber. Gue mempertahankan kalimat faktual sesuai bukti supaya maknanya tidak bergeser ketika ditemani komentar. Sikap membaca yang tenang memberi ruang untuk pertanyaan terbuka, tanpa mengubah potongan informasi menjadi alasan untuk bertindak. Tulisan ini berangkat dari bahan yang tersedia dan menjaga batas antara hal yang tercatat dengan kesan pribadi yang muncul selama membaca.",
        "Bagian ini menempatkan pengamatan sebagai kutipan yang memiliki ruang lingkup. Keterangan sumber membantu pembaca memahami asal catatan tanpa menyulapnya menjadi gambaran lengkap tentang keadaan di luar bukti. Pilihan bahasa yang santai tetap membutuhkan ketelitian karena kalimat pendek juga bisa meninggalkan kesan kepastian. Dengan mempertahankan konteks di sekitar kutipan, pembaca dapat meninjau informasi secara wajar dan memahami bahwa komentar pribadi tidak menambah pengetahuan faktual tentang objek yang sedang dibahas.",
        "Ada batas yang perlu dijaga ketika membaca rincian sumber. Catatan yang jelas asalnya belum tentu menjawab pertanyaan tentang penyebab, pengalaman orang lain, atau keadaan yang belum dicatat. Bagian refleksi ini memberi tempat bagi keterbatasan tersebut agar pembacaan tetap proporsional. Informasi yang belum diketahui dibiarkan terbuka, sementara bagian yang memang tersedia dipertahankan sesuai sumber. Cara menyusun komentar seperti ini membantu menjaga perhatian pada apa yang benar-benar dapat diperiksa kembali dari bahan yang menyertai tulisan.",
        "Buat gue, tulisan yang berguna memberi kesempatan untuk membaca ulang dan mengajukan pertanyaan dengan tenang. Hubungan antara pernyataan dan sumber perlu tetap terlihat meskipun nada tulisannya terasa akrab. Refleksi pribadi tidak memperpanjang masa berlaku pengamatan atau menambah kepastian tentang hal yang belum tersedia. Ketika konteks berubah, catatan perlu ditinjau bersama sumbernya lagi. Penutup ini menjaga ruang bagi keraguan yang beralasan dan menghindari kesimpulan yang melampaui bahan yang benar-benar dipakai selama penyusunan.",
        "Rincian tambahan dipertahankan sebagai kutipan terikat sumber. Ruang untuk membahas catatan ini tidak memberi dasar bagi petunjuk yang belum tercatat. Pembaca dapat melihat batas keterangan dengan mengikuti hubungan antara kutipan dan sumber verifikasinya.",
        "Catatan penunjang tetap memiliki cakupan yang terbatas. Penyusun tidak menganggap keberadaan keterangan tambahan sebagai bukti tentang hal di luar isinya. Penjelasan ini mempertahankan ketidakpastian agar pembacaan tetap sesuai dengan bahan yang tersedia.",
    ];
    let outline = evidence["outline"].as_array().cloned().unwrap_or_default();
    let sections: Vec<_> = outline.iter().enumerate().map(|(i, section)| {
        json!({"heading":match i {0=>"Membaca fakta dalam cakupan sumber",1=>"Batas penafsiran dan pertanyaan terbuka",2=>"Catatan tambahan yang terikat sumber",_=>"Meninjau rincian yang masih tersedia"},
            "paragraphs":[paragraphs[match i {0=>1,1=>2,2=>4,_=>5}]],"fact_block_ids":section["suggested_fact_ids"]})
    }).collect();
    let mut plan = json!({"schema_version":1,
        "title":if deep_dive {"Membaca pasangan utama lewat catatan bursa"} else {"Catatan berkala tentang pengamatan dan batas sumber"},
        "lead":paragraphs[0],"sections":sections,"closing":paragraphs[3]});
    if deep_dive {
        if let Some(id) = evidence["outline"][0]["suggested_fact_ids"][0].as_str() {
            let symbol = id.trim_end_matches(".price");
            plan["sections"][1]["fact_block_ids"] =
                json!([format!("{symbol}.volume"), format!("{symbol}.change")]);
        }
    }
    plan
}

#[derive(Serialize)]
struct CallRecord {
    source: &'static str,
    started_at: DateTime<Utc>,
    base_prompt_hash: String,
    dispatched_prompt_hash: String,
    result: String,
    http_status: Option<u16>,
    dispatched: bool,
    returned_model: Option<String>,
    usage: Option<TokenUsage>,
    effective_output_tokens: Option<u32>,
    allowance_reduced: Option<bool>,
    elapsed_millis: u128,
}
struct BatchProvider {
    live: Option<Coarena>,
    clock: Arc<SystemClock>,
    script: ScriptedProvider,
    angle: String,
    calls: Vec<CallRecord>,
    notes: Vec<String>,
    metadata: Vec<Value>,
    metadata_last_start: Option<Instant>,
    spacing: Duration,
    last_start: Option<Instant>,
    guard: Option<String>,
}
impl BatchProvider {
    fn new(settings: &Settings, clock: Arc<SystemClock>) -> Result<Self> {
        let guard = env::var("COARENA_API_KEY").ok();
        let live = match guard.as_ref() {
            Some(value) => Some(Coarena::new(
                settings,
                SecretString::new(value.clone())?,
                clock.clone(),
            )?),
            None => None,
        };
        let mut provider = Self {
            live,
            clock,
            script: ScriptedProvider {
                index: 0,
                deep_dive: false,
            },
            angle: String::new(),
            calls: Vec::new(),
            notes: Vec::new(),
            metadata: Vec::new(),
            metadata_last_start: None,
            spacing: Duration::from_secs(settings.generation.model_spacing_seconds.max(6)),
            last_start: None,
            guard,
        };
        if provider.live.is_some() {
            if let Err(reason) = provider.preflight(&settings.provider.model) {
                provider.notes.push(format!("Live Coarena preflight blocked: {reason}. Remaining candidates use the scripted provider."));
                provider.live = None;
            }
        } else {
            provider
                .notes
                .push("COARENA_API_KEY absent; all candidates use the scripted provider.".into());
        }
        Ok(provider)
    }
    fn metadata_wait(&mut self) {
        if let Some(last) = self.metadata_last_start {
            thread::sleep(Duration::from_secs(10).saturating_sub(last.elapsed()));
        }
        self.metadata_last_start = Some(Instant::now());
    }
    fn preflight(&mut self, model: &str) -> std::result::Result<(), String> {
        let capabilities = self.metadata_call("capabilities", |live| live.capabilities(model))?;
        println!("Coarena model metadata received; checking free-account quota.");
        if capabilities.available != Some(true) {
            return Err("MODEL_UNAVAILABLE".into());
        }
        // The real adapter explicitly loads /key, then /limits on separate calls.
        for _ in 0..2 {
            let quota = self.metadata_call("quota_status", |live| live.quota_status())?;
            if quota.generation_ready() {
                self.spacing = self.spacing.max(Duration::from_secs(
                    60_u64.div_ceil(u64::from(quota.requests_per_minute.unwrap())),
                ));
                println!("Coarena preflight passed for live gpt-6-luna generation.");
                return Ok(());
            }
        }
        Err(
            "METADATA_UNKNOWN: the real adapter could not establish its required quota contract"
                .into(),
        )
    }
    fn metadata_call<T: Serialize>(
        &mut self,
        operation: &str,
        mut call: impl FnMut(&mut Coarena) -> std::result::Result<T, ProviderError>,
    ) -> std::result::Result<T, String> {
        for attempt in 1..=3 {
            self.metadata_wait();
            match call(self.live.as_mut().unwrap()) {
                Ok(value) => {
                    self.metadata.push(json!({"operation":operation,"checked_at":self.clock.now_utc(),"attempt":attempt,"result":value}));
                    return Ok(value);
                }
                Err(error) => {
                    self.metadata.push(json!({"operation":operation,"checked_at":self.clock.now_utc(),"attempt":attempt,"error_code":error.code,"http_status":error.http_status,"retry_after":error.retry_after,"certainty":error.certainty}));
                    let context = RetryContext {
                        operation_id: operation,
                        now: self.clock.now_utc(),
                        expires_at: self.clock.now_utc() + TimeDelta::minutes(5),
                        dispatched_attempts: attempt,
                        candidate_responses: 0,
                        repairs_used: 0,
                        request_spacing_until: None,
                        breaker_until: None,
                    };
                    let limited = matches!(error.http_status, Some(402 | 429))
                        || error.category == ProviderCategory::DailyQuota;
                    if limited && attempt == 1 {
                        let due = error
                            .retry_after
                            .unwrap_or(context.now)
                            .max(context.now + TimeDelta::seconds(60));
                        if due < context.expires_at {
                            println!(
                                "Coarena {operation}: {}; waiting for one quota retry.",
                                error.code
                            );
                            wait_until(self.clock.as_ref(), due);
                            continue;
                        }
                    }
                    if limited {
                        return Err(error.code.to_string());
                    }
                    if let RetryDecision::RetryAt(due) = retry::decide(
                        Operation::MetadataGet,
                        retry::Failure::from(&error),
                        &context,
                    ) {
                        println!(
                            "Coarena {operation}: {}; waiting for metadata retry.",
                            error.code
                        );
                        wait_until(self.clock.as_ref(), due);
                    } else {
                        return Err(error.code.to_string());
                    }
                }
            }
        }
        Err("Metadata refresh exhausted its attempt bound".into())
    }
    fn safe(&self, text: &str) -> Result<()> {
        if self
            .guard
            .as_ref()
            .is_some_and(|key| !key.is_empty() && text.contains(key))
        {
            return Err("Export stopped because a protected value appeared in output.".into());
        }
        Ok(())
    }
}
impl ModelProvider for BatchProvider {
    fn identity(&self) -> ProviderIdentity {
        if self.live.is_some() {
            ProviderIdentity {
                name: "coarena",
                adapter_version: "1",
            }
        } else {
            self.script.identity()
        }
    }
    fn capabilities(
        &mut self,
        model: &str,
    ) -> std::result::Result<ProviderCapabilities, ProviderError> {
        match self.live.as_mut() {
            Some(live) => live.capabilities(model),
            None => self.script.capabilities(model),
        }
    }
    fn quota_status(&mut self) -> std::result::Result<QuotaStatus, ProviderError> {
        match self.live.as_mut() {
            Some(live) => live.quota_status(),
            None => self.script.quota_status(),
        }
    }
    fn complete(
        &mut self,
        request: &CompletionRequest,
    ) -> std::result::Result<CompletionResponse, ProviderError> {
        if let Some(last) = self.last_start {
            thread::sleep(self.spacing.saturating_sub(last.elapsed()));
        }
        // The pipeline owns its base prompt. Record both hashes because this
        // operator-only provider decorator adds the per-draft editorial angle.
        let mut dispatched = request.clone();
        dispatched.system_instruction.push_str(&format!("\nOperator editorial angle: {} Preserve the schema, evidence, factual coverage, and all validation rules. For short copy, keep commentary under seventy ASCII characters if possible.", self.angle));
        let source = if self.live.is_some() {
            "live Luna"
        } else {
            "scripted"
        };
        let started = Instant::now();
        self.last_start = Some(started);
        let started_at = self.clock.now_utc();
        let result = match self.live.as_mut() {
            Some(live) => live.complete(&dispatched),
            None => self.script.complete(&dispatched),
        };
        let (code, status, was_dispatched, response) = match &result {
            Ok(response) => ("complete".into(), None, true, Some(response)),
            Err(error) => (
                error.code.to_string(),
                error.http_status,
                error.certainty != DeliveryCertainty::NotDispatched,
                error.received.as_deref(),
            ),
        };
        self.calls.push(CallRecord {
            source,
            started_at,
            base_prompt_hash: journal::prompt_hash(request),
            dispatched_prompt_hash: journal::prompt_hash(&dispatched),
            result: code,
            http_status: status,
            dispatched: was_dispatched,
            returned_model: response.map(|r| r.returned_model.clone()),
            usage: response.map(|r| r.usage.clone()),
            effective_output_tokens: response.map(|r| r.effective_output_tokens),
            allowance_reduced: response.map(|r| r.allowance_reduced),
            elapsed_millis: started.elapsed().as_millis(),
        });
        result
    }
}

struct Candidate {
    attempt_id: String,
    report: ValidationReport,
    copy: Option<String>,
    segments: Vec<SourceSegment>,
    received: journal::ReceivedAttempt,
}
struct Artifact {
    slot: Slot,
    evidence: Value,
    candidates: Vec<Candidate>,
    calls: Vec<CallRecord>,
    states: Vec<String>,
    admission: Option<Value>,
}
impl Artifact {
    fn passed(&self) -> bool {
        self.candidates
            .last()
            .is_some_and(|candidate| candidate.report.passed)
            && self.admission.is_none()
    }
    fn origin(&self) -> &'static str {
        self.calls
            .last()
            .map_or("no model call", |call| call.source)
    }
    fn rules(&self) -> BTreeSet<String> {
        let mut rules: BTreeSet<_> = self
            .candidates
            .iter()
            .flat_map(|c| c.report.violations.iter().map(|v| v.rule_id.to_owned()))
            .collect();
        if self.admission.is_some() {
            rules.insert("DR-EVIDENCE".into());
        }
        rules
    }
    fn markdown(&self) -> Result<String> {
        let verdict = if self.passed() { "PASS" } else { "FAIL" };
        let mut text = format!("# {}\n\nValidation verdict: {verdict}\n\nStatus: {}\n\nLane: {}. Final candidate provider: {}.\n\nEditorial angle: {}\n\n## Rendered copy\n\n", self.slot.id, if self.passed(){"VALIDATED"}else{"FAILED"},self.slot.group,self.origin(),self.slot.angle);
        match self.candidates.last().and_then(|c|c.copy.as_deref()) {
            Some(copy)=>text.push_str(&format!("````text\n{copy}\n````\n")),
            None=>text.push_str("Unavailable: evidence admission or provider/schema parsing prevented a rendering. No copy was invented.\n"),
        }
        text.push_str(&format!(
            "\n## Evidence summary\n\n```json\n{}\n```\n\n## Full rule report\n\n",
            serde_json::to_string_pretty(&self.evidence)?
        ));
        if let Some(admission) = &self.admission {
            text.push_str(&format!("Format validator: NOT RUN. This is an operator admission report; no candidate exists.\n\n```json\n{}\n```\n",serde_json::to_string_pretty(admission)?));
        }
        for (i, candidate) in self.candidates.iter().enumerate() {
            text.push_str(&format!("### Candidate {}: {}\n\nAttempt: `{}`. Checked at: {}.\n\n```json\n{}\n```\n\nRule inventory:\n\n",i+1,if candidate.report.passed{"PASS"}else{"FAILED"},candidate.attempt_id,candidate.report.checked_at.to_rfc3339(),serde_json::to_string_pretty(&candidate.report)?));
            for rule in self.slot.format.rules() {
                let status = if candidate.report.has(rule) {
                    "FAIL"
                } else if candidate.copy.is_none() {
                    "NOT EVALUATED"
                } else {
                    "PASS"
                };
                text.push_str(&format!("- {rule}: {status}\n"));
            }
            text.push_str(&format!(
                "\nProvenance segments:\n\n```json\n{}\n```\n\nUnmodified candidate rendering:\n\n",
                serde_json::to_string_pretty(&candidate.segments)?
            ));
            if let Some(copy) = &candidate.copy {
                text.push_str(&format!("````text\n{copy}\n````\n"));
            }
            if let Some(content) = candidate.received.content() {
                text.push_str(&format!("\nReceived assistant plan, retained before parsing:\n\n````json\n{content}\n````\n"));
            }
            if let journal::ReceivedAttempt::Error(error) = &candidate.received {
                text.push_str(&format!(
                    "\nProvider error: {}. HTTP status: {:?}. Certainty: {:?}.\n",
                    error.code, error.http_status, error.certainty
                ));
            }
            text.push_str(&format!(
                "\nReceived raw bytes: {}. SHA-256: `{}`.\n",
                candidate.received.raw().len(),
                content_hash(candidate.received.raw())
            ));
        }
        text.push_str(&format!("\n## Model calls\n\n```json\n{}\n```\n\nPipeline states: {}.\n\nOne initial candidate is evaluated per job. Quality failures and any RepairQueued state are retained without an editorial repair in this sampling batch. Provider failures may receive one explicit replacement attempt and then scripted fallback; all candidates remain above. No draft has been delivered or human approved.\n",serde_json::to_string_pretty(&self.calls)?,self.states.join("; ")));
        Ok(text)
    }
}

struct Batch {
    settings: Settings,
    clock: Arc<SystemClock>,
    provider: BatchProvider,
    market: Binance,
    pairs: Vec<Pair>,
    used_pairs: BTreeMap<String, DateTime<Utc>>,
    last_reservation: Option<Duration>,
    catalog: Option<ValidatedCatalog>,
    raw_catalog: Vec<u8>,
    opportunities: Vec<Arc<EvidenceSnapshot>>,
    notes: Vec<String>,
    market_blocker: Option<String>,
}
impl Batch {
    fn new() -> Result<Self> {
        let settings = Settings::load(&Path::new(ROOT).join("config/settings.json"))?;
        let clock = Arc::new(SystemClock::default());
        // Match the controller's trusted configured labels exactly.
        let pairs = settings
            .market
            .symbols
            .iter()
            .map(|symbol| Pair {
                symbol: symbol.clone(),
                label: symbol.clone(),
                quote: "USDT".into(),
            })
            .collect();
        let raw_catalog = bounded_read(
            &Path::new(ROOT).join("inputs/opportunities.json"),
            settings.opportunities.max_bytes,
        )?;
        let mut notes = Vec::new();
        let catalog = match opportunities::parse_file(&raw_catalog, clock.now_utc()) {
            Ok(catalog) => Some(catalog),
            Err(error) => {
                notes.push(format!("Catalog parsing failed: {error}"));
                None
            }
        };
        let mut opportunities = Vec::new();
        if let Some(catalog) = &catalog {
            for entry in catalog.entries() {
                let errors = entry.current_errors(clock.now_utc(), Some(entry.version_hash()));
                if errors.is_empty() {
                    opportunities.push(Arc::new(EvidenceSnapshot::opportunity(
                        &format!("catalog-{}", entry.id()),
                        clock.now_utc(),
                        raw_catalog.clone(),
                        entry.clone(),
                    )?));
                } else {
                    notes.push(format!(
                        "Opportunity {} is unusable: {}",
                        entry.id(),
                        errors.join(" ")
                    ));
                }
            }
        }
        notes.push(format!("Catalog contains {} entries; {} are currently usable. Ten mint short slots cycle these entries with different angles when any are available. An empty usable set blocks all mint slots.",catalog.as_ref().map_or(0,|c|c.entries().len()),opportunities.len()));
        notes.push("Market short preparation currently selects price frames only. Pair rotation and distinct commentary angles are used; live rolling-day windows refresh through the adapter's one-minute cache. No historical window is invented.".into());
        notes.push("The weekly-style article uses a current rolling-day snapshot, not a weekly time series. The deep dive focuses on the first configured pair and includes another pair to satisfy the real ArticleValidator. Opportunity articles currently bind a single catalog entry, so a multi-project roundup is not supported by that API.".into());
        let market = Binance::new(clock.clone()).map_err(|e| e.code)?;
        println!(
            "Evidence contracts loaded: {} configured pairs, {} usable opportunities.",
            settings.market.symbols.len(),
            opportunities.len()
        );
        let provider = BatchProvider::new(&settings, clock.clone())?;
        Ok(Self {
            settings,
            clock,
            provider,
            market,
            pairs,
            used_pairs: BTreeMap::new(),
            last_reservation: None,
            catalog,
            raw_catalog,
            opportunities,
            notes,
            market_blocker: None,
        })
    }
    fn snapshot(
        &mut self,
        slot: &Slot,
    ) -> std::result::Result<(Arc<EvidenceSnapshot>, bool), String> {
        if slot.opportunity {
            if self.opportunities.is_empty() {
                return Err("No current verified opportunity exists in inputs/opportunities.json; mint generation cannot be admitted.".into());
            }
            return Ok((
                self.opportunities[slot.index % self.opportunities.len()].clone(),
                false,
            ));
        }
        if let Some(reason) = &self.market_blocker {
            return Err(reason.clone());
        }
        for attempt in 1..=3 {
            match self.market.fetch(&self.pairs) {
                Ok(reply) => return Ok((Arc::new(reply.snapshot), reply.cache_hit)),
                Err(error) => {
                    let context = RetryContext {
                        operation_id: &slot.id,
                        now: self.clock.now_utc(),
                        expires_at: self.clock.now_utc() + TimeDelta::minutes(10),
                        dispatched_attempts: attempt,
                        candidate_responses: 0,
                        repairs_used: 0,
                        request_spacing_until: Some(self.clock.now_utc() + TimeDelta::seconds(60)),
                        breaker_until: None,
                    };
                    if let RetryDecision::RetryAt(due) =
                        retry::decide(Operation::MarketGet, error.failure, &context)
                    {
                        println!(
                            "{}: {} on market attempt {}; waiting for bounded retry.",
                            slot.id, error.code, attempt
                        );
                        wait_until(self.clock.as_ref(), due);
                    } else {
                        let reason=format!("{}: market evidence unavailable; source restriction or invalid data is not bypassed.",error.code);
                        self.market_blocker = Some(reason.clone());
                        return Err(reason);
                    }
                }
            }
        }
        Err("Market acquisition exhausted its three-attempt bound.".into())
    }
    fn generate(&mut self, slot: Slot) -> Result<Artifact> {
        self.provider.script.index = slot.index;
        self.provider.script.deep_dive = slot.id == "article-03";
        self.provider.angle = slot.angle.clone();
        let mut artifact = Artifact {
            slot,
            evidence: Value::Null,
            candidates: Vec::new(),
            calls: Vec::new(),
            states: Vec::new(),
            admission: None,
        };
        let (snapshot, cache_hit) = match self.snapshot(&artifact.slot) {
            Ok(evidence) => evidence,
            Err(reason) => {
                artifact.evidence = json!({"catalog_file":"inputs/opportunities.json","catalog_file_hash":content_hash(&self.raw_catalog),"catalog_normalized_hash":self.catalog.as_ref().map(|c|&c.normalized_hash),"catalog_entries":self.catalog.as_ref().map_or(0,|c|c.entries().len()),"usable_opportunities":self.opportunities.len(),"configured_pairs":self.settings.market.symbols,"snapshot":null,"opportunity_version":null});
                artifact.admission = Some(
                    json!({"report_type":"operator input admission; format validator not run","validator_name":"DryRunAdmission","validator_version":"1","rule_id":"DR-EVIDENCE","passed":false,"checked_at":self.clock.now_utc(),"candidate_hash":null,"snapshot_hash":null,"policy_hash":artifact.slot.format.policy_hash(),"catalog_file_hash":content_hash(&self.raw_catalog),"measured":{"catalog_entries":self.catalog.as_ref().map_or(0,|c|c.entries().len()),"usable_opportunities":self.opportunities.len()},"violations":[{"rule_id":"DR-EVIDENCE","severity":"Blocking","field":"evidence","byte_range":null,"explanation":reason}],"not_evaluated":artifact.slot.format.rules()}),
                );
                artifact
                    .states
                    .push("InputFailed; no provider dispatch".into());
                return Ok(artifact);
            }
        };
        artifact.evidence = evidence_summary(
            &snapshot,
            cache_hit,
            &self.settings,
            &self.raw_catalog,
            self.opportunities.len(),
        );
        // Replacement attempts retain the initial short-pair selection as well
        // as the immutable snapshot, rather than rotating during a retry.
        let selection_pairs = self.used_pairs.clone();
        for attempt in 0..3 {
            if let Some(last) = self.last_reservation {
                thread::sleep(
                    self.provider
                        .spacing
                        .saturating_sub(self.clock.monotonic().saturating_sub(last)),
                );
            }
            // Per-draft injected test budget; controller daily accounting is not used.
            let mut budget = ModelBudget {
                posts_today: 0,
                daily_limit: 8,
                last_start: self.last_reservation,
                spacing: self.provider.spacing,
            };
            let mut journal = MemoryJournal::default();
            let mut runtime = EditorialRuntime {
                provider: &mut self.provider,
                clock: self.clock.as_ref(),
                journal: &mut journal,
                budget: &mut budget,
                admission: AdmissionState::default(),
            };
            let request = JobRequest {
                id: format!("{}-operator-{}", artifact.slot.id, attempt + 1),
                expected_version: 1,
                selected_model: self.settings.provider.model.clone(),
                expires_at: self.clock.now_utc() + TimeDelta::minutes(10),
            };
            let context = ValidationContext {
                now: self.clock.now_utc(),
                stage: CurrentnessStage::Generation,
                active_opportunity_version: match snapshot.data() {
                    EvidenceData::Opportunity(o) => Some(o.version_hash().into()),
                    _ => None,
                },
                delivered: Vec::new(),
            };
            match artifact.slot.format {
                Format::Short => {
                    let job = if artifact.slot.opportunity {
                        ShortPostPipeline.run_opportunity(
                            request,
                            snapshot.clone(),
                            &context,
                            &mut runtime,
                        )?
                    } else {
                        ShortPostPipeline.run_market(
                            request,
                            snapshot.clone(),
                            &selection_pairs,
                            &context,
                            &mut runtime,
                        )?
                    };
                    if let Some(brief) = job.brief() {
                        artifact.evidence["selected_frame"] = json!(brief.frame_id());
                        if !artifact.slot.opportunity {
                            if let Some(frame) = snapshot.ledger().frames.get(brief.frame_id()) {
                                if let FrameKind::Price(symbol) = &frame.kind {
                                    self.used_pairs.insert(symbol.clone(), self.clock.now_utc());
                                }
                            }
                        }
                    }
                    artifact.states.push(format!("{:?}", job.state));
                    artifact
                        .candidates
                        .extend(job.candidates.into_iter().map(|c| Candidate {
                            attempt_id: c.attempt_id,
                            report: c.report,
                            copy: c.rendered.as_ref().map(|r| r.text.clone()),
                            segments: c.rendered.map_or_else(Vec::new, |r| r.segments),
                            received: c.received,
                        }));
                }
                Format::Article => {
                    let job = if artifact.slot.opportunity {
                        ArticlePipeline.run_opportunity(
                            request,
                            snapshot.clone(),
                            &context,
                            &mut runtime,
                        )?
                    } else {
                        ArticlePipeline.run_market(
                            request,
                            snapshot.clone(),
                            &context,
                            &mut runtime,
                        )?
                    };
                    artifact.states.push(format!("{:?}", job.state));
                    artifact
                        .candidates
                        .extend(job.candidates.into_iter().map(|c| Candidate {
                            attempt_id: c.attempt_id,
                            report: c.report,
                            copy: c.rendered.as_ref().map(|r| r.text.clone()),
                            segments: c.rendered.map_or_else(Vec::new, |r| r.segments),
                            received: c.received,
                        }));
                }
            }
            self.last_reservation = budget.last_start;
            artifact.calls.append(&mut self.provider.calls);
            let last_error =
                artifact
                    .candidates
                    .last()
                    .and_then(|candidate| match &candidate.received {
                        journal::ReceivedAttempt::Error(error) => Some(error),
                        _ => None,
                    });
            let Some(error) = last_error else { break };
            if self.provider.live.is_none() {
                break;
            }
            // An unusable completion is a sampled quality failure. Preserve it
            // as FAILED rather than replacing it with a scripted success.
            if matches!(
                error.category,
                ProviderCategory::MalformedResponse | ProviderCategory::Filtering
            ) {
                break;
            }
            if error.code == ProviderCode::ModelSubstituted {
                self.provider.notes.push(format!("{}: substituted-model candidate retained as FAILED; subsequent slots use the scripted provider.", artifact.slot.id));
                self.provider.live = None;
                break;
            }
            let limited = matches!(error.http_status, Some(402 | 429))
                || matches!(
                    error.category,
                    ProviderCategory::DailyQuota | ProviderCategory::RateLimit
                );
            let transient = matches!(
                error.category,
                ProviderCategory::Transport
                    | ProviderCategory::Timeout
                    | ProviderCategory::TransientService
            );
            if attempt == 0 && (limited || transient) {
                let context = RetryContext {
                    operation_id: &artifact.slot.id,
                    now: self.clock.now_utc(),
                    expires_at: self.clock.now_utc() + TimeDelta::minutes(5),
                    dispatched_attempts: 1,
                    candidate_responses: 0,
                    repairs_used: 0,
                    request_spacing_until: None,
                    breaker_until: None,
                };
                let due = if limited {
                    Some(
                        error
                            .retry_after
                            .unwrap_or(self.clock.now_utc() + TimeDelta::seconds(60))
                            .max(self.clock.now_utc() + TimeDelta::seconds(60)),
                    )
                } else {
                    match retry::decide(Operation::ModelPost, retry::Failure::from(error), &context)
                    {
                        RetryDecision::RetryAt(due) => Some(due),
                        _ => None,
                    }
                };
                if let Some(due) = due.filter(|due| *due < context.expires_at) {
                    self.provider.notes.push(format!("{}: explicit provider retry after {} (HTTP {:?}); first failed candidate/report retained.",artifact.slot.id,error.code,error.http_status));
                    println!(
                        "{}: {} (HTTP {:?}); waiting for one explicit retry.",
                        artifact.slot.id, error.code, error.http_status
                    );
                    wait_until(self.clock.as_ref(), due);
                    continue;
                }
            }
            self.provider.notes.push(format!("{}: live generation stopped after {} (HTTP {:?}); this slot and remaining eligible slots use scripted plans. All live failures are retained.",artifact.slot.id,error.code,error.http_status));
            self.provider.live = None;
        }
        if artifact.candidates.is_empty() {
            artifact.admission = Some(
                json!({"report_type":"operator pipeline admission; format validator not run","validator_name":"DryRunAdmission","validator_version":"1","rule_id":"DR-EVIDENCE","passed":false,"checked_at":self.clock.now_utc(),"candidate_hash":null,"snapshot_hash":snapshot.hash(),"policy_hash":artifact.slot.format.policy_hash(),"measured":{"candidates":0},"violations":[{"rule_id":"DR-EVIDENCE","severity":"Blocking","field":"pipeline_preparation","byte_range":null,"explanation":artifact.states.join("; ")}],"not_evaluated":artifact.slot.format.rules()}),
            );
        }
        Ok(artifact)
    }
}

fn evidence_summary(
    snapshot: &EvidenceSnapshot,
    cache_hit: bool,
    settings: &Settings,
    raw_catalog: &[u8],
    usable: usize,
) -> Value {
    let data = match snapshot.data() {
        EvidenceData::Market(observations) => {
            json!({"pairs":observations.iter().map(|o|json!({"symbol":o.pair().symbol,"label":o.pair().label,"quote":o.pair().quote,"open_time":o.open_time(),"close_time":o.close_time(),"fields":o.fields()})).collect::<Vec<_>>(),"scope":"Binance named pairs only; rolling 24-hour endpoint; no weekly history or market-wide evidence"})
        }
        EvidenceData::Opportunity(o) => {
            json!({"id":o.id(),"project":o.display_name(),"version_hash":o.version_hash(),"verified_at":o.verified_at(),"deadline":o.deadline(),"announced_supply":o.supply(),"costs":o.costs().qualifier(),"what_is_free":o.what_is_free(),"official_url":o.official_url(),"verification_url":o.verification_url(),"catalog_file_hash":content_hash(raw_catalog),"usable_catalog_entries":usable,"selection":"cycle available validated entries with distinct commentary angles"})
        }
    };
    json!({"source":snapshot.source(),"snapshot_id":snapshot.id(),"snapshot_hash":snapshot.hash(),"raw_sha256":snapshot.raw_hash(),"fetched_or_imported_at":snapshot.fetched_at(),"schema_version":snapshot.schema_version(),"normalization_version":snapshot.normalization_version(),"fact_frame_version":facts::FRAME_VERSION,"request_parameters":snapshot.parameters(),"adapter_cache_hit":cache_hit,"configured_pairs":settings.market.symbols,"evidence":data})
}

fn summary(batch: &Batch, artifacts: &[Artifact]) -> Result<String> {
    let calls: Vec<_> = artifacts.iter().flat_map(|a| &a.calls).collect();
    let live = calls.iter().filter(|c| c.source == "live Luna").count();
    let scripted = calls.len() - live;
    let dispatched = calls
        .iter()
        .filter(|c| c.source == "live Luna" && c.dispatched)
        .count();
    let incidents: Vec<_> = calls
        .iter()
        .filter(|c| matches!(c.http_status, Some(402 | 429)) || c.result == "DAILY_QUOTA_EXHAUSTED")
        .collect();
    let metadata_incidents: Vec<_> = batch
        .provider
        .metadata
        .iter()
        .filter(|entry| {
            matches!(entry["http_status"].as_u64(), Some(402 | 429))
                || entry["error_code"] == "DailyQuota"
        })
        .collect();
    let rendered = artifacts
        .iter()
        .filter(|a| a.candidates.last().is_some_and(|c| c.copy.is_some()))
        .count();
    let mut text=format!("# Extended dry-run report\n\nCompleted at: {}.\n\nRequested slots: 33. Saved records: {}. Records with rendered candidates: {rendered}. Missing-evidence or admission records: {}.\n\nThis is an operator batch calling ShortPostPipeline and ArticlePipeline directly with injected per-draft test ModelBudget values. It bypasses the controller's daily cap of eight, while retaining at least six seconds between sequential model starts and at most three calls per slot. Reports use the real renderers and validators whenever a candidate can be admitted. Admission failures explicitly identify validators that did not run. MemoryJournal is an in-memory export boundary.\n\nModel calls: {} total; {live} live Luna trait calls ({dispatched} dispatched POST attempts), {scripted} scripted. Quota/402/429 incidents: {} model, {} metadata. Metadata operations: {}. Trial calls from a separate --trial invocation are excluded from these batch totals.\n\n| Lane | Requested | PASS | FAIL | Rendered | Blocked before candidate |\n| --- | ---: | ---: | ---: | ---: | ---: |\n",batch.clock.now_utc().to_rfc3339(),artifacts.len(),artifacts.iter().filter(|a|a.admission.is_some()).count(),calls.len(),incidents.len(),metadata_incidents.len(),batch.provider.metadata.len());
    for group in ["market short", "mint short", "article"] {
        let entries: Vec<_> = artifacts.iter().filter(|a| a.slot.group == group).collect();
        let passed = entries.iter().filter(|a| a.passed()).count();
        text.push_str(&format!(
            "| {group} | {} | {passed} | {} | {} | {} |\n",
            entries.len(),
            entries.len() - passed,
            entries
                .iter()
                .filter(|a| a.candidates.last().is_some_and(|c| c.copy.is_some()))
                .count(),
            entries.iter().filter(|a| a.admission.is_some()).count()
        ));
    }
    text.push_str("\n## Evidence and operating notes\n\n");
    for note in batch.notes.iter().chain(&batch.provider.notes) {
        text.push_str(&format!("- {note}\n"));
    }
    text.push_str("\n## Per-draft verdicts\n\n");
    for artifact in artifacts {
        let rules = artifact.rules().into_iter().collect::<Vec<_>>().join(", ");
        text.push_str(&format!(
            "- [{}]({}.md): {}; {}; {} candidate(s); {}.\n",
            artifact.slot.id,
            artifact.slot.id,
            if artifact.passed() { "PASS" } else { "FAIL" },
            artifact.origin(),
            artifact.candidates.len(),
            if rules.is_empty() {
                "no violations"
            } else {
                &rules
            }
        ));
    }
    text.push_str("\n## Three most interesting failures\n\n");
    let mut seen = BTreeSet::new();
    let mut count = 0;
    // Prefer actual validator failures, then show the missing-evidence blocker.
    for artifact in artifacts
        .iter()
        .filter(|a| a.candidates.iter().any(|c| !c.report.passed))
        .chain(artifacts.iter().filter(|a| a.admission.is_some()))
    {
        let rules = artifact.rules().into_iter().collect::<Vec<_>>().join(", ");
        if !seen.insert(rules.clone()) {
            continue;
        }
        let explanation = artifact
            .candidates
            .iter()
            .find_map(|c| c.report.violations.first().map(|v| v.explanation.clone()))
            .or_else(|| {
                artifact.admission.as_ref().and_then(|v| {
                    v["violations"][0]["explanation"]
                        .as_str()
                        .map(str::to_owned)
                })
            })
            .unwrap_or_default();
        text.push_str(&format!("- {}: {rules}. {explanation}\n", artifact.slot.id));
        count += 1;
        if count == 3 {
            break;
        }
    }
    if count == 0 {
        text.push_str("None.\n");
    } else if count < 3 {
        text.push_str(&format!("\nOnly {count} distinct failure pattern(s) occurred; no additional failures were manufactured.\n"));
    }
    text.push_str(&format!("\n## Quota incidents\n\n```json\n{}\n```\n\nMetadata quota incidents:\n\n```json\n{}\n```\n\n## Live preflight reports\n\n```json\n{}\n```\n",serde_json::to_string_pretty(&incidents)?,serde_json::to_string_pretty(&metadata_incidents)?,serde_json::to_string_pretty(&batch.provider.metadata)?));
    Ok(text)
}

fn save(path: &Path, text: &str, provider: &BatchProvider) -> Result<()> {
    provider.safe(text)?;
    let mut file = fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg != "--trial") || args.len() > 1 {
        return Err("Usage: cargo run --locked --example dry_run [-- --trial]".into());
    }
    let mut batch = Batch::new()?;
    let mut requested = slots(&batch.pairs);
    if !args.is_empty() {
        let artifact = batch.generate(requested.remove(0))?;
        let text = artifact.markdown()?;
        batch.provider.safe(&text)?;
        println!("{text}");
        for note in batch.provider.notes {
            println!("Trial note: {note}");
        }
        println!(
            "Trial complete: {} call(s); final provider {}; verdict {}.",
            artifact.calls.len(),
            artifact.origin(),
            if artifact.passed() { "PASS" } else { "FAIL" }
        );
        return Ok(());
    }
    let directory: PathBuf = Path::new(ROOT).join("examples/dry-run");
    fs::create_dir_all(&directory)?;
    let mut artifacts = Vec::new();
    for slot in requested {
        println!("Starting {} ({})", slot.id, slot.format.label());
        io::stdout().flush()?;
        let artifact = batch.generate(slot)?;
        save(
            &directory.join(format!("{}.md", artifact.slot.id)),
            &artifact.markdown()?,
            &batch.provider,
        )?;
        println!(
            "Saved {}: {}; {}; {} candidate(s).",
            artifact.slot.id,
            if artifact.passed() { "PASS" } else { "FAIL" },
            artifact.origin(),
            artifact.candidates.len()
        );
        artifacts.push(artifact);
        save(
            &directory.join("SUMMARY.md"),
            &summary(&batch, &artifacts)?,
            &batch.provider,
        )?;
    }
    let expected: BTreeSet<_> = artifacts
        .iter()
        .map(|a| format!("{}.md", a.slot.id))
        .chain(std::iter::once("SUMMARY.md".into()))
        .collect();
    let actual: BTreeSet<_> = fs::read_dir(&directory)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<_>>()?;
    if actual != expected {
        return Err(
            "Output directory does not contain exactly the 33 draft records and SUMMARY.md.".into(),
        );
    }
    println!(
        "Batch complete: {} records plus SUMMARY.md.",
        artifacts.len()
    );
    Ok(())
}

fn main() {
    if run().is_err() {
        // Do not format arbitrary errors that could contain server data or secrets.
        eprintln!("Dry-run stopped on an input, export, or runtime error; inspect the recorded stage and reports.");
        std::process::exit(1);
    }
}
