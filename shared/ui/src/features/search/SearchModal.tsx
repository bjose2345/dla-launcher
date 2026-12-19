import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  CircleUserRound,
  Clock3,
  Database,
  History,
  LoaderCircle,
  Mic,
  RotateCw,
  Search,
  Shield,
  Store,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { markCoverSource, withCoverTransition } from "../../app/coverTransition";
import { errorMessage } from "../../app/errorMessage";
import { operationIsTerminal } from "../../app/operationStage";
import { ProgressBar } from "../../app/ProgressBar";
import { useModalDialog } from "../../app/useModalDialog";
import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import type { MessageKey } from "../../i18n/catalogs";
import {
  CatalogFilterChip,
  CatalogPager,
  CatalogWorkCard,
  SortSelector,
  catalogFacetCounts,
  catalogFacetFilterKey,
  catalogFacetGroups,
  catalogFacetState,
  catalogSortOptions,
  cycleCatalogFacet,
  emptyCatalogFacetFilters,
  setCatalogFacetState,
  type CatalogFacetFilters,
  type CatalogFacetGroup,
  type CatalogGateway,
} from "../catalog";
import { catalogKeys } from "../catalog/catalogQueryKeys";
import { localizedName } from "../catalog/localizedNames";
import { useCatalogFacets, type CatalogFacetName } from "../catalog/useCatalogFacets";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import {
  clearRecentSearches,
  readRecentSearches,
  recordRecentSearch,
} from "./recentSearches";
import { highlightParts } from "./searchHighlight";
import { TriStateSlider, type TriValue } from "./TriStateSlider";
import type {
  SearchCatalogFields,
  SearchDrm,
  SearchGateway,
  SearchIndexStatus,
  SearchRebuildProgress,
  SearchResultItem,
  SearchSort,
  SearchSuggestion,
  SearchSuggestionKind,
} from "./types";

const SEARCH_PAGE_SIZE = 24;
const SEARCH_INDEX_QUERY_KEY = catalogKeys.searchIndex;
const SEARCH_REBUILD_QUERY_KEY = catalogKeys.searchRebuild;
const SUGGESTION_LIMIT = 8;
const SHORTEST_SUGGESTED_TEXT = 2;
const suggestionKinds: ReadonlyArray<{
  kind: SearchSuggestionKind;
  title: MessageKey;
  icon: ReactNode;
}> = [
  { kind: "voice_actor", title: "search.voiceActors", icon: <Mic aria-hidden="true" /> },
  { kind: "site", title: "search.sites", icon: <Store aria-hidden="true" /> },
  { kind: "tag", title: "search.tags", icon: <Tag aria-hidden="true" /> },
  { kind: "circle", title: "search.circles", icon: <CircleUserRound aria-hidden="true" /> },
];
const suggestionGroups: Record<SearchSuggestionKind, CatalogFacetGroup> = {
  voice_actor: "voiceActors",
  site: "sites",
  tag: "genres",
  circle: "circles",
};
const drmByPosition: Record<TriValue, SearchDrm> = {
  without: "drm_free",
  any: "any",
  with: "has_drm",
};
const drmPosition: Record<SearchDrm, TriValue> = {
  drm_free: "without",
  any: "any",
  has_drm: "with",
};

