# Architecture & Design (`lilyco-intel`)

## Goal
Give AI agents a fast, offline-capable, explainable high-value intelligence engine that surfaces genuinely active, commercially clean, and rising ("Hidden Gem") projects instead of SEO noise or dead high-star repos.

## Workspace Layout (Rule of 4)
- `crates/intel-core` (`#![no_std]`-capable): canonical domain models, TOML-externalized ranking & synonym configs, polyglot query expander, 6-signal value scorer, and analytics aggregator.
- `crates/intel-index`: wraps `lilyco-search` (Tantivy CJK 1/2-gram + fast fields) with atomic JSONL persistence (`items.jsonl.tmp` -> rename) and cross-repo corroboration.
- `crates/intel-connectors`: pure-Rust `rustls-tls` harvesters for `crates.io`, `GitHub`, `npm`, and curated local Markdown tables.
- `crates/intel-cli`: `lilyco-intel` binary providing human/JSON CLI commands and a JSON-RPC 2.0 MCP stdio server (`intel_search`, `intel_harvest`, `intel_analyze`, `intel_stats`).

## 6-Signal Value Formula (`config/ranking.toml`)
`value_score = w_rel * relevance + w_fresh * freshness + w_mom * momentum + w_lic * license + w_corr * corroboration - w_noise * noise_penalty`

- **Hidden Gem bonus**: triggered when `recent_downloads >= hidden_gem_min_recent_downloads` and `stars <= hidden_gem_max_stars`, explicitly surfacing rising libraries (e.g. `waterkit`, `handy-keys`) that star-sorted searches bury.
- **Zero-trust boundaries**: all configs use `#[serde(deny_unknown_fields)]`; production code forbids `unsafe` and avoids `.unwrap()`.
