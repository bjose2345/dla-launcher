use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use dla_application::addons::WorkRelationReader;
use dla_application::catalog::{
    CatalogContext, CatalogContextQuery, CatalogDayBucket, CatalogError, CatalogFacet,
    CatalogFacetFilters, CatalogFacetSelection, CatalogFacets, CatalogMonthBucket, CatalogPage,
    CatalogQuery, CatalogReader, CatalogSnapshot, CatalogTimeline,
};
use dla_application::identity::{
    ArchiveHash, ArchiveHashAlgorithm, CatalogArchiveIdentity, CatalogIdentityError,
    CatalogIdentityReader,
};
use dla_application::recommendation::{
    CatalogRecommendationReader, RecommendationCandidate, RecommendationCandidatePool,
    RecommendationFacetFrequency,
};
use dla_application::search::{
    CatalogIndexSource, CatalogSearchDocument, SearchCatalogFields, SearchError,
};
use dla_catalog::CatalogFixture;
use dla_domain::{
    CatalogDescriptionVersion, CatalogDescriptions, CatalogRanking, CatalogRating,
    CatalogRelatedWork, CatalogRelation, CatalogRelationDirection, CatalogRom, CatalogRomContents,
    CatalogRomEntry, CatalogWork, CatalogWorkDetail, CatalogWorkUpdate, Category, NamedReference,
};
use rusqlite::{
    Connection, OptionalExtension, Row, Transaction, params, params_from_iter,
    types::{Type, Value},
};
use rusqlite_migration::{M, Migrations};

use crate::database;

// Public builds ship the schema as of 2026-08-27 as version 1; every later
// migration follows in order, so alpha.2 catalogs upgrade in place.
const CATALOG_MIGRATION_LIST: &[M<'static>] = &[
    M::up(include_str!("../schema/catalog.sql")),
    M::up(include_str!(
        "../migrations/catalog/0011_add_activity_timeline_index.sql"
    )),
    M::up(include_str!(
        "../migrations/catalog/0012_add_voice_actors.sql"
    )),
    M::up(include_str!(
        "../migrations/catalog/0013_add_site_index.sql"
    )),
    M::up(include_str!("../migrations/catalog/0014_add_drm_index.sql")),
];
pub(crate) const CATALOG_MIGRATIONS: Migrations<'static> =
    Migrations::from_slice(CATALOG_MIGRATION_LIST);

/// Enough readers for a month context, a Grid page, and several Line days
/// to run at once; the command executor queues the rest.
const READER_COUNT: usize = 4;
const STATEMENT_CACHE_CAPACITY: usize = 64;
const CONTEXT_CACHE_CAPACITY: usize = 16;

/// A catalog generation is read-only once open, so every query borrows one of
/// a few WAL reader connections instead of waiting on a single mutex, a month
/// context can be kept for the next identical request, and the filter lists
/// are read once.
pub struct SqliteCatalogStore {
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
    contexts: Mutex<HashMap<String, CatalogContext>>,
    facets: Mutex<Option<CatalogFacets>>,
}

impl SqliteCatalogStore {
    pub fn open(path: &Path, fixture: &CatalogFixture) -> Result<Self, CatalogError> {
        let mut connection =
            database::open(path, &CATALOG_MIGRATIONS).map_err(CatalogError::persistence)?;
        replace_fixture_if_needed(&mut connection, fixture).map_err(CatalogError::persistence)?;
        Self::with_readers(path, connection)
    }

    pub fn open_existing(path: &Path) -> Result<Self, CatalogError> {
        let connection =
            database::open(path, &CATALOG_MIGRATIONS).map_err(CatalogError::persistence)?;
        let snapshot_exists = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM catalog_snapshot WHERE singleton = 1)",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(CatalogError::persistence)?;
        if !snapshot_exists {
            return Err(CatalogError::persistence(
                "catalog database does not contain an activated snapshot",
            ));
        }
        Self::with_readers(path, connection)
    }

    fn with_readers(path: &Path, first: Connection) -> Result<Self, CatalogError> {
        let mut readers = Vec::with_capacity(READER_COUNT);
        first.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
        readers.push(Mutex::new(first));
        for _ in 1..READER_COUNT {
            let reader = database::open_reader(path).map_err(CatalogError::persistence)?;
            reader.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
            readers.push(Mutex::new(reader));
        }
        Ok(Self {
            readers,
            next_reader: AtomicUsize::new(0),
            contexts: Mutex::new(HashMap::new()),
            facets: Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Mutex<Connection> {
        &self.readers[0]
    }

    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, CatalogError> {
        let start = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let idle = (0..self.readers.len())
            .map(|offset| &self.readers[(start + offset) % self.readers.len()])
            .find_map(|reader| reader.try_lock().ok());
        let connection = match idle {
            Some(connection) => connection,
            None => self.readers[start]
                .lock()
                .map_err(|error| CatalogError::persistence(error.to_string()))?,
        };
        operation(&connection).map_err(CatalogError::persistence)
    }
}

pub struct ReloadableCatalogStore {
    active: RwLock<Arc<SqliteCatalogStore>>,
}

impl ReloadableCatalogStore {
    pub fn new(active: Arc<SqliteCatalogStore>) -> Self {
        Self {
            active: RwLock::new(active),
        }
    }

    pub fn replace(
        &self,
        replacement: Arc<SqliteCatalogStore>,
    ) -> Result<Arc<SqliteCatalogStore>, CatalogError> {
        let mut active = self
            .active
            .write()
            .map_err(|error| CatalogError::persistence(error.to_string()))?;
        Ok(std::mem::replace(&mut *active, replacement))
    }

    pub fn current(&self) -> Result<Arc<SqliteCatalogStore>, CatalogError> {
        self.active
            .read()
            .map(|active| Arc::clone(&active))
            .map_err(|error| CatalogError::persistence(error.to_string()))
    }
}

impl CatalogReader for ReloadableCatalogStore {
    fn browse(&self, query: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        self.current()?.browse(query)
    }

    fn context(&self, query: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        self.current()?.context(query)
    }

    fn facets(&self) -> Result<CatalogFacets, CatalogError> {
        self.current()?.facets()
    }

    fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        self.current()?.read(code)
    }

    fn read_works(&self, codes: &[String]) -> Result<Vec<CatalogWork>, CatalogError> {
        self.current()?.read_works(codes)
    }

    fn read_rom_contents(
        &self,
        work_code: &str,
        rom_position: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        self.current()?.read_rom_contents(work_code, rom_position)
    }
}

impl WorkRelationReader for ReloadableCatalogStore {
    fn read_work_relations(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogRelation>, CatalogError> {
        self.current()?.read_work_relations(work_codes)
    }
}

impl CatalogRecommendationReader for ReloadableCatalogStore {
    fn read_recommendation_candidates(
        &self,
        work_code: &str,
        same_circle_limit: usize,
        similar_limit: usize,
    ) -> Result<Option<RecommendationCandidatePool>, CatalogError> {
        self.current()?
            .read_recommendation_candidates(work_code, same_circle_limit, similar_limit)
    }
}

impl CatalogIndexSource for ReloadableCatalogStore {
    fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
        self.current().map_err(SearchError::source)?.snapshot()
    }

    fn read_search_batch(
        &self,
        after_work_code: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
        self.current()
            .map_err(SearchError::source)?
            .read_search_batch(after_work_code, limit)
    }

    fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
        self.current()
            .map_err(SearchError::source)?
            .catalog_fields()
    }
}

impl CatalogIdentityReader for ReloadableCatalogStore {
    fn read_works_by_codes(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        self.current()
            .map_err(CatalogIdentityError::persistence)?
            .read_works_by_codes(work_codes)
    }

    fn resolve_archive_hash(
        &self,
        hash: &ArchiveHash,
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        self.current()
            .map_err(CatalogIdentityError::persistence)?
            .resolve_archive_hash(hash)
    }

    fn find_archive_candidates_by_size(
        &self,
        size: &str,
        limit: usize,
    ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
        self.current()
            .map_err(CatalogIdentityError::persistence)?
            .find_archive_candidates_by_size(size, limit)
    }
}

impl CatalogReader for SqliteCatalogStore {
    fn browse(&self, query: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        if !query.search.is_empty() {
            return Err(CatalogError::TextSearchRequiresIndex);
        }
        let facets = if query.offset == 0 && query.month.is_none() {
            self.facets()?
        } else {
            CatalogFacets::default()
        };
        self.with_connection(|connection| {
            let total = count_works(connection, query)?;
            let unfiltered_total = count_unfiltered_scope(connection, query)?;
            let items = browse_works(connection, query)?;
            let day_buckets = read_day_buckets(connection, query)?;
            let categories = facets.categories.clone();
            let tags = facets.genres.clone();
            let snapshot = read_snapshot(connection)?;

            Ok(CatalogPage {
                has_more: query.offset + items.len() < total,
                items,
                total,
                unfiltered_total,
                limit: query.limit,
                offset: query.offset,
                categories,
                tags,
                facets,
                day_buckets,
                snapshot,
            })
        })
    }

    fn context(&self, query: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        let key = format!("{query:?}");
        if let Some(context) = self
            .contexts
            .lock()
            .ok()
            .and_then(|contexts| contexts.get(&key).cloned())
        {
            return Ok(context);
        }
        let context = self.with_connection(|connection| read_catalog_context(connection, query))?;
        if let Ok(mut contexts) = self.contexts.lock() {
            if contexts.len() >= CONTEXT_CACHE_CAPACITY {
                contexts.clear();
            }
            contexts.insert(key, context.clone());
        }
        Ok(context)
    }

    fn facets(&self) -> Result<CatalogFacets, CatalogError> {
        let mut cached = self.facets.lock().map_err(CatalogError::persistence)?;
        if let Some(facets) = cached.as_ref() {
            return Ok(facets.clone());
        }
        let facets = self.with_connection(read_facets)?;
        cached.replace(facets.clone());
        Ok(facets)
    }

    fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        self.with_connection(|connection| read_work_detail(connection, code))
    }

    fn read_works(&self, codes: &[String]) -> Result<Vec<CatalogWork>, CatalogError> {
        self.with_connection(|connection| read_works_by_code(connection, codes))
    }

    fn read_rom_contents(
        &self,
        work_code: &str,
        rom_position: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        self.with_connection(|connection| read_rom_contents(connection, work_code, rom_position))
    }
}

impl WorkRelationReader for SqliteCatalogStore {
    fn read_work_relations(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogRelation>, CatalogError> {
        self.with_connection(|connection| read_work_relations(connection, work_codes))
    }
}

impl CatalogRecommendationReader for SqliteCatalogStore {
    fn read_recommendation_candidates(
        &self,
        work_code: &str,
        same_circle_limit: usize,
        similar_limit: usize,
    ) -> Result<Option<RecommendationCandidatePool>, CatalogError> {
        self.with_connection(|connection| {
            read_recommendation_candidate_pool(
                connection,
                work_code,
                same_circle_limit,
                similar_limit,
            )
        })
    }
}

impl CatalogIndexSource for SqliteCatalogStore {
    fn snapshot(&self) -> Result<CatalogSnapshot, SearchError> {
        self.with_connection(read_snapshot)
            .map_err(SearchError::source)
    }

    fn read_search_batch(
        &self,
        after_work_code: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CatalogSearchDocument>, SearchError> {
        self.with_connection(|connection| {
            read_search_documents(connection, after_work_code.unwrap_or_default(), limit)
        })
        .map_err(SearchError::source)
    }

    fn catalog_fields(&self) -> Result<SearchCatalogFields, SearchError> {
        self.with_connection(read_search_catalog_fields)
            .map_err(SearchError::source)
    }
}

impl CatalogIdentityReader for SqliteCatalogStore {
    fn read_works_by_codes(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        self.with_connection(|connection| read_works_by_code(connection, work_codes))
            .map_err(CatalogIdentityError::persistence)
    }

    fn resolve_archive_hash(
        &self,
        hash: &ArchiveHash,
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        self.with_connection(|connection| read_works_by_archive_hash(connection, hash))
            .map_err(CatalogIdentityError::persistence)
    }

