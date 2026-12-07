//! Scripted source and plan fixtures. No source or provider I/O.
use super::{
    article::{
        brief::ArticleBrief,
        plan::{ArticlePlan, ArticleSection},
    },
    short::{brief::ShortBrief, plan::ShortPlan},
};
use crate::{
    domain::{
        draft::{CurrentnessStage, ValidationContext},
        evidence::{EvidenceData, EvidenceSnapshot},
    },
    sources::{
        facts::ExactDecimal,
        market::{MarketFields, MarketObservation, Pair},
        opportunities::parse_file,
    },
};
use chrono::{DateTime, TimeDelta, Utc};
use std::{collections::BTreeMap, sync::Arc};

pub fn now() -> DateTime<Utc> {
    "2026-12-07T10:00:00Z".parse().unwrap()
}
pub fn market() -> Arc<EvidenceSnapshot> {
    let observations = [
        ("BTCUSDT", "BTC/USDT", "97000.1200"),
        ("ETHUSDT", "ETH/USDT", "3000.0100"),
    ]
    .into_iter()
    .map(|(symbol, label, price)| {
        let d = |s: &str| ExactDecimal::parse(s).unwrap();
        MarketObservation::new(
            Pair {
                symbol: symbol.into(),
                label: label.into(),
                quote: "USDT".into(),
            },
            MarketFields {
                last_price: d(price),
                price_change_percent: d("-1.2500"),
                volume: d("200.000"),
                quote_volume: d("12000000.0000"),
                high_price: d("100000"),
                low_price: d("1000"),
                open_price: d("5000"),
                count: 200,
            },
            now() - TimeDelta::hours(24),
            now(),
        )
        .unwrap()
    })
    .collect();
    Arc::new(
        EvidenceSnapshot::market(
            "market-fixture",
            now(),
            b"scripted-market-evidence".to_vec(),
            observations,
        )
        .unwrap(),
    )
}
pub fn opportunity_json() -> serde_json::Value {
    serde_json::json!({"schema_version":1,"opportunities":[{
    "id":"sample","project":"Layer2","kind":"free_mint","what_is_free":"biaya mint","deadline":null,"supply":null,
    "costs":"gas_only","official_url":"https://example.org/","verification_url":"https://example.org/source",
    "verified_at":"2026-12-07T09:30:00Z","verified_by":"private-label-sentinel",
    "verified_notes":["Klaim memerlukan pemeriksaan kelayakan dari proyek."]}]})
}
pub fn opportunity() -> Arc<EvidenceSnapshot> {
    opportunity_from(opportunity_json())
}
pub fn opportunity_from(value: serde_json::Value) -> Arc<EvidenceSnapshot> {
    let bytes = serde_json::to_vec(&value).unwrap();
    let catalog = parse_file(&bytes, now()).unwrap();
    Arc::new(
        EvidenceSnapshot::opportunity(
            "opportunity-fixture",
            now(),
            bytes,
            catalog.entries()[0].clone(),
        )
        .unwrap(),
    )
}
pub fn context(snapshot: &EvidenceSnapshot) -> ValidationContext {
    ValidationContext {
        now: now(),
        stage: CurrentnessStage::Generation,
        active_opportunity_version: match snapshot.data() {
            EvidenceData::Opportunity(o) => Some(o.version_hash().into()),
            _ => None,
        },
        delivered: Vec::new(),
    }
}
pub fn short_brief(opportunity_lane: bool) -> ShortBrief {
    if opportunity_lane {
        ShortBrief::opportunity(opportunity()).unwrap()
    } else {
        ShortBrief::market(market(), &BTreeMap::new()).unwrap()
    }
}
pub fn short_plan(brief: &ShortBrief) -> ShortPlan {
    ShortPlan {
        schema_version: 1,
        factual_frame_id: brief.frame_id().into(),
        commentary: vec!["Gue nyimak catatan ini pelan-pelan.".into()],
        emoji: None,
    }
}
pub fn article_brief(opportunity_lane: bool) -> ArticleBrief {
    if opportunity_lane {
        ArticleBrief::opportunity(opportunity()).unwrap()
    } else {
        ArticleBrief::market(market()).unwrap()
    }
}
pub fn article_plan(brief: &ArticleBrief) -> ArticlePlan {
    ArticlePlan{schema_version:1,title:"Catatan santai tentang data dan batasnya".into(),
        lead:"Gue membaca catatan ini sebagai bahan untuk memahami batas informasi yang tersedia. Cara membaca terasa lebih berguna ketika perhatian tetap pada sumber yang jelas dan kalimat yang bisa diperiksa. Nada santai tetap perlu memberi ruang untuk rasa ragu, terutama ketika potongan informasi terlihat menarik saat dibaca cepat. Catatan pribadi ini mengajak pembaca memahami konteks tanpa menganggap pengamatan sebagai petunjuk untuk bertindak atau sebagai gambaran yang lengkap tentang keadaan di luar sumber.".into(),
        sections:vec![
            ArticleSection{heading:"Membaca pengamatan dengan konteks".into(),paragraphs:vec!["Bagian pengamatan perlu dibaca bersama keterangan yang menyertainya. Nama objek, ruang lingkup sumber, dan waktu pencatatan membantu menjelaskan apa yang sebenarnya sedang ditampilkan. Kalimat faktual berikut dipertahankan sesuai sumber agar maknanya tidak bergeser saat dikelilingi komentar. Pembaca bisa membedakan catatan yang terukur dari kesan pribadi yang muncul selama membaca. Pemisahan semacam ini menjaga tulisan tetap jujur terhadap batas pengetahuan dan memberi kesempatan untuk meninjau kembali informasi tanpa tekanan untuk langsung menyimpulkan sesuatu.".into()],fact_block_ids:brief.outline[0].suggested_fact_ids.clone()},
            ArticleSection{heading:"Menjaga batas penafsiran sumber".into(),paragraphs:vec!["Ruang untuk komentar bukan alasan untuk menambahkan kepastian yang tidak tersedia. Informasi yang belum diketahui tetap perlu disebut sebagai keterbatasan, sementara rincian yang sudah tercatat sebaiknya tidak diperluas menjadi cerita lain. Pilihan kata berpengaruh pada kesan yang tertinggal setelah membaca, sehingga penjelasan yang tenang membantu menjaga jarak dari dorongan promosi. Hubungan antara pernyataan dan sumbernya perlu tetap terlihat supaya pembaca dapat menilai catatan ini dengan pemahaman yang seimbang tentang cakupannya.".into()],fact_block_ids:brief.outline[1].suggested_fact_ids.clone()},
        ],closing:"Buat gue, hasil pembacaan yang berguna adalah kesadaran tentang apa yang bisa diperiksa dan apa yang masih terbuka. Tulisan ini sengaja memberi tempat bagi ketidakpastian tanpa mengubahnya menjadi dugaan atau arahan. Saat konteks berubah, catatan juga perlu dibaca kembali bersama sumbernya. Sikap hati-hati dalam memilih kata menjaga refleksi tetap proporsional, sehingga pembaca memiliki ruang untuk memahami informasi dengan tenang dan mempertahankan pertanyaan yang memang belum terjawab.".into()}
}
