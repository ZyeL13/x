use crate::editorial::primitives::{policy::normalize_words, text::single_paragraph};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArticleSection {
    pub heading: String,
    pub paragraphs: Vec<String>,
    pub fact_block_ids: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArticlePlan {
    pub schema_version: u32,
    pub title: String,
    pub lead: String,
    pub sections: Vec<ArticleSection>,
    pub closing: String,
}
impl ArticlePlan {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 64 * 1024 {
            return Err("ArticlePlan exceeds 64 KiB.".into());
        }
        let plan: Self = serde_json::from_slice(bytes)
            .map_err(|e| format!("Return only a strict ArticlePlan v1 JSON object: {e}"))?;
        let errors = plan.schema_errors();
        if errors.is_empty() {
            Ok(plan)
        } else {
            Err(errors.join(" "))
        }
    }
    pub fn schema_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.schema_version != 1 {
            errors.push("ArticlePlan schema_version must be 1.".into());
        }
        for (field, value, max) in [
            ("title", &self.title, 200),
            ("lead", &self.lead, 2048),
            ("closing", &self.closing, 2048),
        ] {
            if value.len() > max || !single_paragraph(value) {
                errors.push(format!("{field} must be a nonempty paragraph up to {max} bytes without newlines or surrounding whitespace."));
            }
        }
        if !(2..=4).contains(&self.sections.len()) {
            errors.push("Use two to four article sections.".into());
        }
        let mut ids = BTreeSet::new();
        let mut headings = BTreeSet::new();
        for (i, section) in self.sections.iter().enumerate() {
            if [
                "sumber",
                "sources",
                "references",
                "referensi",
                "daftar sumber",
            ]
            .contains(&normalize_words(&section.heading).as_str())
            {
                errors.push(format!("sections[{i}] cannot supply a model-authored sources section; references are generated from evidence."));
            }
            if section.heading.len() > 160
                || !single_paragraph(&section.heading)
                || !headings.insert(normalize_words(&section.heading))
            {
                errors.push(format!(
                    "sections[{i}].heading must be distinct, nonempty plain text up to 160 bytes."
                ));
            }
            if !(1..=3).contains(&section.paragraphs.len())
                || section
                    .paragraphs
                    .iter()
                    .any(|p| p.len() > 2048 || !single_paragraph(p))
            {
                errors.push(format!("sections[{i}] needs one to three nonempty paragraphs, each at most 2 KiB without newlines."));
            }
            if section.fact_block_ids.len() > 3
                || section
                    .fact_block_ids
                    .iter()
                    .any(|id| id.is_empty() || id.len() > 128 || !ids.insert(id.clone()))
            {
                errors.push(format!("sections[{i}] permits zero to three bound fact IDs; IDs must be unique across the article and at most 128 bytes."));
            }
        }
        errors
    }
    pub fn authored_fields(&self) -> Vec<(String, &str)> {
        let mut fields = vec![
            ("title".into(), self.title.as_str()),
            ("lead".into(), self.lead.as_str()),
        ];
        for (i, s) in self.sections.iter().enumerate() {
            fields.push((format!("sections[{i}].heading"), s.heading.as_str()));
            for (j, p) in s.paragraphs.iter().enumerate() {
                fields.push((format!("sections[{i}].paragraphs[{j}]"), p.as_str()));
            }
        }
        fields.push(("closing".into(), self.closing.as_str()));
        fields
    }
}
