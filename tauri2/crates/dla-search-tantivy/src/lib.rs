use std::{
    fmt::Debug,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock, TryLockError},
    time::{SystemTime, UNIX_EPOCH},
};

use dla_application::{
    catalog::{CatalogFacetFilters, CatalogFacetSelection, CatalogSnapshot},
    search::{
        CatalogIndexSource, CatalogSearchDocument, CatalogSearchIndex, SearchCacheCleanupReport,
        SearchCatalogFields, SearchDrm, SearchError, SearchIndexPage, SearchIndexState,
        SearchIndexStatus, SearchMatch, SearchQuery, SearchRebuildCancellationToken,
        SearchRebuildProgress, SearchRebuildProgressSink, SearchRebuildStage, SearchSort,
        SearchSuggestionRecord, SearchSuggestions, index_batch_size,
    },
};
use lindera::dictionary::{DictionaryKind, load_embedded_dictionary};
use lindera::{mode::Mode, segmenter::Segmenter};
use lindera_tantivy::tokenizer::LinderaTokenizer;
use serde::{Deserialize, Serialize};
use tantivy::{
    DocAddress, Index, IndexReader, IndexWriter, Order, ReloadPolicy, Searcher, TantivyDocument,
    Term,
    collector::{
        Count, SortKeyComputer, TopDocs,
        sort_key::{SortByStaticFastValue, SortByString},
    },
    query::{
        AllQuery, BooleanQuery, BoostQuery, ConstScoreQuery, DisjunctionMaxQuery, Occur, Query,
        QueryParser, RegexQuery, TermQuery,
    },
    schema::{
        FAST, Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions,
        Value,
    },
    tokenizer::{LowerCaser, TextAnalyzer},
};

/// Version 3 adds the suggested names, the fast fields the search window's
/// orders read and the DRM field (ADR 0099); version 4 the site field and
/// the sites to suggest (ADR 0103); version 5 the DRM names (ADR 0104).
const SEARCH_SCHEMA_VERSION: u32 = 5;
const SUGGESTIONS_FILE: &str = "suggestions.json";
const DRM_FREE: &str = "free";
const DRM_PRESENT: &str = "present";
const JAPANESE_TOKENIZER: &str = "dla_ja_ipadic";
/// What a work's voice actor match scores: more than a fuzzy near-miss in
/// both title fields (5 + 5), less than an exact title word (3 × 5 × its
/// BM25 weight, plus its own fuzzy 5) for a word in fewer than about half of
/// the titles, in a title of average length. Constant, because the Latin keys
/// are guesses whose number differs by name and whose rarity says nothing
/// about the match (ADR 0098).
const VOICE_ACTOR_MATCH_SCORE: f32 = 12.0;
/// Each further key the typed words meet adds a tenth of a match, so a whole
/// name typed lifts that voice actor above one who shares a part of it.
const VOICE_ACTOR_FURTHER_KEY: f32 = 0.1;
const INDEX_WRITER_MEMORY_BUDGET: usize = 20_000_000;
const RETAIN_COMPLETE_GENERATIONS: usize = 2;

pub struct TantivyCatalogSearch {
    root: PathBuf,
    active: RwLock<Option<ActiveIndex>>,
    status: Mutex<SearchIndexStatus>,
    rebuild_lock: Mutex<()>,
}

impl TantivyCatalogSearch {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, SearchError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(SearchError::index)?;
        let _ = cleanup_managed_generations(&root, None, false);
        let mut load_errors = Vec::new();
        let mut outdated = None;
        let active = load_latest_generation(&root, &mut load_errors, &mut outdated);
        let active_path = active.as_ref().map(|active| active.path.as_path());
        let _ = cleanup_managed_generations(&root, active_path, true);
        let status = match (&active, outdated) {
            (Some(active), _) => active.status(),
            (None, Some(outdated)) if load_errors.is_empty() => SearchIndexStatus {
                state: SearchIndexState::Stale,
                schema_version: outdated.schema_version,
                catalog_snapshot_id: outdated.catalog_snapshot_id,
                indexed_documents: 0,
                generation: outdated.generation,
                index_path: root.display().to_string(),
                detail: format!(
                    "search index was built for search schema version {}, not {SEARCH_SCHEMA_VERSION}",
                    outdated.schema_version
                ),
                catalog_fields: SearchCatalogFields::default(),
            },
            (None, None) if load_errors.is_empty() => {
                SearchIndexStatus::missing(root.display().to_string())
            }
            (None, _) => SearchIndexStatus {
                state: SearchIndexState::Failed,
                schema_version: SEARCH_SCHEMA_VERSION,
                catalog_snapshot_id: String::new(),
                indexed_documents: 0,
                generation: String::new(),
                index_path: root.display().to_string(),
                detail: load_errors.join("; "),
                catalog_fields: SearchCatalogFields::default(),
            },
        };
        Ok(Self {
            root,
            active: RwLock::new(active),
            status: Mutex::new(status),
            rebuild_lock: Mutex::new(()),
        })
    }

    /// Whether the newest index on disk was built for another search schema.
    /// Nothing can be searched until it is rebuilt, so the launcher rebuilds
    /// it at start (ADR 0098).
    pub fn built_for_another_schema(&self) -> bool {
        let status = self.status.lock().expect("search status lock");
        status.state == SearchIndexState::Stale && status.schema_version != SEARCH_SCHEMA_VERSION
    }

    fn build_generation(
        &self,
        source: &dyn CatalogIndexSource,
        snapshot: &CatalogSnapshot,
        generation: &str,
        operation_id: &str,
        cancellation: &SearchRebuildCancellationToken,
        progress: &dyn SearchRebuildProgressSink,
    ) -> Result<ActiveIndex, SearchError> {
        let building_path = self.root.join(format!(".building-{generation}"));
        let generation_path = self.root.join(generation);
        fs::create_dir(&building_path).map_err(SearchError::index)?;
        let expected_documents = snapshot.real_works + snapshot.synthetic_works;
        let result = (|| {
            let catalog_fields = source.catalog_fields()?;
            let (schema, fields) = build_schema();
            let index = Index::create_in_dir(&building_path, schema).map_err(SearchError::index)?;
            register_japanese_tokenizer(&index)?;
            let mut writer = index
                .writer(INDEX_WRITER_MEMORY_BUDGET)
                .map_err(SearchError::index)?;
            let indexed_documents = index_documents(
                source,
                &mut writer,
                fields,
                operation_id,
                expected_documents,
                cancellation,
                progress,
            )?;
            if indexed_documents != expected_documents {
                return Err(SearchError::index(format!(
                    "catalog contains {expected_documents} works but {indexed_documents} were indexed"
                )));
            }
            cancellation.check()?;
            progress.publish(&SearchRebuildProgress {
                operation_id: operation_id.to_owned(),
                stage: SearchRebuildStage::Committing,
                indexed_documents,
                total_documents: expected_documents,
                detail: "Saving the new search index".to_owned(),
            })?;
            writer.commit().map_err(SearchError::index)?;
            writer.wait_merging_threads().map_err(SearchError::index)?;
            cancellation.check()?;

            let suggestions =
                serde_json::to_vec(&source.suggestion_records()?).map_err(SearchError::index)?;
            fs::write(building_path.join(SUGGESTIONS_FILE), suggestions)
                .map_err(SearchError::index)?;
            let metadata = GenerationMetadata {
                schema_version: SEARCH_SCHEMA_VERSION,
                catalog_snapshot_id: snapshot.id.clone(),
                indexed_documents,
                generation: generation.to_owned(),
                catalog_fields,
            };
            let metadata_json = serde_json::to_vec_pretty(&metadata).map_err(SearchError::index)?;
            fs::write(building_path.join("metadata.json"), metadata_json)
                .map_err(SearchError::index)?;
            fs::rename(&building_path, &generation_path).map_err(SearchError::index)?;
            load_generation(&generation_path).map_err(|failure| match failure {
                LoadFailure::OtherSchema(metadata) => SearchError::index(format!(
                    "new generation has search schema version {}",
                    metadata.schema_version
                )),
                LoadFailure::Broken(error) => error,
            })
        })();
        if result.is_err() && building_path.exists() {
            let _ = fs::remove_dir_all(&building_path);
        }
        result
    }

    fn set_status(&self, status: SearchIndexStatus) {
        *self.status.lock().expect("search status lock") = status;
    }

    fn run_rebuild(
        &self,
        source: &dyn CatalogIndexSource,
        operation_id: &str,
        cancellation: &SearchRebuildCancellationToken,
        progress: &dyn SearchRebuildProgressSink,
    ) -> Result<SearchIndexStatus, SearchError> {
        let _rebuild = match self.rebuild_lock.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return Err(SearchError::AlreadyBuilding),
            Err(TryLockError::Poisoned(error)) => {
                return Err(SearchError::index(error.to_string()));
            }
        };
        cancellation.check()?;
        let snapshot = source.snapshot()?;
        let generation = generation_name(&snapshot.id);
        let previous_status = self.status();
        let expected_documents = snapshot.real_works + snapshot.synthetic_works;
        self.set_status(SearchIndexStatus {
            state: SearchIndexState::Building,
            schema_version: SEARCH_SCHEMA_VERSION,
            catalog_snapshot_id: snapshot.id.clone(),
            indexed_documents: 0,
            generation: generation.clone(),
            index_path: self.root.display().to_string(),
            detail: "building search index".to_owned(),
            catalog_fields: SearchCatalogFields::default(),
        });
        progress.publish(&SearchRebuildProgress {
            operation_id: operation_id.to_owned(),
            stage: SearchRebuildStage::Indexing,
            indexed_documents: 0,
            total_documents: expected_documents,
            detail: "Indexing catalog works".to_owned(),
        })?;

        match self.build_generation(
            source,
            &snapshot,
            &generation,
            operation_id,
            cancellation,
            progress,
        ) {
            Ok(active) => {
                let status = active.status();
                *self.active.write().expect("active search index lock") = Some(active);
                self.set_status(status.clone());
                progress.publish(&SearchRebuildProgress {
                    operation_id: operation_id.to_owned(),
                    stage: SearchRebuildStage::Cleaning,
                    indexed_documents: status.indexed_documents,
                    total_documents: expected_documents,
                    detail: "Removing old search cache generations".to_owned(),
                })?;
                let active_path = Path::new(&status.index_path);
                let _ = cleanup_managed_generations(&self.root, Some(active_path), true);
                progress.publish(&SearchRebuildProgress {
                    operation_id: operation_id.to_owned(),
                    stage: SearchRebuildStage::Completed,
                    indexed_documents: status.indexed_documents,
                    total_documents: expected_documents,
                    detail: "Search index is ready".to_owned(),
                })?;
                Ok(status)
            }
            Err(error) => {
                if matches!(error, SearchError::Cancelled) {
                    self.set_status(previous_status);
                } else {
                    self.set_status(SearchIndexStatus {
                        state: SearchIndexState::Failed,
                        schema_version: SEARCH_SCHEMA_VERSION,
                        catalog_snapshot_id: snapshot.id,
                        indexed_documents: 0,
                        generation,
                        index_path: self.root.display().to_string(),
                        detail: error.to_string(),
                        catalog_fields: SearchCatalogFields::default(),
                    });
                }
                Err(error)
            }
        }
    }
}

