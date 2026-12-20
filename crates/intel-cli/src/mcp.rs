use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::app::{AppContext, HarvestRequest};

#[derive(Deserialize)]
struct RpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    params: Option<Value>,
}

#[derive(Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
}

#[derive(Serialize)]
struct RpcError {
    code: i32,
    message: String,
}

#[derive(Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
    category: Option<String>,
}

#[derive(Deserialize)]
struct ExportArgs {
    #[serde(default = "default_export_format")]
    format: String,
    #[serde(default = "default_export_title")]
    title: String,
    category: Option<String>,
    #[serde(default = "default_export_limit")]
    limit: usize,
}

fn default_export_format() -> String {
    "markdown".to_string()
}
fn default_export_title() -> String {
    "Lilyco Intel Curated Digest".to_string()
}
fn default_export_limit() -> usize {
    50
}

#[derive(Deserialize)]
struct HarvestArgs {
    query: String,
    #[serde(default = "default_sources")]
    sources: Vec<String>,
    #[serde(default = "default_limit")]
    limit: usize,
    local_md: Option<String>,
    #[serde(default = "default_true")]
    expand: bool,
}

#[derive(Deserialize)]
struct AnalyzeArgs {
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Deserialize)]
struct DumpImportArgs {
    file: Option<String>,
    #[serde(default = "default_dump_url")]
    url: String,
    #[serde(default = "default_dump_limit")]
    limit: usize,
}

fn default_dump_url() -> String {
    intel_connectors::DEFAULT_CRATES_DUMP_URL.to_string()
}
fn default_dump_limit() -> usize {
    20_000
}

fn default_limit() -> usize {
    10
}
fn default_true() -> bool {
    true
}
fn default_sources() -> Vec<String> {
    vec!["crates".to_string(), "github".to_string()]
}

fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "intel_search",
                "description": "Multilingual + multi-keyword search over local lilyco-search index with 6-signal high-value ranking and analytics.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                        "category": { "type": "string" }
                    }
                }
            },
            {
                "name": "intel_harvest",
                "description": "Harvest structured items from crates.io, GitHub, npm, or local Markdown into the local high-value index.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "sources": { "type": "array", "items": { "type": "string" } },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                        "local_md": { "type": "string" },
                        "expand": { "type": "boolean" }
                    }
                }
            },
            {
                "name": "intel_analyze",
                "description": "Return top ranked items and aggregate health/license/hidden-gem analytics across the local store.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                    }
                }
            },
            {
                "name": "intel_stats",
                "description": "Return local intelligence store counts by source and index size in bytes.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "intel_import_crates_dump",
                "description": "Stream-import crates.io db-dump.tar.gz (local file or static.crates.io URL) into the local lilyco-search index.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "file": { "type": "string" },
                        "url": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 0 }
                    }
                }
            },
            {
                "name": "intel_export",
                "description": "Export deduplicated, categorized high-value digest in Markdown or JSON.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "format": { "type": "string", "enum": ["markdown", "json"] },
                        "title": { "type": "string" },
                        "category": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                    }
                }
            }
        ]
    })
}

async fn dispatch_tool(ctx: &AppContext, params: ToolCallParams) -> Result<Value, String> {
    let payload: Value = match params.name.as_str() {
        "intel_search" => {
            let args: SearchArgs =
                serde_json::from_value(params.arguments).map_err(|e| e.to_string())?;
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let res = store
                .search_filtered(
                    &args.query,
                    args.limit,
                    args.category.as_deref(),
                    &ctx.ranking,
                    &ctx.synonyms,
                )
                .map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())?
        }
        "intel_harvest" => {
            let args: HarvestArgs =
                serde_json::from_value(params.arguments).map_err(|e| e.to_string())?;
            let req = HarvestRequest {
                query: args.query,
                sources: args.sources,
                limit: args.limit,
                local_md: args.local_md.map(PathBuf::from),
                expand: args.expand,
            };
            let res = ctx.run_harvest(req).await.map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())?
        }
        "intel_analyze" => {
            let args: AnalyzeArgs =
                serde_json::from_value(params.arguments).map_err(|e| e.to_string())?;
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let hits = store.analyze_all(&ctx.ranking, args.limit);
            let analytics = intel_core::summarize_analytics(&hits);
            json!({ "analytics": analytics, "top_items": hits })
        }
        "intel_stats" => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            serde_json::to_value(store.stats()).map_err(|e| e.to_string())?
        }
        "intel_import_crates_dump" => {
            let args: DumpImportArgs =
                serde_json::from_value(params.arguments).map_err(|e| e.to_string())?;
            let res = ctx
                .run_import_crates_dump(args.file.map(PathBuf::from), &args.url, args.limit)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())?
        }
        "intel_export" => {
            let args: ExportArgs =
                serde_json::from_value(params.arguments).map_err(|e| e.to_string())?;
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let entities = store.export_entities(
                &ctx.ranking,
                &ctx.categories,
                args.category.as_deref(),
                args.limit,
            );
            if args.format.eq_ignore_ascii_case("json") {
                serde_json::to_value(entities).map_err(|e| e.to_string())?
            } else {
                json!({
                    "count": entities.len(),
                    "markdown": intel_core::render_markdown_digest(&entities, &args.title)
                })
            }
        }
        other => return Err(format!("unknown tool: {other}")),
    };
    let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    Ok(json!({ "content": [{ "type": "text", "text": text }] }))
}

pub async fn serve_mcp_stdio(ctx: &AppContext) -> io::Result<()> {
    let mut lines = BufReader::new(io::stdin()).lines();
    let mut stdout = io::stdout();

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(err) => {
                let resp = RpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(RpcError {
                        code: -32700,
                        message: format!("parse error: {err}"),
                    }),
                };
                write_json_line(&mut stdout, &resp).await?;
                continue;
            }
        };

        let Some(id) = req.id else {
            continue; // Notification requires no response.
        };

        let resp = match req.method.as_str() {
            "initialize" => RpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "lilyco-intel", "version": env!("CARGO_PKG_VERSION") }
                })),
                error: None,
            },
            "tools/list" => RpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(tool_definitions()),
                error: None,
            },
            "tools/call" => {
                let parsed: Result<ToolCallParams, _> =
                    serde_json::from_value(req.params.unwrap_or(Value::Null));
                match parsed {
                    Ok(call) => match dispatch_tool(ctx, call).await {
                        Ok(result) => RpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: Some(result),
                            error: None,
                        },
                        Err(message) => RpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: None,
                            error: Some(RpcError {
                                code: -32000,
                                message,
                            }),
                        },
                    },
                    Err(err) => RpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(RpcError {
                            code: -32602,
                            message: format!("invalid params: {err}"),
                        }),
                    },
                }
            }
            other => RpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(RpcError {
                    code: -32601,
                    message: format!("method not found: {other}"),
                }),
            },
        };
        write_json_line(&mut stdout, &resp).await?;
    }
    Ok(())
}

async fn write_json_line(stdout: &mut io::Stdout, resp: &RpcResponse) -> io::Result<()> {
    let encoded = serde_json::to_string(resp).unwrap_or_else(|_| "{}".to_string());
    stdout.write_all(encoded.as_bytes()).await?;
    stdout.write_all(b"\n").await?;
    stdout.flush().await
}
