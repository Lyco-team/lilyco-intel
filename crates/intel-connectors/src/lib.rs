#![forbid(unsafe_code)]

pub mod dump;
pub mod extra;

use std::fs;
use std::path::Path;
use std::time::Duration;

pub use dump::{download_crates_dump, parse_crates_dump_file, DEFAULT_CRATES_DUMP_URL};
pub use extra::{harvest_github_rising, harvest_hn, harvest_pypi_package, unix_to_iso_date};

use intel_core::{IntelItem, MetricSnapshot, SourceKind};
use reqwest::Client;
use serde::Deserialize;

const USER_AGENT: &str = "lilyco-intel/0.1 (https://github.com/Lyco-team/lilyco-intel)";

#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    #[error("HTTP request failed for {source_name}: {error}")]
    Http {
        source_name: &'static str,
        #[source]
        error: reqwest::Error,
    },
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub struct HarvestOutcome {
    pub items: Vec<IntelItem>,
    pub warnings: Vec<String>,
}

pub fn build_http_client() -> Result<Client, ConnectorError> {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| ConnectorError::Http {
            source_name: "client_init",
            error,
        })
}

/// Streaming client for large archive downloads (no short total-request timeout).
pub fn build_streaming_client() -> Result<Client, ConnectorError> {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(90))
        .build()
        .map_err(|error| ConnectorError::Http {
            source_name: "stream_client_init",
            error,
        })
}

/// Parse an ISO-8601 date prefix (`YYYY-MM-DD`) into approximate Unix timestamp (UTC 00:00).
pub fn parse_iso_date_unix(raw: &str) -> i64 {
    let bytes = raw.as_bytes();
    if bytes.len() < 10 {
        return 0;
    }
    let year: i64 = raw[0..4].parse().unwrap_or(0);
    let month: i64 = raw[5..7].parse().unwrap_or(0);
    let day: i64 = raw[8..10].parse().unwrap_or(0);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return 0;
    }
    // Howard Hinnant's civil-from-days inverse algorithm.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400
}

#[derive(Deserialize)]
struct CratesSearchResp {
    crates: Vec<CrateRow>,
}

// crates.io API response DTO (>4 fields matching remote JSON schema).
#[derive(Deserialize)]
struct CrateRow {
    name: String,
    newest_version: Option<String>,
    description: Option<String>,
    downloads: Option<u64>,
    recent_downloads: Option<u64>,
    updated_at: Option<String>,
    repository: Option<String>,
}

pub async fn harvest_crates_io(
    client: &Client,
    query: &str,
    limit: usize,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let per_page = limit.clamp(1, 50);
    let resp: CratesSearchResp = client
        .get("https://crates.io/api/v1/crates")
        .query(&[
            ("q", query),
            ("sort", "recent-downloads"),
            ("per_page", &per_page.to_string()),
        ])
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "crates.io",
            error,
        })?
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "crates.io",
            error,
        })?
        .json()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "crates.io",
            error,
        })?;

    Ok(resp
        .crates
        .into_iter()
        .map(|row| IntelItem {
            id: format!("crates_io:{}", row.name),
            url: format!("https://crates.io/crates/{}", row.name),
            name: row.name,
            source: SourceKind::CratesIo,
            repo_url: row.repository,
            description: row.description.unwrap_or_default().trim().to_string(),
            keywords: Vec::new(),
            categories: Vec::new(),
            version: row.newest_version,
            license: None,
            metrics: MetricSnapshot {
                stars: 0,
                recent_downloads: row.recent_downloads.unwrap_or(0),
                total_downloads: row.downloads.unwrap_or(0),
                updated_at_unix: row
                    .updated_at
                    .as_deref()
                    .map(parse_iso_date_unix)
                    .unwrap_or(0),
                archived: false,
                corroboration_count: 1,
            },
        })
        .collect())
}

#[derive(Deserialize)]
struct GhSearchResp {
    items: Vec<GhRepoRow>,
}

#[derive(Deserialize)]
struct GhLicense {
    spdx_id: Option<String>,
}

// GitHub Search API response DTO (>4 fields matching remote JSON schema).
#[derive(Deserialize)]
struct GhRepoRow {
    full_name: String,
    html_url: String,
    description: Option<String>,
    stargazers_count: u64,
    pushed_at: Option<String>,
    archived: bool,
    license: Option<GhLicense>,
    topics: Option<Vec<String>>,
}

pub async fn harvest_github(
    client: &Client,
    query: &str,
    limit: usize,
    token: Option<&str>,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let per_page = limit.clamp(1, 30);
    let mut req = client
        .get("https://api.github.com/search/repositories")
        .header("Accept", "application/vnd.github+json")
        .query(&[
            ("q", query),
            ("sort", "stars"),
            ("per_page", &per_page.to_string()),
        ]);
    if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp: GhSearchResp = req
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "github",
            error,
        })?
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "github",
            error,
        })?
        .json()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "github",
            error,
        })?;

    Ok(resp
        .items
        .into_iter()
        .map(|row| IntelItem {
            id: format!("github:{}", row.full_name.to_lowercase()),
            name: row.full_name,
            source: SourceKind::GitHub,
            repo_url: Some(row.html_url.clone()),
            url: row.html_url,
            description: row.description.unwrap_or_default().trim().to_string(),
            keywords: row.topics.unwrap_or_default(),
            categories: Vec::new(),
            version: None,
            license: row.license.and_then(|l| l.spdx_id),
            metrics: MetricSnapshot {
                stars: row.stargazers_count,
                recent_downloads: 0,
                total_downloads: 0,
                updated_at_unix: row
                    .pushed_at
                    .as_deref()
                    .map(parse_iso_date_unix)
                    .unwrap_or(0),
                archived: row.archived,
                corroboration_count: 1,
            },
        })
        .collect())
}