    fn find_archive_candidates_by_size(
        &self,
        size: &str,
        limit: usize,
    ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
        self.with_connection(|connection| read_archive_candidates_by_size(connection, size, limit))
            .map_err(CatalogIdentityError::persistence)
    }
}

fn replace_fixture_if_needed(
    connection: &mut Connection,
    fixture: &CatalogFixture,
) -> rusqlite::Result<()> {
    let current_snapshot = connection
        .query_row(
            "SELECT snapshot_id FROM catalog_snapshot WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if current_snapshot.as_deref() == Some(&fixture.snapshot_id) {
        return Ok(());
    }

    let transaction = connection.transaction()?;
    for statement in [
        "DELETE FROM catalog_work",
        "DELETE FROM catalog_relation_type",
        "DELETE FROM catalog_file_format",
        "DELETE FROM catalog_language",
        "DELETE FROM catalog_miscellany",
        "DELETE FROM catalog_circle",
        "DELETE FROM catalog_voice_actor",
        "DELETE FROM catalog_category",
        "DELETE FROM catalog_tag",
        "DELETE FROM catalog_snapshot",
    ] {
        transaction.execute(statement, [])?;
    }

    for work in &fixture.works {
        insert_work(&transaction, work)?;
    }
    for relation in &fixture.relations {
        transaction.execute(
            "INSERT INTO catalog_relation_type (relation_type_code, label)
             VALUES (?1, ?2)
             ON CONFLICT(relation_type_code) DO UPDATE SET label = excluded.label",
            params![relation.relation_type_code, relation.relation_type_label],
        )?;
        transaction.execute(
            "INSERT INTO catalog_work_relation
             (parent_work_code, child_work_code, relation_type_code)
             VALUES (?1, ?2, ?3)",
            params![
                relation.parent_work_code,
                relation.child_work_code,
                relation.relation_type_code
            ],
        )?;
    }
    for rom in &fixture.rom_contents {
        insert_rom_contents(&transaction, rom)?;
    }

    let real_works = fixture
        .works
        .iter()
        .filter(|work| !work.work.synthetic)
        .count();
    let synthetic_works = fixture.works.len() - real_works;
    transaction.execute(
        "INSERT INTO catalog_snapshot
         (singleton, snapshot_id, schema_version, real_work_count, synthetic_work_count, imported_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)",
        params![
            fixture.snapshot_id,
            i64::from(fixture.schema_version),
            real_works as i64,
            synthetic_works as i64,
            database::now_rfc3339(),
        ],
    )?;
    transaction.commit()
}

fn insert_rom_contents(
    transaction: &Transaction<'_>,
    fixture: &dla_catalog::CatalogRomContentsFixture,
) -> rusqlite::Result<()> {
    let contents = &fixture.contents;
    transaction.execute(
        "INSERT INTO catalog_rom_content_scan
         (work_code, rom_position, status, archive_format, entry_count,
          total_uncompressed_size, truncated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            fixture.work_code,
            fixture.rom_position as i64,
            contents.status,
            contents.archive_format,
            contents.entry_count.map(|count| count as i64),
            contents.total_uncompressed_size,
            contents.truncated,
        ],
    )?;
    for entry in &contents.entries {
        transaction.execute(
            "INSERT INTO catalog_rom_content_entry
             (work_code, rom_position, entry_index, path, extension, is_directory,
              size, crc32, md5, sha1, sha256, hash_status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                fixture.work_code,
                fixture.rom_position as i64,
                entry.entry_index as i64,
                entry.path,
                entry.extension,
                entry.is_directory,
                entry.size,
                entry.crc32,
                entry.md5,
                entry.sha1,
                entry.sha256,
                entry.hash_status,
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn insert_work(
    transaction: &Connection,
    detail: &CatalogWorkDetail,
) -> rusqlite::Result<()> {
    let work = &detail.work;
    let main_image_urls = serde_json::to_string(&work.main_image_urls)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let thumbnail_urls = serde_json::to_string(&work.thumbnail_urls)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let sample_image_urls = serde_json::to_string(&detail.sample_image_urls)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let rating_rankings = serde_json::to_string(
        &detail
            .rating
            .as_ref()
            .map(|rating| rating.rankings.as_slice())
            .unwrap_or_default(),
    )
    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    transaction.execute(
        "INSERT INTO catalog_work
         (work_code, source_code, title, title_english, added_date, release_date, updated_date, age_rating, release_type, main_image_urls, thumbnail_urls, is_synthetic, sample_image_urls, rating_score, rating_count, total_sales, rating_rankings)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            work.code,
            work.source_code,
            work.title,
            work.title_english,
            work.added_date,
            work.release_date,
            work.updated_date,
            work.age_rating,
            work.release_type,
            main_image_urls,
            thumbnail_urls,
            work.synthetic,
            sample_image_urls,
            detail.rating.as_ref().map(|rating| rating.score),
            detail
                .rating
                .as_ref()
                .and_then(|rating| rating.rating_count)
                .map(|count| count as i64),
            detail
                .rating
                .as_ref()
                .and_then(|rating| rating.total_sales)
                .map(|count| count as i64),
            rating_rankings,
        ],
    )?;

    for (position, circle) in work.circles.iter().enumerate() {
        let circle_id = upsert_named_reference(
            transaction,
            "catalog_circle",
            "circle_id",
            &circle.name,
            &circle.name_english,
        )?;
        transaction.execute(
            "INSERT INTO catalog_work_circle (work_code, circle_id, position) VALUES (?1, ?2, ?3)",
            params![work.code, circle_id, position as i64],
        )?;
    }

    for (position, category) in work.categories.iter().enumerate() {
        transaction.execute(
            "INSERT INTO catalog_category (category_code, name, name_english)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(category_code) DO NOTHING",
            params![category.code, category.name, category.name_english],
        )?;
        transaction.execute(
            "INSERT INTO catalog_work_category (work_code, category_code, position) VALUES (?1, ?2, ?3)",
            params![work.code, category.code, position as i64],
        )?;
    }

    for (position, tag) in work.tags.iter().enumerate() {
        let tag_id = upsert_named_reference(
            transaction,
            "catalog_tag",
            "tag_id",
            &tag.name,
            &tag.name_english,
        )?;
        transaction.execute(
            "INSERT INTO catalog_work_tag (work_code, tag_id, position) VALUES (?1, ?2, ?3)",
            params![work.code, tag_id, position as i64],
        )?;
    }

    insert_categories(
        transaction,
        &work.code,
        "catalog_file_format",
        "file_format_code",
        "catalog_work_file_format",
        &detail.file_formats,
    )?;
    insert_categories(
        transaction,
        &work.code,
        "catalog_language",
        "language_code",
        "catalog_work_language",
        &detail.supported_languages,
    )?;
    insert_categories(
        transaction,
        &work.code,
        "catalog_miscellany",
        "miscellany_code",
        "catalog_work_miscellany",
        &detail.miscellanies,
    )?;

    for (position, rom) in detail.roms.iter().enumerate() {
        transaction.execute(
            "INSERT INTO catalog_rom
             (work_code, position, name, size, crc, md5, sha1, sha256, file_count, update_date, version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                work.code,
                position as i64,
                rom.name,
                rom.size,
                rom.crc,
                rom.md5,
                rom.sha1,
                rom.sha256,
                rom.file_count.map(|count| count as i64),
                rom.update_date,
                rom.version,
            ],
        )?;
    }

    Ok(())
}

fn insert_categories(
    transaction: &Connection,
    work_code: &str,
    value_table: &str,
    code_column: &str,
    join_table: &str,
    values: &[Category],
) -> rusqlite::Result<()> {
    for (position, value) in values.iter().enumerate() {
        transaction.execute(
            &format!(
                "INSERT INTO {value_table} ({code_column}, name, name_english)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT({code_column}) DO UPDATE SET
                     name = excluded.name,
                     name_english = excluded.name_english"
            ),
            params![value.code, value.name, value.name_english],
        )?;
        transaction.execute(
            &format!(
                "INSERT INTO {join_table} (work_code, {code_column}, position)
                 VALUES (?1, ?2, ?3)"
            ),
            params![work_code, value.code, position as i64],
        )?;
    }
    Ok(())
}

fn upsert_named_reference(
    transaction: &Connection,
    table: &str,
    id_column: &str,
    name: &str,
    name_english: &str,
) -> rusqlite::Result<i64> {
    transaction.execute(
        &format!(
            "INSERT INTO {table} (name, name_english) VALUES (?1, ?2) ON CONFLICT(name, name_english) DO NOTHING"
        ),
        params![name, name_english],
    )?;
    transaction.query_row(
        &format!("SELECT {id_column} FROM {table} WHERE name = ?1 AND name_english = ?2"),
        params![name, name_english],
        |row| row.get(0),
    )
}

fn count_works(connection: &Connection, query: &CatalogQuery) -> rusqlite::Result<usize> {
    let predicate = build_predicate(query);
    connection.query_row(
        &format!(
            "SELECT count(*) FROM catalog_work work WHERE {}",
            predicate.sql
        ),
        params_from_iter(predicate.values.iter()),
        |row| row.get::<_, i64>(0).map(|value| value as usize),
    )
}

fn count_unfiltered_scope(
    connection: &Connection,
    query: &CatalogQuery,
) -> rusqlite::Result<usize> {
    if query.month.is_none() {
        return count_works(connection, query);
    }
    let predicate = build_scoped_predicate(
        &CatalogFacetFilters::default(),
        query.timeline,
        query.month.as_ref(),
        query.day.as_ref(),
    );
    connection.query_row(
        &format!(
            "SELECT count(*) FROM catalog_work work WHERE {}",
            predicate.sql
        ),
        params_from_iter(predicate.values.iter()),
        |row| row.get::<_, i64>(0).map(|value| value as usize),
    )
}

fn browse_works(
    connection: &Connection,
    query: &CatalogQuery,
) -> rusqlite::Result<Vec<CatalogWork>> {
    let mut predicate = build_predicate(query);
    predicate.values.push(Value::Integer(query.limit as i64));
    predicate.values.push(Value::Integer(query.offset as i64));
    let sql = format!(
        "{}
         WHERE {}
         ORDER BY {}
         LIMIT ? OFFSET ?",
        work_select(),
        predicate.sql,
        sort_expression(&query.sort, query.timeline, query.month.is_some()),
    );
    let mut statement = connection.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(predicate.values.iter()), scan_work)?;
    rows.collect()
}

fn read_catalog_context(
    connection: &Connection,
    query: &CatalogContextQuery,
) -> rusqlite::Result<CatalogContext> {
    let column = query.timeline.date_column();
    let on_timeline = match query.timeline.membership() {
        Some(membership) => format!("work.is_synthetic = 0 AND {column} <> '' AND {membership}"),
        None => format!("work.is_synthetic = 0 AND {column} <> ''"),
    };
    let (min_month, max_month) = connection.query_row(
        &format!(
            "SELECT COALESCE(min(substr({column}, 1, 7)), ''),
                    COALESCE(max(substr({column}, 1, 7)), '')
             FROM catalog_work work
             WHERE {on_timeline}"
        ),
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;

    let mut predicate = build_facet_predicate(&query.facets);
    predicate.sql.push_str(&format!(" AND {on_timeline}"));
    let mut statement = connection.prepare_cached(&format!(
        "SELECT substr({column}, 1, 7), count(*)
         FROM catalog_work work
         WHERE {}
         GROUP BY substr({column}, 1, 7)
         ORDER BY substr({column}, 1, 7)",
        predicate.sql
    ))?;
    let months = statement
        .query_map(params_from_iter(predicate.values.iter()), |row| {
            Ok(CatalogMonthBucket {
                month: row.get(0)?,
                count: row.get::<_, i64>(1)? as usize,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let default_month = max_month.clone();

    Ok(CatalogContext {
        min_month,
        max_month,
        default_month,
        months,
        snapshot: read_snapshot(connection)?,
    })
}

fn read_day_buckets(
    connection: &Connection,
    query: &CatalogQuery,
) -> rusqlite::Result<Vec<CatalogDayBucket>> {
    let Some(month) = query.month.as_ref() else {
        return Ok(Vec::new());
    };
    if query.day.is_some() {
        return Ok(Vec::new());
    }
    let predicate = build_predicate(query);
    let column = query.timeline.date_column();
    let mut statement = connection.prepare_cached(&format!(
        "SELECT substr({column}, 1, 10), count(*)
         FROM catalog_work work
         WHERE {}
         GROUP BY substr({column}, 1, 10)
         ORDER BY substr({column}, 1, 10)",
        predicate.sql
    ))?;
    let counts = statement
        .query_map(params_from_iter(predicate.values.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })?
        .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
    Ok((1..=month.days())
        .map(|day| {
            let date = month.day(day);
            CatalogDayBucket {
                count: counts.get(&date).copied().unwrap_or(0),
                day: date,
            }
        })
        .collect())
}

fn read_work(connection: &Connection, code: &str) -> rusqlite::Result<Option<CatalogWork>> {
    connection
        .query_row(
            &format!("{} WHERE work.work_code = ?1 COLLATE NOCASE", work_select()),
            params![code],
            scan_work,
        )
        .optional()
}

fn read_works_by_code(
    connection: &Connection,
    work_codes: &[String],
) -> rusqlite::Result<Vec<CatalogWork>> {
    if work_codes.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "{} WHERE work.work_code COLLATE NOCASE IN ({})",
        work_select(),
        placeholders(work_codes.len())
    );
    let mut statement = connection.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(work_codes.iter()), scan_work)?;
    rows.collect()
}

fn read_works_by_archive_hash(
    connection: &Connection,
    hash: &ArchiveHash,
) -> rusqlite::Result<Vec<CatalogWork>> {
    let hash_column = match hash.algorithm {
        ArchiveHashAlgorithm::Md5 => "md5",
        ArchiveHashAlgorithm::Sha1 => "sha1",
        ArchiveHashAlgorithm::Sha256 => "sha256",
    };
    let mut statement = connection.prepare_cached(&format!(
        "SELECT DISTINCT work_code
         FROM catalog_rom
         WHERE {hash_column} = ?1 COLLATE NOCASE
         ORDER BY work_code COLLATE NOCASE"
    ))?;
    let work_codes = statement
        .query_map(params![hash.digest], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    read_works_by_code(connection, &work_codes)
}

fn read_archive_candidates_by_size(
    connection: &Connection,
    size: &str,
    limit: usize,
) -> rusqlite::Result<Vec<CatalogArchiveIdentity>> {
    let limit = i64::try_from(limit)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let mut statement = connection.prepare_cached(
        "SELECT work_code, position, name, size, md5, sha1, sha256
         FROM catalog_rom
         WHERE size = ?1
         ORDER BY work_code COLLATE NOCASE, position
         LIMIT ?2",
    )?;
    let rows = statement.query_map(params![size, limit], |row| {
        Ok(CatalogArchiveIdentity {
            work_code: row.get(0)?,
            rom_position: row.get::<_, i64>(1)? as usize,
            name: row.get(2)?,
            size: row.get(3)?,
            md5: row.get(4)?,
            sha1: row.get(5)?,
            sha256: row.get(6)?,
        })
    })?;
    rows.collect()
}

fn read_work_detail(
    connection: &Connection,
    code: &str,
) -> rusqlite::Result<Option<CatalogWorkDetail>> {
    let Some(work) = read_work(connection, code)? else {
        return Ok(None);
    };
    let (sample_image_urls, rating_score, rating_count, total_sales, rating_rankings) = connection
        .query_row(
            "SELECT sample_image_urls, rating_score, rating_count, total_sales, rating_rankings
             FROM catalog_work
             WHERE work_code = ?1 COLLATE NOCASE",
            params![work.code],
            |row| {
                Ok((
                    decode_json::<Vec<String>>(row.get(0)?, 0)?,
                    row.get::<_, Option<f64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    decode_json::<Vec<CatalogRanking>>(row.get(4)?, 4)?,
                ))
            },
        )?;
    let rating = rating_score.map(|score| CatalogRating {
        score,
        rating_count: rating_count.map(|count| count as u64),
        total_sales: total_sales.map(|count| count as u64),
        rankings: rating_rankings,
    });
    let (descriptions_included, description_versions) = connection.query_row(
        "SELECT
           EXISTS(SELECT 1 FROM catalog_field_presence WHERE field_id = 'work.descriptions'),
           (SELECT description_versions FROM catalog_work_enrichment WHERE work_code = ?1)",
        params![work.code],
        |row| {
            let included = row.get::<_, bool>(0)?;
            let versions = row
                .get::<_, Option<String>>(1)?
                .map(|value| decode_json::<Vec<CatalogDescriptionVersion>>(value, 1))
                .transpose()?
                .unwrap_or_default();
            Ok((included, versions))
        },
    )?;

    Ok(Some(CatalogWorkDetail {
        file_formats: read_categories(
            connection,
            "catalog_work_file_format",
            "catalog_file_format",
            "file_format_code",
            &work.code,
        )?,
        supported_languages: read_categories(
            connection,
            "catalog_work_language",
            "catalog_language",
            "language_code",
            &work.code,
        )?,
        miscellanies: read_categories(
            connection,
            "catalog_work_miscellany",
            "catalog_miscellany",
            "miscellany_code",
            &work.code,
        )?,
        voice_actors: read_voice_actors(connection, &work.code)?,
        roms: read_roms(connection, &work.code)?,
        related_works: read_related_works(connection, &work.code)?,
        sample_image_urls,
        rating,
        descriptions: CatalogDescriptions {
            included: descriptions_included,
            versions: description_versions,
        },
        work,
    }))
}

const SAME_CIRCLE_RECOMMENDATION_SQL: &str = "WITH anchor_circles AS (
         SELECT circle_id
         FROM catalog_work_circle
         WHERE work_code = ?1
     )
     SELECT candidate.work_code
     FROM anchor_circles
     JOIN catalog_work_circle candidate USING (circle_id)
     JOIN catalog_work work ON work.work_code = candidate.work_code
     WHERE candidate.work_code <> ?1
     GROUP BY candidate.work_code
     ORDER BY work.release_date DESC, candidate.work_code ASC
     LIMIT ?2";

// Dates are read only for works that can still take a place. Every work level
// with the last place stays until then, because the date and the work code
// decide between them.
const SIMILAR_RECOMMENDATION_SQL: &str = "WITH candidate_signal(work_code, weight) AS (
         SELECT candidate.work_code, 8
         FROM catalog_work_tag anchor
         JOIN catalog_work_tag candidate USING (tag_id)
         WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
         UNION ALL
         SELECT candidate.work_code, 5
         FROM catalog_work_category anchor
         JOIN catalog_work_category candidate USING (category_code)
         WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
         UNION ALL
         SELECT candidate.work_code, 2
         FROM catalog_work_miscellany anchor
         JOIN catalog_work_miscellany candidate USING (miscellany_code)
         WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
         UNION ALL
         SELECT candidate.work_code, 1
         FROM catalog_work_file_format anchor
         JOIN catalog_work_file_format candidate USING (file_format_code)
         WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
         UNION ALL
         SELECT candidate.work_code, 1
         FROM catalog_work_language anchor
         JOIN catalog_work_language candidate USING (language_code)
         WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
     ),
     total AS MATERIALIZED (
         SELECT work_code, sum(weight) AS score
         FROM candidate_signal
         GROUP BY work_code
     ),
     allowed AS MATERIALIZED (
         SELECT work_code, score
         FROM total
         WHERE work_code NOT IN (
             SELECT candidate_circle.work_code
             FROM catalog_work_circle anchor_circle
             JOIN catalog_work_circle candidate_circle USING (circle_id)
             WHERE anchor_circle.work_code = ?1
         )
     ),
     last_place AS (
         SELECT min(score) AS score
         FROM (SELECT score FROM allowed ORDER BY score DESC LIMIT ?2)
     )
     SELECT allowed.work_code
     FROM allowed
     JOIN catalog_work work ON work.work_code = allowed.work_code
     WHERE allowed.score >= (SELECT score FROM last_place)
     ORDER BY allowed.score DESC, work.release_date DESC, allowed.work_code ASC
     LIMIT ?2";

fn read_recommendation_candidate_pool(
    connection: &Connection,
    work_code: &str,
    same_circle_limit: usize,
    similar_limit: usize,
) -> rusqlite::Result<Option<RecommendationCandidatePool>> {
    let Some(anchor) = read_work_detail(connection, work_code)? else {
        return Ok(None);
    };
    let same_circle_codes = read_recommendation_candidate_codes(
        connection,
        SAME_CIRCLE_RECOMMENDATION_SQL,
        &anchor.work.code,
        same_circle_limit,
    )?;
    let similar_codes = read_recommendation_candidate_codes(
        connection,
        SIMILAR_RECOMMENDATION_SQL,
        &anchor.work.code,
        similar_limit,
    )?;
    let snapshot = read_snapshot(connection)?;
    Ok(Some(RecommendationCandidatePool {
        same_circle: hydrate_recommendation_candidates(connection, &same_circle_codes)?,
        similar: hydrate_recommendation_candidates(connection, &similar_codes)?,
        tag_frequencies: read_anchor_tag_frequencies(connection, &anchor.work.code)?,
        catalog_size: snapshot.real_works + snapshot.synthetic_works,
        anchor,
    }))
}

fn read_recommendation_candidate_codes(
    connection: &Connection,
    sql: &str,
    work_code: &str,
    limit: usize,
) -> rusqlite::Result<Vec<String>> {
    let limit = i64::try_from(limit)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let mut statement = connection.prepare_cached(sql)?;
    let rows = statement.query_map(params![work_code, limit], |row| row.get(0))?;
    rows.collect()
}

fn hydrate_recommendation_candidates(
    connection: &Connection,
    work_codes: &[String],
) -> rusqlite::Result<Vec<RecommendationCandidate>> {
    if work_codes.is_empty() {
        return Ok(Vec::new());
    }
    let mut works = read_works_by_code(connection, work_codes)?
        .into_iter()
        .map(|work| (work.code.to_lowercase(), work))
        .collect::<HashMap<_, _>>();
    let mut file_formats = read_candidate_categories(
        connection,
        "catalog_work_file_format",
        "catalog_file_format",
        "file_format_code",
        work_codes,
    )?;
    let mut supported_languages = read_candidate_categories(
        connection,
        "catalog_work_language",
        "catalog_language",
        "language_code",
        work_codes,
    )?;
    let mut miscellanies = read_candidate_categories(
        connection,
        "catalog_work_miscellany",
        "catalog_miscellany",
        "miscellany_code",
        work_codes,
    )?;

    Ok(work_codes
        .iter()
        .filter_map(|work_code| {
            let key = work_code.to_lowercase();
            Some(RecommendationCandidate {
                work: works.remove(&key)?,
                file_formats: file_formats.remove(&key).unwrap_or_default(),
                supported_languages: supported_languages.remove(&key).unwrap_or_default(),
                miscellanies: miscellanies.remove(&key).unwrap_or_default(),
            })
        })
        .collect())
}

fn read_candidate_categories(
    connection: &Connection,
    join_table: &str,
    value_table: &str,
    code_column: &str,
    work_codes: &[String],
) -> rusqlite::Result<HashMap<String, Vec<Category>>> {
    let sql = format!(
        "SELECT work_value.work_code, value.{code_column}, value.name, value.name_english
         FROM {join_table} work_value
         JOIN {value_table} value USING ({code_column})
         WHERE work_value.work_code IN ({})
         ORDER BY work_value.work_code, work_value.position",
        placeholders(work_codes.len())
    );
    let mut statement = connection.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(work_codes.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            Category {
                code: row.get(1)?,
                name: row.get(2)?,
                name_english: row.get(3)?,
            },
        ))
    })?;
    let mut categories = HashMap::<String, Vec<Category>>::new();
    for row in rows {
        let (work_code, category) = row?;
        categories
            .entry(work_code.to_lowercase())
            .or_default()
            .push(category);
    }
    Ok(categories)
}

fn read_anchor_tag_frequencies(
    connection: &Connection,
    work_code: &str,
) -> rusqlite::Result<Vec<RecommendationFacetFrequency>> {
    let mut statement = connection.prepare_cached(
        "SELECT tag.name, count(candidate.work_code)
         FROM catalog_work_tag anchor
         JOIN catalog_tag tag USING (tag_id)
         JOIN catalog_work_tag candidate USING (tag_id)
         WHERE anchor.work_code = ?1
         GROUP BY tag.tag_id, tag.name
         ORDER BY tag.name",
    )?;
    let rows = statement.query_map(params![work_code], |row| {
        Ok(RecommendationFacetFrequency {
            key: row.get(0)?,
            count: row.get::<_, i64>(1)? as usize,
        })
    })?;
    rows.collect()
}

fn read_categories(
    connection: &Connection,
    join_table: &str,
    value_table: &str,
    code_column: &str,
    work_code: &str,
) -> rusqlite::Result<Vec<Category>> {
    let sql = format!(
        "SELECT value.{code_column}, value.name, value.name_english
         FROM {join_table} work_value
         JOIN {value_table} value USING ({code_column})
         WHERE work_value.work_code = ?1
         ORDER BY work_value.position"
    );
    let mut statement = connection.prepare_cached(&sql)?;
    let rows = statement.query_map(params![work_code], |row| {
        Ok(Category {
            code: row.get(0)?,
            name: row.get(1)?,
            name_english: row.get(2)?,
        })
    })?;
    rows.collect()
}

fn read_voice_actors(connection: &Connection, work_code: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = connection.prepare_cached(
        "SELECT actor.name
         FROM catalog_work_voice_actor credit
         JOIN catalog_voice_actor actor USING (voice_actor_id)
         WHERE credit.work_code = ?1
         ORDER BY credit.position",
    )?;
    let rows = statement.query_map(params![work_code], |row| row.get(0))?;
    rows.collect()
}

fn read_roms(connection: &Connection, work_code: &str) -> rusqlite::Result<Vec<CatalogRom>> {
    let mut statement = connection.prepare_cached(
        "SELECT name, size, crc, md5, sha1, sha256, file_count, update_date, version
         FROM catalog_rom
         WHERE work_code = ?1
         ORDER BY position",
    )?;
    let rows = statement.query_map(params![work_code], |row| {
        Ok(CatalogRom {
            name: row.get(0)?,
            size: row.get(1)?,
            crc: row.get(2)?,
            md5: row.get(3)?,
            sha1: row.get(4)?,
            sha256: row.get(5)?,
            file_count: row.get::<_, Option<i64>>(6)?.map(|count| count as u64),
            update_date: row.get(7)?,
            version: row.get(8)?,
        })
    })?;
    rows.collect()
}

fn read_rom_contents(
    connection: &Connection,
    work_code: &str,
    rom_position: usize,
) -> rusqlite::Result<Option<CatalogRomContents>> {
    let scan = connection
        .query_row(
            "SELECT status, archive_format, entry_count, total_uncompressed_size, truncated
             FROM catalog_rom_content_scan
             WHERE work_code = ?1 AND rom_position = ?2",
            params![work_code, rom_position as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((status, archive_format, entry_count, total_uncompressed_size, truncated)) = scan
    else {
        return Ok(None);
    };
    let mut statement = connection.prepare_cached(
        "SELECT entry_index, path, extension, is_directory, size, crc32, md5, sha1, sha256,
                hash_status
         FROM catalog_rom_content_entry
         WHERE work_code = ?1 AND rom_position = ?2
         ORDER BY entry_index",
    )?;
    let rows = statement.query_map(params![work_code, rom_position as i64], |row| {
        Ok(CatalogRomEntry {
            entry_index: row.get::<_, i64>(0)? as u64,
            path: row.get(1)?,
            extension: row.get(2)?,
            is_directory: row.get(3)?,
            size: row.get(4)?,
            crc32: row.get(5)?,
            md5: row.get(6)?,
            sha1: row.get(7)?,
            sha256: row.get(8)?,
            hash_status: row.get(9)?,
        })
    })?;
    let entries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(CatalogRomContents {
        status,
        archive_format,
        entry_count: entry_count.map(|count| count as u64),
        total_uncompressed_size,
        truncated,
        entries,
    }))
}

fn read_related_works(
    connection: &Connection,
    work_code: &str,
) -> rusqlite::Result<Vec<CatalogRelatedWork>> {
    let mut statement = connection.prepare_cached(
        "SELECT related.work_code, related.title, related.title_english,
                relation.relation_type_code, relation_type.label,
                relation.direction, related.thumbnail_urls
         FROM (
             SELECT child_work_code AS related_code, relation_type_code,
                    'parent' AS direction, 1 AS direction_order
             FROM catalog_work_relation
             WHERE parent_work_code = ?1
             UNION ALL
             SELECT parent_work_code, relation_type_code,
                    'child' AS direction, 0 AS direction_order
             FROM catalog_work_relation
             WHERE child_work_code = ?1
             UNION ALL
             SELECT sibling.child_work_code, sibling.relation_type_code,
                    'sibling' AS direction, 2 AS direction_order
             FROM catalog_work_relation mine
             JOIN catalog_work_relation sibling
               ON sibling.parent_work_code = mine.parent_work_code
              AND sibling.child_work_code <> mine.child_work_code
             WHERE mine.child_work_code = ?1
         ) relation
         JOIN catalog_work related ON related.work_code = relation.related_code
         JOIN catalog_relation_type relation_type
           ON relation_type.relation_type_code = relation.relation_type_code
         ORDER BY relation.direction_order, relation_type.label, related.work_code",
    )?;
    let rows = statement.query_map(params![work_code], |row| {
        let direction = match row.get::<_, String>(5)?.as_str() {
            "child" => CatalogRelationDirection::Child,
            "sibling" => CatalogRelationDirection::Sibling,
            _ => CatalogRelationDirection::Parent,
        };
        Ok(CatalogRelatedWork {
            code: row.get(0)?,
            title: row.get(1)?,
            title_english: row.get(2)?,
            relation_type_code: row.get(3)?,
            relation_type_label: row.get(4)?,
            direction,
            thumbnail_urls: decode_json(row.get(6)?, 6)?,
        })
    })?;
    let mut seen = std::collections::HashSet::new();
    let mut related = Vec::new();
    for row in rows {
        let item = row?;
        if seen.insert(item.code.to_lowercase()) {
            related.push(item);
        }
    }
    Ok(related)
}

fn read_work_relations(
    connection: &Connection,
    work_codes: &[String],
) -> rusqlite::Result<Vec<CatalogRelation>> {
    if work_codes.is_empty() {
        return Ok(Vec::new());
    }
    let codes = (1..=work_codes.len())
        .map(|position| format!("?{position}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut statement = connection.prepare(&format!(
        "SELECT relation.parent_work_code, relation.child_work_code,
                relation.relation_type_code, COALESCE(relation_type.label, '')
         FROM catalog_work_relation relation
         LEFT JOIN catalog_relation_type relation_type
           ON relation_type.relation_type_code = relation.relation_type_code
         WHERE relation.parent_work_code COLLATE NOCASE IN ({codes})
            OR relation.child_work_code COLLATE NOCASE IN ({codes})
         ORDER BY relation.parent_work_code, relation.child_work_code,
                  relation.relation_type_code"
    ))?;
    let rows = statement.query_map(params_from_iter(work_codes.iter()), |row| {
        Ok(CatalogRelation {
            parent_work_code: row.get(0)?,
            child_work_code: row.get(1)?,
            relation_type_code: row.get(2)?,
            relation_type_label: row.get(3)?,
        })
    })?;
    rows.collect()
}

/// Ordered JSON arrays of a work's circles, categories, and tags, shared by
/// the browse projection and the search-document export so both agree.
const WORK_CIRCLES_JSON: &str = "COALESCE((
                SELECT json_group_array(json_object('name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT circle.name, circle.name_english
                    FROM catalog_work_circle work_circle
                    JOIN catalog_circle circle USING (circle_id)
                    WHERE work_circle.work_code = work.work_code
                    ORDER BY work_circle.position
                ) ordered
            ), '[]')";
const WORK_CATEGORIES_JSON: &str = "COALESCE((
                SELECT json_group_array(json_object('code', ordered.category_code, 'name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT category.category_code, category.name, category.name_english
                    FROM catalog_work_category work_category
                    JOIN catalog_category category USING (category_code)
                    WHERE work_category.work_code = work.work_code
                    ORDER BY work_category.position
                ) ordered
            ), '[]')";
const WORK_TAGS_JSON: &str = "COALESCE((
                SELECT json_group_array(json_object('name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT tag.name, tag.name_english
                    FROM catalog_work_tag work_tag
                    JOIN catalog_tag tag USING (tag_id)
                    WHERE work_tag.work_code = work.work_code
                    ORDER BY work_tag.position
                ) ordered
            ), '[]')";

fn work_select() -> String {
    format!(
        "SELECT
            work.work_code,
            work.source_code,
            work.title,
            work.title_english,
            work.added_date,
            work.release_date,
            work.updated_date,
            work.age_rating,
            work.release_type,
            work.main_image_urls,
            work.thumbnail_urls,
            work.is_synthetic,
            {WORK_CIRCLES_JSON},
            {WORK_CATEGORIES_JSON},
            {WORK_TAGS_JSON},
            (
                SELECT max(rom.update_date)
                FROM catalog_rom rom
                WHERE rom.work_code = work.work_code AND rom.update_date <> ''
            ),
            (
                SELECT rom.version
                FROM catalog_rom rom
                WHERE rom.work_code = work.work_code AND rom.update_date <> ''
                ORDER BY rom.update_date DESC,
                         rom.version GLOB '*[0-9].[0-9]*' DESC,
                         rom.version DESC
                LIMIT 1
            )
         FROM catalog_work work
         LEFT JOIN catalog_work_enrichment enrichment
           ON enrichment.work_code = work.work_code"
    )
}

fn scan_work(row: &Row<'_>) -> rusqlite::Result<CatalogWork> {
    let main_image_urls = decode_json::<Vec<String>>(row.get(9)?, 9)?;
    let thumbnail_urls = decode_json::<Vec<String>>(row.get(10)?, 10)?;
    let circles = decode_json::<Vec<NamedReference>>(row.get(12)?, 12)?;
    let categories = decode_json::<Vec<Category>>(row.get(13)?, 13)?;
    let tags = decode_json::<Vec<NamedReference>>(row.get(14)?, 14)?;
    let latest_update_date: Option<String> = row.get(15)?;
    let latest_version: Option<String> = row.get(16)?;
    Ok(CatalogWork {
        code: row.get(0)?,
        source_code: row.get(1)?,
        title: row.get(2)?,
        title_english: row.get(3)?,
        added_date: row.get(4)?,
        release_date: row.get(5)?,
        updated_date: row.get(6)?,
        age_rating: row.get(7)?,
        release_type: row.get(8)?,
        main_image_urls,
        thumbnail_urls,
        circles,
        categories,
        tags,
        synthetic: row.get(11)?,
        latest_update: latest_update_date.map(|date| CatalogWorkUpdate::new(date, latest_version)),
    })
}

fn decode_json<T: serde::de::DeserializeOwned>(
    value: String,
    column: usize,
) -> rusqlite::Result<T> {
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error.into())
    })
}

