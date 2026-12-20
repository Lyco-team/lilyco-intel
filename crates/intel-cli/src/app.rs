use std::path::{Path, PathBuf};

use futures_util::stream::{self, StreamExt};
use intel_connectors::{
    build_http_client, build_streaming_client, download_crates_dump, harvest_crates_io,
    harvest_github, harvest_github_rising, harvest_hn, harvest_local_markdown, harvest_npm,
    harvest_pypi_package, parse_crates_dump_file,
};
use intel_core::{expand_query, CategoryConfig, IntelItem, RankingConfig, SynonymConfig};
use intel_index::{IndexError, IntelStore};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("config error: {0}")]
    Config(#[from] intel_core::config::ConfigError),
    #[error("index error: {0}")]
    Index(#[from] IndexError),
    #[error("connector error: {0}")]
    Connector(#[from] intel_connectors::ConnectorError),
}

// Harvest request DTO (>4 fields for multi-source + local markdown inputs).
pub struct HarvestRequest {
    pub query: String,
    pub sources: Vec<String>,
    pub limit: usize,
    pub local_md: Option<PathBuf>,
    pub expand: bool,
}

#[derive(Debug, Serialize)]
pub struct HarvestSummary {
    pub query: String,
    pub queries_used: Vec<String>,
    pub ingested: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DumpImportSummary {
    pub source_path: String,
    pub downloaded_bytes: Option<u64>,
    pub ingested: usize,
}

pub struct AppContext {
    pub data_dir: PathBuf,
    pub ranking: RankingConfig,
    pub synonyms: SynonymConfig,
    pub categories: CategoryConfig,
}

impl AppContext {
    pub fn load(data_dir: PathBuf, config_dir: Option<&Path>) -> Result<Self, AppError> {
        let ranking = match config_dir {
            Some(dir) if dir.join("ranking.toml").exists() => {
                RankingConfig::load_from_path(&dir.join("ranking.toml"))?
            }
            _ => RankingConfig::load_default()?,
        };
        let synonyms = match config_dir {
            Some(dir) if dir.join("synonyms.toml").exists() => {
                SynonymConfig::load_from_path(&dir.join("synonyms.toml"))?
            }
            _ => SynonymConfig::load_default()?,
        };
        let categories = match config_dir {
            Some(dir) if dir.join("categories.toml").exists() => {
                CategoryConfig::load_from_path(&dir.join("categories.toml"))?
            }
            _ => CategoryConfig::load_default()?,
        };
        Ok(Self {
            data_dir,
            ranking,
            synonyms,
            categories,
        })
    }

    pub fn open_store(&self) -> Result<IntelStore, AppError> {
        Ok(IntelStore::open(&self.data_dir)?)
    }

    pub async fn run_harvest(&self, req: HarvestRequest) -> Result<HarvestSummary, AppError> {
        let client = build_http_client()?;
        let gh_token = std::env::var("GITHUB_TOKEN").ok();
        let queries_used = if req.expand {
            expand_query(&req.query, &self.synonyms, 4).queries
        } else if req.query.trim().is_empty() {
            vec![]
        } else {
            vec![req.query.trim().to_string()]
        };

        let mut collected: Vec<IntelItem> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut remote_jobs: Vec<(String, String)> = Vec::new();

        for src in &req.sources {
            match src.as_str() {
                "local" => {
                    if let Some(path) = &req.local_md {
                        match harvest_local_markdown(path) {
                            Ok(items) => collected.extend(items),
                            Err(err) => warnings.push(format!("local({}): {err}", path.display())),
                        }
                    }
                }
                "crates" | "crates_io" | "npm" | "hn" | "hacker_news" | "pypi" => {
                    for q in queries_used.iter().filter(|q| q.is_ascii()) {
                        remote_jobs.push((src.clone(), q.clone()));
                    }
                }
                "github" | "github_rising" | "trending" => {
                    for q in &queries_used {
                        remote_jobs.push((src.clone(), q.clone()));
                    }
                }
                other => warnings.push(format!("unknown source ignored: {other}")),
            }
        }

        let limit = req.limit;
        let outcomes = stream::iter(remote_jobs)
            .map(|(src, q)| {
                let client = client.clone();
                let tok = gh_token.clone();
                async move {
                    let res = match src.as_str() {
                        "crates" | "crates_io" => harvest_crates_io(&client, &q, limit).await,
                        "github" => harvest_github(&client, &q, limit, tok.as_deref()).await,
                        "github_rising" | "trending" => {
                            harvest_github_rising(&client, &q, limit, tok.as_deref()).await
                        }
                        "npm" => harvest_npm(&client, &q, limit).await,
                        "hn" | "hacker_news" => harvest_hn(&client, &q, limit).await,
                        "pypi" => harvest_pypi_package(&client, &q)
                            .await
                            .map(|opt| opt.into_iter().collect()),
                        _ => Ok(Vec::new()),
                    };
                    (src, q, res)
                }
            })
            .buffer_unordered(4)
            .collect::<Vec<_>>()
            .await;

        for (src, q, res) in outcomes {
            match res {
                Ok(items) => collected.extend(items),
                Err(err) => warnings.push(format!("{src}({q}): {err}")),
            }
        }

        let mut store = self.open_store()?;
        let ingested = store.upsert_batch_with_categories(collected, &self.categories)?;
        Ok(HarvestSummary {
            query: req.query,
            queries_used,
            ingested,
            warnings,
        })
    }

    pub async fn run_import_crates_dump(
        &self,
        file: Option<PathBuf>,
        url: &str,
        limit: usize,
    ) -> Result<DumpImportSummary, AppError> {
        let (path, downloaded_bytes) = match file {
            Some(existing) => (existing, None),
            None => {
                std::fs::create_dir_all(&self.data_dir).map_err(|source| {
                    intel_connectors::ConnectorError::Io {
                        path: self.data_dir.display().to_string(),
                        source,
                    }
                })?;
                let dest = self.data_dir.join("crates-db-dump.tar.gz");
                let client = build_streaming_client()?;
                let bytes = download_crates_dump(&client, url, &dest).await?;
                (dest, Some(bytes))
            }
        };
        let items = parse_crates_dump_file(&path, limit)?;
        let mut store = self.open_store()?;
        let ingested = store.upsert_batch_with_categories(items, &self.categories)?;
        Ok(DumpImportSummary {
            source_path: path.display().to_string(),
            downloaded_bytes,
            ingested,
        })
    }
}
