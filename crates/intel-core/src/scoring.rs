use crate::config::RankingConfig;
use crate::model::{
    AnalyticsSummary, HealthTag, IntelItem, LicenseClass, ScoreBreakdown, ScoredItem,
};

const SECONDS_PER_DAY: i64 = 86_400;

/// Classify an SPDX or free-form license string into commercial-safety tiers.
pub fn classify_license(license: Option<&str>) -> LicenseClass {
    let Some(raw) = license else {
        return LicenseClass::Unknown;
    };
    let upper = raw.trim().to_uppercase();
    if upper.is_empty() || upper == "NOASSERTION" || upper == "NONE" {
        return LicenseClass::Unknown;
    }
    if upper.contains("MIT")
        || upper.contains("APACHE")
        || upper.contains("BSD")
        || upper.contains("UNLICENSE")
        || upper.contains("ISC")
        || upper.contains("ZLIB")
        || upper.contains("CC0")
    {
        return LicenseClass::Permissive;
    }
    if upper.contains("MPL") || upper.contains("LGPL") || upper.contains("EUPL") {
        return LicenseClass::WeakCopyleft;
    }
    if upper.contains("AGPL") || upper.contains("GPL") {
        return LicenseClass::StrongCopyleft;
    }
    LicenseClass::Unknown
}

fn is_marked_unmaintained(item: &IntelItem) -> bool {
    let desc = item.description.to_lowercase();
    desc.contains("unmaintained") || desc.contains("deprecated")
}

/// Determine the lifecycle health tag of an intelligence item.
pub fn classify_health(item: &IntelItem, now_unix: i64, cfg: &RankingConfig) -> HealthTag {
    if item.metrics.archived {
        return HealthTag::Archived;
    }
    if is_marked_unmaintained(item) {
        return HealthTag::Unmaintained;
    }
    let age_days = if item.metrics.updated_at_unix > 0 && now_unix >= item.metrics.updated_at_unix {
        (now_unix - item.metrics.updated_at_unix) / SECONDS_PER_DAY
    } else {
        cfg.thresholds.stale_days
    };
    if age_days > cfg.thresholds.stale_days {
        return HealthTag::Stale;
    }
    let is_hidden_gem = if item.metrics.stars > 0 {
        item.metrics.recent_downloads >= cfg.thresholds.hidden_gem_min_recent_downloads
            && item.metrics.stars <= cfg.thresholds.hidden_gem_max_stars
    } else {
        // Registries without GitHub star counts qualify only if >=50% of all-time downloads are recent.
        item.metrics.recent_downloads >= cfg.thresholds.hidden_gem_min_recent_downloads
            && item.metrics.total_downloads > 0
            && item.metrics.recent_downloads.saturating_mul(2) >= item.metrics.total_downloads
    };
    if is_hidden_gem {
        return HealthTag::HiddenGem;
    }
    if age_days <= cfg.thresholds.fresh_days {
        HealthTag::Active
    } else {
        HealthTag::Mature
    }
}

fn ln_approx(x: f64) -> f64 {
    #[cfg(feature = "std")]
    {
        x.ln()
    }
    #[cfg(not(feature = "std"))]
    {
        if x <= 1.0 {
            return 0.0;
        }
        // Simple monotonic log2 approximation for no_std targets.
        let bits = (x as u64).leading_zeros();
        let exp = (63u32.saturating_sub(bits)) as f64;
        exp * core::f64::consts::LN_2
    }
}

fn freshness_signal(item: &IntelItem, now_unix: i64, cfg: &RankingConfig) -> f64 {
    if item.metrics.archived || is_marked_unmaintained(item) {
        return -1.0;
    }
    if item.metrics.updated_at_unix <= 0 || now_unix < item.metrics.updated_at_unix {
        return 0.0;
    }
    let age_days = (now_unix - item.metrics.updated_at_unix) as f64 / SECONDS_PER_DAY as f64;
    let fresh = cfg.thresholds.fresh_days.max(1) as f64;
    let stale = cfg.thresholds.stale_days.max(cfg.thresholds.fresh_days + 1) as f64;
    if age_days <= fresh {
        1.0
    } else if age_days >= stale {
        -0.4
    } else {
        1.0 - (age_days - fresh) / (stale - fresh)
    }
}

fn momentum_signal(item: &IntelItem, health: HealthTag) -> f64 {
    let dl = ln_approx((item.metrics.recent_downloads + 1) as f64) / 18.0;
    let stars = ln_approx((item.metrics.stars + 1) as f64) / 12.0;
    let gem_bonus = if health == HealthTag::HiddenGem { 0.45 } else { 0.0 };
    (dl.max(stars) + gem_bonus).min(1.5)
}

fn license_signal(item: &IntelItem, cfg: &RankingConfig) -> f64 {
    match classify_license(item.license.as_deref()) {
        LicenseClass::Permissive => cfg.license_scores.permissive,
        LicenseClass::WeakCopyleft => cfg.license_scores.weak_copyleft,
        LicenseClass::StrongCopyleft => cfg.license_scores.strong_copyleft,
        LicenseClass::Unknown => cfg.license_scores.unknown,
    }
}

fn noise_signal(item: &IntelItem, cfg: &RankingConfig) -> f64 {
    let mut penalty = 0.0;
    if item.description.trim().chars().count() < cfg.thresholds.min_description_chars {
        penalty += 0.5;
    }
    if item.metrics.archived || is_marked_unmaintained(item) {
        penalty += 1.0;
    }
    penalty
}

/// Compute the explainable 6-signal high-value score for a retrieved item.
pub fn score_item(
    item: IntelItem,
    normalized_relevance: f64,
    now_unix: i64,
    cfg: &RankingConfig,
) -> ScoredItem {
    let health = classify_health(&item, now_unix, cfg);
    let rel = normalized_relevance.clamp(0.0, 1.0) * cfg.weights.relevance;
    let fresh = freshness_signal(&item, now_unix, cfg) * cfg.weights.freshness;
    let mom = momentum_signal(&item, health) * cfg.weights.momentum;
    let lic = license_signal(&item, cfg) * cfg.weights.license;
    let corr = (item.metrics.corroboration_count.min(3) as f64 / 3.0) * cfg.weights.corroboration;
    let noise = noise_signal(&item, cfg) * cfg.weights.noise_penalty;

    let value_score = rel + fresh + mom + lic + corr - noise;
    ScoredItem {
        item,
        value_score,
        health,
        breakdown: ScoreBreakdown {
            relevance: rel,
            freshness: fresh,
            momentum: mom,
            license: lic,
            corroboration: corr,
            noise_penalty: noise,
        },
    }
}

/// Produce structured analytics over a ranked result slice.
pub fn summarize_analytics(items: &[ScoredItem]) -> AnalyticsSummary {
    let mut summary = AnalyticsSummary {
        total_hits: items.len(),
        ..AnalyticsSummary::default()
    };
    for scored in items {
        match scored.health {
            HealthTag::HiddenGem => {
                summary.hidden_gems += 1;
                summary.active_count += 1;
            }
            HealthTag::Active => summary.active_count += 1,
            HealthTag::Stale | HealthTag::Unmaintained | HealthTag::Archived => {
                summary.stale_or_unmaintained += 1;
            }
            HealthTag::Mature => {}
        }
        match classify_license(scored.item.license.as_deref()) {
            LicenseClass::Permissive => summary.permissive_license_count += 1,
            LicenseClass::StrongCopyleft => summary.copyleft_warning_count += 1,
            LicenseClass::WeakCopyleft | LicenseClass::Unknown => {}
        }
    }
    summary
}
