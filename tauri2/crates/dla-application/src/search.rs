use crate::cancellation::{CancellationToken, Cancelled};
use std::sync::{Arc, Mutex};

use std::collections::HashMap;

use dla_domain::{CatalogWork, Category, NamedReference};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::catalog::{
    CatalogFacetFilters, CatalogFacetSelection, CatalogSnapshot, normalize_facet_filters,
};
use crate::identity::{ArchiveHash, CatalogIdentityReader};

mod latin;
mod suggestions;

pub use latin::{
    NameDictionary, NameKeys, kana_name_keys, name_keys, typed_keys, voice_actor_keys,
};
use suggestions::SuggestionCounter;
pub use suggestions::{
    SearchSuggestion, SearchSuggestionKind, SearchSuggestionRecord, SearchSuggestionRequest,
    SearchSuggestions,
};

const DEFAULT_LIMIT: usize = 30;
const MAXIMUM_LIMIT: usize = 120;
const INDEX_BATCH_SIZE: usize = 256;
const DEFAULT_SUGGESTION_LIMIT: usize = 8;
const MAXIMUM_SUGGESTION_LIMIT: usize = 24;
/// Fewer typed characters would suggest half the catalog's names.
const SHORTEST_SUGGESTED_TEXT: usize = 2;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchRequest {
    pub text: String,
    pub facets: CatalogFacetFilters,
    pub sort: SearchSort,
    pub drm: SearchDrm,
    pub limit: usize,
    pub offset: usize,
}

/// The search window's orders: relevance, and the catalog page's orders
/// that read only what every work has or what the package carries
/// (ADR 0025, ADR 0099).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    #[default]
    Relevance,
    ReleaseDesc,
    ReleaseAsc,
    TitleAsc,
    TitleDesc,
    Favorites,
}

