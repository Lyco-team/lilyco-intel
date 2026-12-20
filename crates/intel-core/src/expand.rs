use alloc::string::String;
use alloc::vec::Vec;
use crate::config::SynonymConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedQuery {
    pub original: String,
    pub queries: Vec<String>,
    pub matched_concepts: Vec<String>,
}

fn push_unique(target: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }
    if !target.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
        target.push(String::from(trimmed));
    }
}

/// Expand a user query across multilingual (ZH/EN/jargon) synonym groups from `synonyms.toml`.
pub fn expand_query(query: &str, synonyms: &SynonymConfig, max_queries: usize) -> ExpandedQuery {
    let trimmed = query.trim();
    let lower = trimmed.to_lowercase();
    let mut queries = Vec::new();
    let mut matched_concepts = Vec::new();

    if trimmed.is_empty() {
        return ExpandedQuery {
            original: String::new(),
            queries,
            matched_concepts,
        };
    }

    push_unique(&mut queries, trimmed);

    for group in &synonyms.groups {
        let hit = group
            .terms
            .iter()
            .any(|term| lower.contains(&term.to_lowercase()));
        if !hit {
            continue;
        }
        push_unique(&mut matched_concepts, &group.concept);
        for term in &group.terms {
            if queries.len() >= max_queries.max(1) {
                break;
            }
            push_unique(&mut queries, term);
        }
    }

    ExpandedQuery {
        original: String::from(trimmed),
        queries,
        matched_concepts,
    }
}