struct SilentProgress;

impl SearchRebuildProgressSink for SilentProgress {
    fn publish(&self, _progress: &SearchRebuildProgress) -> Result<(), SearchError> {
        Ok(())
    }
}

impl CatalogSearchIndex for TantivyCatalogSearch {
    fn status(&self) -> SearchIndexStatus {
        self.status.lock().expect("search status lock").clone()
    }

    fn rebuild(&self, source: &dyn CatalogIndexSource) -> Result<SearchIndexStatus, SearchError> {
        self.run_rebuild(
            source,
            "synchronous",
            &SearchRebuildCancellationToken::default(),
            &SilentProgress,
        )
    }

    fn rebuild_with_progress(
        &self,
        source: &dyn CatalogIndexSource,
        operation_id: &str,
        cancellation: &SearchRebuildCancellationToken,
        progress: &dyn SearchRebuildProgressSink,
    ) -> Result<SearchIndexStatus, SearchError> {
        self.run_rebuild(source, operation_id, cancellation, progress)
    }

    fn cleanup(&self) -> Result<SearchCacheCleanupReport, SearchError> {
        let _rebuild = match self.rebuild_lock.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return Err(SearchError::AlreadyBuilding),
            Err(TryLockError::Poisoned(error)) => {
                return Err(SearchError::index(error.to_string()));
            }
        };
        let active = self.active.read().expect("active search index lock");
        cleanup_managed_generations(
            &self.root,
            active.as_ref().map(|active| active.path.as_path()),
            true,
        )
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchIndexPage, SearchError> {
        let active = self.active.read().expect("active search index lock");
        let active = active.as_ref().ok_or_else(|| SearchError::Unavailable {
            state: self.status().state,
            detail: self.status().detail,
        })?;
        active.search(query)
    }

    fn suggestions(&self) -> Result<Arc<SearchSuggestions>, SearchError> {
        let active = self.active.read().expect("active search index lock");
        let active = active.as_ref().ok_or_else(|| SearchError::Unavailable {
            state: self.status().state,
            detail: self.status().detail,
        })?;
        Ok(active.suggestions.clone())
    }
}

struct ActiveIndex {
    path: PathBuf,
    index: Index,
    reader: IndexReader,
    fields: SearchFields,
    metadata: GenerationMetadata,
    suggestions: Arc<SearchSuggestions>,
}

