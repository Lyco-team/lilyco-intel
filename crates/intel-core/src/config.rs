use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

pub const DEFAULT_RANKING_TOML: &str = include_str!("../../../config/ranking.toml");
pub const DEFAULT_SYNONYMS_TOML: &str = include_str!("../../../config/synonyms.toml");
pub const DEFAULT_CATEGORIES_TOML: &str = include_str!("../../../config/categories.toml");

// Config DTO (>4 fields: 6 ranking signal weights from config/ranking.toml).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeightConfig {
    pub relevance: f64,
    pub freshness: f64,
    pub momentum: f64,
    pub license: f64,
    pub corroboration: f64,
    pub noise_penalty: f64,
}

// Config DTO (>4 fields: thresholds from config/ranking.toml).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdConfig {
    pub fresh_days: i64,
    pub stale_days: i64,
    pub hidden_gem_min_recent_downloads: u64,
    pub hidden_gem_max_stars: u64,
    pub min_description_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LicenseScoreConfig {
    pub permissive: f64,
    pub weak_copyleft: f64,
    pub strong_copyleft: f64,
    pub unknown: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RankingConfig {
    pub weights: WeightConfig,
    pub thresholds: ThresholdConfig,
    pub license_scores: LicenseScoreConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SynonymGroup {
    pub concept: String,
    pub terms: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SynonymConfig {
    pub groups: Vec<SynonymGroup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryRule {
    pub slug: String,
    pub label: String,
    pub terms: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryConfig {
    pub categories: Vec<CategoryRule>,
}

#[cfg(feature = "std")]
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse TOML config {path}: {source}")]
    Parse {
        path: String,
        #[source]
        source: toml::de::Error,
    },
}

#[cfg(feature = "std")]
impl RankingConfig {
    pub fn parse_toml(raw: &str, label: &str) -> Result<Self, ConfigError> {
        toml::from_str(raw).map_err(|source| ConfigError::Parse {
            path: String::from(label),
            source,
        })
    }

    pub fn load_default() -> Result<Self, ConfigError> {
        Self::parse_toml(DEFAULT_RANKING_TOML, "embedded:config/ranking.toml")
    }

    pub fn load_from_path(path: &std::path::Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse_toml(&raw, &path.display().to_string())
    }
}

#[cfg(feature = "std")]
impl SynonymConfig {
    pub fn parse_toml(raw: &str, label: &str) -> Result<Self, ConfigError> {
        toml::from_str(raw).map_err(|source| ConfigError::Parse {
            path: String::from(label),
            source,
        })
    }

    pub fn load_default() -> Result<Self, ConfigError> {
        Self::parse_toml(DEFAULT_SYNONYMS_TOML, "embedded:config/synonyms.toml")
    }

    pub fn load_from_path(path: &std::path::Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse_toml(&raw, &path.display().to_string())
    }
}

#[cfg(feature = "std")]
impl CategoryConfig {
    pub fn parse_toml(raw: &str, label: &str) -> Result<Self, ConfigError> {
        toml::from_str(raw).map_err(|source| ConfigError::Parse {
            path: String::from(label),
            source,
        })
    }

    pub fn load_default() -> Result<Self, ConfigError> {
        Self::parse_toml(DEFAULT_CATEGORIES_TOML, "embedded:config/categories.toml")
    }

    pub fn load_from_path(path: &std::path::Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse_toml(&raw, &path.display().to_string())
    }
}