export function SearchModal({
  open,
  gateway,
  catalogGateway,
  onClose,
  onOpenWork,
}: {
  open: boolean;
  gateway: SearchGateway;
  /** Names the chosen filters. */
  catalogGateway: Pick<CatalogGateway, "browse" | "facets">;
  onClose: () => void;
  onOpenWork: (code: string) => void | Promise<void>;
}) {
  const { locale, t } = usePresentation();
  // The window's own filters, apart from the catalog page's, kept like the
  // typed text while the window is closed (ADR 0099).
  const [filters, setFilters] = useState<CatalogFacetFilters>(emptyCatalogFacetFilters);
  const queryClient = useQueryClient();
  const input = useRef<HTMLInputElement>(null);
  const autoPrepareKey = useRef("");
  const [text, setText] = useState("");
  const [debouncedText, setDebouncedText] = useState("");
  const [page, setPage] = useState(1);
  const [selectedIndex, setSelectedIndex] = useState(-1);
  const [sort, setSort] = useState<SearchSort>("relevance");
  const [drm, setDrm] = useState<SearchDrm>("any");
  const [recent, setRecent] = useState(readRecentSearches);
  const modalRef = useRef<HTMLElement>(null);
  useModalDialog({ open, dialog: modalRef, onClose, initialFocus: () => input.current });

  const indexStatus = useQuery({
    queryKey: SEARCH_INDEX_QUERY_KEY,
    queryFn: () => gateway.status(),
    enabled: open,
    refetchInterval: (query) => query.state.data?.state === "building" ? 500 : false,
  });
  const rebuildProgress = useQuery({
    queryKey: SEARCH_REBUILD_QUERY_KEY,
    queryFn: () => gateway.readRebuildProgress(),
    enabled: open,
    refetchInterval: (query) => query.state.data && !operationIsTerminal(query.state.data.stage) ? 500 : false,
  });
  const rebuild = useMutation({
    mutationFn: () => gateway.rebuild(),
    onSuccess: (progress) => {
      queryClient.setQueryData(SEARCH_REBUILD_QUERY_KEY, progress);
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: SEARCH_INDEX_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: SEARCH_REBUILD_QUERY_KEY });
    },
  });
  const cancelRebuild = useMutation({
    mutationFn: (operationId: string) => gateway.cancelRebuild(operationId),
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: SEARCH_INDEX_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: SEARCH_REBUILD_QUERY_KEY });
    },
  });
  const cleanupCache = useMutation({
    mutationFn: () => gateway.cleanupCache(),
  });

  useEffect(() => {
    const timer = window.setTimeout(() => setDebouncedText(text.trim()), 160);
    return () => window.clearTimeout(timer);
  }, [text]);

  const status = indexStatus.data;
  const catalogFields = status?.catalogFields;
  const sortOptions = useMemo(() => searchSortOptions(catalogFields), [catalogFields]);
  const shownSort = sortOptions.some((option) => option.value === sort) ? sort : "relevance";
  const shownDrm = catalogFields?.drm ? drm : "any";
  const filterKey = catalogFacetFilterKey(filters);
  const filterCounts = catalogFacetCounts(filters);
  const filtered = filterCounts.include + filterCounts.exclude > 0;
  const searching = debouncedText.length > 0 || filtered;
  useEffect(() => {
    setPage(1);
    setSelectedIndex(-1);
  }, [debouncedText, filterKey, shownSort, shownDrm]);

  const currentRebuild = rebuildProgress.data;
  const rebuildActive = Boolean(currentRebuild && !operationIsTerminal(currentRebuild.stage));
  useEffect(() => {
    if (!open || !status || rebuild.isPending || rebuildActive) return;
    if (status.state !== "missing" && status.state !== "stale") return;
    const key = `${status.state}:${status.catalogSnapshotId}:${status.generation}`;
    if (autoPrepareKey.current === key) return;
    autoPrepareKey.current = key;
    rebuild.mutate();
  }, [open, rebuild, rebuildActive, status]);

  useGatewaySubscription(
    open ? gateway.subscribeRebuildProgress.bind(gateway) : null,
    (progress) => {
      queryClient.setQueryData<SearchRebuildProgress | null>(SEARCH_REBUILD_QUERY_KEY, progress);
      if (operationIsTerminal(progress.stage)) {
        void queryClient.invalidateQueries({ queryKey: SEARCH_INDEX_QUERY_KEY });
      }
    },
    [gateway, open],
  );

  const archiveHash = isArchiveHash(debouncedText);
  const textSearchReady = status?.state === "ready";
  const canSearch = searching && (archiveHash || textSearchReady);
  const results = useQuery({
    queryKey: catalogKeys.search(debouncedText, filterKey, shownSort, shownDrm, page),
    queryFn: async () => {
      const started = performance.now();
      const response = await gateway.search({
        text: debouncedText,
        facets: filters,
        sort: shownSort,
        drm: shownDrm,
        limit: SEARCH_PAGE_SIZE,
        offset: (page - 1) * SEARCH_PAGE_SIZE,
      });
      return { response, seconds: (performance.now() - started) / 1_000 };
    },
    enabled: open && canSearch,
    placeholderData: (previous) => previous,
  });
  const suggestTyped = debouncedText.length >= SHORTEST_SUGGESTED_TEXT && !archiveHash;
  const suggestions = useQuery({
    queryKey: catalogKeys.searchSuggestions(debouncedText),
    queryFn: () => gateway.suggestions(debouncedText, SUGGESTION_LIMIT),
    enabled: open && suggestTyped && textSearchReady,
    placeholderData: (previous) => previous,
  });
  const response = results.data?.response;
  const items = response?.items ?? [];
  const total = response?.total ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / SEARCH_PAGE_SIZE));
  const suggestionRows = useMemo(() => suggestionKinds.flatMap((row) => {
    const found = suggestions.data?.filter((suggestion) => suggestion.kind === row.kind) ?? [];
    return found.length > 0 ? [{ ...row, suggestions: found }] : [];
  }), [suggestions.data]);
  // Read while suggestions show too, so a chosen one is named at once.
  const { facetName } = useCatalogFacets(catalogGateway, open && (filtered || suggestionRows.length > 0));

  useEffect(() => {
    if (selectedIndex >= items.length) setSelectedIndex(items.length > 0 ? 0 : -1);
  }, [items.length, selectedIndex]);

  if (!open) return null;

  // The search closes inside the transition, so the card the cover grows
  // from is still on screen when the old page is captured.
  const openResult = (item: SearchResultItem) => {
    setRecent(recordRecentSearch(debouncedText));
    withCoverTransition(async () => {
      onClose();
      await onOpenWork(item.work.code);
    });
  };
  const handleInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (items.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      event.preventDefault();
      setSelectedIndex((current) => (current + 1 + items.length) % items.length);
    }
    if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      event.preventDefault();
      setSelectedIndex((current) => (current <= 0 ? items.length - 1 : current - 1));
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const at = selectedIndex >= 0 ? selectedIndex : 0;
      const selected = items[at];
      if (!selected) return;
      markCoverSource(
        modalRef.current?.querySelectorAll(".search-result-item")[at]?.querySelector<HTMLElement>(".work-card-image") ?? null,
      );
      openResult(selected);
    }
  };
  const chooseSuggestion = (suggestion: SearchSuggestion) => {
    setFilters((current) => setCatalogFacetState(current, suggestionGroups[suggestion.kind], suggestion.key, "include"));
    setText("");
    setDebouncedText("");
  };

  return createPortal(
    <section ref={modalRef} className="search-modal" role="dialog" aria-modal="true" aria-label={t("search.title")}>
      <header className="search-modal-header">
        <div className="search-modal-heading">
          <h2>
            <span aria-hidden="true">{"//"}</span>
            {t("search.title")}
          </h2>
          <span>{t("search.subtitle")}</span>
        </div>
        <button className="search-modal-close" type="button" onClick={onClose} aria-label={t("search.close")}>
          <X aria-hidden="true" />
        </button>
      </header>

      <div className="search-modal-query">
        <Search aria-hidden="true" />
        <input
          ref={input}
          value={text}
          type="search"
          spellCheck="false"
          autoComplete="off"
          placeholder={t("search.placeholder")}
          aria-label={t("search.placeholder")}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={handleInputKeyDown}
        />
        {text && (
          <button type="button" onClick={() => setText("")} aria-label={t("search.clearQuery")}>
            <X aria-hidden="true" />
          </button>
        )}
        <kbd>ESC</kbd>
      </div>

      <SearchIndexStatePanel
        status={status}
        progress={currentRebuild}
        loading={indexStatus.isPending || rebuild.isPending}
        error={rebuild.error ?? cancelRebuild.error ?? rebuildProgress.error ?? indexStatus.error}
        compact={searching}
        onRebuild={() => rebuild.mutate()}
        onCancel={(operationId) => cancelRebuild.mutate(operationId)}
        cancelling={cancelRebuild.isPending}
      />

      {!searching ? (
        <SearchStart
          recent={recent}
          onSelect={setText}
          onClear={() => {
            clearRecentSearches();
            setRecent([]);
          }}
        />
      ) : (
        <div className="search-modal-results">
          {response && (
            <div className="search-result-summary" aria-live="polite">
              <strong>{pluralText(t, locale, total, "search.resultCountOne", "search.resultCount")}</strong>
              <span>{t("search.resultSeconds", {
                seconds: (results.data?.seconds ?? 0).toLocaleString(locale, {
                  minimumFractionDigits: 2,
                  maximumFractionDigits: 2,
                }),
              })}</span>
              {totalPages > 1 && (
                <span>{t("search.resultPage", {
                  page: page.toLocaleString(locale),
                  pages: totalPages.toLocaleString(locale),
                })}</span>
              )}
              {response.queryKind === "archive_hash" && <span>{t("search.exactHash")}</span>}
            </div>
          )}

          <div className="search-controls">
            <SortSelector value={shownSort} options={sortOptions} onChange={setSort} />
            {catalogFields?.drm && (
              <TriStateSlider
                icon={<Shield aria-hidden="true" />}
                label={t("search.drm")}
                value={drmPosition[shownDrm]}
                onChange={(position) => setDrm(drmByPosition[position])}
                stateLabels={[t("search.drmFree"), t("filter.any"), t("search.hasDrm")]}
                accent="warning"
                negAccent="success"
              />
            )}
          </div>

          {suggestTyped && suggestionRows.length > 0 && (
            <div className="search-suggestions">
              {suggestionRows.map((row) => (
                <SuggestionRow
                  icon={row.icon}
                  title={t(row.title)}
                  typed={debouncedText}
                  suggestions={row.suggestions}
                  filters={filters}
                  englishLabels={locale !== "ja-JP"}
                  onChoose={chooseSuggestion}
                  key={row.kind}
                />
              ))}
            </div>
          )}

          <SearchActiveFilters filters={filters} onChange={setFilters} facetName={facetName} />

          {results.isFetching && !results.data && (
            <div className="search-progress" aria-live="polite">
              <LoaderCircle aria-hidden="true" />
              <span>{t("search.searching")}</span>
            </div>
          )}
          {results.isError && (
            <div className="search-error" role="alert">
              <AlertTriangle aria-hidden="true" />
              <strong>{t("search.failed")}</strong>
              <span>{t("common.technicalDetail", { detail: errorMessage(results.error, t("search.unknownError")) })}</span>
              <button type="button" onClick={() => void results.refetch()}>{t("detail.tryAgain")}</button>
            </div>
          )}
          {response && (
            <>
              {items.length > 0 ? (
                <div className="search-result-grid">
                  {items.map((item, index) => (
                    <div
                      className={`search-result-item ${selectedIndex === index ? "selected" : ""}`}
                      onMouseEnter={() => setSelectedIndex(index)}
                      key={item.work.code}
                    >
                      <CatalogWorkCard
                        work={item.work}
                        englishLabels={locale !== "ja-JP"}
                        animationIndex={index}
                        onOpenWork={() => openResult(item)}
                      />
                    </div>
                  ))}
                </div>
              ) : (
                <div className="search-empty">
                  <Search aria-hidden="true" />
                  <strong>{t("search.noResults")}</strong>
                  <span>{t("search.noResultsHelp")}</span>
                </div>
              )}
              <CatalogPager
                currentPage={page}
                visible={items.length}
                total={total}
                totalPages={totalPages}
                onNavigate={setPage}
              />
            </>
          )}
        </div>
      )}

      <footer className="search-modal-footer">
        <span><kbd>↑</kbd><kbd>↓</kbd> {t("search.navigate")}</span>
        <span><kbd>↵</kbd> {t("search.open")}</span>
        <span><kbd>ESC</kbd> {t("search.close")}</span>
        {status?.state === "ready" && (
          <div className="search-index-actions">
            <button type="button" disabled={rebuild.isPending || rebuildActive} onClick={() => rebuild.mutate()}>
              <Database aria-hidden="true" />
              {t("search.indexed", { count: status.indexedDocuments.toLocaleString(locale) })}
              <RotateCw aria-hidden="true" />
            </button>
            <button type="button" disabled={cleanupCache.isPending || rebuildActive} onClick={() => cleanupCache.mutate()}>
              <Trash2 aria-hidden="true" />
              {t("search.cleanCache")}
            </button>
          </div>
        )}
        {cleanupCache.data && (
          <span className="search-cache-result" role="status">
            {cleanupCache.data.removedCompleteGenerations + cleanupCache.data.removedIncompleteGenerations > 0
              ? t("search.cacheCleaned", {
                count: (cleanupCache.data.removedCompleteGenerations + cleanupCache.data.removedIncompleteGenerations).toLocaleString(locale),
              })
              : t("search.cacheAlreadyClean")}
          </span>
        )}
        {cleanupCache.error && (
          <span className="search-cache-result is-error" role="alert">
            {t("common.requestFailed", { error: errorMessage(cleanupCache.error, t("search.unknownError")) })}
          </span>
        )}
      </footer>
    </section>,
    document.body,
  );
}

