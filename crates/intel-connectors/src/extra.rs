use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use intel_core::{IntelItem, MetricSnapshot, SourceKind};
use reqwest::Client;
use serde::Deserialize;

use crate::{harvest_github, parse_iso_date_unix, ConnectorError};

#[derive(Deserialize)]
struct HnSearchResp {
    hits: Vec<HnHit>,
}

// Hacker News Algolia API DTO (>4 fields matching remote JSON schema).
#[derive(Deserialize)]
struct HnHit {
    #[serde(rename = "objectID")]
    object_id: String,
    title: Option<String>,
    url: Option<String>,
    points: Option<u64>,
    num_comments: Option<u64>,
    created_at_i: Option<i64>,
}

/// Harvest developer discussions, Show HN launches, and pitfall threads via HN Algolia API.
pub async fn harvest_hn(
    client: &Client,
    query: &str,
    limit: usize,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let per_page = limit.clamp(1, 30);
    let resp: HnSearchResp = client
        .get("https://hn.algolia.com/api/v1/search")
        .query(&[
            ("query", query),
            ("tags", "story"),
            ("hitsPerPage", &per_page.to_string()),
        ])
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "hacker_news",
            error,
        })?
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "hacker_news",
            error,
        })?
        .json()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "hacker_news",
            error,
        })?;

    Ok(resp
        .hits
        .into_iter()
        .filter_map(map_hn_hit)
        .collect())
}

fn map_hn_hit(hit: HnHit) -> Option<IntelItem> {
    let title = hit.title?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let hn_url = format!("https://news.ycombinator.com/item?id={}", hit.object_id);
    let repo_url = hit
        .url
        .as_deref()
        .filter(|u| u.contains("github.com/"))
        .map(ToString::to_string);
    let comments = hit.num_comments.unwrap_or(0);
    let points = hit.points.unwrap_or(0);
    let desc = match &hit.url {
        Some(ext) if !ext.is_empty() => {
            format!("HN story ({points} pts, {comments} comments) — {ext}")
        }
        _ => format!("HN discussion ({points} pts, {comments} comments)"),
    };
    Some(IntelItem {
        id: format!("hn:{}", hit.object_id),
        name: title,
        source: SourceKind::HackerNews,
        url: hn_url,
        repo_url,
        description: desc,
        keywords: vec!["hacker-news".to_string()],
        categories: Vec::new(),
        version: None,
        license: None,
        metrics: MetricSnapshot {
            stars: points,
            recent_downloads: 0,
            total_downloads: comments,
            updated_at_unix: hit.created_at_i.unwrap_or(0),
            archived: false,
            corroboration_count: 1,
        },
    })
}

#[derive(Deserialize)]
struct PypiResp {
    info: PypiInfo,
    #[serde(default)]
    urls: Vec<PypiUrlRow>,
}

// PyPI JSON API DTO (>4 fields matching remote JSON schema).
#[derive(Deserialize)]
struct PypiInfo {
    name: String,
    version: Option<String>,
    summary: Option<String>,
    license: Option<String>,
    keywords: Option<String>,
    home_page: Option<String>,
    project_urls: Option<HashMap<String, String>>,
}

#[derive(Deserialize)]
struct PypiUrlRow {
    upload_time_iso_8601: Option<String>,
}

/// Harvest a Python package directly from PyPI's official JSON API (`pypi.org/pypi/<pkg>/json`).
pub async fn harvest_pypi_package(
    client: &Client,
    package_name: &str,
) -> Result<Option<IntelItem>, ConnectorError> {
    let slug = package_name.trim();
    if slug.is_empty() || slug.contains(char::is_whitespace) {
        return Ok(None);
    }
    let url = format!("https://pypi.org/pypi/{slug}/json");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "pypi",
            error,
        })?;
    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    let parsed: PypiResp = resp
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "pypi",
            error,
        })?
        .json()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "pypi",
            error,
        })?;

    Ok(Some(map_pypi_resp(parsed)))
}

fn map_pypi_resp(parsed: PypiResp) -> IntelItem {
    let info = parsed.info;
    let repo_url = info
        .project_urls
        .as_ref()
        .and_then(|urls| {
            urls.values()
                .find(|v| v.contains("github.com/"))
                .cloned()
        })
        .or_else(|| info.home_page.filter(|u| u.contains("github.com/")));
    let updated_at_unix = parsed
        .urls
        .iter()
        .filter_map(|u| u.upload_time_iso_8601.as_deref())
        .map(parse_iso_date_unix)
        .max()
        .unwrap_or(0);
    let keywords: Vec<String> = info
        .keywords
        .unwrap_or_default()
        .split([',', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    IntelItem {
        id: format!("pypi:{}", info.name.to_lowercase()),
        url: format!("https://pypi.org/project/{}/", info.name),
        name: info.name,
        source: SourceKind::PyPi,
        repo_url,
        description: info.summary.unwrap_or_default().trim().to_string(),
        keywords,
        categories: Vec::new(),
        version: info.version,
        license: info.license.filter(|l| !l.trim().is_empty()),
        metrics: MetricSnapshot {
            stars: 0,
            recent_downloads: 0,
            total_downloads: 0,
            updated_at_unix,
            archived: false,
            corroboration_count: 1,
        },
    }
}

/// Format a Unix timestamp into `YYYY-MM-DD` (UTC) for GitHub `created:>=` rising-repo queries.
pub fn unix_to_iso_date(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

/// Harvest newly created rising GitHub repositories (created within last 180 days, not archived).
pub async fn harvest_github_rising(
    client: &Client,
    query: &str,
    limit: usize,
    token: Option<&str>,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let cutoff = unix_to_iso_date(now - 180 * 86_400);
    let rising_query = format!("{query} created:>={cutoff} archived:false");
    harvest_github(client, &rising_query, limit, token).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_unix_timestamps_to_iso_dates() {
        assert_eq!(unix_to_iso_date(0), "1970-01-01");
        let ts = parse_iso_date_unix("2026-12-20T00:00:00Z");
        assert_eq!(unix_to_iso_date(ts), "2026-12-20");
    }

    #[test]
    fn maps_hn_hit_with_github_corroboration() {
        let hit = HnHit {
            object_id: "50453229".into(),
            title: Some("Show HN: Floating overlay in Rust".into()),
            url: Some("https://github.com/example/overlay".into()),
            points: Some(120),
            num_comments: Some(34),
            created_at_i: Some(1_797_000_000),
        };
        let item = map_hn_hit(hit).expect("mapped item");
        assert_eq!(item.source, SourceKind::HackerNews);
        assert_eq!(
            item.repo_url.as_deref(),
            Some("https://github.com/example/overlay")
        );
        assert_eq!(item.metrics.stars, 120);
    }
}
