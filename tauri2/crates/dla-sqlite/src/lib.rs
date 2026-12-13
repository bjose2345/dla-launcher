mod android_app;
mod applied_fix;
mod catalog;
mod catalog_generation;
mod cheat;
mod database;
mod delivery;
mod file_names;
mod game_translation;
mod history;
mod import;
mod installation;
mod launch;
mod library;
mod maintenance;
mod media;
mod old_version;
mod own_work;
mod package_preparation;
mod preference;
mod save_backup;
mod scanner;
mod shelves;
mod translation;

pub use catalog::{ReloadableCatalogStore, SqliteCatalogStore};
pub use catalog_generation::StoredCatalogGeneration;
pub use history::HistoryPruneReport;
pub use import::{
    CatalogDatabaseCounts, CatalogDatabaseFinalizeProgress, CatalogDatabaseFinalizeStage,
    SqliteCatalogImportWriter, database_size,
};
pub use library::SqliteLibraryStore;
pub use translation::SqliteTranslationStore;

pub fn current_timestamp() -> String {
    database::now_rfc3339()
}