/// Which works the search window's DRM switch keeps. A work whose package
/// says nothing about DRM is kept only by `Any`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchDrm {
    #[default]
    Any,
    DrmFree,
    HasDrm,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchQuery {
    /// Empty when the filters alone choose the works.
    pub text: String,
    /// The typed words as Latin keys of voice actor names ([`typed_keys`]).
    pub voice_actor_keys: Vec<String>,
    pub facets: CatalogFacetFilters,
    /// Never `Relevance` without text: filters alone list newest first.
    pub sort: SearchSort,
    pub drm: SearchDrm,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub work_code: String,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchIndexPage {
    pub matches: Vec<SearchMatch>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchQueryKind {
    Text,
    ArchiveHash,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResultItem {
    pub work: CatalogWork,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub items: Vec<SearchResultItem>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
    pub query_kind: SearchQueryKind,
}

/// Optional package fields the indexed catalog carried, which the search
/// window offers a control for only when they are there.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchCatalogFields {
    /// `work.rating.favorites`, for the most favorited order.
    pub favorites: bool,
    /// `work.drm`, for the DRM switch.
    pub drm: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchIndexState {
    Missing,
    Building,
    Ready,
    Stale,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchRebuildStage {
    Queued,
    Indexing,
    Committing,
    Cleaning,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRebuildProgress {
    pub operation_id: String,
    pub stage: SearchRebuildStage,
    pub indexed_documents: usize,
    pub total_documents: usize,
    pub detail: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCacheCleanupReport {
    pub removed_incomplete_generations: usize,
    pub removed_complete_generations: usize,
    pub reclaimed_bytes: u64,
    pub retained_complete_generations: usize,
}

pub type SearchRebuildCancellationToken = CancellationToken<SearchError>;

impl Cancelled for SearchError {
    fn cancelled() -> Self {
        Self::Cancelled
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchIndexStatus {
    pub state: SearchIndexState,
    pub schema_version: u32,
    pub catalog_snapshot_id: String,
    pub indexed_documents: usize,
    pub generation: String,
    pub index_path: String,
    pub detail: String,
    /// What the ready index's catalog carried; nothing otherwise.
    pub catalog_fields: SearchCatalogFields,
}

impl SearchIndexStatus {
    pub fn missing(index_path: impl Into<String>) -> Self {
        Self {
            state: SearchIndexState::Missing,
            schema_version: 0,
            catalog_snapshot_id: String::new(),
            indexed_documents: 0,
            generation: String::new(),
            index_path: index_path.into(),
            detail: "search index has not been built".to_owned(),
            catalog_fields: SearchCatalogFields::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogSearchDocument {
    pub work_code: String,
    pub source_code: String,
    pub title: String,
    pub title_english: String,
    pub added_date: String,
    pub release_date: String,
    pub updated_date: String,
    pub age_rating: String,
    pub circles: Vec<NamedReference>,
    pub categories: Vec<Category>,
    pub tags: Vec<NamedReference>,
    pub file_formats: Vec<Category>,
    pub supported_languages: Vec<Category>,
    pub miscellanies: Vec<Category>,
    /// The credited voice actors' names as the catalog holds them, in
    /// billing order.
    pub voice_actors: Vec<String>,
    /// Latin keys of those names, which the search service adds while it
    /// rebuilds; a catalog source leaves them empty.
    pub voice_actor_keys: Vec<String>,
    pub synthetic: bool,
    /// None when the package does not carry the work's favorites.
    pub favorites: Option<u64>,
    /// Whether the work has DRM; none when the package does not say.
    pub drm: Option<bool>,
    /// The site as the package names it; empty when it does not say.
    pub site: String,
    /// The DRM names the package lists for the work, such as `PlayDRM`.
    pub drms: Vec<String>,
}

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("search query is empty")]
    EmptyQuery,
    #[error("search index is {state:?}: {detail}")]
    Unavailable {
        state: SearchIndexState,
        detail: String,
    },
    #[error("another search index rebuild is already running")]
    AlreadyBuilding,
    #[error("search index rebuild was cancelled")]
    Cancelled,
    #[error("catalog search source failed: {0}")]
    Source(String),
    #[error("catalog search index failed: {0}")]
    Index(String),
}

impl SearchError {
    pub fn source(error: impl std::fmt::Display) -> Self {
        Self::Source(error.to_string())
    }

    pub fn index(error: impl std::fmt::Display) -> Self {
        Self::Index(error.to_string())
    }
}

pub trait CatalogIndexSource: Send + Sync {
    fn snapshot(&self) -> Result<CatalogSnapshot, SearchError>;
    fn read_search_batch(
        &self,
        after_work_code: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CatalogSearchDocument>, SearchError>;
    /// The optional fields the catalog package carried. A source that does
    /// not say carried none.
    fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
        Ok(SearchCatalogFields::default())
    }
    /// The names to suggest, counted over every batch read so far; an index
    /// asks once it has read the last one. A catalog source has none: the
    /// search service counts them while it rebuilds.
    fn suggestion_records(&self) -> Result<Vec<SearchSuggestionRecord>, SearchError> {
        Ok(Vec::new())
    }
}

pub trait SearchRebuildProgressSink: Send + Sync {
    fn publish(&self, progress: &SearchRebuildProgress) -> Result<(), SearchError>;
}

struct SilentSearchRebuildProgress;

impl SearchRebuildProgressSink for SilentSearchRebuildProgress {
    fn publish(&self, _progress: &SearchRebuildProgress) -> Result<(), SearchError> {
        Ok(())
    }
}

pub trait CatalogSearchIndex: Send + Sync {
    fn status(&self) -> SearchIndexStatus;
    fn rebuild(&self, source: &dyn CatalogIndexSource) -> Result<SearchIndexStatus, SearchError>;
    fn rebuild_with_progress(
        &self,
        source: &dyn CatalogIndexSource,
        operation_id: &str,
        cancellation: &SearchRebuildCancellationToken,
        progress: &dyn SearchRebuildProgressSink,
    ) -> Result<SearchIndexStatus, SearchError> {
        cancellation.check()?;
        let status = self.rebuild(source)?;
        progress.publish(&SearchRebuildProgress {
            operation_id: operation_id.to_owned(),
            stage: SearchRebuildStage::Completed,
            indexed_documents: status.indexed_documents,
            total_documents: status.indexed_documents,
            detail: "Search index is ready".to_owned(),
        })?;
        Ok(status)
    }
    fn cleanup(&self) -> Result<SearchCacheCleanupReport, SearchError> {
        Ok(SearchCacheCleanupReport::default())
    }
    fn search(&self, query: &SearchQuery) -> Result<SearchIndexPage, SearchError>;
    /// The names the active index suggests.
    fn suggestions(&self) -> Result<Arc<SearchSuggestions>, SearchError> {
        Ok(Arc::default())
    }
}

pub struct CatalogSearchService {
    source: Arc<dyn CatalogIndexSource>,
    identity: Arc<dyn CatalogIdentityReader>,
    index: Arc<dyn CatalogSearchIndex>,
    names: Option<Arc<dyn NameDictionary>>,
}

impl CatalogSearchService {
    pub fn new(
        source: Arc<dyn CatalogIndexSource>,
        identity: Arc<dyn CatalogIdentityReader>,
        index: Arc<dyn CatalogSearchIndex>,
    ) -> Self {
        Self {
            source,
            identity,
            index,
            names: None,
        }
    }

    /// Reads voice actor names written with kanji for their Latin keys.
    /// Without it, only names in kana or Latin letters get keys.
    pub fn with_name_dictionary(mut self, names: Arc<dyn NameDictionary>) -> Self {
        self.names = Some(names);
        self
    }

    fn rebuild_source(&self) -> RebuildSource<'_> {
        RebuildSource {
            inner: self.source.as_ref(),
            names: self.names.as_deref(),
            read: Mutex::new(RebuildReading::default()),
        }
    }

    pub fn status(&self) -> SearchIndexStatus {
        let mut status = self.index.status();
        if status.state != SearchIndexState::Ready {
            return status;
        }
        match self.source.snapshot() {
            Ok(snapshot) if snapshot.id != status.catalog_snapshot_id => {
                status.state = SearchIndexState::Stale;
                status.detail = format!(
                    "index snapshot {} does not match catalog snapshot {}",
                    status.catalog_snapshot_id, snapshot.id
                );
            }
            Ok(_) => {}
            Err(error) => {
                status.state = SearchIndexState::Failed;
                status.detail = error.to_string();
            }
        }
        status
    }

    pub fn rebuild(&self) -> Result<SearchIndexStatus, SearchError> {
        self.index.rebuild_with_progress(
            &self.rebuild_source(),
            "synchronous",
            &SearchRebuildCancellationToken::default(),
            &SilentSearchRebuildProgress,
        )
    }

    pub fn rebuild_with_progress(
        &self,
        operation_id: &str,
        cancellation: &SearchRebuildCancellationToken,
        progress: &dyn SearchRebuildProgressSink,
    ) -> Result<SearchIndexStatus, SearchError> {
        self.index.rebuild_with_progress(
            &self.rebuild_source(),
            operation_id,
            cancellation,
            progress,
        )
    }

    fn require_ready_index(&self) -> Result<(), SearchError> {
        let status = self.status();
        if status.state == SearchIndexState::Ready {
            Ok(())
        } else {
            Err(SearchError::Unavailable {
                state: status.state,
                detail: status.detail,
            })
        }
    }

    pub fn cleanup(&self) -> Result<SearchCacheCleanupReport, SearchError> {
        self.index.cleanup()
    }

    pub fn search(&self, request: SearchRequest) -> Result<SearchResponse, SearchError> {
        let query = normalize(request)?;
        if let Some(hash) = ArchiveHash::parse(&query.text) {
            let works = self
                .identity
                .resolve_archive_hash(&hash)
                .map_err(SearchError::source)?;
            let total = works.len();
            let items = works
                .into_iter()
                .skip(query.offset)
                .take(query.limit)
                .map(|work| SearchResultItem { work, score: 1.0 })
                .collect();
            return Ok(SearchResponse {
                items,
                total,
                limit: query.limit,
                offset: query.offset,
                query_kind: SearchQueryKind::ArchiveHash,
            });
        }
        self.require_ready_index()?;
        let ranked = self.index.search(&query)?;
        let work_codes = ranked
            .matches
            .iter()
            .map(|result| result.work_code.clone())
            .collect::<Vec<_>>();
        let works = self
            .identity
            .read_works_by_codes(&work_codes)
            .map_err(SearchError::source)?;
        let mut works_by_code = works
            .into_iter()
            .map(|work| (work.code.to_ascii_lowercase(), work))
            .collect::<HashMap<_, _>>();
        let items = ranked
            .matches
            .into_iter()
            .filter_map(|result| {
                works_by_code
                    .remove(&result.work_code.to_ascii_lowercase())
                    .map(|work| SearchResultItem {
                        work,
                        score: result.score,
                    })
            })
            .collect();
        Ok(SearchResponse {
            items,
            total: ranked.total,
            limit: ranked.limit,
            offset: ranked.offset,
            query_kind: SearchQueryKind::Text,
        })
    }

    /// Voice actors, tags and circles whose names meet the typed text, at
    /// most `limit` of each kind; none for fewer than two characters.
    pub fn suggestions(
        &self,
        request: SearchSuggestionRequest,
    ) -> Result<Vec<SearchSuggestion>, SearchError> {
        let text = request.text.trim();
        if text.chars().count() < SHORTEST_SUGGESTED_TEXT {
            return Ok(Vec::new());
        }
        let limit = match request.limit {
            0 => DEFAULT_SUGGESTION_LIMIT,
            value => value.min(MAXIMUM_SUGGESTION_LIMIT),
        };
        self.require_ready_index()?;
        Ok(self.index.suggestions()?.find(text, limit))
    }
}

pub fn index_batch_size() -> usize {
    INDEX_BATCH_SIZE
}

/// The catalog's search documents as a rebuild reads them: with the Latin
/// keys of their voice actor names, each name read once, and the names they
/// count toward suggestions.
struct RebuildSource<'a> {
    inner: &'a dyn CatalogIndexSource,
    names: Option<&'a dyn NameDictionary>,
    read: Mutex<RebuildReading>,
}

#[derive(Default)]
struct RebuildReading {
    voice_actor_keys: HashMap<String, NameKeys>,
    suggestions: SuggestionCounter,
}

impl CatalogIndexSource for RebuildSource<'_> {
    fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
        self.inner.snapshot()
    }

    fn read_search_batch(
        &self,
        after_work_code: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
        let mut documents = self.inner.read_search_batch(after_work_code, limit)?;
        let mut read = self
            .read
            .lock()
            .map_err(|error| SearchError::source(error.to_string()))?;
        let read = &mut *read;
        for document in &mut documents {
            let mut keys = Vec::new();
            for name in &document.voice_actors {
                let credit = read
                    .voice_actor_keys
                    .entry(name.clone())
                    .or_insert_with(|| name_keys(name, self.names));
                for key in credit.all() {
                    if !keys.contains(key) {
                        keys.push(key.clone());
                    }
                }
            }
            document.voice_actor_keys = keys;
            read.suggestions.add(document);
        }
        Ok(documents)
    }

    fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
        self.inner.catalog_fields()
    }

    fn suggestion_records(&self) -> Result<Vec<SearchSuggestionRecord>, SearchError> {
        let read = self
            .read
            .lock()
            .map_err(|error| SearchError::source(error.to_string()))?;
        Ok(read.suggestions.records(|kind, name| match kind {
            SearchSuggestionKind::VoiceActor => read
                .voice_actor_keys
                .get(name)
                .cloned()
                .unwrap_or_else(|| name_keys(name, self.names)),
            SearchSuggestionKind::Circle => kana_name_keys(name),
            SearchSuggestionKind::Site | SearchSuggestionKind::Tag => NameKeys::default(),
        }))
    }
}

fn normalize(request: SearchRequest) -> Result<SearchQuery, SearchError> {
    let text = request.text.trim().to_owned();
    let facets = normalize_facet_filters(request.facets);
    if text.is_empty() && !selects_anything(&facets) {
        return Err(SearchError::EmptyQuery);
    }
    let sort = match request.sort {
        SearchSort::Relevance if text.is_empty() => SearchSort::ReleaseDesc,
        sort => sort,
    };
    Ok(SearchQuery {
        voice_actor_keys: typed_keys(&text),
        text,
        facets,
        sort,
        drm: request.drm,
        limit: match request.limit {
            0 => DEFAULT_LIMIT,
            value => value.min(MAXIMUM_LIMIT),
        },
        offset: request.offset,
    })
}

fn selects_anything(facets: &CatalogFacetFilters) -> bool {
    [
        &facets.ages,
        &facets.languages,
        &facets.categories,
        &facets.sites,
        &facets.genres,
        &facets.file_types,
        &facets.miscellanies,
        &facets.drms,
        &facets.circles,
        &facets.voice_actors,
    ]
    .into_iter()
    .any(|selection: &CatalogFacetSelection| {
        !selection.include.is_empty() || !selection.exclude.is_empty()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Source {
        snapshot: Mutex<CatalogSnapshot>,
    }

    impl CatalogIndexSource for Source {
        fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
            Ok(self.snapshot.lock().expect("snapshot lock").clone())
        }

        fn read_search_batch(
            &self,
            _after_work_code: Option<&str>,
            _limit: usize,
        ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
            Ok(Vec::new())
        }
    }

    struct Index {
        status: SearchIndexStatus,
    }

    struct Identity;

    impl CatalogIdentityReader for Identity {
        fn read_works_by_codes(
            &self,
            _work_codes: &[String],
        ) -> Result<Vec<CatalogWork>, crate::identity::CatalogIdentityError> {
            Ok(Vec::new())
        }

        fn resolve_archive_hash(
            &self,
            _hash: &ArchiveHash,
        ) -> Result<Vec<CatalogWork>, crate::identity::CatalogIdentityError> {
            Ok(Vec::new())
        }

        fn find_archive_candidates_by_size(
            &self,
            _size: &str,
            _limit: usize,
        ) -> Result<
            Vec<crate::identity::CatalogArchiveIdentity>,
            crate::identity::CatalogIdentityError,
        > {
            Ok(Vec::new())
        }
    }

    impl CatalogSearchIndex for Index {
        fn status(&self) -> SearchIndexStatus {
            self.status.clone()
        }

        fn rebuild(
            &self,
            _source: &dyn CatalogIndexSource,
        ) -> Result<SearchIndexStatus, SearchError> {
            Ok(self.status.clone())
        }

        fn search(&self, query: &SearchQuery) -> Result<SearchIndexPage, SearchError> {
            Ok(SearchIndexPage {
                matches: Vec::new(),
                total: 0,
                limit: query.limit,
                offset: query.offset,
            })
        }
    }

    #[test]
    fn reports_a_ready_index_as_stale_when_the_catalog_changes() {
        let source = Arc::new(Source {
            snapshot: Mutex::new(CatalogSnapshot {
                id: "catalog-v2".to_owned(),
                real_works: 1,
                synthetic_works: 0,
            }),
        });
        let index = Arc::new(Index {
            status: SearchIndexStatus {
                state: SearchIndexState::Ready,
                schema_version: 1,
                catalog_snapshot_id: "catalog-v1".to_owned(),
                indexed_documents: 1,
                generation: "one".to_owned(),
                index_path: "/index".to_owned(),
                detail: "ready".to_owned(),
                catalog_fields: SearchCatalogFields::default(),
            },
        });
        let service = CatalogSearchService::new(source, Arc::new(Identity), index);

        let status = service.status();

        assert_eq!(status.state, SearchIndexState::Stale);
        assert!(status.detail.contains("catalog-v2"));
    }

    #[test]
    fn refuses_to_search_when_the_index_is_missing() {
        let source = Arc::new(Source {
            snapshot: Mutex::new(CatalogSnapshot {
                id: "catalog-v1".to_owned(),
                real_works: 1,
                synthetic_works: 0,
            }),
        });
        let index = Arc::new(Index {
            status: SearchIndexStatus::missing("/index"),
        });
        let service = CatalogSearchService::new(source, Arc::new(Identity), index);

        let error = service
            .search(SearchRequest {
                text: "図書館".to_owned(),
                ..SearchRequest::default()
            })
            .expect_err("missing index must fail");

        assert!(matches!(
            error,
            SearchError::Unavailable {
                state: SearchIndexState::Missing,
                ..
            }
        ));
    }

    #[test]
    fn resolves_an_exact_archive_hash_without_a_text_index() {
        let source = Arc::new(Source {
            snapshot: Mutex::new(CatalogSnapshot {
                id: "catalog-v1".to_owned(),
                real_works: 1,
                synthetic_works: 0,
            }),
        });
        let index = Arc::new(Index {
            status: SearchIndexStatus::missing("/index"),
        });
        let service = CatalogSearchService::new(source, Arc::new(Identity), index);

        let response = service
            .search(SearchRequest {
                text: "0123456789abcdef0123456789abcdef".to_owned(),
                ..SearchRequest::default()
            })
            .expect("hash resolution");

        assert_eq!(response.query_kind, SearchQueryKind::ArchiveHash);
    }

    struct CreditedSource;

    impl CatalogIndexSource for CreditedSource {
        fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
            Ok(CatalogSnapshot {
                id: "catalog-v1".to_owned(),
                real_works: 2,
                synthetic_works: 0,
            })
        }

        fn read_search_batch(
            &self,
            after_work_code: Option<&str>,
            _limit: usize,
        ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
            if after_work_code.is_some() {
                return Ok(Vec::new());
            }
            let mut credited = document("VJ90000001", &["モモ", "智代", "モモ"]);
            credited.circles = vec![NamedReference {
                name: "ほしのや".to_owned(),
                name_english: String::new(),
            }];
            credited.tags = vec![NamedReference {
                name: "ファンタジー".to_owned(),
                name_english: "Fantasy".to_owned(),
            }];
            credited.site = "AIx".to_owned();
            Ok(vec![credited, document("VJ90000002", &[])])
        }

        fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
            Ok(SearchCatalogFields {
                favorites: true,
                drm: true,
            })
        }
    }

    fn document(code: &str, voice_actors: &[&str]) -> CatalogSearchDocument {
        CatalogSearchDocument {
            work_code: code.to_owned(),
            source_code: String::new(),
            title: String::new(),
            title_english: String::new(),
            added_date: String::new(),
            release_date: String::new(),
            updated_date: String::new(),
            age_rating: String::new(),
            circles: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: voice_actors.iter().map(|&name| name.to_owned()).collect(),
            voice_actor_keys: Vec::new(),
            synthetic: false,
            favorites: None,
            drm: None,
            site: String::new(),
            drms: Vec::new(),
        }
    }

    #[derive(Default)]
    struct RecordingIndex {
        documents: Mutex<Vec<CatalogSearchDocument>>,
        queries: Mutex<Vec<SearchQuery>>,
        suggestions: Mutex<Vec<SearchSuggestionRecord>>,
        catalog_fields: Mutex<SearchCatalogFields>,
    }

    impl CatalogSearchIndex for RecordingIndex {
        fn status(&self) -> SearchIndexStatus {
            SearchIndexStatus {
                state: SearchIndexState::Ready,
                schema_version: 2,
                catalog_snapshot_id: "catalog-v1".to_owned(),
                indexed_documents: 2,
                generation: "one".to_owned(),
                index_path: "/index".to_owned(),
                detail: "ready".to_owned(),
                catalog_fields: *self.catalog_fields.lock().expect("catalog fields"),
            }
        }

        fn rebuild(
            &self,
            source: &dyn CatalogIndexSource,
        ) -> Result<SearchIndexStatus, SearchError> {
            let documents = source.read_search_batch(None, index_batch_size())?;
            *self.documents.lock().expect("documents") = documents;
            *self.suggestions.lock().expect("suggestions") = source.suggestion_records()?;
            *self.catalog_fields.lock().expect("catalog fields") = source.catalog_fields()?;
            Ok(self.status())
        }

        fn suggestions(&self) -> Result<Arc<SearchSuggestions>, SearchError> {
            Ok(Arc::new(SearchSuggestions::new(
                self.suggestions.lock().expect("suggestions").clone(),
            )))
        }

        fn search(&self, query: &SearchQuery) -> Result<SearchIndexPage, SearchError> {
            self.queries.lock().expect("queries").push(query.clone());
            Ok(SearchIndexPage {
                matches: Vec::new(),
                total: 0,
                limit: query.limit,
                offset: query.offset,
            })
        }
    }

    struct Names;

    impl NameDictionary for Names {
        fn spellings(&self, name: &str) -> Vec<String> {
            match name {
                "智代" => vec!["Tomoyo".to_owned(), "Chiyo".to_owned()],
                _ => Vec::new(),
            }
        }

        fn reading(&self, _text: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_rebuild_adds_the_latin_keys_of_each_credit_once() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone())
                .with_name_dictionary(Arc::new(Names));

        service.rebuild().expect("rebuild");

        let documents = index.documents.lock().expect("documents");
        assert_eq!(documents[0].voice_actor_keys, ["momo", "tomoyo", "tiyo"]);
        assert_eq!(documents[0].voice_actors, ["モモ", "智代", "モモ"]);
        assert!(documents[1].voice_actor_keys.is_empty());
    }

    #[test]
    fn without_a_dictionary_only_kana_and_latin_names_get_keys() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone());

        service.rebuild().expect("rebuild");

        assert_eq!(
            index.documents.lock().expect("documents")[0].voice_actor_keys,
            ["momo"]
        );
    }

    #[test]
    fn a_query_carries_the_typed_words_as_latin_keys() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone());

        for text in ["もも", "Takahashi Hinata", "智代"] {
            service
                .search(SearchRequest {
                    text: text.to_owned(),
                    ..SearchRequest::default()
                })
                .expect("search");
        }

        let queries = index.queries.lock().expect("queries");
        assert_eq!(queries[0].voice_actor_keys, ["momo"]);
        assert_eq!(
            queries[1].voice_actor_keys,
            ["takahasi", "hinata", "takahasihinata"]
        );
        assert!(queries[2].voice_actor_keys.is_empty());
    }
    #[test]
    fn a_rebuild_counts_the_names_to_suggest_with_their_latin_keys() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone())
                .with_name_dictionary(Arc::new(Names));

        let status = service.rebuild().expect("rebuild");

        assert_eq!(
            status.catalog_fields,
            SearchCatalogFields {
                favorites: true,
                drm: true
            }
        );
        let records = index.suggestions.lock().expect("suggestions").clone();
        let summary = records
            .iter()
            .map(|record| {
                (
                    record.kind,
                    record.key.as_str(),
                    record.count,
                    record.whole_keys.clone(),
                    record.part_keys.clone(),
                )
            })
            .collect::<Vec<_>>();
        let keys = |keys: &[&str]| keys.iter().map(|&key| key.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                (
                    SearchSuggestionKind::VoiceActor,
                    "モモ",
                    1,
                    keys(&["momo"]),
                    Vec::new()
                ),
                (
                    SearchSuggestionKind::VoiceActor,
                    "智代",
                    1,
                    keys(&["tomoyo", "tiyo"]),
                    Vec::new()
                ),
                (SearchSuggestionKind::Site, "AIx", 1, Vec::new(), Vec::new()),
                (
                    SearchSuggestionKind::Tag,
                    "ファンタジー",
                    1,
                    Vec::new(),
                    Vec::new()
                ),
                (
                    SearchSuggestionKind::Circle,
                    "ほしのや",
                    1,
                    keys(&["hosinoya"]),
                    Vec::new()
                ),
            ]
        );
        assert_eq!(records[3].label_english, "Fantasy");
        assert_eq!(records[2].label_english, "");
    }

    #[test]
    fn suggestions_need_two_characters_and_a_ready_index() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone())
                .with_name_dictionary(Arc::new(Names));
        service.rebuild().expect("rebuild");
        let suggest = |text: &str| {
            service
                .suggestions(SearchSuggestionRequest {
                    text: text.to_owned(),
                    limit: 0,
                })
                .expect("suggestions")
        };

        assert!(suggest(" も ").is_empty());
        let found = suggest("chiyo");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, SearchSuggestionKind::VoiceActor);
        assert_eq!(found[0].key, "智代");
        assert_eq!(found[0].count, 1);
        assert_eq!(
            suggest("hoshino")
                .iter()
                .map(|suggestion| suggestion.kind)
                .collect::<Vec<_>>(),
            [SearchSuggestionKind::Circle]
        );

        let missing = CatalogSearchService::new(
            Arc::new(CreditedSource),
            Arc::new(Identity),
            Arc::new(Index {
                status: SearchIndexStatus::missing("/index"),
            }),
        );
        assert!(matches!(
            missing.suggestions(SearchSuggestionRequest {
                text: "momo".to_owned(),
                limit: 8,
            }),
            Err(SearchError::Unavailable {
                state: SearchIndexState::Missing,
                ..
            })
        ));
    }

    #[test]
    fn filters_alone_list_works_newest_first_unless_another_order_is_chosen() {
        let index = Arc::new(RecordingIndex::default());
        let service =
            CatalogSearchService::new(Arc::new(CreditedSource), Arc::new(Identity), index.clone());
        let circle = CatalogFacetFilters {
            circles: CatalogFacetSelection {
                include: vec![" ほしのや ".to_owned()],
                exclude: Vec::new(),
            },
            ..CatalogFacetFilters::default()
        };
        let excluded = CatalogFacetFilters {
            genres: CatalogFacetSelection {
                include: Vec::new(),
                exclude: vec!["ファンタジー".to_owned()],
            },
            ..CatalogFacetFilters::default()
        };

        for (text, facets, sort, drm) in [
            ("  ", circle.clone(), SearchSort::Relevance, SearchDrm::Any),
            ("", excluded, SearchSort::TitleAsc, SearchDrm::DrmFree),
            ("momo", circle, SearchSort::Relevance, SearchDrm::HasDrm),
        ] {
            service
                .search(SearchRequest {
                    text: text.to_owned(),
                    facets,
                    sort,
                    drm,
                    ..SearchRequest::default()
                })
                .expect("search");
        }
        for drm in [SearchDrm::Any, SearchDrm::DrmFree] {
            assert!(matches!(
                service.search(SearchRequest {
                    text: " ".to_owned(),
                    drm,
                    ..SearchRequest::default()
                }),
                Err(SearchError::EmptyQuery)
            ));
        }

        let queries = index.queries.lock().expect("queries");
        let summary = queries
            .iter()
            .map(|query| (query.text.as_str(), query.sort, query.drm))
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("", SearchSort::ReleaseDesc, SearchDrm::Any),
                ("", SearchSort::TitleAsc, SearchDrm::DrmFree),
                ("momo", SearchSort::Relevance, SearchDrm::HasDrm),
            ]
        );
        assert_eq!(queries[0].facets.circles.include, ["ほしのや"]);
        assert!(queries[0].voice_actor_keys.is_empty());
    }

    #[test]
    fn a_request_reads_its_order_and_drm_choice_in_snake_case() {
        let request = serde_json::from_str::<SearchRequest>(
            r#"{"text":"","sort":"release_asc","drm":"drm_free","limit":24}"#,
        )
        .expect("request");
        assert_eq!(request.sort, SearchSort::ReleaseAsc);
        assert_eq!(request.drm, SearchDrm::DrmFree);
        let defaults = serde_json::from_str::<SearchRequest>(r#"{"text":"x"}"#).expect("request");
        assert_eq!(defaults.sort, SearchSort::Relevance);
        assert_eq!(defaults.drm, SearchDrm::Any);
        assert_eq!(
            serde_json::to_value(SearchCatalogFields {
                favorites: true,
                drm: false
            })
            .expect("fields"),
            serde_json::json!({ "favorites": true, "drm": false })
        );
    }
}
