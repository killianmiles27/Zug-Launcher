//! Root search providers from extensions (EXT-04).
//!
//! Extensions stream [`ExtensionItem`]s into root search (GitHub PRs,
//! Notion pages, tickets). [`RootSearchProvider`] maps them to
//! [`zug_search::SearchItem`]s — lowercased fuzzy keywords, aliases,
//! and the item's ranking prior clamped to the `zug-search` range
//! (`-0.15..=0.10`) — and ranks them with the blended `zug-search`
//! pipeline ([`zug_search::rank`]), so extension results blend with
//! apps/commands instead of living in a silo.

use zug_search::{rank, rank_with, ItemKind, RankConfig, ScoredItem, SearchItem};

/// One result an extension streams into root search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtensionItem {
    /// Display title.
    pub title: String,
    /// Subtitle shown under the title.
    pub subtitle: String,
    /// Fuzzy match terms (lowercased on mapping).
    pub keywords: Vec<String>,
    /// Extra names the row also answers to.
    pub aliases: Vec<String>,
    /// Cold-start popularity prior (`-0.15..=0.10`).
    pub prior: f32,
}

impl ExtensionItem {
    /// Builds an item.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    /// Builder: subtitle.
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Builder: match keywords.
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = String>) -> Self {
        self.keywords.extend(keywords);
        self
    }

    /// Builder: aliases.
    pub fn aliases(mut self, aliases: impl IntoIterator<Item = String>) -> Self {
        self.aliases.extend(aliases);
        self
    }

    /// Builder: ranking prior.
    pub fn prior(mut self, prior: f32) -> Self {
        self.prior = prior;
        self
    }
}

/// A root-search provider owned by one extension.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RootSearchProvider {
    /// Provider/extension id (`gh-prs`).
    pub id: String,
    /// Provider title (`GitHub PRs`).
    pub title: String,
    /// Prior applied to items that declare none (kept for reporting;
    /// per-item `prior` wins).
    pub default_prior: f32,
    /// Streamed items, in provider order (ranking reorders them).
    pub items: Vec<ExtensionItem>,
}

impl RootSearchProvider {
    /// Streams every item (borrowing, in provider order).
    pub fn stream(&self) -> impl Iterator<Item = &ExtensionItem> {
        self.items.iter()
    }

    /// Number of streamed items.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Maps every item to a rankable [`SearchItem`]: id is
    /// `<provider>:<kebab-title>`, kind is `Command`, keywords are
    /// lowercased, and the prior is clamped with
    /// [`SearchItem::popularity_prior`] (`-0.15..=0.10`).
    pub fn to_search_items(&self) -> Vec<SearchItem> {
        self.items
            .iter()
            .map(|item| {
                SearchItem::new(
                    format!("{}:{}", self.id, slug(&item.title)),
                    item.title.clone(),
                    ItemKind::Command,
                )
                .subtitle(item.subtitle.clone())
                .keywords(
                    item.keywords
                        .iter()
                        .map(|keyword| keyword.to_ascii_lowercase()),
                )
                .aliases(item.aliases.iter().map(|alias| alias.to_ascii_lowercase()))
                .popularity_prior(item.prior)
            })
            .collect()
    }

    /// Ranks the provider's items for `query` through the default
    /// (Medium sensitivity, no learned signals) pipeline.
    pub fn search(&self, query: &str) -> Vec<ScoredItem> {
        rank(query, &self.to_search_items())
    }

    /// Ranks with an explicit [`RankConfig`] (sensitivity/store/now).
    pub fn search_with(&self, query: &str, config: RankConfig<'_>) -> Vec<ScoredItem> {
        rank_with(query, &self.to_search_items(), config)
    }
}

/// Kebab-case slug for search-item ids (`Fix HDR → fix-hdr`).
pub fn slug(title: &str) -> String {
    let mut slug = String::new();
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> RootSearchProvider {
        RootSearchProvider {
            id: "gh-prs".to_owned(),
            title: "GitHub PRs".to_owned(),
            default_prior: 0.05,
            items: vec![
                ExtensionItem::new("Fix HDR toggle")
                    .subtitle("zug/launcher#42")
                    .keywords(["hdr".to_owned(), "display".to_owned()])
                    .aliases(["fix-hdr".to_owned()])
                    .prior(0.08),
                ExtensionItem::new("Empty Recycle Bin")
                    .subtitle("zug/launcher#7")
                    .keywords(["recycle".to_owned()])
                    .prior(-0.10),
            ],
        }
    }

    #[test]
    fn items_map_to_search_items_with_clamped_priors() {
        let items = provider().to_search_items();
        assert_eq!(items.len(), 2);
        let first = &items[0];
        assert_eq!(first.id, "gh-prs:fix-hdr-toggle");
        assert_eq!(first.title, "Fix HDR toggle");
        assert_eq!(first.kind, ItemKind::Command);
        assert_eq!(first.keywords, vec!["hdr".to_owned(), "display".to_owned()]);
        assert!((first.popularity_prior - 0.08).abs() < f32::EPSILON);
        assert_eq!(items[1].popularity_prior, -0.10);
    }

    #[test]
    fn out_of_range_priors_are_clamped_to_the_search_range() {
        let mut provider = provider();
        provider.items[0].prior = 9.0;
        provider.items[1].prior = -9.0;
        let items = provider.to_search_items();
        assert!(items[0].popularity_prior <= 0.10);
        assert!(items[1].popularity_prior >= -0.15);
    }

    #[test]
    fn query_matches_a_streamed_item_by_keyword() {
        let results = provider().search("hdr");
        assert!(!results.is_empty(), "expected a match for hdr");
        assert_eq!(results[0].item.title, "Fix HDR toggle");
    }

    #[test]
    fn query_matches_a_streamed_item_by_alias() {
        let results = provider().search("fix-hdr");
        assert!(!results.is_empty());
        assert_eq!(results[0].item.title, "Fix HDR toggle");
    }

    #[test]
    fn search_is_scoped_to_the_provider_items() {
        // `Arc` exists in the launcher catalog but not in this
        // provider; it must never rank here.
        let results = provider().search("Arc");
        assert!(
            results.iter().all(|item| item.item.title != "Arc"),
            "no Arc in provider results: {results:?}"
        );
    }

    #[test]
    fn empty_query_lists_the_provider_items() {
        // The search pipeline treats an empty query as "list everything
        // by prior", so the summary view shows the streamed items.
        assert_eq!(provider().search("").len(), provider().item_count());
    }

    #[test]
    fn stream_and_count_preserve_provider_order() {
        let provider = provider();
        assert_eq!(provider.item_count(), 2);
        let titles: Vec<&str> = provider.stream().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, vec!["Fix HDR toggle", "Empty Recycle Bin"]);
    }

    #[test]
    fn slug_handles_punctuation_and_case() {
        assert_eq!(slug("Fix HDR!"), "fix-hdr");
        assert_eq!(slug("  Toggle Wi-Fi  "), "toggle-wi-fi");
        assert_eq!(slug("!!!"), "");
    }
}
