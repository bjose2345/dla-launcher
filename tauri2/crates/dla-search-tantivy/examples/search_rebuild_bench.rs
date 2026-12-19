//! Times a complete Tantivy rebuild from an imported catalog into a throwaway
//! cache directory, then a few representative queries, name suggestions and
//! the works of the first suggested tag alone through the search service.
//!
//! ```bash
//! cargo run --release -p dla-search-tantivy --example search_rebuild_bench -- <catalog.sqlite>
//! ```

use std::{
    env,
    error::Error,
    fs,
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use dla_application::{
    catalog::{CatalogFacetFilters, CatalogFacetSelection},
    search::{
        CatalogSearchService, SearchRequest, SearchSort, SearchSuggestionKind,
        SearchSuggestionRequest,
    },
};
use dla_search_tantivy::TantivyCatalogSearch;
use dla_sqlite::SqliteCatalogStore;

const QUERIES: [&str; 4] = ["RJ0132", "whisp", "おねえさん", "asmr 耳かき"];
const SUGGESTED: [&str; 5] = ["fantasy", "hosh", "ファンタ", "good comp", "ai"];
const WARM_ITERATIONS: usize = 20;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("search rebuild bench failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let path = env::args()
        .nth(1)
        .ok_or("usage: search_rebuild_bench <catalog.sqlite>")?;
    let store = Arc::new(SqliteCatalogStore::open_existing(Path::new(&path))?);
    let cache = tempfile::tempdir()?;
    let index = Arc::new(TantivyCatalogSearch::open(
        cache.path().join("search/catalog"),
    )?);
    let service = CatalogSearchService::new(
        Arc::clone(&store) as Arc<_>,
        Arc::clone(&store) as Arc<_>,
        index as Arc<_>,
    );

    let started = Instant::now();
    let status = service.rebuild()?;
    println!(
        "rebuild: {:?}, {} documents in {:.2} s, {:.1} MB on disk",
        status.state,
        status.indexed_documents,
        started.elapsed().as_secs_f64(),
        directory_bytes(Path::new(&status.index_path))? as f64 / 1_000_000.0,
    );

    for text in QUERIES {
        let request = || SearchRequest {
            text: text.to_owned(),
            limit: 24,
            ..SearchRequest::default()
        };
        let (total, first, samples) = timed(|| Ok(service.search(request())?.total))?;
        report("search", text, total, first, &samples);
    }
    let newest = || SearchRequest {
        text: "asmr".to_owned(),
        sort: SearchSort::ReleaseDesc,
        limit: 24,
        ..SearchRequest::default()
    };
    let (total, first, samples) = timed(|| Ok(service.search(newest())?.total))?;
    report("newest", "asmr", total, first, &samples);
    for text in SUGGESTED {
        let request = || SearchSuggestionRequest {
            text: text.to_owned(),
            limit: 8,
        };
        let (found, first, samples) = timed(|| Ok(service.suggestions(request())?.len()))?;
        report("suggest", text, found, first, &samples);
    }
    let tag = service
        .suggestions(SearchSuggestionRequest {
            text: SUGGESTED[0].to_owned(),
            limit: 8,
        })?
        .into_iter()
        .find(|suggestion| suggestion.kind == SearchSuggestionKind::Tag);
    if let Some(tag) = tag {
        let filtered = || SearchRequest {
            facets: CatalogFacetFilters {
                genres: CatalogFacetSelection {
                    include: vec![tag.key.clone()],
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
            limit: 24,
            ..SearchRequest::default()
        };
        let (total, first, samples) = timed(|| Ok(service.search(filtered())?.total))?;
        report("filter", &tag.label, total, first, &samples);
    }
    let sites = service
        .suggestions(SearchSuggestionRequest {
            text: "ai".to_owned(),
            limit: 8,
        })?
        .into_iter()
        .filter(|suggestion| suggestion.kind == SearchSuggestionKind::Site)
        .map(|suggestion| suggestion.key)
        .collect::<Vec<_>>();
    if !sites.is_empty() {
        let label = sites.join(" + ");
        let filtered = || SearchRequest {
            text: "asmr".to_owned(),
            facets: CatalogFacetFilters {
                sites: CatalogFacetSelection {
                    include: sites.clone(),
                    exclude: Vec::new(),
                },
                ..CatalogFacetFilters::default()
            },
            limit: 24,
            ..SearchRequest::default()
        };
        let (total, first, samples) = timed(|| Ok(service.search(filtered())?.total))?;
        report("site", &label, total, first, &samples);
    }
    Ok(())
}

fn timed(
    mut operation: impl FnMut() -> Result<usize, Box<dyn Error>>,
) -> Result<(usize, Duration, Vec<Duration>), Box<dyn Error>> {
    let started = Instant::now();
    let found = operation()?;
    let first = started.elapsed();
    let mut samples = Vec::with_capacity(WARM_ITERATIONS);
    for _ in 0..WARM_ITERATIONS {
        let started = Instant::now();
        operation()?;
        samples.push(started.elapsed());
    }
    samples.sort();
    Ok((found, first, samples))
}

fn report(kind: &str, text: &str, found: usize, first: Duration, samples: &[Duration]) {
    println!(
        "{kind:<7} {text:<14} {found:>5} found   first {:>7.2} ms   p50 {:>7.2} ms   p95 {:>7.2} ms",
        millis(first),
        millis(samples[samples.len() / 2]),
        millis(samples[(samples.len() * 95 / 100).min(samples.len() - 1)]),
    );
}

fn directory_bytes(path: &Path) -> Result<u64, Box<dyn Error>> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let metadata = entry?.metadata()?;
        total += if metadata.is_dir() { 0 } else { metadata.len() };
    }
    Ok(total)
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
