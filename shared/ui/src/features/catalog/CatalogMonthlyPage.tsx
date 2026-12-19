import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { errorMessage } from "../../app/errorMessage";
import { usePresentation } from "../../preferences/PresentationProvider";
import { useCatalogFacetFilters } from "./CatalogFacetFiltersProvider";
import { CatalogEmptyState, catalogSnapshotIsEmpty } from "./CatalogEmptyState";
import { CatalogFiltersDrawer } from "./CatalogFiltersDrawer";
import { CatalogMonthlyResults } from "./CatalogMonthlyResults";
import { catalogFacetFilterKey, catalogFacetCounts, emptyCatalogFacetCatalog } from "./catalogFilters";
import { reconcileCatalogMonth } from "./catalogMonth";
import { catalogGridPageSize } from "./catalogPagination";
import { catalogKeys } from "./catalogQueryKeys";
import { catalogContextRequest, catalogRequest, isCatalogMonth } from "./query";
import type {
  CatalogBrowsePage,
  CatalogContext,
  CatalogContextRequest,
  CatalogGateway,
  CatalogRouteState,
} from "./types";
import { useCatalogFacets } from "./useCatalogFacets";

interface MonthlyGateway extends CatalogGateway {
  context(request: CatalogContextRequest): Promise<CatalogContext>;
}

interface CatalogMonthlyPageProps {
  route: CatalogRouteState;
  gateway: MonthlyGateway;
  onOpenWork?: (code: string) => void | Promise<void>;
  onRouteChange: (
    change: Partial<Pick<CatalogRouteState, "sort" | "timeline" | "month" | "page" | "day">>,
    replace?: boolean,
  ) => void;
}