/// Every value of each group with its works in the whole catalog. The filter
/// lists do not follow the chosen filters or the timeline (ADR 0104), so a
/// generation reads them once.
fn read_facets(connection: &Connection) -> rusqlite::Result<CatalogFacets> {
    Ok(CatalogFacets {
        ages: age_facets(connection)?,
        languages: association_facets(
            connection,
            "catalog_language",
            "catalog_work_language",
            "language_code",
            "language_code",
            "value.name_english",
        )?,
        categories: association_facets(
            connection,
            "catalog_category",
            "catalog_work_category",
            "category_code",
            "category_code",
            "value.name_english",
        )?,
        sites: site_facets(connection)?,
        genres: association_facets(
            connection,
            "catalog_tag",
            "catalog_work_tag",
            "tag_id",
            "name",
            "value.name_english",
        )?,
        file_types: association_facets(
            connection,
            "catalog_file_format",
            "catalog_work_file_format",
            "file_format_code",
            "file_format_code",
            "value.name_english",
        )?,
        miscellanies: association_facets(
            connection,
            "catalog_miscellany",
            "catalog_work_miscellany",
            "miscellany_code",
            "miscellany_code",
            "value.name_english",
        )?,
        drms: drm_facets(connection)?,
        circles: association_facets(
            connection,
            "catalog_circle",
            "catalog_work_circle",
            "circle_id",
            "name",
            "value.name_english",
        )?,
        // Voice actors are named only in Japanese, on every screen.
        voice_actors: association_facets(
            connection,
            "catalog_voice_actor",
            "catalog_work_voice_actor",
            "voice_actor_id",
            "name",
            "value.name",
        )?,
    })
}

