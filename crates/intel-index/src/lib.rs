#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use intel_core::{
    classify_categories, deduplicate_scored, expand_query, score_item, summarize_analytics,
    AnalyticsSummary, CategoryConfig, IntelItem, MergedEntity, RankingConfig, ScoredItem,
    SynonymConfig,
};
use lilyco_search::{
    Engine, IndexSchema, MatchMode, SearchDoc, SearchOptions, SignalKind, Signals,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("lilyco-search engine error: {0}")]
    Search(#[from] lilyco_search::SearchError),
}

// Search response DTO (>4 fields: query provenance, expanded terms, analytics, ranked hits).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntelSearchResponse {
    pub query: String,
    pub expanded_queries: Vec<String>,
    pub matched_concepts: Vec<String>,
    pub analytics: AnalyticsSummary,
    pub hits: Vec<ScoredItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreStats {
    pub total_items: usize,
    pub by_source: HashMap<String, usize>,
    pub by_category: HashMap<String, usize>,
    pub index_bytes: u64,
}

fn build_schema() -> IndexSchema {
    IndexSchema::builder()
        .text("title", 3.5)
        .text("body", 1.2)
        .text("keywords", 2.0)
        .signal("updated_at", SignalKind::Timestamp)
        .signal("downloads", SignalKind::Counter)
        .build()
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn normalize_repo_key(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_lowercase()
}

pub struct IntelStore {
    root: PathBuf,
    items: HashMap<String, IntelItem>,
    engine: Engine,
}

impl IntelStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, IndexError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root).map_err(|source| IndexError::Io {
            path: root.display().to_string(),
            source,
        })?;
        let items = load_items(&root.join("items.jsonl"))?;
        let idx_dir = root.join("idx");
        let engine = if idx_dir.join("meta.json").exists() {
            match Engine::open(&idx_dir, build_schema()) {
                Ok(e) => e,
                Err(_) => rebuild_engine(&idx_dir, items.values())?,
            }
        } else {
            rebuild_engine(&idx_dir, items.values())?
        };
        Ok(Self {
            root,
            items,
            engine,
        })
    }

    pub fn upsert_batch_with_categories(
        &mut self,
        incoming: Vec<IntelItem>,
        categories: &CategoryConfig,
    ) -> Result<usize, IndexError> {
        let mut added_or_updated = 0usize;
        for mut item in incoming {
            item.categories = classify_categories(&item, categories);
            self.items.insert(item.id.clone(), item);
            added_or_updated += 1;
        }
        for item in self.items.values_mut() {
            if item.categories.is_empty() {
                item.categories = classify_categories(item, categories);
            }
        }
        apply_corroboration(&mut self.items);
        save_items_atomic(&self.root.join("items.jsonl"), self.items.values())?;
        self.engine = rebuild_engine(&self.root.join("idx"), self.items.values())?;
        Ok(added_or_updated)
    }

    pub fn upsert_batch(&mut self, incoming: Vec<IntelItem>) -> Result<usize, IndexError> {
        let default_cats = CategoryConfig::load_default().unwrap_or_default();
        self.upsert_batch_with_categories(incoming, &default_cats)
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
        ranking: &RankingConfig,
        synonyms: &SynonymConfig,
    ) -> Result<IntelSearchResponse, IndexError> {
        self.search_filtered(query, limit, None, ranking, synonyms)
    }

    pub fn search_filtered(
        &self,
        query: &str,
        limit: usize,
        category: Option<&str>,
        ranking: &RankingConfig,
        synonyms: &SynonymConfig,
    ) -> Result<IntelSearchResponse, IndexError> {
        let expanded = expand_query(query, synonyms, 10);
        let mut best_rel: HashMap<String, f64> = HashMap::new();
        let cap = limit.clamp(1, 100);

        for term in &expanded.queries {
            let res = self.engine.search_with(
                term,
                &SearchOptions {
                    mode: MatchMode::Relaxed,
                    limit: cap * 3,
                    ..Default::default()
                },
            )?;
            let max_score = res
                .hits
                .iter()
                .map(|h| h.score)
                .fold(0.0f64, f64::max)
                .max(1e-6);
            for hit in res.hits {
                let norm = (hit.score / max_score).clamp(0.0, 1.0);
                let boost = if term == &expanded.original { 1.0 } else { 0.88 };
                let candidate = norm * boost;
                best_rel
                    .entry(hit.id)
                    .and_modify(|prev| {
                        if candidate > *prev {
                            *prev = candidate;
                        }
                    })
                    .or_insert(candidate);
            }
        }

        let now = now_unix();
        let cat_filter = category.map(str::trim).filter(|c| !c.is_empty());
        let mut scored: Vec<ScoredItem> = best_rel
            .into_iter()
            .filter_map(|(id, rel)| {
                let item = self.items.get(&id)?.clone();
                if let Some(target_cat) = cat_filter {
                    if !item
                        .categories
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(target_cat))
                    {
                        return None;
                    }
                }
                Some(score_item(item, rel, now, ranking))
            })
            .collect();

        scored.sort_by(|a, b| {
            b.value_score
                .partial_cmp(&a.value_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(cap);

        let analytics = summarize_analytics(&scored);
        Ok(IntelSearchResponse {
            query: expanded.original,
            expanded_queries: expanded.queries,
            matched_concepts: expanded.matched_concepts,
            analytics,
            hits: scored,
        })
    }

    pub fn export_entities(
        &self,
        ranking: &RankingConfig,
        categories: &CategoryConfig,
        category: Option<&str>,
        limit: usize,
    ) -> Vec<MergedEntity> {
        let now = now_unix();
        let cat_filter = category.map(str::trim).filter(|c| !c.is_empty());
        let scored: Vec<ScoredItem> = self
            .items
            .values()
            .cloned()
            .filter_map(|mut item| {
                if item.categories.is_empty() {
                    item.categories = classify_categories(&item, categories);
                }
                if let Some(target_cat) = cat_filter {
                    if !item
                        .categories
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(target_cat))
                    {
                        return None;
                    }
                }
                Some(score_item(item, 0.5, now, ranking))
            })
            .collect();
        let mut merged = deduplicate_scored(scored);
        merged.truncate(limit.clamp(1, 500));
        merged
    }

    pub fn analyze_all(&self, ranking: &RankingConfig, limit: usize) -> Vec<ScoredItem> {
        let now = now_unix();
        let mut scored: Vec<ScoredItem> = self
            .items
            .values()
            .cloned()
            .map(|item| score_item(item, 0.5, now, ranking))
            .collect();
        scored.sort_by(|a, b| {
            b.value_score
                .partial_cmp(&a.value_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(limit.max(1));
        scored
    }

    pub fn stats(&self) -> StoreStats {
        let mut by_source: HashMap<String, usize> = HashMap::new();
        let mut by_category: HashMap<String, usize> = HashMap::new();
        for item in self.items.values() {
            *by_source
                .entry(item.source.as_str().to_string())
                .or_insert(0) += 1;
            if item.categories.is_empty() {
                *by_category.entry("uncategorized".to_string()).or_insert(0) += 1;
            } else {
                for cat in &item.categories {
                    *by_category.entry(cat.clone()).or_insert(0) += 1;
                }
            }
        }
        StoreStats {
            total_items: self.items.len(),
            by_source,
            by_category,
            index_bytes: lilyco_search::dir_size(self.root.join("idx")),
        }
    }
}

fn apply_corroboration(items: &mut HashMap<String, IntelItem>) {
    let mut repo_counts: HashMap<String, u32> = HashMap::new();
    for item in items.values() {
        if let Some(repo) = &item.repo_url {
            let key = normalize_repo_key(repo);
            if !key.is_empty() {
                *repo_counts.entry(key).or_insert(0) += 1;
            }
        }
    }
    for item in items.values_mut() {
        let count = item
            .repo_url
            .as_deref()
            .map(normalize_repo_key)
            .and_then(|k| repo_counts.get(&k).copied())
            .unwrap_or(1);
        item.metrics.corroboration_count = count;
    }
}

fn load_items(path: &Path) -> Result<HashMap<String, IntelItem>, IndexError> {
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let file = File::open(path).map_err(|source| IndexError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut map = HashMap::new();
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|source| IndexError::Io {
            path: path.display().to_string(),
            source,
        })?;
        if line.trim().is_empty() {
            continue;
        }
        let item: IntelItem = serde_json::from_str(&line)?;
        map.insert(item.id.clone(), item);
    }
    Ok(map)
}

fn save_items_atomic<'a>(
    path: &Path,
    items: impl Iterator<Item = &'a IntelItem>,
) -> Result<(), IndexError> {
    let tmp = path.with_extension("jsonl.tmp");
    {
        let file = File::create(&tmp).map_err(|source| IndexError::Io {
            path: tmp.display().to_string(),
            source,
        })?;
        let mut writer = BufWriter::new(file);
        for item in items {
            serde_json::to_writer(&mut writer, item)?;
            writer.write_all(b"\n").map_err(|source| IndexError::Io {
                path: tmp.display().to_string(),
                source,
            })?;
        }
        writer.flush().map_err(|source| IndexError::Io {
            path: tmp.display().to_string(),
            source,
        })?;
    }
    fs::rename(&tmp, path).map_err(|source| IndexError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(())
}

fn rebuild_engine<'a>(
    idx_dir: &Path,
    items: impl Iterator<Item = &'a IntelItem>,
) -> Result<Engine, IndexError> {
    if idx_dir.exists() {
        fs::remove_dir_all(idx_dir).map_err(|source| IndexError::Io {
            path: idx_dir.display().to_string(),
            source,
        })?;
    }
    let mut engine = Engine::create(idx_dir, build_schema())?;
    for item in items {
        let kw = item.keywords.join(" ");
        let doc = SearchDoc::new(&item.id)
            .text("title", &item.name)
            .text("body", &item.description)
            .text("keywords", &kw)
            .signal(
                Signals::new()
                    .timestamp("updated_at", item.metrics.updated_at_unix)
                    .counter(
                        "downloads",
                        i64::try_from(item.metrics.recent_downloads.max(item.metrics.stars))
                            .unwrap_or(i64::MAX),
                    ),
            );
        engine.add(doc)?;
    }
    engine.commit()?;
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use intel_core::{HealthTag, MetricSnapshot, SourceKind};

    #[test]
    fn bilingual_search_finds_english_crates_via_synonym_expansion() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = IntelStore::open(dir.path()).expect("open store");
        let now = now_unix();
        store
            .upsert_batch(vec![
                IntelItem {
                    id: "crates_io:tao".into(),
                    name: "tao".into(),
                    source: SourceKind::CratesIo,
                    url: "https://crates.io/crates/tao".into(),
                    repo_url: Some("https://github.com/tauri-apps/tao".into()),
                    description: "Cross-platform windowing with always-on-top and click-through overlay".into(),
                    keywords: vec!["window".into(), "overlay".into()],
                    categories: Vec::new(),
                    version: Some("0.38.0".into()),
                    license: Some("Apache-2.0".into()),
                    metrics: MetricSnapshot {
                        stars: 2255,
                        recent_downloads: 25_000_000,
                        total_downloads: 59_000_000,
                        updated_at_unix: now - 86_400 * 10,
                        archived: false,
                        corroboration_count: 1,
                    },
                },
                IntelItem {
                    id: "crates_io:gtk-layer-shell".into(),
                    name: "gtk-layer-shell".into(),
                    source: SourceKind::CratesIo,
                    url: "https://crates.io/crates/gtk-layer-shell".into(),
                    repo_url: None,
                    description: "UNMAINTAINED layer-shell wrapper".into(),
                    keywords: vec!["layer-shell".into()],
                    categories: Vec::new(),
                    version: Some("0.8.2".into()),
                    license: Some("MIT".into()),
                    metrics: MetricSnapshot {
                        stars: 50,
                        recent_downloads: 80_000,
                        total_downloads: 550_000,
                        updated_at_unix: now - 86_400 * 700,
                        archived: false,
                        corroboration_count: 1,
                    },
                },
            ])
            .expect("upsert");

        let ranking = RankingConfig::load_default().expect("ranking");
        let synonyms = SynonymConfig::load_default().expect("synonyms");
        let res = store.search("桌面歌词 悬浮窗", 10, &ranking, &synonyms).expect("search");
        assert!(!res.hits.is_empty());
        assert_eq!(res.hits[0].item.name, "tao");
        assert!(res
            .hits
            .iter()
            .any(|h| h.item.name == "gtk-layer-shell" && h.health == HealthTag::Unmaintained));
    }
}