export function CatalogMonthlyPage({
  route,
  gateway,
  onOpenWork,
  onRouteChange,
}: CatalogMonthlyPageProps) {
  const { locale, t } = usePresentation();
  const { filters: facetFilters, setFilters: setFacetFilters } = useCatalogFacetFilters();
  const [filtersOpen, setFiltersOpen] = useState(false);
  const openFilters = useCallback(() => setFiltersOpen(true), []);
  const closeFilters = useCallback(() => setFiltersOpen(false), []);
  const filterKey = `${route.category}:${route.tag}:${catalogFacetFilterKey(facetFilters)}`;
  const facetCounts = catalogFacetCounts(facetFilters);
  const filterCount = facetCounts.include
    + facetCounts.exclude
    + Number(Boolean(route.category))
    + Number(Boolean(route.tag));
  const previousFilters = useRef({ key: filterKey, count: filterCount });
  const preferLatest = useRef(false);
  const filtersChanged = useRef(false);

  useEffect(() => {
    if (previousFilters.current.key === filterKey) return;
    preferLatest.current = previousFilters.current.count > 0 && filterCount === 0;
    filtersChanged.current = true;
    previousFilters.current = { key: filterKey, count: filterCount };
  }, [filterCount, filterKey]);

  // The previous context stays while the next one loads, so the results and
  // the drawer above them stay on screen when a filter changes.
  const context = useQuery({
    queryKey: catalogKeys.context(route.category, route.tag, facetFilters, route.timeline),
    queryFn: () => gateway.context(catalogContextRequest(route, route.timeline, facetFilters)),
    placeholderData: keepPreviousData,
  });
  const { facets, facetName } = useCatalogFacets(gateway, true);
  const contextValue = context.data;
  // The context of the filters now chosen. A choice undone before its context
  // arrives returns to the same cached object, so the month and page are
  // reconciled when the context settles, not when the shown object changes.
  const settled = context.isPlaceholderData ? undefined : contextValue;

  useEffect(() => {
    if (!settled) return;
    const nextMonth = reconcileCatalogMonth(
      route.month,
      settled.months,
      settled.defaultMonth,
      preferLatest.current,
    );
    const resetPage = filtersChanged.current || nextMonth !== route.month;
    preferLatest.current = false;
    filtersChanged.current = false;
    if (nextMonth !== route.month) {
      onRouteChange({ month: nextMonth, page: 1, day: "" }, true);
    } else if (resetPage && route.page !== 1) {
      onRouteChange({ page: 1 }, true);
    }
  }, [settled, onRouteChange, route.month, route.page]);

  const enabled = Boolean(settled && isCatalogMonth(route.month));
  const lockedDay = route.day.startsWith(route.month) ? route.day : "";
  const scope = [route.search, route.category, route.tag, route.sort, route.timeline, route.month] as const;
  // The month page always describes the whole month (totals and the day
  // rail); a locked day lists through its own page query.
  const page = useQuery({
    queryKey: ["catalog-month", ...scope, facetFilters, lockedDay ? 1 : route.page],
    queryFn: () => gateway.browse(catalogRequest(
      route,
      lockedDay ? 0 : (route.page - 1) * catalogGridPageSize,
      route.timeline,
      facetFilters,
      route.month,
      "",
      catalogGridPageSize,
    )),
    enabled,
    placeholderData: keepWhileFiltering(scope),
  });
  const dayPage = useQuery({
    queryKey: ["catalog-month-day-page", ...scope, lockedDay, facetFilters, route.page],
    queryFn: () => gateway.browse(catalogRequest(
      route,
      (route.page - 1) * catalogGridPageSize,
      route.timeline,
      facetFilters,
      route.month,
      lockedDay,
      catalogGridPageSize,
    )),
    enabled: enabled && Boolean(lockedDay),
    placeholderData: keepWhileFiltering([...scope, lockedDay]),
  });
  const listing = lockedDay ? dayPage.data : page.data;
  const listingPending = lockedDay ? dayPage.isPending : page.isPending;
  const loading = !listing && (context.isPlaceholderData || (enabled && listingPending));

  useEffect(() => {
    if (!listing) return;
    const totalPages = Math.max(1, Math.ceil(listing.total / catalogGridPageSize));
    if (route.page > totalPages) onRouteChange({ page: totalPages }, true);
  }, [listing, onRouteChange, route.page]);

  const filters = useMemo(() => ({
    search: route.search,
    category: route.category,
    tag: route.tag,
    sort: route.sort,
  }), [route.category, route.search, route.sort, route.tag]);
  const changeFacetFilters = useCallback((next: typeof facetFilters) => {
    setFacetFilters(next);
    if (route.page !== 1 || route.day) onRouteChange({ page: 1, day: "" }, true);
  }, [onRouteChange, route.day, route.page, setFacetFilters]);

  return (
    <main className="catalog-shell">
      {(context.isError || page.isError || dayPage.isError) && (
        <section className="catalog-error" role="alert">
          <strong>{t("catalog.bindingFailed")}</strong>
          <span>{t("common.technicalDetail", { detail: errorMessage(context.error ?? page.error ?? dayPage.error) })}</span>
          <button
            type="button"
            onClick={() => void (context.isError ? context.refetch() : page.isError ? page.refetch() : dayPage.refetch())}
          >
            {t("detail.tryAgain")}
          </button>
        </section>
      )}
      {!contextValue && context.isPending && <CatalogMonthlyLoading />}
      {contextValue && catalogSnapshotIsEmpty(contextValue.snapshot) ? (
        <CatalogEmptyState />
      ) : contextValue ? (
        <CatalogMonthlyResults
          route={route}
          filters={filters}
          context={contextValue}
          page={page.data ?? emptyPage(contextValue)}
          dayPage={lockedDay ? dayPage.data ?? null : null}
          lockedDay={lockedDay}
          loading={loading}
          gateway={gateway}
          facetFilters={facetFilters}
          facetName={facetName}
          englishLabels={locale !== "ja-JP"}
          onFacetFiltersChange={changeFacetFilters}
          onOpenFilters={openFilters}
          onOpenWork={onOpenWork}
          onRouteChange={onRouteChange}
        />
      ) : null}
      <CatalogFiltersDrawer
        open={filtersOpen}
        facets={facets}
        facetName={facetName}
        filters={facetFilters}
        onChange={changeFacetFilters}
        onClose={closeFilters}
      />
    </main>
  );
}

/**
 * Keeps the listing on screen while only the filters or the page change, so
 * the results refresh in place; another month, order or timeline loads anew.
 */
function keepWhileFiltering(scope: readonly unknown[]) {
  return <Page,>(previous: Page | undefined, previousQuery?: { queryKey: readonly unknown[] }) => {
    const previousScope = previousQuery?.queryKey.slice(1, scope.length + 1) ?? [];
    return scope.every((value, index) => Object.is(value, previousScope[index])) ? previous : undefined;
  };
}

function emptyPage(context: CatalogContext): CatalogBrowsePage {
  return {
    items: [],
    total: 0,
    unfilteredTotal: 0,
    limit: catalogGridPageSize,
    offset: 0,
    hasMore: false,
    categories: [],
    tags: [],
    facets: emptyCatalogFacetCatalog(),
    dayBuckets: [],
    snapshot: context.snapshot,
  };
}

function CatalogMonthlyLoading() {
  const { t } = usePresentation();
  return (
    <section className="catalog-loading" aria-label={t("catalog.loadingMonth")}>
      {Array.from({ length: 7 }, (_, index) => <span key={index} />)}
    </section>
  );
}