impl ActiveIndex {
    fn status(&self) -> SearchIndexStatus {
        SearchIndexStatus {
            state: SearchIndexState::Ready,
            schema_version: self.metadata.schema_version,
            catalog_snapshot_id: self.metadata.catalog_snapshot_id.clone(),
            indexed_documents: self.metadata.indexed_documents,
            generation: self.metadata.generation.clone(),
            index_path: self.path.display().to_string(),
            detail: "search index is ready".to_owned(),
            catalog_fields: self.metadata.catalog_fields,
        }
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchIndexPage, SearchError> {
        let searcher = self.reader.searcher();
        let compiled = build_query(&self.index, self.fields, query);
        let total = searcher
            .search(compiled.as_ref(), &Count)
            .map_err(SearchError::index)?;
        let top = || TopDocs::with_limit(query.limit).and_offset(query.offset);
        let synthetic_last = (
            SortByStaticFastValue::<u64>::for_field("synthetic"),
            Order::Asc,
        );
        let by = |field: &str, order| (SortByString::for_field(field), order);
        let top_docs = match query.sort {
            SearchSort::Relevance => searcher
                .search(compiled.as_ref(), &top().order_by_score())
                .map_err(SearchError::index)?,
            SearchSort::ReleaseDesc => sorted(
                &searcher,
                compiled.as_ref(),
                top(),
                (
                    synthetic_last,
                    by("release_date", Order::Desc),
                    by("work_code", Order::Desc),
                ),
            )?,
            SearchSort::ReleaseAsc => sorted(
                &searcher,
                compiled.as_ref(),
                top(),
                (
                    synthetic_last,
                    by("release_date", Order::Asc),
                    by("work_code", Order::Asc),
                ),
            )?,
            SearchSort::TitleAsc => sorted(
                &searcher,
                compiled.as_ref(),
                top(),
                (
                    synthetic_last,
                    by("title_sort", Order::Asc),
                    by("work_code", Order::Asc),
                ),
            )?,
            SearchSort::TitleDesc => sorted(
                &searcher,
                compiled.as_ref(),
                top(),
                (
                    synthetic_last,
                    by("title_sort", Order::Desc),
                    by("work_code", Order::Asc),
                ),
            )?,
            SearchSort::Favorites => sorted(
                &searcher,
                compiled.as_ref(),
                top(),
                // Tantivy 0.26 ignores the orders of a four-part key, so the
                // key is two parts, the second of three.
                (
                    synthetic_last,
                    (
                        (
                            SortByStaticFastValue::<u64>::for_field("favorites"),
                            Order::Desc,
                        ),
                        by("added_date", Order::Desc),
                        by("work_code", Order::Desc),
                    ),
                ),
            )?,
        };
        let mut matches = Vec::with_capacity(top_docs.len());
        for (score, address) in top_docs {
            let document: TantivyDocument = searcher.doc(address).map_err(SearchError::index)?;
            let work_code = document
                .get_first(self.fields.work_code)
                .and_then(|value| value.as_str())
                .ok_or_else(|| SearchError::index("search document has no work code"))?;
            matches.push(SearchMatch {
                work_code: work_code.to_owned(),
                score,
            });
        }
        Ok(SearchIndexPage {
            matches,
            total,
            limit: query.limit,
            offset: query.offset,
        })
    }
}

/// The page of works an order other than relevance puts first, the way the
/// catalog page orders them (ADR 0025): synthetic works last, works without
/// the value last, the work code breaking ties. Such matches score nothing.
fn sorted<Sort>(
    searcher: &Searcher,
    query: &dyn Query,
    top: TopDocs,
    sort: Sort,
) -> Result<Vec<(f32, DocAddress)>, SearchError>
where
    Sort: SortKeyComputer + Send + 'static,
    Sort::SortKey: 'static + Clone + Send + Sync + Debug,
{
    Ok(searcher
        .search(query, &top.order_by(sort))
        .map_err(SearchError::index)?
        .into_iter()
        .map(|(_, address)| (0.0, address))
        .collect())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerationMetadata {
    schema_version: u32,
    catalog_snapshot_id: String,
    indexed_documents: usize,
    generation: String,
    #[serde(default)]
    catalog_fields: SearchCatalogFields,
}

#[derive(Clone, Copy)]
struct SearchFields {
    work_code: Field,
    source_code: Field,
    title: Field,
    title_english: Field,
    circle: Field,
    circle_english: Field,
    circle_filter: Field,
    tag: Field,
    tag_english: Field,
    tag_filter: Field,
    age: Field,
    language: Field,
    category: Field,
    site: Field,
    drm_name: Field,
    file_type: Field,
    miscellany: Field,
    voice_actor: Field,
    voice_actor_latin: Field,
    voice_actor_filter: Field,
    added_date: Field,
    release_date: Field,
    updated_date: Field,
    title_sort: Field,
    favorites: Field,
    synthetic: Field,
    drm: Field,
}

fn build_schema() -> (Schema, SearchFields) {
    let mut builder = Schema::builder();
    let japanese = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(JAPANESE_TOKENIZER)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let work_code = builder.add_text_field("work_code", STRING | STORED | FAST);
    let source_code = builder.add_text_field("source_code", STRING);
    let title = builder.add_text_field("title", japanese.clone());
    let title_english = builder.add_text_field("title_english", japanese.clone());
    let circle = builder.add_text_field("circle", japanese.clone());
    let circle_english = builder.add_text_field("circle_english", japanese.clone());
    let circle_filter = builder.add_text_field("circle_filter", STRING);
    let tag = builder.add_text_field("tag", japanese.clone());
    let tag_english = builder.add_text_field("tag_english", japanese.clone());
    let tag_filter = builder.add_text_field("tag_filter", STRING);
    let voice_actor = builder.add_text_field("voice_actor", japanese);
    let voice_actor_latin = builder.add_text_field("voice_actor_latin", STRING);
    let voice_actor_filter = builder.add_text_field("voice_actor_filter", STRING);
    let age = builder.add_text_field("age", STRING);
    let language = builder.add_text_field("language", STRING);
    let category = builder.add_text_field("category", STRING);
    let site = builder.add_text_field("site", STRING);
    let drm_name = builder.add_text_field("drm_name", STRING);
    let file_type = builder.add_text_field("file_type", STRING);
    let miscellany = builder.add_text_field("miscellany", STRING);
    let added_date = builder.add_text_field("added_date", STRING | FAST);
    let release_date = builder.add_text_field("release_date", STRING | FAST);
    let updated_date = builder.add_text_field("updated_date", STRING);
    let title_sort = builder.add_text_field("title_sort", FAST);
    let favorites = builder.add_u64_field("favorites", FAST);
    let synthetic = builder.add_u64_field("synthetic", FAST);
    let drm = builder.add_text_field("drm", STRING);
    let fields = SearchFields {
        work_code,
        source_code,
        title,
        title_english,
        circle,
        circle_english,
        circle_filter,
        tag,
        tag_english,
        tag_filter,
        age,
        language,
        category,
        site,
        drm_name,
        file_type,
        miscellany,
        voice_actor,
        voice_actor_latin,
        voice_actor_filter,
        added_date,
        release_date,
        updated_date,
        title_sort,
        favorites,
        synthetic,
        drm,
    };
    (builder.build(), fields)
}

fn fields_from_schema(schema: &Schema) -> Result<SearchFields, SearchError> {
    let field = |name| schema.get_field(name).map_err(SearchError::index);
    Ok(SearchFields {
        work_code: field("work_code")?,
        source_code: field("source_code")?,
        title: field("title")?,
        title_english: field("title_english")?,
        circle: field("circle")?,
        circle_english: field("circle_english")?,
        circle_filter: field("circle_filter")?,
        tag: field("tag")?,
        tag_english: field("tag_english")?,
        tag_filter: field("tag_filter")?,
        age: field("age")?,
        language: field("language")?,
        category: field("category")?,
        site: field("site")?,
        drm_name: field("drm_name")?,
        file_type: field("file_type")?,
        miscellany: field("miscellany")?,
        voice_actor: field("voice_actor")?,
        voice_actor_latin: field("voice_actor_latin")?,
        voice_actor_filter: field("voice_actor_filter")?,
        added_date: field("added_date")?,
        release_date: field("release_date")?,
        updated_date: field("updated_date")?,
        title_sort: field("title_sort")?,
        favorites: field("favorites")?,
        synthetic: field("synthetic")?,
        drm: field("drm")?,
    })
}

fn register_japanese_tokenizer(index: &Index) -> Result<(), SearchError> {
    let dictionary =
        load_embedded_dictionary(DictionaryKind::IPADIC).map_err(SearchError::index)?;
    let segmenter = Segmenter::new(Mode::Normal, dictionary, None);
    let analyzer = TextAnalyzer::builder(LinderaTokenizer::from_segmenter(segmenter))
        .filter(LowerCaser)
        .build();
    index.tokenizers().register(JAPANESE_TOKENIZER, analyzer);
    Ok(())
}

fn index_documents(
    source: &dyn CatalogIndexSource,
    writer: &mut IndexWriter,
    fields: SearchFields,
    operation_id: &str,
    total_documents: usize,
    cancellation: &SearchRebuildCancellationToken,
    progress: &dyn SearchRebuildProgressSink,
) -> Result<usize, SearchError> {
    let mut after_work_code = None;
    let mut indexed = 0;
    loop {
        cancellation.check()?;
        let documents = source.read_search_batch(after_work_code.as_deref(), index_batch_size())?;
        if documents.is_empty() {
            break;
        }
        let next_work_code = documents
            .last()
            .map(|document| document.work_code.clone())
            .ok_or_else(|| SearchError::source("catalog search batch has no cursor"))?;
        if after_work_code.as_deref() == Some(next_work_code.as_str()) {
            return Err(SearchError::source("catalog search cursor did not advance"));
        }
        for document in &documents {
            cancellation.check()?;
            writer
                .add_document(map_document(fields, document))
                .map_err(SearchError::index)?;
        }
        indexed += documents.len();
        after_work_code = Some(next_work_code);
        progress.publish(&SearchRebuildProgress {
            operation_id: operation_id.to_owned(),
            stage: SearchRebuildStage::Indexing,
            indexed_documents: indexed,
            total_documents,
            detail: "Indexing catalog works".to_owned(),
        })?;
        if documents.len() < index_batch_size() {
            break;
        }
    }
    Ok(indexed)
}

fn map_document(fields: SearchFields, source: &CatalogSearchDocument) -> TantivyDocument {
    let mut document = TantivyDocument::new();
    document.add_text(fields.work_code, &source.work_code);
    document.add_text(fields.source_code, &source.source_code);
    document.add_text(fields.title, &source.title);
    document.add_text(fields.title_english, &source.title_english);
    document.add_text(fields.age, normalize_filter(&source.age_rating));
    // A work without a date has no value, so every order puts it last.
    if !source.added_date.is_empty() {
        document.add_text(fields.added_date, &source.added_date);
    }
    if !source.release_date.is_empty() {
        document.add_text(fields.release_date, &source.release_date);
    }
    document.add_text(fields.updated_date, &source.updated_date);
    // ASCII case folded, as the catalog's NOCASE title order folds it.
    document.add_text(fields.title_sort, source.title.to_ascii_lowercase());
    if let Some(favorites) = source.favorites {
        document.add_u64(fields.favorites, favorites);
    }
    document.add_u64(fields.synthetic, u64::from(source.synthetic));
    if let Some(drm) = source.drm {
        document.add_text(fields.drm, if drm { DRM_PRESENT } else { DRM_FREE });
    }
    for circle in &source.circles {
        document.add_text(fields.circle, &circle.name);
        document.add_text(fields.circle_english, &circle.name_english);
        document.add_text(fields.circle_filter, normalize_filter(&circle.name));
    }
    for tag in &source.tags {
        document.add_text(fields.tag, &tag.name);
        document.add_text(fields.tag_english, &tag.name_english);
        document.add_text(fields.tag_filter, normalize_filter(&tag.name));
    }
    for category in &source.categories {
        document.add_text(fields.category, normalize_filter(&category.code));
    }
    if !source.site.trim().is_empty() {
        document.add_text(fields.site, normalize_filter(&source.site));
    }
    for drm in source.drms.iter().filter(|drm| !drm.trim().is_empty()) {
        document.add_text(fields.drm_name, normalize_filter(drm));
    }
    for language in &source.supported_languages {
        document.add_text(fields.language, normalize_filter(&language.code));
    }
    for file_type in &source.file_formats {
        document.add_text(fields.file_type, normalize_filter(&file_type.code));
    }
    for miscellany in &source.miscellanies {
        document.add_text(fields.miscellany, normalize_filter(&miscellany.code));
    }
    for name in &source.voice_actors {
        document.add_text(fields.voice_actor, name);
        document.add_text(fields.voice_actor_filter, normalize_filter(name));
    }
    for key in &source.voice_actor_keys {
        document.add_text(fields.voice_actor_latin, key);
    }
    document
}

fn build_query(index: &Index, fields: SearchFields, query: &SearchQuery) -> Box<dyn Query> {
    let chosen = if query.text.is_empty() {
        Box::new(AllQuery) as Box<dyn Query>
    } else {
        relevance_query(index, fields, query)
    };
    let mut clauses = vec![(Occur::Must, chosen)];
    add_filters(&mut clauses, fields, &query.facets);
    let drm = match query.drm {
        SearchDrm::Any => None,
        SearchDrm::DrmFree => Some(DRM_FREE),
        SearchDrm::HasDrm => Some(DRM_PRESENT),
    };
    if let Some(drm) = drm {
        clauses.push((
            Occur::Must,
            Box::new(TermQuery::new(
                Term::from_field_text(fields.drm, drm),
                IndexRecordOption::Basic,
            )),
        ));
    }
    Box::new(BooleanQuery::new(clauses))
}

fn relevance_query(index: &Index, fields: SearchFields, query: &SearchQuery) -> Box<dyn Query> {
    let text_fields = vec![
        fields.work_code,
        fields.source_code,
        fields.title,
        fields.title_english,
        fields.circle,
        fields.circle_english,
        fields.tag,
        fields.tag_english,
    ];
    let mut exact_parser = QueryParser::for_index(index, text_fields.clone());
    configure_boosts(&mut exact_parser, fields);
    let (exact, _) = exact_parser.parse_query_lenient(&query.text);

    let mut fuzzy_parser = QueryParser::for_index(index, text_fields);
    configure_boosts(&mut fuzzy_parser, fields);
    for field in [
        fields.title,
        fields.title_english,
        fields.circle,
        fields.circle_english,
        fields.tag,
        fields.tag_english,
    ] {
        fuzzy_parser.set_field_fuzzy(field, false, fuzzy_distance(&query.text), true);
    }
    let (fuzzy, _) = fuzzy_parser.parse_query_lenient(&query.text);

    let mut relevance = vec![
        (
            Occur::Should,
            Box::new(BoostQuery::new(exact, 3.0)) as Box<dyn Query>,
        ),
        (Occur::Should, fuzzy),
    ];
    if query.text.split_whitespace().count() > 1 {
        let phrase = format!("\"{}\"", query.text.replace('"', "\\\""));
        let (phrase_query, _) = exact_parser.parse_query_lenient(&phrase);
        relevance.push((Occur::Should, Box::new(BoostQuery::new(phrase_query, 2.0))));
    }
    relevance.push((Occur::Should, voice_actor_query(index, fields, query)));
    if let Some(code) = work_code_prefix(&query.text) {
        let pattern = format!("{code}.*");
        for field in [fields.work_code, fields.source_code] {
            if let Ok(prefix) = RegexQuery::from_pattern(&pattern, field) {
                relevance.push((
                    Occur::Should,
                    Box::new(BoostQuery::new(Box::new(prefix), 8.0)),
                ));
            }
        }
    }
    Box::new(BooleanQuery::new(relevance))
}

fn voice_actor_query(index: &Index, fields: SearchFields, query: &SearchQuery) -> Box<dyn Query> {
    let (name, _) =
        QueryParser::for_index(index, vec![fields.voice_actor]).parse_query_lenient(&query.text);
    let mut matches =
        vec![Box::new(ConstScoreQuery::new(name, VOICE_ACTOR_MATCH_SCORE)) as Box<dyn Query>];
    matches.extend(query.voice_actor_keys.iter().map(|key| {
        let key = TermQuery::new(
            Term::from_field_text(fields.voice_actor_latin, key),
            IndexRecordOption::Basic,
        );
        Box::new(ConstScoreQuery::new(Box::new(key), VOICE_ACTOR_MATCH_SCORE)) as Box<dyn Query>
    }));
    Box::new(DisjunctionMaxQuery::with_tie_breaker(
        matches,
        VOICE_ACTOR_FURTHER_KEY,
    ))
}

fn configure_boosts(parser: &mut QueryParser, fields: SearchFields) {
    parser.set_field_boost(fields.work_code, 12.0);
    parser.set_field_boost(fields.source_code, 10.0);
    parser.set_field_boost(fields.title, 5.0);
    parser.set_field_boost(fields.title_english, 5.0);
    parser.set_field_boost(fields.circle, 3.0);
    parser.set_field_boost(fields.circle_english, 3.0);
    parser.set_field_boost(fields.tag, 1.5);
    parser.set_field_boost(fields.tag_english, 1.5);
}

fn add_filters(
    clauses: &mut Vec<(Occur, Box<dyn Query>)>,
    fields: SearchFields,
    filters: &CatalogFacetFilters,
) {
    // Tags and extra features need every selected value; the other groups any
    // of them, as in the SQLite catalog and on the DLA website.
    for (field, selection, every) in [
        (fields.age, &filters.ages, false),
        (fields.language, &filters.languages, false),
        (fields.category, &filters.categories, false),
        (fields.site, &filters.sites, false),
        (fields.drm_name, &filters.drms, false),
        (fields.tag_filter, &filters.genres, true),
        (fields.file_type, &filters.file_types, false),
        (fields.miscellany, &filters.miscellanies, true),
        (fields.circle_filter, &filters.circles, false),
        (fields.voice_actor_filter, &filters.voice_actors, false),
    ] {
        add_filter_group(clauses, field, selection, every);
    }
}

fn add_filter_group(
    clauses: &mut Vec<(Occur, Box<dyn Query>)>,
    field: Field,
    selection: &CatalogFacetSelection,
    every: bool,
) {
    let term = |value: &String| -> Box<dyn Query> {
        Box::new(TermQuery::new(
            Term::from_field_text(field, &normalize_filter(value)),
            IndexRecordOption::Basic,
        ))
    };
    if every {
        for value in &selection.include {
            clauses.push((Occur::Must, term(value)));
        }
    } else if !selection.include.is_empty() {
        let included = selection
            .include
            .iter()
            .map(|value| (Occur::Should, term(value)))
            .collect();
        clauses.push((Occur::Must, Box::new(BooleanQuery::new(included))));
    }
    for value in &selection.exclude {
        clauses.push((
            Occur::MustNot,
            Box::new(TermQuery::new(
                Term::from_field_text(field, &normalize_filter(value)),
                IndexRecordOption::Basic,
            )),
        ));
    }
}

fn fuzzy_distance(text: &str) -> u8 {
    if text.chars().count() >= 8 { 2 } else { 1 }
}

fn work_code_prefix(text: &str) -> Option<String> {
    let code = text.trim().to_ascii_uppercase();
    let prefix = code.get(..2)?;
    let digits = code.get(2..)?;
    if matches!(prefix, "RJ" | "BJ" | "VJ")
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        Some(code)
    } else {
        None
    }
}

fn normalize_filter(value: &str) -> String {
    value.trim().to_lowercase()
}

fn generation_name(snapshot_id: &str) -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let snapshot = snapshot_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '_'
            }
        })
        .take(48)
        .collect::<String>();
    format!("generation-{timestamp}-{snapshot}")
}

