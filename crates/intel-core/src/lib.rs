#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod classify;
pub mod config;
pub mod dedup;
pub mod expand;
pub mod export;
pub mod model;
pub mod scoring;

pub use classify::classify_categories;
pub use config::{
    CategoryConfig, CategoryRule, LicenseScoreConfig, RankingConfig, SynonymConfig, SynonymGroup,
    ThresholdConfig, WeightConfig, DEFAULT_CATEGORIES_TOML, DEFAULT_RANKING_TOML,
    DEFAULT_SYNONYMS_TOML,
};
pub use dedup::{deduplicate_scored, MergedEntity, SourceLink};
pub use expand::{expand_query, ExpandedQuery};
pub use export::render_markdown_digest;
pub use model::{
    AnalyticsSummary, HealthTag, IntelItem, LicenseClass, MetricSnapshot, ScoreBreakdown,
    ScoredItem, SourceKind,
};
pub use scoring::{classify_health, classify_license, score_item, summarize_analytics};

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    fn sample_item(name: &str, stars: u64, recent_dl: u64, license: &str, desc: &str) -> IntelItem {
        IntelItem {
            id: format!("crates_io:{name}"),
            name: name.to_string(),
            source: SourceKind::CratesIo,
            url: format!("https://crates.io/crates/{name}"),
            repo_url: None,
            description: desc.to_string(),
            keywords: vec!["desktop".to_string()],
            categories: Vec::new(),
            version: Some("0.4.0".to_string()),
            license: Some(license.to_string()),
            metrics: MetricSnapshot {
                stars,
                recent_downloads: recent_dl,
                total_downloads: recent_dl,
                updated_at_unix: 1_797_000_000,
                archived: false,
                corroboration_count: 1,
            },
        }
    }

    #[test]
    fn default_toml_configs_parse_cleanly() {
        let ranking = RankingConfig::load_default().expect("ranking.toml should parse");
        let synonyms = SynonymConfig::load_default().expect("synonyms.toml should parse");
        assert!(ranking.weights.relevance > 0.0);
        assert!(synonyms.groups.len() >= 6);
    }

    #[test]
    fn polyglot_expansion_maps_chinese_to_english_jargon() {
        let synonyms = SynonymConfig::load_default().expect("synonyms.toml");
        let expanded = expand_query("桌面歌词 悬浮窗", &synonyms, 12);
        assert!(expanded.matched_concepts.contains(&"floating_overlay".to_string()));
        assert!(expanded.queries.iter().any(|q| q == "layer-shell"));
        assert!(expanded.queries.iter().any(|q| q == "click-through"));
    }

    #[test]
    fn hidden_gem_outranks_unmaintained_gpl_crate() {
        let cfg = RankingConfig::load_default().expect("ranking.toml");
        let now = 1_797_700_000;
        let gem = sample_item(
            "waterkit-hotkey",
            9,
            13_000,
            "MIT OR Apache-2.0",
            "Cross-platform global keyboard shortcuts across desktop and mobile",
        );
        let bad = sample_item(
            "legacy-hotkey",
            500,
            1_000,
            "GPL-3.0",
            "UNMAINTAINED legacy shortcut wrapper",
        );
        let s_gem = score_item(gem, 0.9, now, &cfg);
        let s_bad = score_item(bad, 0.9, now, &cfg);
        assert_eq!(s_gem.health, HealthTag::HiddenGem);
        assert_eq!(s_bad.health, HealthTag::Unmaintained);
        assert!(s_gem.value_score > s_bad.value_score);

        let analytics = summarize_analytics(&[s_gem, s_bad]);
        assert_eq!(analytics.hidden_gems, 1);
        assert_eq!(analytics.copyleft_warning_count, 1);
        assert_eq!(analytics.stale_or_unmaintained, 1);
    }

    #[test]
    fn zero_star_crate_needs_high_recent_ratio_for_hidden_gem() {
        let cfg = RankingConfig::load_default().expect("ranking.toml");
        let now = 1_797_700_000;
        let mut mature = sample_item(
            "ic-drbg",
            0,
            18_000,
            "Apache-2.0",
            "SP 800-90A DRBG implementation",
        );
        mature.metrics.total_downloads = 500_000;
        assert_eq!(classify_health(&mature, now, &cfg), HealthTag::Active);

        let mut rising = sample_item(
            "waterkit-hotkey",
            0,
            13_000,
            "MIT OR Apache-2.0",
            "Cross-platform global hotkeys",
        );
        rising.metrics.total_downloads = 15_000;
        assert_eq!(classify_health(&rising, now, &cfg), HealthTag::HiddenGem);
    }

    #[test]
    fn auto_classify_dedup_and_markdown_export_work_end_to_end() {
        let cat_cfg = CategoryConfig::load_default().expect("categories.toml");
        let rank_cfg = RankingConfig::load_default().expect("ranking.toml");
        let now = 1_797_700_000;

        let mut gh = sample_item(
            "google/osv-scanner",
            11_000,
            0,
            "Apache-2.0",
            "Vulnerability scanner for OSV and CVE advisories",
        );
        gh.source = SourceKind::GitHub;
        gh.repo_url = Some("https://github.com/google/osv-scanner".into());
        gh.categories = classify_categories(&gh, &cat_cfg);
        assert!(gh.categories.contains(&"security/cve".to_string()));

        let mut hn = sample_item(
            "Show HN: OSV Scanner",
            300,
            0,
            "Apache-2.0",
            "Vulnerability scanner discussion on HN",
        );
        hn.id = "hn:999".into();
        hn.source = SourceKind::HackerNews;
        hn.url = "https://news.ycombinator.com/item?id=999".into();
        hn.repo_url = Some("https://github.com/google/osv-scanner/".into());
        hn.categories = classify_categories(&hn, &cat_cfg);

        let merged = deduplicate_scored(vec![
            score_item(gh, 1.0, now, &rank_cfg),
            score_item(hn, 0.7, now, &rank_cfg),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].sources.len(), 2);
        assert_eq!(merged[0].primary.item.metrics.stars, 11_000);

        let md = render_markdown_digest(&merged, "Test Digest");
        assert!(md.contains("# Test Digest"));
        assert!(md.contains("## security/cve (1)"));
        assert!(md.contains("google/osv-scanner"));
        assert!(md.contains("hacker_news"));
    }
}