#[derive(Deserialize)]
struct NpmSearchResp {
    objects: Vec<NpmObject>,
}

#[derive(Deserialize)]
struct NpmObject {
    package: NpmPackage,
}

#[derive(Deserialize)]
struct NpmLinks {
    npm: Option<String>,
    repository: Option<String>,
}

// npm Registry API DTO (>4 fields matching remote JSON schema).
#[derive(Deserialize)]
struct NpmPackage {
    name: String,
    version: Option<String>,
    description: Option<String>,
    keywords: Option<Vec<String>>,
    date: Option<String>,
    links: Option<NpmLinks>,
}

pub async fn harvest_npm(
    client: &Client,
    query: &str,
    limit: usize,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let size = limit.clamp(1, 30);
    let resp: NpmSearchResp = client
        .get("https://registry.npmjs.org/-/v1/search")
        .query(&[("text", query), ("size", &size.to_string())])
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "npm",
            error,
        })?
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "npm",
            error,
        })?
        .json()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "npm",
            error,
        })?;

    Ok(resp
        .objects
        .into_iter()
        .map(|obj| {
            let pkg = obj.package;
            let url = pkg
                .links
                .as_ref()
                .and_then(|l| l.npm.clone())
                .unwrap_or_else(|| format!("https://www.npmjs.com/package/{}", pkg.name));
            let repo_url = pkg.links.and_then(|l| l.repository);
            IntelItem {
                id: format!("npm:{}", pkg.name),
                name: pkg.name,
                source: SourceKind::Npm,
                url,
                repo_url,
                description: pkg.description.unwrap_or_default().trim().to_string(),
                keywords: pkg.keywords.unwrap_or_default(),
                categories: Vec::new(),
                version: pkg.version,
                license: None,
                metrics: MetricSnapshot {
                    stars: 0,
                    recent_downloads: 0,
                    total_downloads: 0,
                    updated_at_unix: pkg
                        .date
                        .as_deref()
                        .map(parse_iso_date_unix)
                        .unwrap_or(0),
                    archived: false,
                    corroboration_count: 1,
                },
            }
        })
        .collect())
}

/// Extract curated Markdown table rows (`| [name](url) | ... |`) into local `IntelItem`s.
pub fn harvest_local_markdown(path: &Path) -> Result<Vec<IntelItem>, ConnectorError> {
    let raw = fs::read_to_string(path).map_err(|source| ConnectorError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut items = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') || trimmed.starts_with("|---") {
            continue;
        }
        let cols: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cols.len() < 3 {
            continue;
        }
        let Some((name, url)) = extract_md_link(cols[0]) else {
            continue;
        };
        let description = cols[cols.len() - 1].to_string();
        let license = cols
            .iter()
            .skip(1)
            .find(|c| {
                let u = c.to_uppercase();
                u.contains("MIT") || u.contains("APACHE") || u.contains("BSD") || u.contains("MPL")
            })
            .map(|c| c.to_string());
        items.push(IntelItem {
            id: format!("local_md:{}", name.to_lowercase()),
            name,
            source: SourceKind::LocalMarkdown,
            repo_url: if url.contains("github.com") {
                Some(url.clone())
            } else {
                None
            },
            url,
            description,
            keywords: vec!["curated".to_string()],
            categories: Vec::new(),
            version: None,
            license,
            metrics: MetricSnapshot {
                stars: 0,
                recent_downloads: 10_000,
                total_downloads: 10_000,
                updated_at_unix: parse_iso_date_unix("2026-12-20"),
                archived: false,
                corroboration_count: 1,
            },
        });
    }
    Ok(items)
}

fn extract_md_link(cell: &str) -> Option<(String, String)> {
    let open_b = cell.find('[')?;
    let close_b = cell[open_b + 1..].find(']')? + open_b + 1;
    let rest = &cell[close_b + 1..];
    let open_p = rest.find('(')?;
    let close_p = rest[open_p + 1..].find(')')? + open_p + 1;
    let name = cell[open_b + 1..close_b]
        .trim_matches('`')
        .trim_matches('*')
        .trim()
        .to_string();
    let url = rest[open_p + 1..close_p].trim().to_string();
    if name.is_empty() || url.is_empty() {
        return None;
    }
    Some((name, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_dates_accurately() {
        assert_eq!(parse_iso_date_unix("1970-01-01T00:00:00Z"), 0);
        assert!(parse_iso_date_unix("2026-12-20T00:00:00Z") > 1_790_000_000);
        assert_eq!(parse_iso_date_unix("invalid"), 0);
    }

    #[test]
    fn extracts_markdown_links() {
        let parsed = extract_md_link("[`tao`](https://crates.io/crates/tao)");
        assert_eq!(
            parsed,
            Some(("tao".to_string(), "https://crates.io/crates/tao".to_string()))
        );
    }
}