/// The newest generation this launcher can read. A generation built for
/// another search schema is no error: it is reported in `outdated`, so the
/// index shows as stale and is rebuilt by itself.
fn load_latest_generation(
    root: &Path,
    errors: &mut Vec<String>,
    outdated: &mut Option<GenerationMetadata>,
) -> Option<ActiveIndex> {
    let mut paths = match fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("generation-"))
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            errors.push(error.to_string());
            return None;
        }
    };
    paths.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    for path in paths {
        match load_generation(&path) {
            Ok(active) => return Some(active),
            Err(LoadFailure::OtherSchema(metadata)) => {
                outdated.get_or_insert(metadata);
            }
            Err(LoadFailure::Broken(error)) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    None
}

enum LoadFailure {
    OtherSchema(GenerationMetadata),
    Broken(SearchError),
}

impl From<SearchError> for LoadFailure {
    fn from(error: SearchError) -> Self {
        Self::Broken(error)
    }
}

fn load_generation(path: &Path) -> Result<ActiveIndex, LoadFailure> {
    let metadata = serde_json::from_slice::<GenerationMetadata>(
        &fs::read(path.join("metadata.json")).map_err(SearchError::index)?,
    )
    .map_err(SearchError::index)?;
    if metadata.schema_version != SEARCH_SCHEMA_VERSION {
        return Err(LoadFailure::OtherSchema(metadata));
    }
    let index = Index::open_in_dir(path).map_err(SearchError::index)?;
    register_japanese_tokenizer(&index)?;
    let fields = fields_from_schema(&index.schema())?;
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::OnCommitWithDelay)
        .try_into()
        .map_err(SearchError::index)?;
    let suggestions = serde_json::from_slice::<Vec<SearchSuggestionRecord>>(
        &fs::read(path.join(SUGGESTIONS_FILE)).map_err(SearchError::index)?,
    )
    .map_err(SearchError::index)?;
    Ok(ActiveIndex {
        path: path.to_owned(),
        index,
        reader,
        fields,
        metadata,
        suggestions: Arc::new(SearchSuggestions::new(suggestions)),
    })
}

