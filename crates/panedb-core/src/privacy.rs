use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::types::{ColumnMeta, DbValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskStrategy {
    Phone,
    Email,
    Secret,
    KeepEnds,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskRuleConfig {
    pub id: String,
    pub name: String,
    pub column_pattern: String,
    pub strategy: MaskStrategy,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
struct CompiledRule {
    regex: Regex,
    strategy: MaskStrategy,
}

/// Engine-level privacy masker protecting screen-sharing sessions and MCP AI reads.
#[derive(Debug, Clone)]
pub struct PrivacyMasker {
    rules: Vec<CompiledRule>,
}

impl Default for PrivacyMasker {
    fn default() -> Self {
        Self::from_configs(&default_mask_rules())
    }
}

pub fn default_mask_rules() -> Vec<MaskRuleConfig> {
    vec![
        MaskRuleConfig {
            id: "phone".into(),
            name: "Phone / Mobile".into(),
            column_pattern: r"(?i)(phone|mobile|tel|cellphone)".into(),
            strategy: MaskStrategy::Phone,
            enabled: true,
        },
        MaskRuleConfig {
            id: "email".into(),
            name: "Email".into(),
            column_pattern: r"(?i)(email|e_mail|mail_addr)".into(),
            strategy: MaskStrategy::Email,
            enabled: true,
        },
        MaskRuleConfig {
            id: "secret".into(),
            name: "Password / Token / Secret".into(),
            column_pattern: r"(?i)(password|passwd|pwd|secret|token|api_key|private_key|salt|hash)"
                .into(),
            strategy: MaskStrategy::Secret,
            enabled: true,
        },
        MaskRuleConfig {
            id: "identity".into(),
            name: "ID Card / Bank Card / SSN".into(),
            column_pattern: r"(?i)(id_card|idcard|ssn|passport|bank_card|credit_card|card_no)"
                .into(),
            strategy: MaskStrategy::KeepEnds,
            enabled: true,
        },
    ]
}

impl PrivacyMasker {
    pub fn from_configs(configs: &[MaskRuleConfig]) -> Self {
        let rules = configs
            .iter()
            .filter(|c| c.enabled)
            .filter_map(|c| {
                Regex::new(&c.column_pattern).ok().map(|regex| CompiledRule {
                    regex,
                    strategy: c.strategy,
                })
            })
            .collect();
        Self { rules }
    }

    pub fn match_column(&self, column_name: &str) -> Option<MaskStrategy> {
        self.rules
            .iter()
            .find(|r| r.regex.is_match(column_name))
            .map(|r| r.strategy)
    }

    pub fn mask_value(&self, column_name: &str, value: &DbValue) -> DbValue {
        if value.is_null() {
            return DbValue::Null;
        }
        let Some(strategy) = self.match_column(column_name) else {
            return value.clone();
        };
        let raw = value.to_display_string();
        DbValue::Text(apply_strategy(strategy, &raw))
    }

    pub fn mask_rows(&self, columns: &[ColumnMeta], rows: &[Vec<DbValue>]) -> Vec<Vec<DbValue>> {
        let strategies: Vec<Option<MaskStrategy>> = columns
            .iter()
            .map(|col| self.match_column(&col.name))
            .collect();

        if strategies.iter().all(Option::is_none) {
            return rows.to_vec();
        }

        rows.iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(idx, val)| match strategies.get(idx).copied().flatten() {
                        Some(strategy) if !val.is_null() => {
                            DbValue::Text(apply_strategy(strategy, &val.to_display_string()))
                        }
                        _ => val.clone(),
                    })
                    .collect()
            })
            .collect()
    }
}

fn apply_strategy(strategy: MaskStrategy, raw: &str) -> String {
    match strategy {
        MaskStrategy::Secret => "••••••••".to_string(),
        MaskStrategy::Email => {
            if let Some((local, domain)) = raw.split_once('@') {
                let first: String = local.chars().take(1).collect();
                format!("{first}***@{domain}")
            } else {
                mask_keep_ends(raw, 1, 2)
            }
        }
        MaskStrategy::Phone => mask_keep_ends(raw, 3, 4),
        MaskStrategy::KeepEnds => mask_keep_ends(raw, 4, 4),
    }
}

fn mask_keep_ends(raw: &str, head: usize, tail: usize) -> String {
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() <= head + tail {
        return "****".to_string();
    }
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}****{end}")
}
