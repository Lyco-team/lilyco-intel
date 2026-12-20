#![forbid(unsafe_code)]

mod app;
mod mcp;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::app::{AppContext, HarvestRequest};

#[derive(Parser)]
#[command(name = "lilyco-intel", version, about = "AI-native high-value intelligence & multi-source search engine")]
struct Cli {
    /// Local index & metadata directory
    #[arg(long, default_value = ".lilyco-intel-data", global = true)]
    data_dir: PathBuf,

    /// Optional directory containing ranking.toml & synonyms.toml overrides
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,

    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Harvest items from crates.io, GitHub, npm, or local Markdown into the index
    Harvest {
        #[arg(long)]
        query: String,
        #[arg(long, value_delimiter = ',', default_value = "crates,github")]
        sources: Vec<String>,
        #[arg(long, default_value_t = 12)]
        limit: usize,
        #[arg(long)]
        local_md: Option<PathBuf>,
        #[arg(long, default_value_t = true)]
        expand: bool,
    },
    /// Search local index with multilingual expansion, 6-signal ranking, and analytics
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Optional category slug filter (e.g. security/cve, desktop/system)
        #[arg(long)]
        category: Option<String>,
    },
    /// Export deduplicated, categorized high-value digest (Markdown or JSON)
    Export {
        #[arg(long, default_value = "markdown")]
        format: String,
        #[arg(long, default_value = "Lilyco Intel Curated Digest")]
        title: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Analyze top high-value items & hidden gems across the local store
    Analyze {
        #[arg(long, default_value_t = 15)]
        limit: usize,
    },
    /// Show store statistics by source and index size
    Stats,
    /// Import crates.io db-dump.tar.gz (local file or official static.crates.io URL) for full offline search
    ImportCratesDump {
        /// Local path to db-dump.tar.gz (if omitted, streams from --url)
        #[arg(long)]
        file: Option<PathBuf>,
        /// Download URL when --file is not provided
        #[arg(long, default_value = intel_connectors::DEFAULT_CRATES_DUMP_URL)]
        url: String,
        /// Top N crates by downloads to ingest (0 = all crates in dump)
        #[arg(long, default_value_t = 20_000)]
        limit: usize,
    },
    /// Run MCP JSON-RPC 2.0 server over stdio for AI agents
    Mcp,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let ctx = match AppContext::load(cli.data_dir, cli.config_dir.as_deref()) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = run(ctx, cli.command, cli.json).await {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run(ctx: AppContext, command: Commands, as_json: bool) -> Result<(), String> {
    match command {
        Commands::Harvest {
            query,
            sources,
            limit,
            local_md,
            expand,
        } => {
            let summary = ctx
                .run_harvest(HarvestRequest {
                    query,
                    sources,
                    limit,
                    local_md,
                    expand,
                })
                .await
                .map_err(|e| e.to_string())?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Harvested {} items across {} queries ({} warnings)",
                    summary.ingested,
                    summary.queries_used.len(),
                    summary.warnings.len()
                );
                for w in summary.warnings {
                    eprintln!("  warn: {w}");
                }
            }
        }
        Commands::Search {
            query,
            limit,
            category,
        } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let res = store
                .search_filtered(
                    &query,
                    limit,
                    category.as_deref(),
                    &ctx.ranking,
                    &ctx.synonyms,
                )
                .map_err(|e| e.to_string())?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Query: {} | concepts={:?} | hits={} (hidden_gems={}, active={}, copyleft_warn={})",
                    res.query,
                    res.matched_concepts,
                    res.analytics.total_hits,
                    res.analytics.hidden_gems,
                    res.analytics.active_count,
                    res.analytics.copyleft_warning_count
                );
                for (idx, h) in res.hits.iter().enumerate() {
                    println!(
                        "{:>2}. [{:?}] {} ({:.2}) | src={} | 90d={} ★={} | lic={} | {}",
                        idx + 1,
                        h.health,
                        h.item.name,
                        h.value_score,
                        h.item.source.as_str(),
                        h.item.metrics.recent_downloads,
                        h.item.metrics.stars,
                        h.item.license.as_deref().unwrap_or("?"),
                        h.item.url
                    );
                }
            }
        }
        Commands::Export {
            format,
            title,
            category,
            limit,
            output,
        } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let entities =
                store.export_entities(&ctx.ranking, &ctx.categories, category.as_deref(), limit);
            let rendered = if format.eq_ignore_ascii_case("json") || as_json {
                serde_json::to_string_pretty(&entities).map_err(|e| e.to_string())?
            } else {
                intel_core::render_markdown_digest(&entities, &title)
            };
            if let Some(path) = output {
                std::fs::write(&path, &rendered).map_err(|e| e.to_string())?;
                println!(
                    "Exported {} deduplicated entities to {}",
                    entities.len(),
                    path.display()
                );
            } else {
                println!("{rendered}");
            }
        }
        Commands::Analyze { limit } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let hits = store.analyze_all(&ctx.ranking, limit);
            let analytics = intel_core::summarize_analytics(&hits);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "analytics": analytics,
                        "top_items": hits
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Analytics: total={} hidden_gems={} active={} stale={} permissive={} copyleft_warn={}",
                    analytics.total_hits,
                    analytics.hidden_gems,
                    analytics.active_count,
                    analytics.stale_or_unmaintained,
                    analytics.permissive_license_count,
                    analytics.copyleft_warning_count
                );
                for (idx, h) in hits.iter().enumerate() {
                    println!(
                        "{:>2}. [{:?}] {} ({:.2}) — {}",
                        idx + 1,
                        h.health,
                        h.item.name,
                        h.value_score,
                        h.item.description
                    );
                }
            }
        }
        Commands::Stats => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let stats = store.stats();
            println!(
                "{}",
                serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
            );
        }
        Commands::ImportCratesDump { file, url, limit } => {
            let summary = ctx
                .run_import_crates_dump(file, &url, limit)
                .await
                .map_err(|e| e.to_string())?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Imported {} crates from {} (downloaded={:?} bytes)",
                    summary.ingested, summary.source_path, summary.downloaded_bytes
                );
            }
        }
        Commands::Mcp => {
            mcp::serve_mcp_stdio(&ctx)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