fn cleanup_managed_generations(
    root: &Path,
    active_path: Option<&Path>,
    prune_complete: bool,
) -> Result<SearchCacheCleanupReport, SearchError> {
    let entries = fs::read_dir(root).map_err(SearchError::index)?;
    let mut incomplete = Vec::new();
    let mut complete = Vec::new();
    for entry in entries {
        let entry = entry.map_err(SearchError::index)?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(SearchError::index)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with(".building-generation-") {
            incomplete.push(path);
        } else if name.starts_with("generation-") {
            complete.push(path);
        }
    }

    let mut report = SearchCacheCleanupReport::default();
    for path in incomplete {
        report.reclaimed_bytes = report
            .reclaimed_bytes
            .saturating_add(directory_size(&path)?);
        fs::remove_dir_all(path).map_err(SearchError::index)?;
        report.removed_incomplete_generations += 1;
    }

    complete.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    if !prune_complete {
        report.retained_complete_generations = complete.len();
        return Ok(report);
    }
    let mut retained = Vec::new();
    if let Some(active_path) = active_path
        && complete.iter().any(|path| path == active_path)
    {
        retained.push(active_path.to_path_buf());
    }
    for path in &complete {
        if retained.len() >= RETAIN_COMPLETE_GENERATIONS {
            break;
        }
        if !retained.contains(path) {
            retained.push(path.clone());
        }
    }
    for path in complete {
        if retained.contains(&path) {
            continue;
        }
        report.reclaimed_bytes = report
            .reclaimed_bytes
            .saturating_add(directory_size(&path)?);
        fs::remove_dir_all(path).map_err(SearchError::index)?;
        report.removed_complete_generations += 1;
    }
    report.retained_complete_generations = retained.len();
    Ok(report)
}