fn age_facets(connection: &Connection) -> rusqlite::Result<Vec<CatalogFacet>> {
    let mut facets = scan_facets(
        connection,
        "SELECT age_rating, age_rating, age_rating, count(*)
         FROM catalog_work
         WHERE age_rating <> ''
         GROUP BY age_rating
         ORDER BY count(*) DESC, age_rating",
    )?;
    for facet in &mut facets {
        let label = match facet.key.as_str() {
            "all_ages" => "All Ages",
            "r15" => "R15",
            "r18" => "R18",
            value => value,
        };
        facet.label = label.to_owned();
        facet.label_english = label.to_owned();
    }
    Ok(facets)
}

fn association_facets(
    connection: &Connection,
    value_table: &str,
    join_table: &str,
    join_key: &str,
    filter_key: &str,
    label_english: &str,
) -> rusqlite::Result<Vec<CatalogFacet>> {
    // Each work has one row per value, so count(*) is the distinct work count.
    scan_facets(
        connection,
        &format!(
            "SELECT value.{filter_key}, value.name, {label_english}, count(*)
             FROM {value_table} value
             JOIN {join_table} work_value ON work_value.{join_key} = value.{join_key}
             GROUP BY value.{join_key}
             ORDER BY count(*) DESC, value.name COLLATE NOCASE, value.{filter_key}"
        ),
    )
}

/// A package may leave the site out (ADR 0011): such a work is counted under
/// no site. The narrow site index answers the counts without reading the wide
/// enrichment rows.
fn site_facets(connection: &Connection) -> rusqlite::Result<Vec<CatalogFacet>> {
    scan_facets(connection, SITE_FACETS)
}

const SITE_FACETS: &str = "SELECT min(site_name), min(site_name), min(site_name), count(*)
     FROM catalog_work_enrichment
     WHERE site_name <> ''
     GROUP BY site_name COLLATE NOCASE
     ORDER BY count(*) DESC, site_name COLLATE NOCASE";

/// A work lists no DRM, one or several; a package without `work.drm` lists
/// none (ADR 0104). The few works that list one are read through the partial
/// DRM index instead of the wide enrichment rows.
fn drm_facets(connection: &Connection) -> rusqlite::Result<Vec<CatalogFacet>> {
    scan_facets(connection, DRM_FACETS)
}

const DRM_FACETS: &str =
    "SELECT min(drm.value), min(drm.value), min(drm.value), count(DISTINCT listed.work_code)
     FROM catalog_work_enrichment listed, json_each(listed.drm_values) drm
     WHERE listed.drm_values <> '[]' AND drm.type = 'text' AND drm.value <> ''
     GROUP BY drm.value COLLATE NOCASE
     ORDER BY count(DISTINCT listed.work_code) DESC, drm.value COLLATE NOCASE";

fn scan_facets(connection: &Connection, sql: &str) -> rusqlite::Result<Vec<CatalogFacet>> {
    let mut statement = connection.prepare_cached(sql)?;
    let rows = statement.query_map([], |row| {
        Ok(CatalogFacet {
            key: row.get(0)?,
            label: row.get(1)?,
            label_english: row.get(2)?,
            count: row.get::<_, i64>(3)? as usize,
        })
    })?;
    rows.collect()
}

fn read_snapshot(connection: &Connection) -> rusqlite::Result<CatalogSnapshot> {
    connection.query_row(
        "SELECT snapshot_id, real_work_count, synthetic_work_count FROM catalog_snapshot WHERE singleton = 1",
        [],
        |row| {
            Ok(CatalogSnapshot {
                id: row.get(0)?,
                real_works: row.get::<_, i64>(1)? as usize,
                synthetic_works: row.get::<_, i64>(2)? as usize,
            })
        },
    )
}

fn read_search_documents(
    connection: &Connection,
    after_work_code: &str,
    limit: usize,
) -> rusqlite::Result<Vec<CatalogSearchDocument>> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT
            work.work_code,
            work.source_code,
            work.title,
            work.title_english,
            work.added_date,
            work.release_date,
            work.updated_date,
            work.age_rating,
            {WORK_CIRCLES_JSON},
            {WORK_CATEGORIES_JSON},
            {WORK_TAGS_JSON},
            COALESCE((
                SELECT json_group_array(json_object('code', ordered.file_format_code, 'name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT format.file_format_code, format.name, format.name_english
                    FROM catalog_work_file_format work_format
                    JOIN catalog_file_format format USING (file_format_code)
                    WHERE work_format.work_code = work.work_code
                    ORDER BY work_format.position
                ) ordered
            ), '[]'),
            COALESCE((
                SELECT json_group_array(json_object('code', ordered.language_code, 'name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT language.language_code, language.name, language.name_english
                    FROM catalog_work_language work_language
                    JOIN catalog_language language USING (language_code)
                    WHERE work_language.work_code = work.work_code
                    ORDER BY work_language.position
                ) ordered
            ), '[]'),
            COALESCE((
                SELECT json_group_array(json_object('code', ordered.miscellany_code, 'name', ordered.name, 'nameEnglish', ordered.name_english))
                FROM (
                    SELECT miscellany.miscellany_code, miscellany.name, miscellany.name_english
                    FROM catalog_work_miscellany work_miscellany
                    JOIN catalog_miscellany miscellany USING (miscellany_code)
                    WHERE work_miscellany.work_code = work.work_code
                    ORDER BY work_miscellany.position
                ) ordered
            ), '[]'),
            COALESCE((
                SELECT json_group_array(ordered.name)
                FROM (
                    SELECT actor.name
                    FROM catalog_work_voice_actor credit
                    JOIN catalog_voice_actor actor USING (voice_actor_id)
                    WHERE credit.work_code = work.work_code
                    ORDER BY credit.position
                ) ordered
            ), '[]'),
            work.is_synthetic,
            enrichment.favorites_count,
            json_array_length(enrichment.drm_values) > 0,
            COALESCE(enrichment.site_name, ''),
            COALESCE(enrichment.drm_values, '[]')
         FROM catalog_work work
         LEFT JOIN catalog_work_enrichment enrichment ON enrichment.work_code = work.work_code
         WHERE work.work_code > ?1 COLLATE NOCASE
         ORDER BY work.work_code COLLATE NOCASE
         LIMIT ?2",
    ))?;
    let rows = statement.query_map(params![after_work_code, limit as i64], |row| {
        Ok(CatalogSearchDocument {
            work_code: row.get(0)?,
            source_code: row.get(1)?,
            title: row.get(2)?,
            title_english: row.get(3)?,
            added_date: row.get(4)?,
            release_date: row.get(5)?,
            updated_date: row.get(6)?,
            age_rating: row.get(7)?,
            circles: decode_json(row.get(8)?, 8)?,
            categories: decode_json(row.get(9)?, 9)?,
            tags: decode_json(row.get(10)?, 10)?,
            file_formats: decode_json(row.get(11)?, 11)?,
            supported_languages: decode_json(row.get(12)?, 12)?,
            miscellanies: decode_json(row.get(13)?, 13)?,
            voice_actors: decode_json(row.get(14)?, 14)?,
            voice_actor_keys: Vec::new(),
            synthetic: row.get(15)?,
            favorites: row
                .get::<_, Option<i64>>(16)?
                .and_then(|count| u64::try_from(count).ok()),
            drm: row.get(17)?,
            site: row.get(18)?,
            drms: decode_json(row.get(19)?, 19)?,
        })
    })?;
    rows.collect()
}

fn read_search_catalog_fields(connection: &Connection) -> rusqlite::Result<SearchCatalogFields> {
    connection.query_row(
        "SELECT
           EXISTS(SELECT 1 FROM catalog_field_presence WHERE field_id = 'work.rating.favorites'),
           EXISTS(SELECT 1 FROM catalog_field_presence WHERE field_id = 'work.drm')",
        [],
        |row| {
            Ok(SearchCatalogFields {
                favorites: row.get(0)?,
                drm: row.get(1)?,
            })
        },
    )
}

struct Predicate {
    sql: String,
    values: Vec<Value>,
}

fn build_predicate(query: &CatalogQuery) -> Predicate {
    build_scoped_predicate(
        &query.facets,
        query.timeline,
        query.month.as_ref(),
        query.day.as_ref(),
    )
}

fn build_scoped_predicate(
    facets: &CatalogFacetFilters,
    timeline: CatalogTimeline,
    month: Option<&dla_application::catalog::CatalogMonth>,
    day: Option<&dla_application::catalog::CatalogDay>,
) -> Predicate {
    let mut predicate = build_facet_predicate(facets);
    let column = timeline.date_column();
    if let Some(membership) = timeline.membership() {
        predicate.sql.push_str(&format!(" AND {membership}"));
    }
    if let Some(day) = day {
        predicate
            .sql
            .push_str(&format!(" AND {column} >= ? AND {column} < ?"));
        predicate.values.push(Value::Text(day.as_str().to_owned()));
        predicate.values.push(Value::Text(day.end().to_owned()));
    } else if let Some(month) = month {
        predicate
            .sql
            .push_str(&format!(" AND {column} >= ? AND {column} < ?"));
        predicate.values.push(Value::Text(month.start()));
        predicate.values.push(Value::Text(month.end()));
    }
    predicate
}

fn build_facet_predicate(facets: &CatalogFacetFilters) -> Predicate {
    let mut conditions = vec!["1 = 1".to_owned()];
    let mut values = Vec::new();

    add_direct_filter(
        &mut conditions,
        &mut values,
        "work.age_rating",
        &facets.ages,
    );
    add_association_filter(
        &mut conditions,
        &mut values,
        "catalog_work_language",
        "catalog_language",
        "language_code",
        "language_code",
        &facets.languages,
    );
    add_association_filter(
        &mut conditions,
        &mut values,
        "catalog_work_category",
        "catalog_category",
        "category_code",
        "category_code",
        &facets.categories,
    );
    add_site_filter(&mut conditions, &mut values, &facets.sites);
    add_every_value_filter(
        &mut conditions,
        &mut values,
        "catalog_work_tag",
        "catalog_tag",
        "tag_id",
        "name",
        &facets.genres,
    );
    add_association_filter(
        &mut conditions,
        &mut values,
        "catalog_work_file_format",
        "catalog_file_format",
        "file_format_code",
        "file_format_code",
        &facets.file_types,
    );
    add_every_value_filter(
        &mut conditions,
        &mut values,
        "catalog_work_miscellany",
        "catalog_miscellany",
        "miscellany_code",
        "miscellany_code",
        &facets.miscellanies,
    );
    add_drm_filter(&mut conditions, &mut values, &facets.drms);
    add_association_filter(
        &mut conditions,
        &mut values,
        "catalog_work_circle",
        "catalog_circle",
        "circle_id",
        "name",
        &facets.circles,
    );
    add_association_filter(
        &mut conditions,
        &mut values,
        "catalog_work_voice_actor",
        "catalog_voice_actor",
        "voice_actor_id",
        "name",
        &facets.voice_actors,
    );

    Predicate {
        sql: conditions.join(" AND "),
        values,
    }
}

fn add_direct_filter(
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
    column: &'static str,
    selection: &CatalogFacetSelection,
) {
    // Every condition tests only work.work_code, so a facet query can alias
    // its association table as `work` and skip the catalog_work join.
    if !selection.include.is_empty() {
        let condition = format!(
            "work.work_code IN (SELECT work.work_code FROM catalog_work work
                WHERE {column} COLLATE NOCASE IN ({}))",
            placeholders(selection.include.len())
        );
        conditions.push(condition);
        values.extend(selection.include.iter().cloned().map(Value::Text));
    }
    if !selection.exclude.is_empty() {
        let condition = format!(
            "work.work_code NOT IN (SELECT work.work_code FROM catalog_work work
                WHERE {column} COLLATE NOCASE IN ({}))",
            placeholders(selection.exclude.len())
        );
        conditions.push(condition);
        values.extend(selection.exclude.iter().cloned().map(Value::Text));
    }
}

fn add_site_filter(
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
    selection: &CatalogFacetSelection,
) {
    for (operator, sites) in [("IN", &selection.include), ("NOT IN", &selection.exclude)] {
        if sites.is_empty() {
            continue;
        }
        conditions.push(format!(
            "work.work_code {operator} (
                SELECT site.work_code FROM catalog_work_enrichment site
                WHERE site.site_name COLLATE NOCASE IN ({})
            )",
            placeholders(sites.len())
        ));
        values.extend(sites.iter().cloned().map(Value::Text));
    }
}

/// A work matches an included DRM when it lists any of them, and drops out
/// when it lists any excluded one, as on the website (ADR 0104).
fn add_drm_filter(
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
    selection: &CatalogFacetSelection,
) {
    for (operator, drms) in [("IN", &selection.include), ("NOT IN", &selection.exclude)] {
        if drms.is_empty() {
            continue;
        }
        conditions.push(format!(
            "work.work_code {operator} (
                SELECT listed.work_code
                FROM catalog_work_enrichment listed, json_each(listed.drm_values) drm
                WHERE listed.drm_values <> '[]' AND drm.value COLLATE NOCASE IN ({})
            )",
            placeholders(drms.len())
        ));
        values.extend(drms.iter().cloned().map(Value::Text));
    }
}

fn add_association_filter(
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
    join_table: &'static str,
    value_table: &'static str,
    join_key: &'static str,
    filter_key: &'static str,
    selection: &CatalogFacetSelection,
) {
    if !selection.include.is_empty() {
        let condition = association_condition(
            "IN",
            join_table,
            value_table,
            join_key,
            filter_key,
            selection.include.len(),
        );
        conditions.push(condition);
        values.extend(selection.include.iter().cloned().map(Value::Text));
    }
    if !selection.exclude.is_empty() {
        let condition = association_condition(
            "NOT IN",
            join_table,
            value_table,
            join_key,
            filter_key,
            selection.exclude.len(),
        );
        conditions.push(condition);
        values.extend(selection.exclude.iter().cloned().map(Value::Text));
    }
}

/// Tags and extra features narrow the results, so a work needs every selected
/// value; the other groups describe one property, so any selected value
/// matches. Groups combine with AND. The DLA website uses the same rule.
fn add_every_value_filter(
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
    join_table: &'static str,
    value_table: &'static str,
    join_key: &'static str,
    filter_key: &'static str,
    selection: &CatalogFacetSelection,
) {
    for value in &selection.include {
        conditions.push(association_condition(
            "IN",
            join_table,
            value_table,
            join_key,
            filter_key,
            1,
        ));
        values.push(Value::Text(value.clone()));
    }
    add_association_filter(
        conditions,
        values,
        join_table,
        value_table,
        join_key,
        filter_key,
        &CatalogFacetSelection {
            include: Vec::new(),
            exclude: selection.exclude.clone(),
        },
    );
}

fn association_condition(
    operator: &str,
    join_table: &str,
    value_table: &str,
    join_key: &str,
    filter_key: &str,
    value_count: usize,
) -> String {
    // An uncorrelated membership set is built once per statement, where a
    // correlated EXISTS would run again for every candidate row.
    format!(
        "work.work_code {operator} (
            SELECT selected_work_value.work_code
            FROM {join_table} selected_work_value
            JOIN {value_table} selected_value
              ON selected_value.{join_key} = selected_work_value.{join_key}
            WHERE selected_value.{filter_key} COLLATE NOCASE IN ({})
        )",
        placeholders(value_count)
    )
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(", ")
}

