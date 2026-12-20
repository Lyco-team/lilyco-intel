# lilyco-intel

**AI-native high-value intelligence & multi-source search engine** built on [`lilyco-search`](https://github.com/Lyco-team/lilyco/tree/main/crates/lilyco-search).

Designed to solve the "AI agents only skim surface-level web/GitHub hits" problem by combining:
1. **Multi-source structured harvesting** (`crates.io`, `GitHub`, `npm`, and curated local Markdown like `awesome-rust`) with graceful per-source fallback;
2. **Polyglot & jargon query expansion** (`config/synonyms.toml`, ZH ↔ EN ↔ domain terms);
3. **Explainable 6-signal value ranking & analytics** (`config/ranking.toml`): relevance (`lilyco-search` 1/2-gram + BM25), freshness, momentum / **Hidden Gem** detection (low stars + high 90-day downloads), commercial license safety, cross-source corroboration, and noise penalty;
4. **AI-native MCP stdio server & JSON CLI** (`lilyco-intel mcp` / `lilyco-intel search --json`).

## Quick Start

```bash
# Harvest from crates.io + curated local awesome-rust
cargo run -- harvest --query "系统托盘" --sources crates,local --local-md ../awesome-rust/README.md

# Bilingual high-value search with analytics
cargo run -- search "桌面歌词 悬浮窗"

# Machine-readable JSON for scripts/agents
cargo run -- search "全局快捷键" --json

# Stream-import official crates.io db-dump.tar.gz for full offline search (top 20,000 crates, or --limit 0 for all)
cargo run -- import-crates-dump --limit 20000

# Run as MCP stdio server for AI coding agents
cargo run -- mcp
```

See [docs/architecture.md](docs/architecture.md) for the 6-signal scoring formula, TOML schemas, and MCP tool contract.
