use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortEmoji {
    Thinking,
    Eyes,
    Note,
    Search,
    Seedling,
    Smile,
}
impl ShortEmoji {
    pub fn scalar(self) -> char {
        match self {
            Self::Thinking => '🤔',
            Self::Eyes => '👀',
            Self::Note => '📝',
            Self::Search => '🔎',
            Self::Seedling => '🌱',
            Self::Smile => '🙂',
        }
    }
}
fn required_emoji<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ShortEmoji>, D::Error> {
    Option::deserialize(d)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ShortPlan {
    pub schema_version: u32,
    pub factual_frame_id: String,
    pub commentary: Vec<String>,
    #[serde(deserialize_with = "required_emoji")]
    pub emoji: Option<ShortEmoji>,
}
impl ShortPlan {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 64 * 1024 {
            return Err("ShortPlan exceeds 64 KiB.".into());
        }
        let plan: Self = serde_json::from_slice(bytes)
            .map_err(|e| format!("Return only a strict ShortPlan v1 JSON object: {e}"))?;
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
            errors.push("ShortPlan schema_version must be 1.".into());
        }
        if self.factual_frame_id.is_empty() || self.factual_frame_id.len() > 128 {
            errors.push("Select one nonempty factual_frame_id up to 128 bytes.".into());
        }
        if self.commentary.len() > 2
            || self.commentary.iter().any(|s| {
                s.is_empty()
                    || s.len() > 512
                    || !crate::editorial::primitives::text::single_paragraph(s)
            })
        {
            errors.push("Use zero to two nonempty commentary sentences, each at most 512 bytes and without newlines or surrounding whitespace.".into());
        }
        errors
    }
}