fn sort_expression(sort: &str, timeline: CatalogTimeline, scoped_month: bool) -> String {
    let timeline_column = timeline.date_column();
    match sort {
        "release_asc" if scoped_month => {
            format!("{timeline_column} ASC, work.work_code ASC")
        }
        "release_asc" => format!(
            "work.is_synthetic ASC, {timeline_column} = '', {timeline_column} ASC, work.work_code ASC"
        ),
        "title_asc" => {
            "work.is_synthetic ASC, work.title COLLATE NOCASE ASC, work.work_code ASC".to_owned()
        }
        "title_desc" => {
            "work.is_synthetic ASC, work.title COLLATE NOCASE DESC, work.work_code ASC".to_owned()
        }
        "favorites" => {
            "work.is_synthetic ASC, enrichment.favorites_count IS NULL ASC, enrichment.favorites_count DESC, work.added_date = '' ASC, work.added_date DESC, work.work_code DESC".to_owned()
        }
        "code_asc" => "work.is_synthetic ASC, work.work_code ASC".to_owned(),
        "code_desc" => "work.is_synthetic ASC, work.work_code DESC".to_owned(),
        _ if scoped_month => format!("{timeline_column} DESC, work.work_code DESC"),
        _ => format!(
            "work.is_synthetic ASC, {timeline_column} = '', {timeline_column} DESC, work.work_code DESC"
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dla_application::catalog::{
        BrowseRequest, CatalogContextRequest, CatalogFacetFilters, CatalogFacetSelection,
        CatalogService,
    };
    use dla_application::recommendation::{
        CatalogRecommendationLaneKey, CatalogRecommendationService,
    };
    use dla_catalog::{CatalogFixture, CatalogRomContentsFixture};
    use dla_domain::{
        CatalogRating, CatalogRelation, CatalogRom, CatalogRomContents, CatalogRomEntry, Category,
        NamedReference,
    };
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn opens_the_empty_production_catalog() {
        let directory = tempdir().expect("temporary directory");
        let fixture = dla_catalog::empty();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store);

        let page = browse(&service, "", "", "code_asc", "release", 20, 0);
        assert_eq!(page.total, 0);
        assert_eq!(page.snapshot.real_works, 0);
        assert_eq!(page.snapshot.synthetic_works, 0);
    }

    #[test]
    fn imports_and_queries_the_shared_fixture() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store.clone());

        let page = browse(&service, "", "", "code_asc", "release", 60, 0);
        assert_eq!(page.total, 12);
        assert_eq!(page.snapshot.real_works, 12);
        assert_eq!(page.snapshot.synthetic_works, 0);
        assert!(page.categories.len() >= 8);
        assert_eq!(page.categories, page.facets.categories);
        assert_eq!(page.tags, page.facets.genres);
        assert!(page.facets.ages.iter().any(|facet| facet.key == "r18"));
        assert!(!page.facets.languages.is_empty());
        assert!(!page.facets.file_types.is_empty());
        assert!(!page.facets.miscellanies.is_empty());
        assert!(!page.facets.circles.is_empty());
        assert!(page.facets.voice_actors.is_empty());
        assert!(!page.has_more);
        assert!(!page.items[0].synthetic);

        assert_eq!(
            browse(&service, "", "タグ11", "code_asc", "release", 20, 0).items[0].code,
            "DLA-SYNTH-0008"
        );

        let text_search_error = service
            .browse(BrowseRequest {
                search: "図書館".to_owned(),
                ..BrowseRequest::default()
            })
            .expect_err("SQLite text search must not run");
        assert!(matches!(
            text_search_error,
            CatalogError::TextSearchRequiresIndex
        ));

        let age_filtered = browse_with_filters(
            &service,
            CatalogFacetFilters {
                ages: CatalogFacetSelection {
                    include: vec!["all_ages".to_owned(), "r15".to_owned()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(age_filtered.total > 0);
        assert!(
            age_filtered
                .items
                .iter()
                .all(|work| { work.age_rating == "all_ages" || work.age_rating == "r15" })
        );

        let exemplar_filters = service.read("DLA-SYNTH-0008").expect("filter exemplar");
        let age = exemplar_filters.work.age_rating.clone();
        let language = exemplar_filters.supported_languages[0].code.clone();
        let category = exemplar_filters.work.categories[0].code.clone();
        let genre = exemplar_filters.work.tags[0].name.clone();
        let file_type = exemplar_filters.file_formats[0].code.clone();
        let miscellany = exemplar_filters.miscellanies[0].code.clone();
        let circle = exemplar_filters.work.circles[0].name.clone();
        let combined = browse_with_filters(
            &service,
            CatalogFacetFilters {
                ages: CatalogFacetSelection {
                    include: vec![age],
                    exclude: Vec::new(),
                },
                languages: CatalogFacetSelection {
                    include: vec![language],
                    exclude: Vec::new(),
                },
                categories: CatalogFacetSelection {
                    include: vec![category.clone()],
                    exclude: Vec::new(),
                },
                genres: CatalogFacetSelection {
                    include: vec![genre.clone()],
                    exclude: Vec::new(),
                },
                file_types: CatalogFacetSelection {
                    include: vec![file_type],
                    exclude: Vec::new(),
                },
                miscellanies: CatalogFacetSelection {
                    include: vec![miscellany],
                    exclude: Vec::new(),
                },
                circles: CatalogFacetSelection {
                    include: vec![circle],
                    exclude: Vec::new(),
                },
                sites: CatalogFacetSelection::default(),
                drms: CatalogFacetSelection::default(),
                voice_actors: CatalogFacetSelection::default(),
            },
        );
        assert!(combined.total > 0);
        assert!(
            combined
                .items
                .iter()
                .any(|work| work.code == "DLA-SYNTH-0008")
        );
        assert!(combined.items.iter().all(|work| {
            work.categories.iter().any(|value| value.code == category)
                && work.tags.iter().any(|value| value.name == genre)
        }));

        let excluded = browse_with_filters(
            &service,
            CatalogFacetFilters {
                genres: CatalogFacetSelection {
                    include: Vec::new(),
                    exclude: vec![genre.clone()],
                },
                ..CatalogFacetFilters::default()
            },
        );
        assert!(excluded.total < page.total);
        assert!(
            excluded
                .items
                .iter()
                .all(|work| work.tags.iter().all(|value| value.name != genre))
        );

        let added = browse(&service, "", "", "release_desc", "added", 60, 0);
        assert!(
            added
                .items
                .windows(2)
                .all(|pair| pair[0].added_date >= pair[1].added_date)
        );
        let updated = browse(&service, "", "", "release_desc", "updated", 60, 0);
        assert!(
            updated
                .items
                .iter()
                .any(|work| !work.updated_date.is_empty())
        );

        {
            let connection = store.connection().lock().expect("catalog connection");
            for (code, favorites, added_date) in [
                ("DLA-SYNTH-0002", 900, "2026-08-02"),
                ("DLA-SYNTH-0003", 900, "2026-08-01"),
                ("DLA-SYNTH-0004", 400, "2026-08-03"),
            ] {
                connection
                    .execute(
                        "INSERT INTO catalog_work_enrichment (work_code, favorites_count)
                         VALUES (?1, ?2)
                         ON CONFLICT(work_code) DO UPDATE SET favorites_count = excluded.favorites_count",
                        params![code, favorites],
                    )
                    .expect("favorites enrichment");
                connection
                    .execute(
                        "UPDATE catalog_work SET added_date = ?2 WHERE work_code = ?1",
                        params![code, added_date],
                    )
                    .expect("favorites tie-break date");
            }
        }
        let favorites = browse(&service, "", "", "favorites", "added", 3, 0);
        assert_eq!(
            favorites
                .items
                .iter()
                .map(|work| work.code.as_str())
                .collect::<Vec<_>>(),
            vec!["DLA-SYNTH-0002", "DLA-SYNTH-0003", "DLA-SYNTH-0004"]
        );

        let continuation = browse(&service, "", "", "code_asc", "release", 6, 6);
        assert_eq!(continuation.items.len(), 6);
        assert!(continuation.categories.is_empty());
        assert!(continuation.tags.is_empty());

        let work = service.read("dla-synth-0008").expect("work detail");
        assert_eq!(work.work.code, "DLA-SYNTH-0008");
        assert!(work.work.tags.len() > 10);
        assert!(!work.work.categories.is_empty());

        let exemplar = service.read("DLA-SYNTH-0008").expect("rich work detail");
        assert_eq!(exemplar.sample_image_urls.len(), 1);
        assert_eq!(exemplar.roms.len(), 1);
        assert_eq!(exemplar.related_works.len(), 1);
        assert_eq!(
            exemplar
                .rating
                .as_ref()
                .and_then(|rating| rating.rating_count),
            Some(42)
        );
        assert_eq!(exemplar.file_formats[0].code, "ZIP");
        assert_eq!(exemplar.supported_languages[0].code, "ENG");
        let contents = service
            .read_rom_contents("DLA-SYNTH-0008", 0)
            .expect("ROM contents");
        assert_eq!(contents.entries.len(), 1);
        assert_eq!(contents.entries[0].path, "game/readme.txt");
    }

    #[test]
    fn tags_and_extra_features_need_every_value_other_groups_any() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store);
        // タグ12 is on three works, タグ01 only on DLA-SYNTH-0008.
        let first = "タグ12".to_owned();
        let second = "タグ01".to_owned();
        let genres = |include: &[&String], exclude: &[&String]| CatalogFacetFilters {
            genres: CatalogFacetSelection {
                include: include.iter().map(|value| (*value).clone()).collect(),
                exclude: exclude.iter().map(|value| (*value).clone()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let genre_count = |page: &CatalogPage, name: &str| {
            page.facets
                .genres
                .iter()
                .find(|facet| facet.key == name)
                .map(|facet| facet.count)
        };

        let one = browse_with_filters(&service, genres(&[&first], &[]));
        let both = browse_with_filters(&service, genres(&[&first, &second], &[]));
        assert!(both.items.iter().any(|work| work.code == "DLA-SYNTH-0008"));
        assert!(both.total <= one.total);
        assert!(both.items.iter().all(|work| {
            [&first, &second]
                .iter()
                .all(|tag| work.tags.iter().any(|value| &&value.name == tag))
        }));
        let without = browse_with_filters(&service, genres(&[&first], &[&second]));
        assert_eq!(without.total, one.total - both.total);

        let unfiltered = browse(&service, "", "", "code_asc", "release", 1, 0);
        // A tag's count is its works in the whole catalog, whatever is chosen.
        for page in [&one, &both, &without] {
            assert_eq!(
                genre_count(page, &second),
                genre_count(&unfiltered, &second)
            );
            assert_eq!(page.facets, unfiltered.facets);
        }
        assert!(genre_count(&unfiltered, &second) >= Some(both.total));
        let left = unfiltered.facets.categories[0].key.clone();
        let right = unfiltered.facets.categories[1].key.clone();
        let categories = |include: Vec<String>| CatalogFacetFilters {
            categories: CatalogFacetSelection {
                include,
                exclude: Vec::new(),
            },
            ..CatalogFacetFilters::default()
        };
        let left_only = browse_with_filters(&service, categories(vec![left.clone()]));
        let either = browse_with_filters(&service, categories(vec![left.clone(), right.clone()]));
        assert!(either.total > left_only.total);
        assert!(either.items.iter().all(|work| {
            work.categories
                .iter()
                .any(|value| value.code == left || value.code == right)
        }));
    }

    #[test]
    fn updated_timeline_holds_only_works_changed_on_a_later_day_than_added() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        {
            let connection = store.connection().lock().expect("catalog connection");
            connection
                .execute("UPDATE catalog_work SET updated_date = ''", [])
                .expect("no other updates");
            for (code, added, updated) in [
                // Its first files, minutes after it was added.
                (
                    "DLA-SYNTH-0003",
                    "2030-05-03T07:16:02.000Z",
                    "2030-05-03T07:16:44.000Z",
                ),
                (
                    "DLA-SYNTH-0005",
                    "2021-01-10T09:00:00.000Z",
                    "2030-05-20T10:00:00.000Z",
                ),
            ] {
                connection
                    .execute(
                        "UPDATE catalog_work SET added_date = ?2, updated_date = ?3
                         WHERE work_code = ?1",
                        params![code, added, updated],
                    )
                    .expect("timeline dates");
            }
        }
        let service = CatalogService::new(store);

        let context = service
            .context(CatalogContextRequest {
                timeline: "updated".to_owned(),
                ..CatalogContextRequest::default()
            })
            .expect("updated context");
        assert_eq!(
            context
                .months
                .iter()
                .map(|bucket| (bucket.month.as_str(), bucket.count))
                .collect::<Vec<_>>(),
            [("2030-05", 1)]
        );

        let page = service
            .browse(BrowseRequest {
                sort: "release_desc".to_owned(),
                timeline: "updated".to_owned(),
                month: "2030-05".to_owned(),
                limit: 24,
                ..BrowseRequest::default()
            })
            .expect("updated month");
        assert_eq!(
            page.items
                .iter()
                .map(|work| work.code.as_str())
                .collect::<Vec<_>>(),
            ["DLA-SYNTH-0005"]
        );
        assert_eq!(
            page.day_buckets
                .iter()
                .filter(|bucket| bucket.count > 0)
                .map(|bucket| (bucket.day.as_str(), bucket.count))
                .collect::<Vec<_>>(),
            [("2030-05-20", 1)]
        );

        // The work added that month is on the Added timeline, and on Added +
        // Updated beside the one updated.
        for (timeline, codes) in [
            ("added", vec!["DLA-SYNTH-0003"]),
            ("activity", vec!["DLA-SYNTH-0005", "DLA-SYNTH-0003"]),
        ] {
            let page = service
                .browse(BrowseRequest {
                    sort: "release_desc".to_owned(),
                    timeline: timeline.to_owned(),
                    month: "2030-05".to_owned(),
                    limit: 24,
                    ..BrowseRequest::default()
                })
                .expect("month");
            assert_eq!(
                page.items
                    .iter()
                    .map(|work| work.code.as_str())
                    .collect::<Vec<_>>(),
                codes,
                "{timeline}"
            );
        }
    }

    #[test]
    fn activity_timeline_places_a_work_at_its_latest_event() {
        let directory = tempdir().expect("temporary directory");
        let mut fixture = production_test_fixture();
        fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0008")
            .expect("rich synthetic work")
            .roms
            .push(CatalogRom {
                name: "synthetic-patch.zip".to_owned(),
                size: "7".to_owned(),
                crc: String::new(),
                md5: String::new(),
                sha1: String::new(),
                sha256: String::new(),
                file_count: Some(1),
                update_date: String::new(),
                version: String::new(),
            });
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        {
            let connection = store.connection().lock().expect("catalog connection");
            // DLA-SYNTH-0011 otherwise sits in 2099 and would be the newest month.
            for (code, added, updated) in [
                ("DLA-SYNTH-0008", "2030-05-03", ""),
                ("DLA-SYNTH-0002", "2021-01-10", "2030-05-20T10:00:00.000Z"),
                ("DLA-SYNTH-0011", "2020-01-01", ""),
            ] {
                connection
                    .execute(
                        "UPDATE catalog_work SET added_date = ?2, updated_date = ?3
                         WHERE work_code = ?1",
                        params![code, added, updated],
                    )
                    .expect("timeline dates");
            }
            for (position, date, version) in
                [(0, "2030-04-27", "Ver.1.20."), (1, "2030-04-27", "2")]
            {
                connection
                    .execute(
                        "UPDATE catalog_rom SET update_date = ?2, version = ?3
                         WHERE work_code = 'DLA-SYNTH-0008' AND position = ?1",
                        params![position, date, version],
                    )
                    .expect("ROM update");
            }
        }
        let service = CatalogService::new(store);

        let context = service
            .context(CatalogContextRequest::default())
            .expect("activity context");
        assert_eq!(context.default_month, "2030-05");
        assert_eq!(context.months.last().map(|bucket| bucket.count), Some(2));

        let page = service
            .browse(BrowseRequest {
                sort: "release_desc".to_owned(),
                month: "2030-05".to_owned(),
                limit: 24,
                ..BrowseRequest::default()
            })
            .expect("activity month");
        assert_eq!(
            page.items
                .iter()
                .map(|work| work.code.as_str())
                .collect::<Vec<_>>(),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0008"]
        );
        assert_eq!(
            page.day_buckets
                .iter()
                .filter(|bucket| bucket.count > 0)
                .map(|bucket| bucket.day.as_str())
                .collect::<Vec<_>>(),
            ["2030-05-03", "2030-05-20"]
        );
        // A real version wins over an odd one from the same day.
        assert_eq!(
            page.items[1].latest_update,
            Some(CatalogWorkUpdate {
                date: "2030-04-27".to_owned(),
                version: Some("1.20".to_owned()),
            })
        );
    }

    #[test]
    fn scopes_month_navigation_and_daily_density_in_sqlite() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store.clone());
        let context = service
            .context(CatalogContextRequest {
                timeline: "release".to_owned(),
                ..CatalogContextRequest::default()
            })
            .expect("catalog context");

        assert!(!context.months.is_empty());
        assert_eq!(
            context.default_month,
            context.months.last().expect("latest month").month
        );
        assert_eq!(
            context.min_month,
            context.months.first().expect("earliest month").month
        );
        assert_eq!(context.max_month, context.default_month);
        assert!(
            !service
                .facets()
                .expect("catalog facets")
                .categories
                .is_empty()
        );

        let page = service
            .browse(BrowseRequest {
                sort: "release_desc".to_owned(),
                timeline: "release".to_owned(),
                month: context.default_month.clone(),
                limit: 24,
                ..BrowseRequest::default()
            })
            .expect("monthly page");
        let scoped_total = page
            .day_buckets
            .iter()
            .map(|bucket| bucket.count)
            .sum::<usize>();

        assert_eq!(page.items.len(), page.total.min(24));
        assert_eq!(page.total, scoped_total);
        assert_eq!(page.day_buckets.len(), 31);
        assert!(page.facets.categories.is_empty());
        assert!(
            page.items
                .iter()
                .all(|work| work.release_date.starts_with(&context.default_month))
        );
        assert!(page.unfiltered_total >= page.total);

        let populated_day = page
            .day_buckets
            .iter()
            .find(|bucket| bucket.count > 0)
            .expect("populated day");
        let day = service
            .browse(BrowseRequest {
                sort: "release_desc".to_owned(),
                timeline: "release".to_owned(),
                month: context.default_month.clone(),
                day: populated_day.day.clone(),
                limit: 12,
                ..BrowseRequest::default()
            })
            .expect("daily page");
        assert_eq!(day.total, populated_day.count);
        assert!(day.day_buckets.is_empty());
        assert!(
            day.items
                .iter()
                .all(|work| work.release_date.starts_with(&populated_day.day))
        );

        let connection = store.connection().lock().expect("catalog connection");
        let plan = query_plan(
            &connection,
            &format!(
                "SELECT work_code FROM catalog_work work
                 WHERE release_date >= '{}-01' AND release_date < '{}-32'
                 ORDER BY work.release_date DESC, work.work_code DESC
                 LIMIT 24",
                context.default_month, context.default_month
            ),
        );
        assert!(plan.contains("catalog_work_release_month_browse"), "{plan}");
    }

    #[test]
    fn returns_no_stale_month_when_filters_have_no_matches() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store);
        let context = service
            .context(CatalogContextRequest {
                facets: CatalogFacetFilters {
                    circles: CatalogFacetSelection {
                        include: vec!["circle-that-does-not-exist".to_owned()],
                        exclude: Vec::new(),
                    },
                    ..CatalogFacetFilters::default()
                },
                timeline: "release".to_owned(),
                ..CatalogContextRequest::default()
            })
            .expect("empty context");

        assert!(context.months.is_empty());
        assert!(!context.min_month.is_empty());
        assert!(!context.max_month.is_empty());
        assert_eq!(context.default_month, context.max_month);
    }

    #[test]
    fn replaces_a_changed_snapshot_atomically() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("catalog.sqlite");
        let fixture = production_test_fixture();
        drop(SqliteCatalogStore::open(&path, &fixture).expect("first catalog store"));

        let mut replacement = fixture.clone();
        replacement.snapshot_id.push_str("-replacement");
        replacement.works.truncate(1);
        replacement.relations.clear();
        replacement.rom_contents.clear();
        let store =
            Arc::new(SqliteCatalogStore::open(&path, &replacement).expect("replacement store"));
        let service = CatalogService::new(store);
        let page = browse(&service, "", "", "code_asc", "release", 10, 0);
        assert_eq!(page.total, 1);
        assert_eq!(page.snapshot.id, replacement.snapshot_id);
    }

    #[test]
    fn resolves_catalog_identity_without_search_index_ownership() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store");
        let hash =
            ArchiveHash::parse("AF752B95D170411F60FD279016C06877879C6DD5D7F9F9152FE584EE8EA5F557")
                .expect("fixture archive hash");

        let exact = store.resolve_archive_hash(&hash).expect("exact identity");
        let candidates = store
            .find_archive_candidates_by_size("12", 16)
            .expect("size candidates");

        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].code, "DLA-SYNTH-0008");
        assert!(candidates.iter().any(|candidate| {
            candidate.work_code == "DLA-SYNTH-0008"
                && candidate.sha256
                    == "af752b95d170411f60fd279016c06877879c6dd5d7f9f9152fe584ee8ea5f557"
        }));

        let connection = store.connection().lock().expect("catalog connection");
        let size_plan = query_plan(
            &connection,
            "SELECT work_code, position, name, size, md5, sha1, sha256
             FROM catalog_rom
             WHERE size = '12'
             ORDER BY work_code COLLATE NOCASE, position
             LIMIT 16",
        );
        let hash_plan = query_plan(
            &connection,
            "SELECT DISTINCT work_code
             FROM catalog_rom
             WHERE sha256 = 'af752b95d170411f60fd279016c06877879c6dd5d7f9f9152fe584ee8ea5f557' COLLATE NOCASE
             ORDER BY work_code COLLATE NOCASE",
        );
        assert!(size_plan.contains("catalog_rom_size_identity"));
        assert!(hash_plan.contains("catalog_rom_sha256_identity"));
    }

    #[test]
    fn builds_bounded_explainable_recommendations_with_indexed_candidates() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogRecommendationService::new(store.clone());

        let recommendations = service.read("DLA-SYNTH-0008").expect("recommendations");

        let same_circle = recommendations
            .lanes
            .iter()
            .find(|lane| lane.key == CatalogRecommendationLaneKey::SameCircle)
            .expect("same-circle lane");
        let similar = recommendations
            .lanes
            .iter()
            .find(|lane| lane.key == CatalogRecommendationLaneKey::Similar)
            .expect("similar lane");
        assert!(!same_circle.items.is_empty());
        assert!(!similar.items.is_empty());
        assert!(same_circle.items.len() <= 12);
        assert!(similar.items.len() <= 12);
        let detail = store
            .read("DLA-SYNTH-0008")
            .expect("catalog detail")
            .expect("catalog work");
        let related = detail
            .related_works
            .iter()
            .map(|work| work.code.to_lowercase())
            .collect::<std::collections::HashSet<_>>();
        let mut seen = std::collections::HashSet::new();
        for item in same_circle.items.iter().chain(&similar.items) {
            assert_ne!(item.work.code, "DLA-SYNTH-0008");
            assert!(!related.contains(&item.work.code.to_lowercase()));
            assert!(seen.insert(item.work.code.to_lowercase()));
            assert!(!item.reasons.is_empty());
        }

        let connection = store.connection().lock().expect("catalog connection");
        let same_circle_plan = recommendation_query_plan(
            &connection,
            SAME_CIRCLE_RECOMMENDATION_SQL,
            "DLA-SYNTH-0008",
            48,
        );
        let similar_plan = recommendation_query_plan(
            &connection,
            SIMILAR_RECOMMENDATION_SQL,
            "DLA-SYNTH-0008",
            160,
        );
        assert!(same_circle_plan.contains("catalog_work_circle_circle"));
        for index in [
            "catalog_work_tag_tag",
            "catalog_work_category_category",
            "catalog_work_miscellany_value",
            "catalog_work_file_format_value",
            "catalog_work_language_value",
        ] {
            assert!(
                similar_plan.contains(index),
                "missing {index}: {similar_plan}"
            );
        }
    }

    /// The similar works ranked row by row, without setting anything aside:
    /// the reference `SIMILAR_RECOMMENDATION_SQL` must agree with.
    const SIMILAR_BY_SIGNAL_ROW_SQL: &str = "WITH candidate_signal(work_code, weight) AS (
             SELECT candidate.work_code, 8
             FROM catalog_work_tag anchor
             JOIN catalog_work_tag candidate USING (tag_id)
             WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
             UNION ALL
             SELECT candidate.work_code, 5
             FROM catalog_work_category anchor
             JOIN catalog_work_category candidate USING (category_code)
             WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
             UNION ALL
             SELECT candidate.work_code, 2
             FROM catalog_work_miscellany anchor
             JOIN catalog_work_miscellany candidate USING (miscellany_code)
             WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
             UNION ALL
             SELECT candidate.work_code, 1
             FROM catalog_work_file_format anchor
             JOIN catalog_work_file_format candidate USING (file_format_code)
             WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
             UNION ALL
             SELECT candidate.work_code, 1
             FROM catalog_work_language anchor
             JOIN catalog_work_language candidate USING (language_code)
             WHERE anchor.work_code = ?1 AND candidate.work_code <> ?1
         )
         SELECT signal.work_code
         FROM candidate_signal signal
         JOIN catalog_work work ON work.work_code = signal.work_code
         WHERE NOT EXISTS (
             SELECT 1
             FROM catalog_work_circle anchor_circle
             JOIN catalog_work_circle candidate_circle USING (circle_id)
             WHERE anchor_circle.work_code = ?1
               AND candidate_circle.work_code = signal.work_code
         )
         GROUP BY signal.work_code
         ORDER BY sum(signal.weight) DESC, work.release_date DESC, signal.work_code ASC
         LIMIT ?2";

    #[test]
    fn similar_works_rank_by_shared_signals_then_date_then_code() {
        let directory = tempdir().expect("temporary directory");
        let store = made_up_store(
            directory.path(),
            &[
                made_up_work("MADE-ANCHOR", "2026-05-01", &["Own"], &["a", "b"]),
                made_up_work("MADE-CIRCLE-MATE", "2026-05-01", &["Own"], &["a", "b"]),
                made_up_work("MADE-BOTH-TAGS", "2020-01-01", &["Other"], &["a", "b"]),
                made_up_work("MADE-TIE-OLD", "2021-01-01", &["Other"], &["a"]),
                made_up_work("MADE-TIE-NEW-B", "2025-01-01", &[], &["b"]),
                made_up_work("MADE-TIE-NEW-A", "2025-01-01", &["Third"], &["a", "z"]),
                made_up_work("MADE-NO-DATE", "", &["Other"], &["b"]),
                made_up_work("MADE-NO-TAGS", "2026-01-01", &["Other"], &[]),
                CatalogWorkDetail {
                    file_formats: Vec::new(),
                    ..made_up_work("MADE-NOTHING-SHARED", "2026-01-01", &["Other"], &["z"])
                },
            ],
        );
        let connection = reversing_connection(&store);
        let similar = |code: &str, limit| {
            read_recommendation_candidate_codes(
                &connection,
                SIMILAR_RECOMMENDATION_SQL,
                code,
                limit,
            )
            .expect("similar works")
        };
        let ranked = [
            "MADE-BOTH-TAGS",
            "MADE-TIE-NEW-A",
            "MADE-TIE-NEW-B",
            "MADE-TIE-OLD",
            "MADE-NO-DATE",
            "MADE-NO-TAGS",
        ];

        for limit in 0..=ranked.len() {
            assert_eq!(similar("MADE-ANCHOR", limit), ranked[..limit], "{limit}");
        }
        assert_eq!(similar("MADE-ANCHOR", 160), ranked);
        assert_eq!(
            similar("MADE-NO-TAGS", 2),
            ["MADE-ANCHOR", "MADE-CIRCLE-MATE"]
        );
        assert_eq!(similar("MADE-NOTHING-SHARED", 160), ["MADE-TIE-NEW-A"]);
        assert!(similar("MADE-UNKNOWN", 160).is_empty());
    }

    #[test]
    fn similar_works_agree_with_ranking_every_signal_row() {
        let directory = tempdir().expect("temporary directory");
        let works = (0..90_usize)
            .map(|number| {
                let tags = ["a", "b", "c", "d", "e"]
                    .into_iter()
                    .enumerate()
                    .filter(|(bit, _)| (number * 7) >> bit & 1 == 1)
                    .map(|(_, tag)| tag)
                    .collect::<Vec<_>>();
                let circles: &[&str] = match number % 6 {
                    0 => &[],
                    1 | 2 => &["Own"],
                    3 => &["Own", "Other"],
                    _ => &["Other"],
                };
                let date = match number % 4 {
                    0 => "",
                    1 => "2025-01-01",
                    _ => "2026-01-01",
                };
                let mut work = made_up_work(
                    &format!("MADE-{:03}", number * 37 % 90),
                    date,
                    circles,
                    &tags,
                );
                if number % 3 == 0 {
                    work.work.categories = vec![category("MADE-KIND", "Kind")];
                }
                if number % 5 == 0 {
                    work.miscellanies = vec![category("MADE-EXTRA", "Extra")];
                }
                if number % 7 < 3 {
                    work.supported_languages = vec![category("MADE-LANGUAGE", "Language")];
                }
                if number % 8 == 0 {
                    work.file_formats = Vec::new();
                }
                work
            })
            .collect::<Vec<_>>();
        let store = made_up_store(directory.path(), &works);
        let connection = reversing_connection(&store);

        for work in &works {
            for limit in [0, 1, 2, 5, 12, 40, 160] {
                let [ranked, expected] = [SIMILAR_RECOMMENDATION_SQL, SIMILAR_BY_SIGNAL_ROW_SQL]
                    .map(|sql| {
                        read_recommendation_candidate_codes(
                            &connection,
                            sql,
                            &work.work.code,
                            limit,
                        )
                        .expect("similar works")
                    });
                assert_eq!(ranked, expected, "{} limit {limit}", work.work.code);
            }
        }
    }

    #[test]
    fn works_read_together_match_works_read_one_by_one() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteCatalogStore::open(
            &directory.path().join("catalog.sqlite"),
            &production_test_fixture(),
        )
        .expect("catalog store");
        let codes = [
            "DLA-SYNTH-0008",
            "MADE-UNKNOWN",
            "dla-synth-0002",
            "DLA-SYNTH-0011",
            "DLA-SYNTH-0008",
            " DLA-SYNTH-0001",
        ]
        .map(str::to_owned);

        let mut together = store.read_works(&codes).expect("works");
        together.sort_by(|left, right| left.code.cmp(&right.code));
        let mut one_by_one = codes
            .iter()
            .filter_map(|code| store.read(code).expect("work"))
            .map(|detail| detail.work)
            .collect::<Vec<_>>();
        one_by_one.sort_by(|left, right| left.code.cmp(&right.code));
        one_by_one.dedup();

        assert_eq!(together, one_by_one);
        assert_eq!(together.len(), 3);
    }

    /// SQLite turns every order a query leaves open round, so an order that
    /// only happens to come out right fails.
    fn reversing_connection(store: &SqliteCatalogStore) -> std::sync::MutexGuard<'_, Connection> {
        let connection = store.connection().lock().expect("catalog connection");
        connection
            .pragma_update(None, "reverse_unordered_selects", true)
            .expect("reversed open orders");
        connection
    }

    fn made_up_store(directory: &Path, works: &[CatalogWorkDetail]) -> SqliteCatalogStore {
        let mut fixture = production_test_fixture();
        fixture.relations.clear();
        fixture.rom_contents.clear();
        fixture.works = works.to_vec();
        SqliteCatalogStore::open(&directory.join("catalog.sqlite"), &fixture)
            .expect("catalog store")
    }

    /// A work whose only signals are its tags and one file format.
    fn made_up_work(
        code: &str,
        release_date: &str,
        circles: &[&str],
        tags: &[&str],
    ) -> CatalogWorkDetail {
        let named = |names: &[&str]| {
            names
                .iter()
                .map(|name| NamedReference {
                    name: (*name).to_owned(),
                    name_english: String::new(),
                })
                .collect()
        };
        let mut detail = production_test_fixture().works.remove(0);
        detail.work.code = code.to_owned();
        detail.work.source_code = code.to_owned();
        detail.work.release_date = release_date.to_owned();
        detail.work.circles = named(circles);
        detail.work.tags = named(tags);
        detail.work.categories = Vec::new();
        detail.file_formats = vec![category("MADE-FORMAT", "Format")];
        detail.supported_languages = Vec::new();
        detail.miscellanies = Vec::new();
        detail.voice_actors = Vec::new();
        detail.roms = Vec::new();
        detail
    }

    fn production_test_fixture() -> CatalogFixture {
        let mut fixture = dla_catalog::load_test_fixture().expect("fixture");
        for detail in &mut fixture.works {
            detail.work.synthetic = false;
        }

        let rich = fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0008")
            .expect("rich synthetic work");
        rich.work.main_image_urls = vec!["https://example.invalid/main.webp".to_owned()];
        rich.sample_image_urls = vec!["https://example.invalid/sample.webp".to_owned()];
        rich.file_formats = vec![category("ZIP", "ZIP archive")];
        rich.supported_languages = vec![category("ENG", "English")];
        rich.miscellanies = vec![category("VOICE", "Voice included")];
        rich.roms = vec![CatalogRom {
            name: "synthetic-payload.zip".to_owned(),
            size: "12".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: "af752b95d170411f60fd279016c06877879c6dd5d7f9f9152fe584ee8ea5f557".to_owned(),
            file_count: Some(1),
            update_date: "2026-08-01".to_owned(),
            version: "1".to_owned(),
        }];
        rich.rating = Some(CatalogRating {
            score: 4.5,
            rating_count: Some(42),
            total_sales: Some(128),
            rankings: Vec::new(),
        });

        let recommendation_candidate = fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0011")
            .expect("recommendation candidate");
        recommendation_candidate.work.circles.push(NamedReference {
            name: "Fixture Circle".to_owned(),
            name_english: "Fixture Circle".to_owned(),
        });
        recommendation_candidate.work.tags.push(NamedReference {
            name: "タグ12".to_owned(),
            name_english: "Tag 12".to_owned(),
        });
        let similar_candidate = fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0002")
            .expect("similar recommendation candidate");
        similar_candidate.work.tags.push(NamedReference {
            name: "タグ12".to_owned(),
            name_english: "Tag 12".to_owned(),
        });

        fixture.relations.push(CatalogRelation {
            parent_work_code: "DLA-SYNTH-0008".to_owned(),
            child_work_code: "DLA-SYNTH-0010".to_owned(),
            relation_type_code: "fixture-related".to_owned(),
            relation_type_label: "Fixture related".to_owned(),
        });
        fixture.rom_contents.push(CatalogRomContentsFixture {
            work_code: "DLA-SYNTH-0008".to_owned(),
            rom_position: 0,
            contents: CatalogRomContents {
                status: "complete".to_owned(),
                archive_format: "zip".to_owned(),
                entry_count: Some(1),
                total_uncompressed_size: Some("12".to_owned()),
                truncated: false,
                entries: vec![CatalogRomEntry {
                    entry_index: 0,
                    path: "game/readme.txt".to_owned(),
                    extension: "txt".to_owned(),
                    is_directory: false,
                    size: Some("12".to_owned()),
                    crc32: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: String::new(),
                    hash_status: "not_requested".to_owned(),
                }],
            },
        });
        fixture
    }

    fn category(code: &str, name: &str) -> Category {
        Category {
            code: code.to_owned(),
            name: name.to_owned(),
            name_english: name.to_owned(),
        }
    }

    fn query_plan(connection: &Connection, sql: &str) -> String {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("query plan");
        statement
            .query_map([], |row| row.get::<_, String>(3))
            .expect("query plan rows")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("query plan details")
            .join("\n")
    }

    #[test]
    fn filters_and_counts_sites_with_the_other_groups() {
        let directory = tempdir().expect("temporary directory");
        let mut fixture = production_test_fixture();
        let unchanged = &mut fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0012")
            .expect("a work to keep off the Updated timeline")
            .work;
        unchanged.updated_date = unchanged.added_date.clone();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let (released, release_date) = {
            let connection = store.connection().lock().expect("catalog connection");
            let (released, release_date) = connection
                .query_row(
                    "SELECT work_code, release_date FROM catalog_work
                     WHERE is_synthetic = 0 AND release_date <> ''
                       AND substr(updated_date, 1, 10) <= substr(added_date, 1, 10)
                     ORDER BY work_code LIMIT 1",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .expect("a released work off the Updated timeline");
            for (code, site) in [
                ("DLA-SYNTH-0001", "AI"),
                ("DLA-SYNTH-0002", "AIx"),
                ("DLA-SYNTH-0003", ""),
                ("DLA-SYNTH-0004", "AIx"),
                ("DLA-SYNTH-0005", "Maniax"),
                (released.as_str(), "Books"),
            ] {
                connection
                    .execute(
                        "INSERT INTO catalog_work_enrichment (work_code, site_name) VALUES (?1, ?2)
                         ON CONFLICT(work_code) DO UPDATE SET site_name = excluded.site_name",
                        params![code, site],
                    )
                    .expect("site");
            }
            for code in ["DLA-SYNTH-0002", "DLA-SYNTH-0005"] {
                connection
                    .execute(
                        "INSERT INTO catalog_voice_actor (name) VALUES ('モモ')
                         ON CONFLICT(name) DO NOTHING",
                        [],
                    )
                    .expect("voice actor");
                connection
                    .execute(
                        "INSERT INTO catalog_work_voice_actor (work_code, voice_actor_id, position)
                         SELECT ?1, voice_actor_id, 0 FROM catalog_voice_actor WHERE name = 'モモ'",
                        params![code],
                    )
                    .expect("credit");
            }
            (released, release_date)
        };
        let service = CatalogService::new(store.clone());
        let sites = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            sites: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let codes = |page: &CatalogPage| {
            page.items
                .iter()
                .map(|work| work.code.clone())
                .collect::<Vec<_>>()
        };
        let counts = |facets: &[CatalogFacet]| {
            facets
                .iter()
                .map(|facet| (facet.key.clone(), facet.count))
                .collect::<Vec<_>>()
        };
        let owned = |pairs: &[(&str, usize)]| {
            pairs
                .iter()
                .map(|&(key, count)| (key.to_owned(), count))
                .collect::<Vec<_>>()
        };

        let everything = browse(&service, "", "", "code_asc", "release", 60, 0);
        assert_eq!(
            everything
                .facets
                .sites
                .iter()
                .map(|facet| (
                    facet.key.as_str(),
                    facet.label.as_str(),
                    facet.label_english.as_str(),
                    facet.count
                ))
                .collect::<Vec<_>>(),
            [
                ("AIx", "AIx", "AIx", 2),
                ("AI", "AI", "AI", 1),
                ("Books", "Books", "Books", 1),
                ("Maniax", "Maniax", "Maniax", 1)
            ]
        );

        let aix = browse_with_filters(&service, sites(&["aix"], &[]));
        assert_eq!(codes(&aix), ["DLA-SYNTH-0002", "DLA-SYNTH-0004"]);
        assert_eq!(
            counts(&aix.facets.sites),
            owned(&[("AIx", 2), ("AI", 1), ("Books", 1), ("Maniax", 1)])
        );
        let either = browse_with_filters(&service, sites(&["AI", "AIx"], &[]));
        assert_eq!(
            codes(&either),
            ["DLA-SYNTH-0001", "DLA-SYNTH-0002", "DLA-SYNTH-0004"]
        );
        let without = browse_with_filters(&service, sites(&[], &["AI", "AIx"]));
        assert_eq!(
            without.total,
            everything.total - 3,
            "a work without a site stays under an excluded site"
        );

        let mut momo_on_aix = sites(&["AIx"], &[]);
        momo_on_aix.voice_actors.include.push("モモ".to_owned());
        let both = browse_with_filters(&service, momo_on_aix);
        assert_eq!(codes(&both), ["DLA-SYNTH-0002"]);
        assert_eq!(both.facets, everything.facets);
        assert_eq!(counts(&both.facets.voice_actors), owned(&[("モモ", 2)]));

        let month = &release_date[..7];
        let books = service
            .context(CatalogContextRequest {
                facets: sites(&["Books"], &[]),
                timeline: "release".to_owned(),
                ..CatalogContextRequest::default()
            })
            .expect("release context");
        assert_eq!(
            books
                .months
                .iter()
                .map(|bucket| (bucket.month.as_str(), bucket.count))
                .collect::<Vec<_>>(),
            [(month, 1)]
        );
        let books_month = service
            .browse(BrowseRequest {
                facets: sites(&["Books"], &[]),
                sort: "release_desc".to_owned(),
                timeline: "release".to_owned(),
                month: month.to_owned(),
                limit: 24,
                ..BrowseRequest::default()
            })
            .expect("month page");
        assert_eq!(codes(&books_month), std::slice::from_ref(&released));
        assert_eq!(
            books_month
                .day_buckets
                .iter()
                .map(|bucket| bucket.count)
                .sum::<usize>(),
            1
        );
        let updated = service
            .context(CatalogContextRequest {
                facets: sites(&["AI", "AIx"], &[]),
                timeline: "updated".to_owned(),
                ..CatalogContextRequest::default()
            })
            .expect("updated context");
        assert_eq!(service.facets().expect("catalog facets"), everything.facets);
        assert!(updated.months.iter().all(|bucket| bucket.count > 0));

        let documents = CatalogIndexSource::read_search_batch(store.as_ref(), None, 2000)
            .expect("search documents");
        let site = |code: &str| {
            documents
                .iter()
                .find(|document| document.work_code == code)
                .map(|document| document.site.as_str())
                .expect("document")
        };
        assert_eq!(site("DLA-SYNTH-0004"), "AIx");
        assert_eq!(site("DLA-SYNTH-0003"), "");
        assert_eq!(site("DLA-SYNTH-0009"), "");

        let connection = store.connection().lock().expect("catalog connection");
        let filtered = CatalogQuery {
            search: String::new(),
            facets: sites(&["AI", "AIx"], &["Home"]),
            sort: "release_desc".to_owned(),
            timeline: CatalogTimeline::Activity,
            month: None,
            day: None,
            limit: 1,
            offset: 0,
        };
        let predicate = build_predicate(&filtered);
        let filter_plan = bound_query_plan(
            &connection,
            &format!(
                "SELECT count(*) FROM catalog_work work WHERE {}",
                predicate.sql
            ),
            &predicate.values,
        );
        assert!(
            filter_plan.contains("USING COVERING INDEX catalog_work_enrichment_site"),
            "{filter_plan}"
        );
        let site_plan = bound_query_plan(&connection, SITE_FACETS, &[]);
        assert!(
            site_plan.contains("USING COVERING INDEX catalog_work_enrichment_site"),
            "{site_plan}"
        );
    }

    #[test]
    fn a_catalog_without_sites_lists_none_and_filters_without_error() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store);
        let everything = browse(&service, "", "", "code_asc", "release", 60, 0);
        assert!(everything.facets.sites.is_empty());

        let chosen = |include: Vec<String>, exclude: Vec<String>| CatalogFacetFilters {
            sites: CatalogFacetSelection { include, exclude },
            ..CatalogFacetFilters::default()
        };
        let included = browse_with_filters(&service, chosen(vec!["AIx".to_owned()], Vec::new()));
        assert_eq!(included.total, 0);
        let excluded = browse_with_filters(&service, chosen(Vec::new(), vec!["AIx".to_owned()]));
        assert_eq!(excluded.total, everything.total);
    }

    #[test]
    fn lists_and_filters_drm_as_the_website_does() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let service = CatalogService::new(store.clone());
        assert!(service.facets().expect("catalog facets").drms.is_empty());

        let directory = tempdir().expect("temporary directory");
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        {
            let connection = store.connection().lock().expect("catalog connection");
            for (code, drms, site) in [
                ("DLA-SYNTH-0001", r#"["PlayDRM"]"#, "Maniax"),
                ("DLA-SYNTH-0002", r#"["PlayDRM","Serial"]"#, "AIx"),
                ("DLA-SYNTH-0003", r#"["serial","Serial"]"#, "Maniax"),
                ("DLA-SYNTH-0004", "[]", "Maniax"),
            ] {
                connection
                    .execute(
                        "INSERT INTO catalog_work_enrichment (work_code, site_name, drm_values)
                         VALUES (?1, ?3, ?2)
                         ON CONFLICT(work_code) DO UPDATE
                         SET drm_values = excluded.drm_values, site_name = excluded.site_name",
                        params![code, drms, site],
                    )
                    .expect("DRM");
            }
        }
        let service = CatalogService::new(store.clone());
        let drms = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            drms: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let codes = |page: &CatalogPage| {
            let mut codes = page
                .items
                .iter()
                .map(|work| work.code.clone())
                .collect::<Vec<_>>();
            codes.sort();
            codes
        };

        let everything = browse(&service, "", "", "code_asc", "release", 60, 0);
        assert_eq!(
            everything
                .facets
                .drms
                .iter()
                .map(|facet| (facet.key.as_str(), facet.count))
                .collect::<Vec<_>>(),
            [("PlayDRM", 2), ("Serial", 2)],
            "a work counts once under a name it lists twice"
        );
        assert_eq!(
            codes(&browse_with_filters(&service, drms(&["serial"], &[]))),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0003"]
        );
        assert_eq!(
            codes(&browse_with_filters(
                &service,
                drms(&["PlayDRM", "Serial"], &[])
            )),
            ["DLA-SYNTH-0001", "DLA-SYNTH-0002", "DLA-SYNTH-0003"]
        );
        assert_eq!(
            browse_with_filters(&service, drms(&[], &["PlayDRM"])).total,
            everything.total - 2,
            "a work listing an excluded DRM drops out, whatever else it lists"
        );
        let mut on_maniax = drms(&["PlayDRM"], &[]);
        on_maniax.sites.include.push("Maniax".to_owned());
        assert_eq!(
            codes(&browse_with_filters(&service, on_maniax)),
            ["DLA-SYNTH-0001"]
        );

        let connection = store.connection().lock().expect("catalog connection");
        let predicate = build_predicate(&CatalogQuery {
            search: String::new(),
            facets: drms(&["PlayDRM"], &["Serial"]),
            sort: "release_desc".to_owned(),
            timeline: CatalogTimeline::Activity,
            month: None,
            day: None,
            limit: 1,
            offset: 0,
        });
        let plan = bound_query_plan(
            &connection,
            &format!(
                "SELECT count(*) FROM catalog_work work WHERE {}",
                predicate.sql
            ),
            &predicate.values,
        );
        assert_eq!(
            plan.matches("USING COVERING INDEX catalog_work_enrichment_drm")
                .count(),
            2,
            "{plan}"
        );
        let facet_plan = bound_query_plan(&connection, DRM_FACETS, &[]);
        assert!(
            facet_plan.contains("USING COVERING INDEX catalog_work_enrichment_drm"),
            "{facet_plan}"
        );
    }

    fn bound_query_plan(connection: &Connection, sql: &str, values: &[Value]) -> String {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("query plan");
        statement
            .query_map(params_from_iter(values.iter()), |row| {
                row.get::<_, String>(3)
            })
            .expect("query plan rows")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("query plan details")
            .join("\n")
    }

    #[test]
    fn filters_counts_and_reads_voice_actors_in_billing_order() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        {
            let connection = store.connection().lock().expect("catalog connection");
            for (code, names) in [
                ("DLA-SYNTH-0002", &["モモ"][..]),
                ("DLA-SYNTH-0004", &["こやまはな"][..]),
                ("DLA-SYNTH-0005", &["智代", "モモ"][..]),
            ] {
                for (position, name) in names.iter().enumerate() {
                    connection
                        .execute(
                            "INSERT INTO catalog_voice_actor (name) VALUES (?1)
                             ON CONFLICT(name) DO NOTHING",
                            params![name],
                        )
                        .expect("voice actor");
                    connection
                        .execute(
                            "INSERT INTO catalog_work_voice_actor (work_code, voice_actor_id, position)
                             SELECT ?1, voice_actor_id, ?3 FROM catalog_voice_actor WHERE name = ?2",
                            params![code, name, position as i64],
                        )
                        .expect("credit");
                }
            }
        }
        let service = CatalogService::new(store.clone());
        let voice_actors = |include: &[&str], exclude: &[&str]| CatalogFacetFilters {
            voice_actors: CatalogFacetSelection {
                include: include.iter().map(|&name| name.to_owned()).collect(),
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            },
            ..CatalogFacetFilters::default()
        };
        let codes = |page: &CatalogPage| {
            let mut codes = page
                .items
                .iter()
                .map(|work| work.code.clone())
                .collect::<Vec<_>>();
            codes.sort();
            codes
        };

        let everything = browse(&service, "", "", "code_asc", "release", 60, 0);
        assert_eq!(
            everything
                .facets
                .voice_actors
                .iter()
                .map(|facet| (
                    facet.key.as_str(),
                    facet.label.as_str(),
                    facet.label_english.as_str(),
                    facet.count
                ))
                .collect::<Vec<_>>(),
            [
                ("モモ", "モモ", "モモ", 2),
                ("こやまはな", "こやまはな", "こやまはな", 1),
                ("智代", "智代", "智代", 1),
            ]
        );

        let one = browse_with_filters(&service, voice_actors(&["モモ"], &[]));
        assert_eq!(codes(&one), ["DLA-SYNTH-0002", "DLA-SYNTH-0005"]);
        assert_eq!(one.total, 2);
        let either = browse_with_filters(&service, voice_actors(&["モモ", "こやまはな"], &[]));
        assert_eq!(
            codes(&either),
            ["DLA-SYNTH-0002", "DLA-SYNTH-0004", "DLA-SYNTH-0005"]
        );
        let narrowed = either
            .facets
            .voice_actors
            .iter()
            .map(|facet| (facet.key.as_str(), facet.count))
            .collect::<Vec<_>>();
        assert!(narrowed.contains(&("智代", 1)), "{narrowed:?}");
        let without = browse_with_filters(&service, voice_actors(&[], &["モモ"]));
        assert_eq!(without.total, everything.total - 2);

        assert_eq!(
            service
                .read("DLA-SYNTH-0005")
                .expect("credited work")
                .voice_actors,
            ["智代", "モモ"]
        );
        assert!(
            service
                .read("DLA-SYNTH-0001")
                .expect("uncredited work")
                .voice_actors
                .is_empty()
        );
        let documents = CatalogIndexSource::read_search_batch(store.as_ref(), None, 2000)
            .expect("search documents");
        let credited = documents
            .iter()
            .find(|document| document.work_code == "DLA-SYNTH-0005")
            .expect("credited document");
        assert_eq!(credited.voice_actors, ["智代", "モモ"]);
        assert!(credited.voice_actor_keys.is_empty());
        assert_eq!(
            documents
                .iter()
                .filter(|document| !document.voice_actors.is_empty())
                .count(),
            3
        );
    }

    fn recommendation_query_plan(
        connection: &Connection,
        sql: &str,
        work_code: &str,
        limit: i64,
    ) -> String {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("recommendation query plan");
        statement
            .query_map(params![work_code, limit], |row| row.get::<_, String>(3))
            .expect("recommendation query plan rows")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("recommendation query plan details")
            .join("\n")
    }

    fn browse(
        service: &CatalogService,
        search: &str,
        tag: &str,
        sort: &str,
        timeline: &str,
        limit: usize,
        offset: usize,
    ) -> CatalogPage {
        service
            .browse(BrowseRequest {
                search: search.to_owned(),
                category: String::new(),
                tag: tag.to_owned(),
                facets: CatalogFacetFilters::default(),
                sort: sort.to_owned(),
                timeline: timeline.to_owned(),
                month: String::new(),
                day: String::new(),
                limit,
                offset,
            })
            .expect("browse")
    }

    fn browse_with_filters(service: &CatalogService, facets: CatalogFacetFilters) -> CatalogPage {
        service
            .browse(BrowseRequest {
                search: String::new(),
                category: String::new(),
                tag: String::new(),
                facets,
                sort: "code_asc".to_owned(),
                timeline: "release".to_owned(),
                month: String::new(),
                day: String::new(),
                limit: 120,
                offset: 0,
            })
            .expect("filtered browse")
    }

    /// The fixture work's release at `position` unpacked as preparation
    /// unpacks it: the archive's SHA-256 as the scan records it, the day and
    /// version the catalog lists it with.
    fn unpacked(
        work: &CatalogWorkDetail,
        position: usize,
    ) -> dla_domain::package::PreparedPackageInstallation {
        use dla_domain::{
            installation::{InstallationId, RelativePath},
            package::{
                ArchiveRetentionPolicy, CatalogPackageRelease, PackageSourceSet,
                PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact,
                SourceArtifactKind,
            },
            scanner::ScanEntryId,
        };

        let rom = &work.roms[position];
        let release = CatalogPackageRelease {
            rom_position: position,
            rom_count: work.roms.len(),
            name: rom.name.clone(),
            version: rom.version.clone(),
            update_date: rom.update_date.clone(),
        };
        PreparedPackageInstallation {
            installation_id: InstallationId("installation-1".to_owned()),
            destination_root: "/library/work".to_owned(),
            content_root: None,
            preferred_action: None,
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![SourceArtifact {
                    scan_entry_id: ScanEntryId("entry-1".to_owned()),
                    kind: SourceArtifactKind::Archive,
                    relative_path: RelativePath::parse("work.zip").expect("path"),
                    size_bytes: None,
                    // The scan records the hash in lower case.
                    sha256: (!rom.sha256.is_empty()).then(|| rom.sha256.to_ascii_lowercase()),
                }],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 1,
            installed_bytes: 1,
            prepared_at: "2026-12-10T00:00:00Z".to_owned(),
            version: release.game_version(),
            inner_unpack: None,
        }
    }

    /// Every release of the test fixture, with releases added for each case,
    /// unpacked as preparation unpacks it, its version day read back through
    /// the catalog store (ADR 0094).
    #[test]
    fn a_fixture_release_is_its_update_day_or_never_updated_the_works_release_day() {
        let directory = tempdir().expect("temporary directory");
        let mut fixture = production_test_fixture();
        let rom = |name: &str, sha256: String, update_date: &str, version: &str| CatalogRom {
            name: name.to_owned(),
            size: "12".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256,
            file_count: Some(1),
            update_date: update_date.to_owned(),
            version: version.to_owned(),
        };
        for (code, roms) in [
            (
                "DLA-SYNTH-0003",
                vec![
                    rom("first.zip", "A".repeat(64), "", ""),
                    rom("second.zip", "b".repeat(64), "2025-10-31", "2"),
                ],
            ),
            (
                "DLA-SYNTH-0005",
                vec![rom("work.zip", "c".repeat(64), "", "")],
            ),
            (
                "DLA-SYNTH-0006",
                vec![rom("work.zip", String::new(), "", "")],
            ),
            (
                "DLA-SYNTH-0001",
                vec![rom("work.zip", "d".repeat(64), "", "")],
            ),
        ] {
            fixture
                .works
                .iter_mut()
                .find(|detail| detail.work.code == code)
                .expect("synthetic work")
                .roms = roms;
        }
        let store = SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store");
        let (mut updated, mut released, mut none) = (0, 0, 0);
        for work in &fixture.works {
            for (position, rom) in work.roms.iter().enumerate() {
                let prepared = unpacked(work, position);
                let day = dla_domain::fix::fix_version_day(&prepared, || {
                    store.read(&work.work.code).expect("read")
                });
                match day {
                    Some(day) if Some(&day) == prepared.version.as_ref().map(|v| &v.day) => {
                        updated += 1;
                    }
                    Some(day) => {
                        assert!(rom.update_date.trim().is_empty(), "{}", work.work.code);
                        assert_eq!(day, work.work.release_date[..10], "{}", work.work.code);
                        released += 1;
                    }
                    None => none += 1,
                }
            }
        }
        // Six releases: DLA-SYNTH-0008's and the second of 0003 with an
        // update day; the first of 0003 and 0005's never updated; of the two
        // left, 0006's has no SHA-256 and 0001 has no release day.
        assert_eq!((updated, released, none), (2, 2, 2));
    }

    /// Every dated release of the test fixture, with releases and file
    /// records added for each case, unpacked as preparation unpacks it,
    /// checked through the catalog store for being the work's release never
    /// updated, repacked (ADR 0094).
    #[test]
    fn no_dated_fixture_release_is_proven_the_release_never_updated_repacked() {
        use dla_domain::fix::{repacked_release, same_files};

        let directory = tempdir().expect("temporary directory");
        let mut fixture = production_test_fixture();
        let rom = |name: &str, sha256: String, update_date: &str, version: &str| CatalogRom {
            name: name.to_owned(),
            size: "12".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256,
            file_count: Some(1),
            update_date: update_date.to_owned(),
            version: version.to_owned(),
        };
        for (code, roms) in [
            (
                "DLA-SYNTH-0004",
                vec![
                    rom("work.zip", "a".repeat(64), "", ""),
                    rom("work-2.zip", "b".repeat(64), "2001-01-02", "2"),
                ],
            ),
            (
                "DLA-SYNTH-0005",
                vec![
                    rom("work.zip", "c".repeat(64), "", ""),
                    rom("work-2.zip", "d".repeat(64), "2025-01-10", "2"),
                ],
            ),
            (
                "DLA-SYNTH-0006",
                vec![
                    rom("work.zip", "e".repeat(64), "", ""),
                    rom("work-2.zip", "f".repeat(64), "2021-03-01", "2"),
                ],
            ),
        ] {
            fixture
                .works
                .iter_mut()
                .find(|detail| detail.work.code == code)
                .expect("synthetic work")
                .roms = roms;
        }
        for (position, sha256) in [(0, "1"), (1, "2")] {
            fixture.rom_contents.push(CatalogRomContentsFixture {
                work_code: "DLA-SYNTH-0006".to_owned(),
                rom_position: position,
                contents: CatalogRomContents {
                    status: "complete".to_owned(),
                    archive_format: "zip".to_owned(),
                    entry_count: Some(1),
                    total_uncompressed_size: Some("12".to_owned()),
                    truncated: false,
                    entries: vec![CatalogRomEntry {
                        entry_index: 0,
                        path: "game/Game.exe".to_owned(),
                        extension: "exe".to_owned(),
                        is_directory: false,
                        size: Some("12".to_owned()),
                        crc32: String::new(),
                        md5: String::new(),
                        sha1: String::new(),
                        sha256: sha256.repeat(64),
                        hash_status: "complete".to_owned(),
                    }],
                },
            });
        }
        let store = SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store");
        let (mut alone, mut no_other_day, mut no_records, mut differ, mut proven) = (0, 0, 0, 0, 0);
        let mut works_proven = std::collections::BTreeSet::new();
        for work in &fixture.works {
            let code = &work.work.code;
            let never_updated = work
                .roms
                .iter()
                .any(|rom| rom.update_date.trim().is_empty());
            for (position, rom) in work.roms.iter().enumerate() {
                if rom.update_date.trim().is_empty() {
                    continue;
                }
                if !never_updated {
                    alone += 1;
                    continue;
                }
                let detail = store.read(code).expect("read").expect("listed");
                let Some(repacked) = repacked_release(&unpacked(work, position), &detail) else {
                    no_other_day += 1;
                    continue;
                };
                let files = |position: usize| {
                    store
                        .read_rom_contents(code, position)
                        .expect("file records")
                };
                let (Some(archive), Some(original)) = (
                    files(repacked.archive),
                    repacked
                        .original
                        .iter()
                        .map(|position| files(*position))
                        .collect::<Option<Vec<_>>>(),
                ) else {
                    no_records += 1;
                    continue;
                };
                if same_files(&archive, &original) {
                    proven += 1;
                    works_proven.insert(code.clone());
                } else {
                    differ += 1;
                }
            }
        }
        // Four dated releases: DLA-SYNTH-0008's, in a work with no release
        // never updated; of the three in works with one, 0004's carries the
        // work's release day, 0005's has no file records, and 0006's has them
        // for both releases with the program changed.
        assert_eq!(
            (alone, no_other_day, no_records, differ, proven),
            (1, 1, 1, 1, 0)
        );
        assert!(works_proven.is_empty());
    }

    fn table_counts(connection: &Connection) -> std::collections::BTreeMap<String, i64> {
        let tables = connection
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .expect("table query")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("table rows")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("tables");
        tables
            .into_iter()
            .map(|table| {
                let count = connection
                    .query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
                        row.get(0)
                    })
                    .expect("row count");
                (table, count)
            })
            .collect()
    }

    #[test]
    fn a_version_two_catalog_gains_empty_voice_actor_tables_and_keeps_every_row() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("catalog.sqlite");
        let fixture = production_test_fixture();
        let before = {
            let mut connection =
                database::open(&path, &Migrations::from_slice(&CATALOG_MIGRATION_LIST[..2]))
                    .expect("version two catalog");
            let transaction = connection.transaction().expect("transaction");
            for work in &fixture.works {
                insert_work(&transaction, work).expect("work");
            }
            for rom in &fixture.rom_contents {
                insert_rom_contents(&transaction, rom).expect("ROM contents");
            }
            transaction
                .execute(
                    "INSERT INTO catalog_snapshot
                     (singleton, snapshot_id, schema_version, real_work_count,
                      synthetic_work_count, imported_at)
                     VALUES (1, 'version-two', 2, ?1, 0, '2026-12-01T00:00:00Z')",
                    params![fixture.works.len() as i64],
                )
                .expect("snapshot");
            transaction.commit().expect("commit");
            let version: i64 = connection
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .expect("version");
            assert_eq!(version, 2);
            table_counts(&connection)
        };
        assert!(!before.contains_key("catalog_voice_actor"));
        assert_eq!(before["catalog_work"], fixture.works.len() as i64);

        let store = SqliteCatalogStore::open_existing(&path).expect("upgraded catalog");
        let connection = database::open_reader(&path).expect("reader");
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, CATALOG_MIGRATION_LIST.len() as i64);
        let indexes: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master
                 WHERE type = 'index'
                   AND name IN ('catalog_work_enrichment_site', 'catalog_work_enrichment_drm')",
                [],
                |row| row.get(0),
            )
            .expect("site and DRM indexes");
        assert_eq!(indexes, 2);
        let mut after = table_counts(&connection);
        assert_eq!(after.remove("catalog_voice_actor"), Some(0));
        assert_eq!(after.remove("catalog_work_voice_actor"), Some(0));
        assert_eq!(after, before);
        let violations = connection
            .prepare("PRAGMA foreign_key_check")
            .expect("foreign key check")
            .query_map([], |_| Ok(()))
            .expect("violations")
            .count();
        assert_eq!(violations, 0);

        let work = &fixture.works[0].work;
        let read = store.read(&work.code).expect("read").expect("work");
        assert_eq!(
            (read.work.code, read.work.title),
            (work.code.clone(), work.title.clone())
        );
    }

    #[test]
    fn search_documents_carry_what_the_search_window_sorts_and_filters_by() {
        let directory = tempdir().expect("temporary directory");
        let mut fixture = production_test_fixture();
        fixture
            .works
            .iter_mut()
            .find(|detail| detail.work.code == "DLA-SYNTH-0001")
            .expect("synthetic work")
            .work
            .synthetic = true;
        let store = SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store");
        assert_eq!(
            CatalogIndexSource::catalog_fields(&store).expect("catalog fields"),
            SearchCatalogFields::default()
        );
        store
            .connection()
            .lock()
            .expect("catalog connection")
            .execute_batch(
                "INSERT INTO catalog_field_presence (field_id)
                 VALUES ('work.drm'), ('work.rating.favorites');
                 INSERT INTO catalog_work_enrichment (work_code, favorites_count, drm_values)
                 VALUES ('DLA-SYNTH-0008', 120, '[]'), ('DLA-SYNTH-0011', NULL, '[\"PlayDRM\"]')
                 ON CONFLICT(work_code) DO UPDATE SET
                   favorites_count = excluded.favorites_count,
                   drm_values = excluded.drm_values;",
            )
            .expect("enrichment");

        assert_eq!(
            CatalogIndexSource::catalog_fields(&store).expect("catalog fields"),
            SearchCatalogFields {
                favorites: true,
                drm: true
            }
        );
        let documents =
            CatalogIndexSource::read_search_batch(&store, None, 2000).expect("search documents");
        let read = |code: &str| {
            let document = documents
                .iter()
                .find(|document| document.work_code == code)
                .unwrap_or_else(|| panic!("{code}"));
            (document.favorites, document.drm, document.synthetic)
        };
        assert_eq!(read("DLA-SYNTH-0008"), (Some(120), Some(false), false));
        assert_eq!(read("DLA-SYNTH-0011"), (None, Some(true), false));
        assert_eq!(read("DLA-SYNTH-0002"), (None, None, false));
        assert_eq!(read("DLA-SYNTH-0001"), (None, None, true));
    }

    #[test]
    fn reads_every_relation_of_the_asked_works_as_parent_or_child() {
        let directory = tempdir().expect("temporary directory");
        let fixture = production_test_fixture();
        let store = SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store");
        let first = fixture.relations.first().expect("a fixture relation");
        let rows = |relations: &mut dyn Iterator<Item = &CatalogRelation>| {
            let mut rows = relations
                .map(|relation| {
                    (
                        relation.parent_work_code.clone(),
                        relation.child_work_code.clone(),
                        relation.relation_type_code.clone(),
                    )
                })
                .collect::<Vec<_>>();
            rows.sort();
            rows
        };
        for code in [&first.parent_work_code, &first.child_work_code] {
            let read = store
                .read_work_relations(&[code.to_lowercase()])
                .expect("relations");
            assert_eq!(
                rows(&mut read.iter()),
                rows(&mut fixture.relations.iter().filter(|relation| {
                    relation.parent_work_code.eq_ignore_ascii_case(code)
                        || relation.child_work_code.eq_ignore_ascii_case(code)
                })),
            );
            assert!(
                read.iter()
                    .all(|relation| !relation.relation_type_label.is_empty())
            );
        }
        assert!(store.read_work_relations(&[]).expect("no codes").is_empty());
    }
}
