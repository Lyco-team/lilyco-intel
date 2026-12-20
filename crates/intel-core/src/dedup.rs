use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::model::{ScoredItem, SourceKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLink {
    pub source: SourceKind,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergedEntity {
    pub canonical_key: String,
    pub primary: ScoredItem,
    pub sources: Vec<SourceLink>,
    pub categories: Vec<String>,
}

fn canonical_key_of(scored: &ScoredItem) -> String {
    if let Some(repo) = &scored.item.repo_url {
        let norm = repo
            .trim()
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .to_lowercase();
        if !norm.is_empty() {
            return norm;
        }
    }
    scored.item.name.trim().to_lowercase()
}

fn push_unique_str(vec: &mut Vec<String>, val: &str) {
    if !val.is_empty() && !vec.iter().any(|s| s == val) {
        vec.push(String::from(val));
    }
}

fn push_unique_link(vec: &mut Vec<SourceLink>, source: SourceKind, url: &str) {
    if !vec.iter().any(|l| l.source == source && l.url == url) {
        vec.push(SourceLink {
            source,
            url: String::from(url),
        });
    }
}

/// Deduplicate scored items across multiple sources (GitHub + crates.io + HN + local Markdown)
/// into unified entities preserving multi-source evidence links and merged metrics.
pub fn deduplicate_scored(items: Vec<ScoredItem>) -> Vec<MergedEntity> {
    let mut grouped: BTreeMap<String, MergedEntity> = BTreeMap::new();

    for scored in items {
        let key = canonical_key_of(&scored);
        match grouped.get_mut(&key) {
            None => {
                let mut sources = Vec::new();
                push_unique_link(&mut sources, scored.item.source, &scored.item.url);
                let categories = scored.item.categories.clone();
                grouped.insert(
                    key.clone(),
                    MergedEntity {
                        canonical_key: key,
                        primary: scored,
                        sources,
                        categories,
                    },
                );
            }
            Some(entity) => {
                push_unique_link(&mut entity.sources, scored.item.source, &scored.item.url);
                for cat in &scored.item.categories {
                    push_unique_str(&mut entity.categories, cat);
                }
                let max_stars = entity.primary.item.metrics.stars.max(scored.item.metrics.stars);
                let max_recent = entity
                    .primary
                    .item
                    .metrics
                    .recent_downloads
                    .max(scored.item.metrics.recent_downloads);
                let max_total = entity
                    .primary
                    .item
                    .metrics
                    .total_downloads
                    .max(scored.item.metrics.total_downloads);
                if scored.value_score > entity.primary.value_score {
                    entity.primary = scored;
                }
                entity.primary.item.metrics.stars = max_stars;
                entity.primary.item.metrics.recent_downloads = max_recent;
                entity.primary.item.metrics.total_downloads = max_total;
                entity.primary.item.metrics.corroboration_count = entity.sources.len() as u32;
            }
        }
    }

    let mut out: Vec<MergedEntity> = grouped.into_values().collect();
    out.sort_by(|a, b| {
        b.primary
            .value_score
            .partial_cmp(&a.primary.value_score)
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    out
}
