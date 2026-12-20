use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::config::CategoryConfig;
use crate::model::IntelItem;

/// Auto-classify an item into one or more category slugs defined in `config/categories.toml`.
pub fn classify_categories(item: &IntelItem, cfg: &CategoryConfig) -> Vec<String> {
    let mut haystack = String::with_capacity(item.name.len() + item.description.len() + 64);
    haystack.push_str(&item.name);
    haystack.push(' ');
    haystack.push_str(&item.description);
    for kw in &item.keywords {
        haystack.push(' ');
        haystack.push_str(kw);
    }
    let lower = haystack.to_lowercase();

    let mut matched = Vec::new();
    for rule in &cfg.categories {
        let hit = rule
            .terms
            .iter()
            .any(|term| !term.is_empty() && lower.contains(&term.to_lowercase()));
        if hit && !matched.iter().any(|s| s == &rule.slug) {
            matched.push(rule.slug.clone());
        }
    }
    if matched.is_empty() {
        vec![String::from("uncategorized")]
    } else {
        matched
    }
}
