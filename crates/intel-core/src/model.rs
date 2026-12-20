use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    CratesIo,
    GitHub,
    Npm,
    PyPi,
    HackerNews,
    LocalMarkdown,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CratesIo => "crates_io",
            Self::GitHub => "github",
            Self::Npm => "npm",
            Self::PyPi => "pypi",
            Self::HackerNews => "hacker_news",
            Self::LocalMarkdown => "local_markdown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenseClass {
    Permissive,
    WeakCopyleft,
    StrongCopyleft,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthTag {
    HiddenGem,
    Active,
    Mature,
    Stale,
    Unmaintained,
    Archived,
}

// Quantitative signals DTO (>4 fields due to multi-ecosystem metrics).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricSnapshot {
    pub stars: u64,
    pub recent_downloads: u64,
    pub total_downloads: u64,
    pub updated_at_unix: i64,
    pub archived: bool,
    pub corroboration_count: u32,
}

// Canonical normalized intelligence item DTO (>4 fields for full provenance + search payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntelItem {
    pub id: String,
    pub name: String,
    pub source: SourceKind,
    pub url: String,
    pub repo_url: Option<String>,
    pub description: String,
    pub keywords: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    pub version: Option<String>,
    pub license: Option<String>,
    pub metrics: MetricSnapshot,
}

// Explainable 6-signal breakdown DTO (>4 fields: one per ranking dimension).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScoreBreakdown {
    pub relevance: f64,
    pub freshness: f64,
    pub momentum: f64,
    pub license: f64,
    pub corroboration: f64,
    pub noise_penalty: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredItem {
    pub item: IntelItem,
    pub value_score: f64,
    pub health: HealthTag,
    pub breakdown: ScoreBreakdown,
}

// Aggregate analytics summary DTO (>4 fields for multi-axis distribution stats).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsSummary {
    pub total_hits: usize,
    pub hidden_gems: usize,
    pub active_count: usize,
    pub stale_or_unmaintained: usize,
    pub permissive_license_count: usize,
    pub copyleft_warning_count: usize,
}