function SearchStart({
  recent,
  onSelect,
  onClear,
}: {
  recent: string[];
  onSelect: (query: string) => void;
  onClear: () => void;
}) {
  const { t } = usePresentation();
  return (
    <div className="search-start">
      <div className="search-start-mark"><Search aria-hidden="true" /></div>
      <strong>{t("search.startTyping")}</strong>
      <span>{t("search.startHelp")}</span>
      {recent.length > 0 && (
        <section className="search-recent">
          <header>
            <span><History aria-hidden="true" />{t("search.recent")}</span>
            <button type="button" onClick={onClear}>{t("search.clearRecent")}</button>
          </header>
          <div>
            {recent.map((query) => (
              <button type="button" onClick={() => onSelect(query)} key={query}>
                <Clock3 aria-hidden="true" />
                {query}
              </button>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function SuggestionRow({
  icon,
  title,
  typed,
  suggestions,
  filters,
  englishLabels,
  onChoose,
}: {
  icon: ReactNode;
  title: string;
  typed: string;
  suggestions: SearchSuggestion[];
  filters: CatalogFacetFilters;
  englishLabels: boolean;
  onChoose: (suggestion: SearchSuggestion) => void;
}) {
  return (
    <section aria-label={title}>
      <header>{icon}<span>{title}</span></header>
      <div>
        {suggestions.map((suggestion) => {
          const label = localizedName(suggestion.label, suggestion.labelEnglish, englishLabels);
          return (
            <CatalogFilterChip
              label={label}
              display={highlightParts(label, typed).map((part, index) => (
                part.marked ? <mark key={index}>{part.text}</mark> : part.text
              ))}
              count={suggestion.count}
              state={catalogFacetState(filters, suggestionGroups[suggestion.kind], suggestion.key)}
              onCycle={() => onChoose(suggestion)}
              key={`${suggestion.kind}:${suggestion.key}`}
            />
          );
        })}
      </div>
    </section>
  );
}

function SearchActiveFilters({
  filters,
  onChange,
  facetName,
}: {
  filters: CatalogFacetFilters;
  onChange: (update: (current: CatalogFacetFilters) => CatalogFacetFilters) => void;
  facetName: CatalogFacetName;
}) {
  const { t } = usePresentation();
  const selected = catalogFacetGroups.flatMap((group) => [
    ...filters[group].include.map((key) => ({ group, key, state: "include" as const })),
    ...filters[group].exclude.map((key) => ({ group, key, state: "exclude" as const })),
  ]).map((chip) => ({ ...chip, name: facetName(chip.group, chip.key) }));
  if (selected.length === 0) return null;
  return (
    <div className="search-active-filters" aria-busy={selected.some(({ name }) => name === undefined) || undefined}>
      <strong>{t("filter.active")}</strong>
      {selected.map(({ group, key, state, name }) => (
        <CatalogFilterChip
          label={name ?? key}
          pending={name === undefined}
          state={state}
          onCycle={() => onChange((current) => cycleCatalogFacet(current, group, key))}
          onRemove={() => onChange((current) => setCatalogFacetState(current, group, key, "off"))}
          key={`${group}:${key}`}
        />
      ))}
      <button type="button" onClick={() => onChange(() => emptyCatalogFacetFilters())}>
        {t("filter.clearAll")}
      </button>
    </div>
  );
}

function SearchIndexStatePanel({
  status,
  progress,
  loading,
  error,
  compact,
  onRebuild,
  onCancel,
  cancelling,
}: {
  status: SearchIndexStatus | undefined;
  progress: SearchRebuildProgress | null | undefined;
  loading: boolean;
  error: unknown;
  compact: boolean;
  onRebuild: () => void;
  onCancel: (operationId: string) => void;
  cancelling: boolean;
}) {
  const { locale, t } = usePresentation();
  const active = Boolean(progress && !operationIsTerminal(progress.stage));
  const cancelled = progress?.stage === "cancelled";
  const failed = progress?.stage === "failed" || status?.state === "failed" || Boolean(error);
  const state = active || loading ? "building" : status?.state;
  if (state === "ready" && !failed && !cancelled) return null;
  const percent = progress && progress.totalDocuments > 0
    ? Math.min(100, (progress.indexedDocuments / progress.totalDocuments) * 100)
    : null;
  return (
    <div className={`search-index-state ${compact ? "compact" : ""} ${failed ? "failed" : ""} ${cancelled ? "cancelled" : ""}`} role={failed ? "alert" : "status"}>
      {failed ? <AlertTriangle aria-hidden="true" /> : cancelled ? <X aria-hidden="true" /> : <LoaderCircle aria-hidden="true" />}
      <div>
        <strong>{t(failed ? "search.indexFailed" : cancelled ? "search.indexCancelled" : "search.preparingIndex")}</strong>
        {active && progress && (
          <>
            <span>{t(`search.rebuildStage.${progress.stage}` as MessageKey)}</span>
            <ProgressBar
              className="search-index-progress"
              percent={percent}
              size="slim"
              label={t("search.indexProgressLabel")}
            />
            {progress.totalDocuments > 0 && (
              <span>{t("search.indexProgress", {
                current: progress.indexedDocuments.toLocaleString(locale),
                total: progress.totalDocuments.toLocaleString(locale),
              })}</span>
            )}
          </>
        )}
        {failed && <span>{t("common.technicalDetail", { detail: errorMessage(error ?? progress?.detail ?? status?.detail, t("search.unknownError")) })}</span>}
      </div>
      {active && progress ? (
        <button type="button" disabled={cancelling} onClick={() => onCancel(progress.operationId)}>
          {t(cancelling ? "search.cancellingIndex" : "search.cancelIndex")}
        </button>
      ) : (failed || cancelled) ? (
        <button type="button" onClick={onRebuild}>{t(failed ? "search.retryIndex" : "search.resumeIndex")}</button>
      ) : null}
    </div>
  );
}

function searchSortOptions(fields: SearchCatalogFields | undefined) {
  return [
    { value: "relevance" as const, label: "search.sortRelevance" as const },
    ...catalogSortOptions.filter((option) => option.value !== "favorites" || fields?.favorites),
  ];
}

function isArchiveHash(text: string): boolean {
  return /^(?:[a-f\d]{32}|[a-f\d]{40}|[a-f\d]{64})$/i.test(text);
}