fn directory_size(path: &Path) -> Result<u64, SearchError> {
    let mut total = 0_u64;
    for entry in fs::read_dir(path).map_err(SearchError::index)? {
        let entry = entry.map_err(SearchError::index)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(SearchError::index)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            total = total.saturating_add(directory_size(&entry.path())?);
        } else if metadata.is_file() {
            total = total.saturating_add(metadata.len());
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use dla_application::{
        catalog::{CatalogFacetFilters, CatalogFacetSelection, CatalogReader},
        search::{
            CatalogSearchService, NameDictionary, SearchIndexState, SearchRequest,
            SearchSuggestion, SearchSuggestionKind, SearchSuggestionRequest,
        },
    };
    use dla_sqlite::SqliteCatalogStore;
    use tempfile::tempdir;

    use super::*;

    struct CancelAfterFirstBatch {
        cancellation: SearchRebuildCancellationToken,
        events: Mutex<Vec<SearchRebuildProgress>>,
    }

    impl SearchRebuildProgressSink for CancelAfterFirstBatch {
        fn publish(&self, progress: &SearchRebuildProgress) -> Result<(), SearchError> {
            self.events.lock().expect("events").push(progress.clone());
            if progress.stage == SearchRebuildStage::Indexing && progress.indexed_documents > 0 {
                self.cancellation.cancel();
            }
            Ok(())
        }
    }

    #[test]
    fn indexes_reopens_and_searches_the_synthetic_catalog_fixture() {
        let directory = tempdir().expect("temporary directory");
        let fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let index_path = directory.path().join("search");
        let index = Arc::new(TantivyCatalogSearch::open(&index_path).expect("search index"));
        let service = CatalogSearchService::new(store.clone(), store.clone(), index);

        assert_eq!(service.status().state, SearchIndexState::Missing);
        let status = service.rebuild().expect("index rebuild");
        assert_eq!(status.state, SearchIndexState::Ready);
        assert_eq!(status.indexed_documents, 12);

        let exact = search(&service, "DLA-SYNTH-0008", CatalogFacetFilters::default());
        assert_eq!(exact.items[0].work.code, "DLA-SYNTH-0008");

        let japanese = search(&service, "多数タグ", CatalogFacetFilters::default());
        assert!(
            japanese
                .items
                .iter()
                .any(|result| result.work.code == "DLA-SYNTH-0008")
        );

        let detail = store
            .read("DLA-SYNTH-0008")
            .expect("catalog read")
            .expect("work");

        let tags = suggest(&service, "タグ12");
        assert!(tags.iter().any(|suggestion| {
            suggestion.kind == SearchSuggestionKind::Tag && suggestion.key == "タグ12"
        }));
        let circles = suggest(&service, "Fixture");
        assert_eq!(circles[0].kind, SearchSuggestionKind::Circle);
        assert_eq!(circles[0].key, "Fixture Circle");
        assert!(circles[0].count > 0);

        let category = detail.work.categories[0].code.clone();
        let filtered = search(
            &service,
            "多数タグ",
            CatalogFacetFilters {
                categories: CatalogFacetSelection {
                    include: vec![category],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(
            filtered
                .items
                .iter()
                .any(|result| result.work.code == "DLA-SYNTH-0008")
        );

        let filtered_tag = search(
            &service,
            "多数タグ",
            CatalogFacetFilters {
                genres: CatalogFacetSelection {
                    include: vec!["タグ12".to_owned()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(
            filtered_tag
                .items
                .iter()
                .any(|result| result.work.code == "DLA-SYNTH-0008")
        );

        // Tags need every selected value: a tag the work lacks drops it.
        let every_tag = search(
            &service,
            "多数タグ",
            CatalogFacetFilters {
                genres: CatalogFacetSelection {
                    include: vec!["タグ12".to_owned(), "タグ99".to_owned()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(
            every_tag
                .items
                .iter()
                .all(|result| result.work.code != "DLA-SYNTH-0008")
        );
        // Other groups take any selected value.
        let any_category = search(
            &service,
            "多数タグ",
            CatalogFacetFilters {
                categories: CatalogFacetSelection {
                    include: vec![detail.work.categories[0].code.clone(), "NONE".to_owned()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(
            any_category
                .items
                .iter()
                .any(|result| result.work.code == "DLA-SYNTH-0008")
        );

        let excluded_tag = search(
            &service,
            "多数タグ",
            CatalogFacetFilters {
                genres: CatalogFacetSelection {
                    include: Vec::new(),
                    exclude: vec!["タグ12".to_owned()],
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(
            excluded_tag
                .items
                .iter()
                .all(|result| result.work.code != "DLA-SYNTH-0008")
        );

        let filtered_circle = search(
            &service,
            "複数カテゴリ",
            CatalogFacetFilters {
                circles: CatalogFacetSelection {
                    include: vec!["Cross Genre".to_owned()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert_eq!(filtered_circle.items[0].work.code, "DLA-SYNTH-0011");

        let reopened = Arc::new(TantivyCatalogSearch::open(&index_path).expect("reopened index"));
        let reopened_service = CatalogSearchService::new(store.clone(), store, reopened);
        assert_eq!(reopened_service.status().state, SearchIndexState::Ready);
        assert_eq!(suggest(&reopened_service, "Fixture"), circles);
        assert_eq!(
            search(
                &reopened_service,
                "DLA-SYNTH-0008",
                CatalogFacetFilters::default()
            )
            .items[0]
                .work
                .code,
            "DLA-SYNTH-0008"
        );
    }

    #[test]
    fn cancellation_removes_the_incomplete_generation_and_preserves_the_active_index() {
        let directory = tempdir().expect("temporary directory");
        let fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let index_path = directory.path().join("search");
        let index = Arc::new(TantivyCatalogSearch::open(&index_path).expect("search index"));
        let service = CatalogSearchService::new(store.clone(), store, index);
        let ready = service.rebuild().expect("initial search index");
        let cancellation = SearchRebuildCancellationToken::default();
        let progress = CancelAfterFirstBatch {
            cancellation: cancellation.clone(),
            events: Mutex::new(Vec::new()),
        };

        let error = service
            .rebuild_with_progress("cancelled-rebuild", &cancellation, &progress)
            .expect_err("cancelled rebuild");

        assert!(matches!(error, SearchError::Cancelled));
        assert_eq!(service.status().state, SearchIndexState::Ready);
        assert_eq!(service.status().generation, ready.generation);
        assert!(
            fs::read_dir(&index_path)
                .expect("search directory")
                .filter_map(Result::ok)
                .all(|entry| !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".building-"))
        );
    }

    #[test]
    fn cleanup_removes_incomplete_and_old_generations_without_deleting_the_active_one() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        let active = root.join("generation-100-active");
        for name in [
            ".building-generation-400-interrupted",
            "generation-300-newest",
            "generation-200-old",
            "generation-100-active",
        ] {
            let path = root.join(name);
            fs::create_dir(&path).expect("generation directory");
            fs::write(path.join("payload"), b"derived cache").expect("payload");
        }

        let report = cleanup_managed_generations(root, Some(&active), true).expect("cleanup");

        assert_eq!(report.removed_incomplete_generations, 1);
        assert_eq!(report.removed_complete_generations, 1);
        assert_eq!(report.retained_complete_generations, 2);
        assert!(active.is_dir());
        assert!(root.join("generation-300-newest").is_dir());
        assert!(!root.join("generation-200-old").exists());
        assert!(!root.join(".building-generation-400-interrupted").exists());
        assert!(report.reclaimed_bytes > 0);
    }

    /// The shared fixture with invented credits and titles on its synthetic
    /// works.
    struct Credited {
        store: Arc<SqliteCatalogStore>,
    }

    impl CatalogIndexSource for Credited {
        fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
            CatalogIndexSource::snapshot(self.store.as_ref())
        }

        fn read_search_batch(
            &self,
            after_work_code: Option<&str>,
            limit: usize,
        ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
            let mut documents = self.store.read_search_batch(after_work_code, limit)?;
            for document in &mut documents {
                let credits: &[&str] = match document.work_code.as_str() {
                    "DLA-SYNTH-0001" => {
                        document.title = "モモの花".to_owned();
                        document.title_english = "The Momo Flower".to_owned();
                        &[]
                    }
                    "DLA-SYNTH-0002" => &["モモ"],
                    "DLA-SYNTH-0003" => {
                        document.title_english = "Mono Days".to_owned();
                        &[]
                    }
                    "DLA-SYNTH-0004" => &["こやまはな"],
                    "DLA-SYNTH-0005" => &["智代", "モモ"],
                    "DLA-SYNTH-0006" => &["高橋 ひなた"],
                    "DLA-SYNTH-0007" => &["高橋 智代"],
                    _ => &[],
                };
                document.voice_actors = credits.iter().map(|&name| name.to_owned()).collect();
                document.site = match document.work_code.as_str() {
                    "DLA-SYNTH-0001" => "AI",
                    "DLA-SYNTH-0002" | "DLA-SYNTH-0004" => "AIx",
                    "DLA-SYNTH-0005" => "Maniax",
                    _ => "",
                }
                .to_owned();
                let drms: &[&str] = match document.work_code.as_str() {
                    "DLA-SYNTH-0001" => &["PlayDRM"],
                    "DLA-SYNTH-0002" => &["PlayDRM", "Serial"],
                    "DLA-SYNTH-0003" => &["Serial"],
                    _ => &[],
                };
                document.drms = drms.iter().map(|&name| name.to_owned()).collect();
            }
            Ok(documents)
        }
    }

    struct Names;

    impl NameDictionary for Names {
        fn spellings(&self, name: &str) -> Vec<String> {
            let spellings: &[&str] = match name {
                "智代" => &["Tomoyo", "Chiyo"],
                "高橋" => &["Takahashi"],
                _ => &[],
            };
            spellings
                .iter()
                .map(|&spelling| spelling.to_owned())
                .collect()
        }

        fn reading(&self, _text: &str) -> Option<String> {
            None
        }
    }

    fn credited_service(index_path: &Path) -> (tempfile::TempDir, CatalogSearchService) {
        let directory = tempdir().expect("temporary directory");
        let fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let index = Arc::new(TantivyCatalogSearch::open(index_path).expect("search index"));
        let service = CatalogSearchService::new(
            Arc::new(Credited {
                store: store.clone(),
            }),
            store,
            index,
        )
        .with_name_dictionary(Arc::new(Names));
        (directory, service)
    }

    fn codes(
        service: &CatalogSearchService,
        text: &str,
        facets: CatalogFacetFilters,
    ) -> Vec<String> {
        search(service, text, facets)
            .items
            .into_iter()
            .map(|item| item.work.code)
            .collect()
    }

    fn position(codes: &[String], code: &str) -> usize {
        codes
            .iter()
            .position(|found| found == code)
            .unwrap_or_else(|| panic!("{code} not found in {codes:?}"))
    }

    #[test]
    fn finds_voice_actors_by_latin_keys_and_by_their_japanese_names() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");

        let found = |text: &str| codes(&service, text, CatalogFacetFilters::default());
        for text in ["momo", "Momo", "ＭＯＭＯ", "もも", "モモ"] {
            let found = found(text);
            for code in ["DLA-SYNTH-0002", "DLA-SYNTH-0005"] {
                assert!(
                    found.contains(&code.to_owned()),
                    "{text}: {code} in {found:?}"
                );
            }
        }
        for text in ["koyamahana", "koyama hana", "コヤマハナ", "こやまはな"] {
            assert!(found(text).contains(&"DLA-SYNTH-0004".to_owned()), "{text}");
        }
        for text in ["tomoyo", "chiyo", "tiyo", "智代"] {
            let found = found(text);
            for code in ["DLA-SYNTH-0005", "DLA-SYNTH-0007"] {
                assert!(
                    found.contains(&code.to_owned()),
                    "{text}: {code} in {found:?}"
                );
            }
        }
        for text in [
            "takahashi hinata",
            "hinata takahashi",
            "takahashihinata",
            "Takahashi Hinata",
        ] {
            assert_eq!(found(text)[0], "DLA-SYNTH-0006", "{text}");
        }
        let family = found("takahashi");
        assert!(family.contains(&"DLA-SYNTH-0006".to_owned()));
        assert!(family.contains(&"DLA-SYNTH-0007".to_owned()));
        let japanese = found("高橋");
        assert!(japanese.contains(&"DLA-SYNTH-0006".to_owned()));
        assert!(japanese.contains(&"DLA-SYNTH-0007".to_owned()));
        assert!(found("ひなた").contains(&"DLA-SYNTH-0006".to_owned()));
        assert!(!found("momoka").contains(&"DLA-SYNTH-0002".to_owned()));
    }

    #[test]
    fn voice_actor_matches_rank_below_work_codes_and_titles() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");

        let latin = codes(&service, "momo", CatalogFacetFilters::default());
        let title = position(&latin, "DLA-SYNTH-0001");
        let near_miss = position(&latin, "DLA-SYNTH-0003");
        for credited in ["DLA-SYNTH-0002", "DLA-SYNTH-0005"] {
            let credited = position(&latin, credited);
            assert!(title < credited, "{latin:?}");
            assert!(credited < near_miss, "{latin:?}");
        }

        let japanese = codes(&service, "モモ", CatalogFacetFilters::default());
        assert_eq!(japanese[0], "DLA-SYNTH-0001");

        assert_eq!(
            codes(&service, "DLA-SYNTH-0002", CatalogFacetFilters::default())[0],
            "DLA-SYNTH-0002"
        );
        let credited_code = codes(&service, "DLA-SYNTH-0005", CatalogFacetFilters::default());
        assert_eq!(credited_code[0], "DLA-SYNTH-0005");
    }

    #[test]
    fn filters_by_one_voice_actor_or_any_of_several() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");
        let voice_actors = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            voice_actors: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let sorted = |mut codes: Vec<String>| {
            codes.sort();
            codes
        };

        assert_eq!(
            sorted(codes(&service, "momo", voice_actors(&["モモ"], &[]))),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0005"]
        );
        assert_eq!(
            sorted(codes(
                &service,
                "momo koyamahana",
                voice_actors(&["モモ", "こやまはな"], &[])
            )),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0004", "DLA-SYNTH-0005"]
        );
        let without = codes(&service, "momo", voice_actors(&[], &["モモ"]));
        assert!(without.contains(&"DLA-SYNTH-0001".to_owned()));
        assert!(!without.contains(&"DLA-SYNTH-0002".to_owned()));
        assert!(!without.contains(&"DLA-SYNTH-0005".to_owned()));
    }

    #[test]
    fn filters_by_site_any_of_several_and_with_the_other_groups() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");
        let sites = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            sites: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let sorted = |mut codes: Vec<String>| {
            codes.sort();
            codes
        };
        let everything = search(&service, "", sites(&[], &["Nowhere"])).total;

        assert_eq!(
            sorted(codes(&service, "", sites(&["aix"], &[]))),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0004"]
        );
        assert_eq!(
            sorted(codes(&service, "", sites(&["AI", "AIx"], &[]))),
            ["DLA-SYNTH-0001", "DLA-SYNTH-0002", "DLA-SYNTH-0004"]
        );
        let momo_on_aix = CatalogFacetFilters {
            voice_actors: CatalogFacetSelection {
                include: vec!["モモ".to_owned()],
                exclude: Vec::new(),
            },
            ..sites(&["AIx"], &[])
        };
        assert_eq!(codes(&service, "", momo_on_aix), ["DLA-SYNTH-0002"]);
        let momo = codes(&service, "momo", sites(&[], &["AIx"]));
        assert!(momo.contains(&"DLA-SYNTH-0005".to_owned()));
        assert!(!momo.contains(&"DLA-SYNTH-0002".to_owned()));
        assert_eq!(
            search(&service, "", sites(&[], &["AI", "AIx"])).total,
            everything - 3,
            "works without a site stay under an excluded site"
        );
    }

    #[test]
    fn suggests_the_sites_of_the_index_it_built_by_the_website_rule() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");
        let sites = |text: &str| {
            suggest(&service, text)
                .into_iter()
                .filter(|suggestion| suggestion.kind == SearchSuggestionKind::Site)
                .map(|suggestion| (suggestion.key, suggestion.count))
                .collect::<Vec<_>>()
        };

        assert_eq!(sites("ai"), [("AI".to_owned(), 1), ("AIx".to_owned(), 2)]);
        assert_eq!(sites("ai adult"), [("AIx".to_owned(), 2)]);
        assert_eq!(sites("maniax"), [("Maniax".to_owned(), 1)]);
        assert!(sites("home").is_empty());
    }

    #[test]
    fn an_index_of_the_previous_schema_is_stale_and_rebuilt_without_failing() {
        let index_path = tempdir().expect("index directory");
        let previous = index_path.path().join("generation-100-catalog-v4");
        fs::create_dir(&previous).expect("previous generation");
        fs::write(
            previous.join("metadata.json"),
            br#"{"schemaVersion":4,"catalogSnapshotId":"catalog-v4","indexedDocuments":1012,"generation":"generation-100-catalog-v4"}"#,
        )
        .expect("previous metadata");
        assert!(
            TantivyCatalogSearch::open(index_path.path())
                .expect("index of the previous schema")
                .built_for_another_schema()
        );

        let (_catalog, service) = credited_service(index_path.path());
        let status = service.status();
        assert_eq!(status.state, SearchIndexState::Stale, "{}", status.detail);
        assert!(
            status.detail.contains("schema version 4"),
            "{}",
            status.detail
        );

        let rebuilt = service.rebuild().expect("index rebuild");
        assert_eq!(rebuilt.state, SearchIndexState::Ready);
        assert_eq!(rebuilt.schema_version, SEARCH_SCHEMA_VERSION);
        let reopened = TantivyCatalogSearch::open(index_path.path()).expect("reopened index");
        assert_eq!(reopened.status().state, SearchIndexState::Ready);
        assert!(!reopened.built_for_another_schema());
        let missing = tempdir().expect("empty index directory");
        assert!(
            !TantivyCatalogSearch::open(missing.path())
                .expect("missing index")
                .built_for_another_schema()
        );
        assert!(
            codes(&service, "momo", CatalogFacetFilters::default())
                .contains(&"DLA-SYNTH-0002".to_owned())
        );
        let on_aix = CatalogFacetFilters {
            sites: CatalogFacetSelection {
                include: vec!["AIx".to_owned()],
                exclude: Vec::new(),
            },
            ..CatalogFacetFilters::default()
        };
        assert_eq!(search(&service, "", on_aix).total, 2);
        let drms = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            drms: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let mut serial = codes(&service, "", drms(&["serial"], &[]));
        serial.sort();
        assert_eq!(serial, ["DLA-SYNTH-0002", "DLA-SYNTH-0003"]);
        let mut either = codes(&service, "", drms(&["PlayDRM", "Serial"], &[]));
        either.sort();
        assert_eq!(
            either,
            ["DLA-SYNTH-0001", "DLA-SYNTH-0002", "DLA-SYNTH-0003"]
        );
        let everything = search(&service, "", drms(&[], &["Nowhere"])).total;
        assert_eq!(
            search(&service, "", drms(&[], &["Serial"])).total,
            everything - 2,
            "a work listing an excluded DRM drops out, whatever else it lists"
        );
    }

    fn search(
        service: &CatalogSearchService,
        text: &str,
        facets: CatalogFacetFilters,
    ) -> dla_application::search::SearchResponse {
        service
            .search(SearchRequest {
                text: text.to_owned(),
                facets,
                limit: 30,
                ..SearchRequest::default()
            })
            .expect("search response")
    }

    fn suggest(service: &CatalogSearchService, text: &str) -> Vec<SearchSuggestion> {
        service
            .suggestions(SearchSuggestionRequest {
                text: text.to_owned(),
                limit: 8,
            })
            .expect("suggestions")
    }

    #[test]
    fn suggests_voice_actors_tags_and_circles_from_the_index_it_built() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        service.rebuild().expect("index rebuild");

        let found = suggest(&service, "takahashi");
        let voice_actors = found
            .iter()
            .map(|suggestion| (suggestion.kind, suggestion.key.as_str(), suggestion.count))
            .collect::<Vec<_>>();
        assert_eq!(
            voice_actors,
            [
                (SearchSuggestionKind::VoiceActor, "高橋 ひなた", 1),
                (SearchSuggestionKind::VoiceActor, "高橋 智代", 1),
            ]
        );
        let typing = suggest(&service, "takah");
        assert_eq!(typing.len(), 2, "{typing:?}");
        let momo = suggest(&service, "momo");
        assert_eq!(momo[0].key, "モモ");
        assert_eq!(momo[0].count, 2);
        assert_eq!(suggest(&service, "モモ")[0].key, "モモ");
        assert!(suggest(&service, "m").is_empty());

        let reopened = TantivyCatalogSearch::open(index.path()).expect("reopened index");
        let suggestions = reopened.suggestions().expect("suggestions");
        assert_eq!(suggestions.find("takahashi", 8).len(), 2);
    }

    /// Five works whose order differs under each sort, all rated and
    /// titled alike in English.
    struct Handmade;

    impl Handmade {
        fn documents() -> Vec<CatalogSearchDocument> {
            [
                (
                    "DLA-SYNTH-0001",
                    "aardvark",
                    "2025-01-01",
                    "2025-01-01",
                    Some(99),
                    Some(false),
                    true,
                ),
                (
                    "RJ000001",
                    "Delta",
                    "2024-01-02",
                    "2024-01-05",
                    Some(10),
                    Some(false),
                    false,
                ),
                (
                    "RJ000002",
                    "alpha",
                    "2024-03-01",
                    "2024-01-01",
                    Some(10),
                    Some(true),
                    false,
                ),
                ("RJ000003", "Gamma", "", "2024-02-01", None, None, false),
                (
                    "RJ000004",
                    "beta",
                    "2023-12-31",
                    "2024-03-01",
                    Some(50),
                    Some(false),
                    false,
                ),
            ]
            .into_iter()
            .map(
                |(code, title, release_date, added_date, favorites, drm, synthetic)| {
                    CatalogSearchDocument {
                        work_code: code.to_owned(),
                        source_code: String::new(),
                        title: title.to_owned(),
                        title_english: "Fantasy Days".to_owned(),
                        added_date: added_date.to_owned(),
                        release_date: release_date.to_owned(),
                        updated_date: String::new(),
                        age_rating: "r18".to_owned(),
                        circles: Vec::new(),
                        categories: Vec::new(),
                        tags: Vec::new(),
                        file_formats: Vec::new(),
                        supported_languages: Vec::new(),
                        miscellanies: Vec::new(),
                        voice_actors: Vec::new(),
                        voice_actor_keys: Vec::new(),
                        synthetic,
                        favorites,
                        drm,
                        site: String::new(),
                        drms: Vec::new(),
                    }
                },
            )
            .collect()
        }
    }

    impl CatalogIndexSource for Handmade {
        fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
            Ok(CatalogSnapshot {
                id: "handmade".to_owned(),
                real_works: 4,
                synthetic_works: 1,
            })
        }

        fn read_search_batch(
            &self,
            after_work_code: Option<&str>,
            limit: usize,
        ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
            Ok(Self::documents()
                .into_iter()
                .filter(|document| {
                    after_work_code.is_none_or(|after| document.work_code.as_str() > after)
                })
                .take(limit)
                .collect())
        }

        fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
            Ok(SearchCatalogFields {
                favorites: true,
                drm: true,
            })
        }
    }

    fn handmade_codes(
        index: &TantivyCatalogSearch,
        text: &str,
        sort: SearchSort,
        drm: SearchDrm,
        offset: usize,
    ) -> (Vec<String>, usize) {
        let page = index
            .search(&SearchQuery {
                text: text.to_owned(),
                voice_actor_keys: Vec::new(),
                facets: CatalogFacetFilters {
                    ages: CatalogFacetSelection {
                        include: vec!["r18".to_owned()],
                        exclude: Vec::new(),
                    },
                    ..CatalogFacetFilters::default()
                },
                sort,
                drm,
                limit: 10,
                offset,
            })
            .expect("search page");
        let codes = page
            .matches
            .into_iter()
            .map(|found| found.work_code.trim_start_matches("RJ00000").to_owned())
            .collect();
        (codes, page.total)
    }

    #[test]
    fn filters_alone_list_works_in_each_order_with_missing_values_and_synthetic_works_last() {
        let directory = tempdir().expect("index directory");
        let index = TantivyCatalogSearch::open(directory.path()).expect("search index");
        let status = index.rebuild(&Handmade).expect("index rebuild");
        assert_eq!(
            status.catalog_fields,
            SearchCatalogFields {
                favorites: true,
                drm: true
            }
        );
        let order = |sort| handmade_codes(&index, "", sort, SearchDrm::Any, 0).0;

        assert_eq!(
            order(SearchSort::ReleaseDesc),
            ["2", "1", "4", "3", "DLA-SYNTH-0001"]
        );
        assert_eq!(
            order(SearchSort::ReleaseAsc),
            ["4", "1", "2", "3", "DLA-SYNTH-0001"]
        );
        assert_eq!(
            order(SearchSort::TitleAsc),
            ["2", "4", "1", "3", "DLA-SYNTH-0001"]
        );
        assert_eq!(
            order(SearchSort::TitleDesc),
            ["3", "1", "4", "2", "DLA-SYNTH-0001"]
        );
        assert_eq!(
            order(SearchSort::Favorites),
            ["4", "1", "2", "3", "DLA-SYNTH-0001"]
        );
        assert_eq!(
            handmade_codes(&index, "", SearchSort::ReleaseDesc, SearchDrm::Any, 1),
            (
                vec![
                    "1".to_owned(),
                    "4".to_owned(),
                    "3".to_owned(),
                    "DLA-SYNTH-0001".to_owned()
                ],
                5
            )
        );
        assert_eq!(
            handmade_codes(&index, "fantasy", SearchSort::TitleAsc, SearchDrm::Any, 0).0,
            ["2", "4", "1", "3", "DLA-SYNTH-0001"],
            "typed text keeps the chosen order"
        );

        let reopened = TantivyCatalogSearch::open(directory.path()).expect("reopened index");
        assert_eq!(reopened.status().catalog_fields, status.catalog_fields);
    }

    #[test]
    fn the_drm_switch_keeps_drm_free_works_works_with_drm_or_every_work() {
        let directory = tempdir().expect("index directory");
        let index = TantivyCatalogSearch::open(directory.path()).expect("search index");
        index.rebuild(&Handmade).expect("index rebuild");
        let kept = |drm| handmade_codes(&index, "", SearchSort::ReleaseDesc, drm, 0);

        assert_eq!(
            kept(SearchDrm::DrmFree),
            (
                vec!["1".to_owned(), "4".to_owned(), "DLA-SYNTH-0001".to_owned()],
                3
            )
        );
        assert_eq!(kept(SearchDrm::HasDrm), (vec!["2".to_owned()], 1));
        assert_eq!(kept(SearchDrm::Any).1, 5);
        assert_eq!(
            handmade_codes(
                &index,
                "alpha",
                SearchSort::Relevance,
                SearchDrm::DrmFree,
                0
            )
            .1,
            0
        );
    }

    #[test]
    fn a_catalog_without_optional_fields_reports_none() {
        let index = tempdir().expect("index directory");
        let (_catalog, service) = credited_service(index.path());
        let status = service.rebuild().expect("index rebuild");
        assert_eq!(status.catalog_fields, SearchCatalogFields::default());
        assert_eq!(
            service.status().catalog_fields,
            SearchCatalogFields::default()
        );
    }
}
