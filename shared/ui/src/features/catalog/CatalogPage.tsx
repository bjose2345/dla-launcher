import { useInfiniteQuery } from "@tanstack/react-query";
import { useCallback, useMemo, useState } from "react";

import { useCatalogFacetFilters } from "./CatalogFacetFiltersProvider";
import { CatalogFiltersDrawer } from "./CatalogFiltersDrawer";
import { CatalogResults } from "./CatalogResults";
import { CatalogEmptyState, catalogSnapshotIsEmpty } from "./CatalogEmptyState";
import { catalogKeys } from "./catalogQueryKeys";
import { catalogRequest, nextCatalogOffset } from "./query";
import type { CatalogGateway, CatalogRouteState, CatalogTimeline } from "./types";
import { useCatalogFacets } from "./useCatalogFacets";
import { errorMessage } from "../../app/errorMessage";
import { usePresentation } from "../../preferences/PresentationProvider";
import { CatalogMonthlyPage } from "./CatalogMonthlyPage";

interface CatalogPageProps {
  filters: CatalogRouteState;
  gateway: CatalogGateway;
  onOpenWork?: (code: string) => void | Promise<void>;
  onRouteChange?: (
    change: Partial<Pick<CatalogRouteState, "sort" | "timeline" | "month" | "page" | "day">>,
    replace?: boolean,
  ) => void;
}

export function CatalogPage(props: CatalogPageProps) {
  if (props.gateway.context && props.onRouteChange) {
    return (
      <CatalogMonthlyPage
        route={props.filters}
        gateway={{ browse: props.gateway.browse, context: props.gateway.context, facets: props.gateway.facets }}
        onOpenWork={props.onOpenWork}
        onRouteChange={props.onRouteChange}
      />
    );
  }
  return <LegacyCatalogPage filters={props.filters} gateway={props.gateway} onOpenWork={props.onOpenWork} />;
}

function LegacyCatalogPage({ filters, gateway, onOpenWork }: Omit<CatalogPageProps, "onRouteChange">) {
  const { locale, t } = usePresentation();
  const [timeline, setTimeline] = useState<CatalogTimeline>("added");
  const { filters: facetFilters, setFilters: setFacetFilters } = useCatalogFacetFilters();
  const [filtersOpen, setFiltersOpen] = useState(false);
  const openFilters = useCallback(() => setFiltersOpen(true), []);
  const closeFilters = useCallback(() => setFiltersOpen(false), []);
  const { facets, facetName } = useCatalogFacets(gateway, true);
  const catalog = useInfiniteQuery({
    queryKey: catalogKeys.browse(filters, facetFilters, timeline),
    initialPageParam: 0,
    queryFn: ({ pageParam }) => gateway.browse(catalogRequest(filters, pageParam, timeline, facetFilters)),
    getNextPageParam: nextCatalogOffset,
    placeholderData: (previousData) => previousData,
  });
  const pages = catalog.data?.pages ?? [];
  const firstPage = pages[0];
  const works = useMemo(() => pages.flatMap((page) => page.items), [pages]);
  const total = firstPage?.total ?? 0;

  return (
    <main className="catalog-shell">
      {catalog.isError && (
        <section className="catalog-error" role="alert">
          <strong>{t("catalog.bindingFailed")}</strong>
          <span>{t("common.technicalDetail", { detail: errorMessage(catalog.error) })}</span>
          <button type="button" onClick={() => void catalog.refetch()}>{t("detail.tryAgain")}</button>
        </section>
      )}

      {catalog.isPending && <CatalogLoading />}

      {firstPage && catalogSnapshotIsEmpty(firstPage.snapshot) ? (
        <CatalogEmptyState />
      ) : firstPage ? (
        <CatalogResults
          works={works}
          total={total}
          sort={filters.sort}
          timeline={timeline}
          facetFilters={facetFilters}
          facetName={facetName}
          englishLabels={locale !== "ja-JP"}
          hasMore={!catalog.isPlaceholderData && catalog.hasNextPage}
          fetchingMore={catalog.isFetchingNextPage}
          onLoadMore={catalog.fetchNextPage}
          onOpenWork={onOpenWork}
          onTimelineChange={setTimeline}
          onFacetFiltersChange={setFacetFilters}
          onOpenFilters={openFilters}
        />
      ) : null}
      <CatalogFiltersDrawer
        open={filtersOpen}
        facets={facets}
        facetName={facetName}
        filters={facetFilters}
        onChange={setFacetFilters}
        onClose={closeFilters}
      />
    </main>
  );
}

function CatalogLoading() {
  const { t } = usePresentation();
  return (
    <section className="catalog-loading" aria-label={t("catalog.loading")}>
      {Array.from({ length: 7 }, (_, index) => <span key={index} />)}
    </section>
  );
}
