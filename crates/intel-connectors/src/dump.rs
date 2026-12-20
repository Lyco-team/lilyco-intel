use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use flate2::read::GzDecoder;
use futures_util::StreamExt;
use intel_core::{IntelItem, MetricSnapshot, SourceKind};
use reqwest::Client;
use tar::Archive;
use tokio::io::AsyncWriteExt;

use crate::{parse_iso_date_unix, ConnectorError};

pub const DEFAULT_CRATES_DUMP_URL: &str = "https://static.crates.io/db-dump.tar.gz";

struct CrateMeta {
    name: String,
    description: String,
    repository: Option<String>,
    updated_at_unix: i64,
}

struct VersionMeta {
    num: String,
    license: Option<String>,
    downloads: u64,
    updated_at_unix: i64,
}

fn col_index(headers: &csv::StringRecord, name: &str) -> Option<usize> {
    headers.iter().position(|h| h == name)
}

fn field(record: &csv::StringRecord, idx: Option<usize>) -> &str {
    idx.and_then(|i| record.get(i)).unwrap_or("").trim()
}

fn parse_crates_csv<R: std::io::Read>(reader: R) -> HashMap<u64, CrateMeta> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(reader);
    let Ok(headers) = rdr.headers().cloned() else {
        return HashMap::new();
    };
    let i_id = col_index(&headers, "id");
    let i_name = col_index(&headers, "name");
    let i_desc = col_index(&headers, "description");
    let i_repo = col_index(&headers, "repository");
    let i_upd = col_index(&headers, "updated_at");

    let mut out = HashMap::new();
    for rec in rdr.records().flatten() {
        let Ok(id) = field(&rec, i_id).parse::<u64>() else {
            continue;
        };
        let name = field(&rec, i_name);
        if name.is_empty() {
            continue;
        }
        let repo = field(&rec, i_repo);
        out.insert(
            id,
            CrateMeta {
                name: name.to_string(),
                description: field(&rec, i_desc).to_string(),
                repository: if repo.is_empty() {
                    None
                } else {
                    Some(repo.to_string())
                },
                updated_at_unix: parse_iso_date_unix(field(&rec, i_upd)),
            },
        );
    }
    out
}

fn parse_versions_csv<R: std::io::Read>(reader: R) -> HashMap<u64, VersionMeta> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(reader);
    let Ok(headers) = rdr.headers().cloned() else {
        return HashMap::new();
    };
    let i_cid = col_index(&headers, "crate_id");
    let i_num = col_index(&headers, "num");
    let i_lic = col_index(&headers, "license");
    let i_dl = col_index(&headers, "downloads");
    let i_upd = col_index(&headers, "updated_at");
    let i_yanked = col_index(&headers, "yanked");

    let mut latest: HashMap<u64, VersionMeta> = HashMap::new();
    for rec in rdr.records().flatten() {
        if field(&rec, i_yanked).eq_ignore_ascii_case("t")
            || field(&rec, i_yanked).eq_ignore_ascii_case("true")
        {
            continue;
        }
        let Ok(cid) = field(&rec, i_cid).parse::<u64>() else {
            continue;
        };
        let updated_at_unix = parse_iso_date_unix(field(&rec, i_upd));
        let replace = latest
            .get(&cid)
            .map(|prev| updated_at_unix >= prev.updated_at_unix)
            .unwrap_or(true);
        if !replace {
            continue;
        }
        let lic = field(&rec, i_lic);
        latest.insert(
            cid,
            VersionMeta {
                num: field(&rec, i_num).to_string(),
                license: if lic.is_empty() {
                    None
                } else {
                    Some(lic.to_string())
                },
                downloads: field(&rec, i_dl).parse().unwrap_or(0),
                updated_at_unix,
            },
        );
    }
    latest
}

fn parse_downloads_csv<R: std::io::Read>(reader: R) -> HashMap<u64, u64> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(reader);
    let Ok(headers) = rdr.headers().cloned() else {
        return HashMap::new();
    };
    let i_cid = col_index(&headers, "crate_id");
    let i_dl = col_index(&headers, "downloads");

    let mut out = HashMap::new();
    for rec in rdr.records().flatten() {
        let Ok(cid) = field(&rec, i_cid).parse::<u64>() else {
            continue;
        };
        let dl: u64 = field(&rec, i_dl).parse().unwrap_or(0);
        out.insert(cid, dl);
    }
    out
}

/// Stream-download `db-dump.tar.gz` to disk without buffering the archive in RAM.
pub async fn download_crates_dump(
    client: &Client,
    url: &str,
    dest: &Path,
) -> Result<u64, ConnectorError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|error| ConnectorError::Http {
            source_name: "crates_dump",
            error,
        })?
        .error_for_status()
        .map_err(|error| ConnectorError::Http {
            source_name: "crates_dump",
            error,
        })?;

    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|source| ConnectorError::Io {
            path: dest.display().to_string(),
            source,
        })?;

    let mut total = 0u64;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|error| ConnectorError::Http {
            source_name: "crates_dump",
            error,
        })?;
        file.write_all(&bytes)
            .await
            .map_err(|source| ConnectorError::Io {
                path: dest.display().to_string(),
                source,
            })?;
        total += bytes.len() as u64;
    }
    file.flush().await.map_err(|source| ConnectorError::Io {
        path: dest.display().to_string(),
        source,
    })?;
    Ok(total)
}

