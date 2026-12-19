//! Times the catalog read paths behind the browse route against an imported
//! catalog: the first open with its pending migrations, the filter lists,
//! month context, a Grid page, Line day slices read one at a time and
//! concurrently, one work detail, and a 24-work hydration.
//!
//! ```bash
//! cargo run --release -p dla-sqlite --example catalog_browse_bench -- <catalog.sqlite> [iterations]
//! ```

use std::{
    env,
    error::Error,
    path::Path,
    process::ExitCode,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use dla_application::{
    catalog::{
        CatalogContextQuery, CatalogDay, CatalogError, CatalogFacetFilters, CatalogFacetSelection,
        CatalogMonth, CatalogQuery, CatalogReader, CatalogTimeline,
    },
    search::CatalogIndexSource,
};
use dla_sqlite::SqliteCatalogStore;

const DEFAULT_ITERATIONS: usize = 20;
const CONCURRENT_DAYS: usize = 8;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("catalog browse bench failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let path = env::args()
        .nth(1)
        .ok_or("usage: catalog_browse_bench <catalog.sqlite> [iterations]")?;
    let iterations = env::args()
        .nth(2)
        .map(|value| value.parse::<usize>())
        .transpose()?
        .unwrap_or(DEFAULT_ITERATIONS)
        .clamp(1, 500);
    let opened = Instant::now();
    let store = Arc::new(SqliteCatalogStore::open_existing(Path::new(&path))?);
    println!(
        "first open, with migrations   {:>8.2} ms",
        millis(opened.elapsed())
    );
    let snapshot = CatalogIndexSource::snapshot(&*store)?;
    println!(
        "catalog {} ({} real works), {iterations} warm iterations",
        snapshot.id, snapshot.real_works
    );

    let context_query = CatalogContextQuery {
        facets: no_filters(),
        timeline: CatalogTimeline::Activity,
    };
    let context = store.context(&context_query)?;
    let month = CatalogMonth::parse(&context.default_month).ok_or("default month")?;
    // A fresh store per call bypasses the per-generation caches.
    measure("filter lists, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .facets()
            .map(|_| ())
    })?;
    let facets = store.facets()?;
    measure("filter lists, cached", iterations, || {
        store.facets().map(|_| ())
    })?;
    measure("context, no filters, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .context(&context_query)
            .map(|_| ())
    })?;
    measure("context, no filters, cached", iterations, || {
        store.context(&context_query).map(|_| ())
    })?;

    let updated_query = CatalogContextQuery {
        facets: no_filters(),
        timeline: CatalogTimeline::Updated,
    };
    measure("context, Updated, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .context(&updated_query)
            .map(|_| ())
    })?;

    let mut one_tag = no_filters();
    if let Some(tag) = facets.genres.first() {
        one_tag.genres.include.push(tag.key.clone());
    }
    let tag_query = CatalogContextQuery {
        facets: one_tag,
        timeline: CatalogTimeline::Activity,
    };
    measure("context, one tag, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .context(&tag_query)
            .map(|_| ())
    })?;
    measure("context, one tag, cached", iterations, || {
        store.context(&tag_query).map(|_| ())
    })?;

    let mut ai_sites = no_filters();
    ai_sites.sites.include.extend(
        facets
            .sites
            .iter()
            .filter(|site| site.key.to_ascii_lowercase().starts_with("ai"))
            .map(|site| site.key.clone()),
    );
    let site_query = CatalogContextQuery {
        facets: ai_sites.clone(),
        timeline: CatalogTimeline::Activity,
    };
    measure("context, AI sites, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .context(&site_query)
            .map(|_| ())
    })?;
    measure("context, AI sites, cached", iterations, || {
        store.context(&site_query).map(|_| ())
    })?;

    let page_query = CatalogQuery {
        search: String::new(),
        facets: no_filters(),
        sort: "release_desc".to_owned(),
        timeline: CatalogTimeline::Activity,
        month: Some(month.clone()),
        day: None,
        limit: 24,
        offset: 0,
    };
    let page = store.browse(&page_query)?;
    measure("grid page 1", iterations, || {
        store.browse(&page_query).map(|_| ())
    })?;
    let site_page_query = CatalogQuery {
        facets: ai_sites,
        ..page_query.clone()
    };
    measure("grid page 1, AI sites", iterations, || {
        store.browse(&site_page_query).map(|_| ())
    })?;
    let mut drm = no_filters();
    drm.drms
        .include
        .extend(facets.drms.first().map(|drm| drm.key.clone()));
    let drm_page_query = CatalogQuery {
        facets: drm.clone(),
        ..page_query.clone()
    };
    measure("grid page 1, one DRM", iterations, || {
        store.browse(&drm_page_query).map(|_| ())
    })?;
    let drm_query = CatalogContextQuery {
        facets: drm,
        timeline: CatalogTimeline::Activity,
    };
    measure("context, one DRM, cold", iterations, || {
        SqliteCatalogStore::open_existing(Path::new(&path))?
            .context(&drm_query)
            .map(|_| ())
    })?;

    let days = page
        .day_buckets
        .iter()
        .filter(|bucket| bucket.count > 0)
        .take(CONCURRENT_DAYS)
        .map(|bucket| CatalogDay::parse(&bucket.day, &month).ok_or("day"))
        .collect::<Result<Vec<_>, _>>()?;
    let day_queries = days
        .iter()
        .map(|day| CatalogQuery {
            day: Some(day.clone()),
            limit: 12,
            ..page_query.clone()
        })
        .collect::<Vec<_>>();
    measure(
        &format!("{} line days, sequential", day_queries.len()),
        iterations,
        || {
            day_queries
                .iter()
                .try_for_each(|query| store.browse(query).map(|_| ()))
        },
    )?;
    measure(
        &format!("{} line days, concurrent", day_queries.len()),
        iterations,
        || {
            let handles = day_queries
                .iter()
                .cloned()
                .map(|query| {
                    let store = Arc::clone(&store);
                    thread::spawn(move || store.browse(&query).map(|_| ()))
                })
                .collect::<Vec<_>>();
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| CatalogError::persistence("day thread panicked"))??;
            }
            Ok::<(), CatalogError>(())
        },
    )?;

    let code = page
        .items
        .first()
        .map(|work| work.code.clone())
        .ok_or("empty page")?;
    measure("work detail", iterations, || store.read(&code).map(|_| ()))?;
    let codes = page
        .items
        .iter()
        .map(|work| work.code.clone())
        .collect::<Vec<_>>();
    measure("read_works(24)", iterations, || {
        store.read_works(&codes).map(|_| ())
    })?;
    Ok(())
}

fn no_filters() -> CatalogFacetFilters {
    CatalogFacetFilters {
        ages: CatalogFacetSelection::default(),
        languages: CatalogFacetSelection::default(),
        categories: CatalogFacetSelection::default(),
        sites: CatalogFacetSelection::default(),
        genres: CatalogFacetSelection::default(),
        file_types: CatalogFacetSelection::default(),
        miscellanies: CatalogFacetSelection::default(),
        drms: CatalogFacetSelection::default(),
        circles: CatalogFacetSelection::default(),
        voice_actors: CatalogFacetSelection::default(),
    }
}

fn measure<E: Error + 'static>(
    label: &str,
    iterations: usize,
    mut operation: impl FnMut() -> Result<(), E>,
) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    operation()?;
    let first = started.elapsed();
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let started = Instant::now();
        operation()?;
        samples.push(started.elapsed());
    }
    samples.sort();
    println!(
        "{label:<28} first {:>8.2} ms   p50 {:>8.2} ms   p95 {:>8.2} ms",
        millis(first),
        millis(samples[samples.len() / 2]),
        millis(samples[(samples.len() * 95 / 100).min(samples.len() - 1)]),
    );
    Ok(())
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