/// Stream-parse a local crates.io `db-dump.tar.gz` into normalized `IntelItem`s.
/// When `limit > 0`, returns the top `limit` crates sorted by downloads descending.
pub fn parse_crates_dump_file(
    path: &Path,
    limit: usize,
) -> Result<Vec<IntelItem>, ConnectorError> {
    let file = File::open(path).map_err(|source| ConnectorError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let gz = GzDecoder::new(BufReader::new(file));
    let mut archive = Archive::new(gz);

    let mut crates_map: HashMap<u64, CrateMeta> = HashMap::new();
    let mut versions_map: HashMap<u64, VersionMeta> = HashMap::new();
    let mut downloads_map: HashMap<u64, u64> = HashMap::new();

    let entries = archive.entries().map_err(|source| ConnectorError::Io {
        path: path.display().to_string(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| ConnectorError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let entry_path = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if entry_path.ends_with("/crates.csv") || entry_path == "crates.csv" {
            crates_map = parse_crates_csv(entry);
        } else if entry_path.ends_with("/versions.csv") || entry_path == "versions.csv" {
            versions_map = parse_versions_csv(entry);
        } else if entry_path.ends_with("/crate_downloads.csv")
            || entry_path == "crate_downloads.csv"
        {
            downloads_map = parse_downloads_csv(entry);
        }
    }

    let mut items: Vec<IntelItem> = crates_map
        .into_iter()
        .map(|(cid, meta)| {
            let ver = versions_map.remove(&cid);
            let total_dl = downloads_map.get(&cid).copied().unwrap_or(0);
            let latest_dl = ver.as_ref().map(|v| v.downloads).unwrap_or(0);
            let updated_at_unix = ver
                .as_ref()
                .map(|v| v.updated_at_unix.max(meta.updated_at_unix))
                .unwrap_or(meta.updated_at_unix);
            IntelItem {
                id: format!("crates_io:{}", meta.name),
                url: format!("https://crates.io/crates/{}", meta.name),
                name: meta.name,
                source: SourceKind::CratesIo,
                repo_url: meta.repository,
                description: meta.description,
                keywords: vec!["crates.io".to_string()],
                categories: Vec::new(),
                version: ver.as_ref().map(|v| v.num.clone()),
                license: ver.and_then(|v| v.license),
                metrics: MetricSnapshot {
                    stars: 0,
                    recent_downloads: latest_dl.max(total_dl / 4),
                    total_downloads: total_dl.max(latest_dl),
                    updated_at_unix,
                    archived: false,
                    corroboration_count: 1,
                },
            }
        })
        .collect();

    if limit > 0 && items.len() > limit {
        items.sort_by_key(|a| std::cmp::Reverse(a.metrics.total_downloads));
        items.truncate(limit);
    }

    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tar::{Builder, Header};

    fn append_csv(builder: &mut Builder<GzEncoder<File>>, name: &str, body: &str) {
        let mut header = Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, name, body.as_bytes())
            .expect("append tar entry");
    }

    #[test]
    fn parses_synthetic_crates_db_dump_and_skips_yanked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dump_path = dir.path().join("db-dump.tar.gz");
        {
            let file = File::create(&dump_path).expect("create tar.gz");
            let enc = GzEncoder::new(file, Compression::default());
            let mut tar = Builder::new(enc);
            append_csv(
                &mut tar,
                "2026-12-20/data/crates.csv",
                "id,name,description,repository,updated_at\n\
                 1,waterkit-hotkey,Global hotkeys for desktop and mobile,https://github.com/water-rs/waterkit,2026-12-18T00:00:00Z\n\
                 2,tiny-old,Old crate,,2020-01-01T00:00:00Z\n",
            );
            append_csv(
                &mut tar,
                "2026-12-20/data/versions.csv",
                "crate_id,num,license,downloads,updated_at,yanked\n\
                 1,0.4.0,MIT OR Apache-2.0,13000,2026-12-18T00:00:00Z,f\n\
                 1,0.4.1,GPL-3.0,5,2026-12-19T00:00:00Z,t\n\
                 2,0.1.0,MIT,100,2020-01-01T00:00:00Z,f\n",
            );
            append_csv(
                &mut tar,
                "2026-12-20/data/crate_downloads.csv",
                "crate_id,downloads\n1,15000\n2,100\n",
            );
            tar.finish().expect("finish tar");
        }

        let items = parse_crates_dump_file(&dump_path, 1).expect("parse dump");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "waterkit-hotkey");
        assert_eq!(items[0].version.as_deref(), Some("0.4.0"));
        assert_eq!(items[0].license.as_deref(), Some("MIT OR Apache-2.0"));
        assert_eq!(items[0].metrics.total_downloads, 15_000);
    }
}
