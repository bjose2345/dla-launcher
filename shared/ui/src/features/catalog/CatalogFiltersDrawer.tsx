import {
  ArrowDown10,
  ArrowDownAZ,
  ChevronDown,
  Mic,
  Minus,
  Plus,
  Search,
  Settings2,
  Shield,
  SlidersHorizontal,
  Store,
  Tag,
  UsersRound,
  X,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { AnimatePresence, motion, useAnimate, useReducedMotion } from "motion/react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../preferences/preferences";
import {
  catalogFacetCounts,
  catalogFacetState,
  catalogSiteAliases,
  cycleCatalogFacet,
  emptyCatalogFacetFilters,
  setCatalogFacetState,
} from "./catalogFilters";
import { CatalogFilterChip } from "./CatalogFilterChip";
import type {
  CatalogFacetCatalog,
  CatalogFacetFilters,
  CatalogFacetGroup,
  CatalogFacetState,
} from "./types";
import { catalogFacetLabel, type CatalogFacetName } from "./useCatalogFacets";

interface FacetGroupDefinition {
  key: CatalogFacetGroup;
  labelKey: MessageKey;
}

interface FacetOption {
  key: string;
  text: string;
  /** The names and the value, as the drawer's search box matches them. */
  terms: string;
  /** Other names the box finds the value by as they are typed from the start. */
  aliases: readonly string[];
  count: number;
}

interface FacetSection {
  key: CatalogFacetGroup;
  title: string;
  total: number;
  matches: FacetOption[];
}

// The website's order; voice actors, which it has no section for, come last.
const facetGroups: readonly FacetGroupDefinition[] = [
  { key: "ages", labelKey: "facet.age" },
  { key: "languages", labelKey: "facet.languages" },
  { key: "categories", labelKey: "facet.categories" },
  { key: "sites", labelKey: "facet.sites" },
  { key: "genres", labelKey: "facet.genres" },
  { key: "fileTypes", labelKey: "facet.fileTypes" },
  { key: "miscellanies", labelKey: "facet.miscellaneous" },
  { key: "drms", labelKey: "facet.drms" },
  { key: "circles", labelKey: "facet.circles" },
  { key: "voiceActors", labelKey: "facet.voiceActors" },
];

const groupIcons: Partial<Record<CatalogFacetGroup, LucideIcon>> = {
  sites: Store,
  drms: Shield,
  circles: UsersRound,
  voiceActors: Mic,
};

/** Chips a section shows before its first "+ N more". */
const initialVisible: Partial<Record<CatalogFacetGroup, number>> = { genres: 24, circles: 50 };
const defaultVisible = 24;

/** Room a section keeps above itself when a tab lands on it. */
const landOffset = 8;

/**
 * How far below the landing line the tab follows the scroll: deeper than a
 * sliver of the previous section, shallower than a folded section's heading.
 */
const spyOffset = 36;

const drawerEase = [0.32, 0.72, 0, 1] as const;

/**
 * The filter drawer, as the website draws it: every group in one scroller
 * with tabs that jump and follow the scroll, the chosen values on one line,
 * one search across the groups, and chips that cycle include, exclude, off.
 * Each group lists every value with its works in the whole catalog
 * (ADR 0104). It stays open while values are chosen, until the player closes it.
 */
export function CatalogFiltersDrawer({
  open,
  facets,
  facetName,
  filters,
  onChange,
  onClose,
}: {
  open: boolean;
  /** Undefined until the catalog's lists are read. */
  facets: CatalogFacetCatalog | undefined;
  /** Names the chosen values the catalog does not list. */
  facetName: CatalogFacetName;
  filters: CatalogFacetFilters;
  onChange: (filters: CatalogFacetFilters) => void;
  onClose: () => void;
}) {
  const { locale, t } = usePresentation();
  const reduceMotion = useReducedMotion() ?? false;
  const panelRef = useRef<HTMLElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const runwayRef = useRef<HTMLDivElement>(null);
  const tabRefs = useRef<Partial<Record<CatalogFacetGroup, HTMLButtonElement | null>>>({});
  const sectionRefs = useRef<Partial<Record<CatalogFacetGroup, HTMLElement | null>>>({});
  const suppressSpy = useRef(false);
  const settleTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [query, setQuery] = useState("");
  const [sortBy, setSortBy] = useState<"count" | "name">("count");
  const [visibleCount, setVisibleCount] = useState<Partial<Record<CatalogFacetGroup, number>>>({});
  const [collapsed, setCollapsed] = useState<Set<CatalogFacetGroup>>(() => new Set());
  const [activeSection, setActiveSection] = useState<CatalogFacetGroup>("ages");
  const sortRef = useRef<HTMLButtonElement>(null);
  // The website's native dialog focuses its first control, the sort button.
  useModalDialog({ open, dialog: panelRef, onClose, initialFocus: () => sortRef.current });

  const counts = catalogFacetCounts(filters);
  const totalSelected = counts.include + counts.exclude;
  const q = query.trim();
  const qLower = q.toLocaleLowerCase();

  const sections = useMemo(() => facetGroups.flatMap(({ key, labelKey }): FacetSection[] => {
    const listed = facets?.[key] ?? [];
    const known = new Set(listed.map((facet) => facet.key));
    const unlisted = [...filters[key].include, ...filters[key].exclude].filter((value) => !known.has(value));
    // A group the catalog has no value for, such as DRM in a package
    // without it, shows only while one of its values is chosen.
    if (listed.length === 0 && unlisted.length === 0) return [];
    const options: FacetOption[] = [
      ...listed.map((facet) => {
        const text = catalogFacetLabel(key, facet, locale, t);
        return {
          key: facet.key,
          text,
          terms: `${text} ${facet.label} ${facet.labelEnglish} ${facet.key}`.toLocaleLowerCase(),
          aliases: key === "sites" ? catalogSiteAliases(facet.key) : [],
          count: facet.count,
        };
      }),
      ...unlisted.map((value) => {
        const text = facetName(key, value) ?? value;
        return { key: value, text, terms: `${text} ${value}`.toLocaleLowerCase(), aliases: [], count: 0 };
      }),
    ];
    const matches = qLower
      ? options.filter((option) => option.terms.includes(qLower)
        || option.aliases.some((alias) => alias.startsWith(qLower)))
      : [...options];
    matches.sort((left, right) => sortBy === "count"
      ? right.count - left.count
      : left.text.localeCompare(right.text, locale));
    return [{ key, title: t(labelKey), total: options.length, matches }];
  }), [facetName, facets, filters, locale, qLower, sortBy, t]);
  const shownSections = sections.filter((section) => section.matches.length > 0);
  const labelOf = useCallback((group: CatalogFacetGroup, value: string) => {
    const listed = facets?.[group].find((facet) => facet.key === value);
    return listed ? catalogFacetLabel(group, listed, locale, t) : facetName(group, value) ?? value;
  }, [facetName, facets, locale, t]);
  const anyMatches = shownSections.length > 0;

  const trayItems = useMemo(() => [
    ...facetGroups.flatMap(({ key }) => filters[key].include.map((value) => ({ group: key, value, state: "include" as const }))),
    ...facetGroups.flatMap(({ key }) => filters[key].exclude.map((value) => ({ group: key, value, state: "exclude" as const }))),
  ], [filters]);
  // The row hides only after the last chip has shrunk away.
  const [trayVisible, setTrayVisible] = useState(trayItems.length > 0);
  const trayLength = useRef(trayItems.length);
  trayLength.current = trayItems.length;
  useEffect(() => {
    if (trayItems.length > 0) setTrayVisible(true);
  }, [trayItems.length]);

  const scrollToSection = useCallback((key: CatalogFacetGroup, behavior: ScrollBehavior) => {
    const content = contentRef.current;
    const section = sectionRefs.current[key];
    if (!content || !section) return;
    content.scrollTo?.({ top: Math.max(0, section.offsetTop - landOffset), behavior: reduceMotion ? "auto" : behavior });
  }, [reduceMotion]);

  // A tab click holds its own section until the smooth scroll settles, so
  // the tabs do not flicker through the sections in between.
  const suppressSpyUntilSettled = useCallback(() => {
    suppressSpy.current = true;
    clearTimeout(settleTimer.current);
    const content = contentRef.current;
    const release = () => {
      suppressSpy.current = false;
      content?.removeEventListener("scrollend", release);
      clearTimeout(settleTimer.current);
    };
    content?.addEventListener("scrollend", release);
    settleTimer.current = setTimeout(release, 1000);
  }, []);

  const syncSpy = useCallback(() => {
    const content = contentRef.current;
    if (!content || suppressSpy.current) return;
    const line = content.scrollTop + landOffset + spyOffset;
    let active = shownSections[0]?.key ?? "ages";
    for (const section of shownSections) {
      const element = sectionRefs.current[section.key];
      if (element && element.offsetTop <= line) active = section.key;
    }
    if (content.scrollTop + content.clientHeight >= content.scrollHeight - 4) {
      active = shownSections.at(-1)?.key ?? active;
    }
    setActiveSection(active);
  }, [shownSections]);

  // A chosen value can widen the active tab, so it is brought into view again.
  const activeIncludes = filters[activeSection].include.length;
  const activeExcludes = filters[activeSection].exclude.length;
  useEffect(() => {
    if (!open) return;
    tabRefs.current[activeSection]?.scrollIntoView?.({
      inline: "center",
      block: "nearest",
      behavior: reduceMotion ? "auto" : "smooth",
    });
  }, [open, activeSection, activeIncludes, activeExcludes, reduceMotion]);

  useEffect(() => () => clearTimeout(settleTimer.current), []);

  const jumpTo = useCallback((key: CatalogFacetGroup) => {
    setCollapsed((current) => {
      if (!current.has(key)) return current;
      const next = new Set(current);
      next.delete(key);
      return next;
    });
    setActiveSection(key);
    suppressSpyUntilSettled();
    requestAnimationFrame(() => scrollToSection(key, "smooth"));
  }, [scrollToSection, suppressSpyUntilSettled]);

  // Room under the last section, so the scroll ends where that section
  // lands flush under the tabs and no further.
  useLayoutEffect(() => {
    if (!open) return undefined;
    const content = contentRef.current;
    const runway = runwayRef.current;
    if (!content || !runway) return undefined;
    const measure = () => {
      const last = shownSections.length ? sectionRefs.current[shownSections.at(-1)!.key] : null;
      runway.style.height = "0px";
      if (!last) return;
      const bare = content.scrollHeight;
      runway.style.height = `${Math.max(0, last.offsetTop - landOffset + content.clientHeight - bare)}px`;
    };
    measure();
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    return () => observer.disconnect();
  }, [open, shownSections, visibleCount, collapsed]);

  // Each opening starts with no search text, every group folded open and
  // at its first chips, at the top; the order stays as the player left it.
  useLayoutEffect(() => {
    if (!open) return undefined;
    setQuery("");
    setVisibleCount({});
    setCollapsed(new Set());
    const frame = requestAnimationFrame(() => {
      contentRef.current?.scrollTo?.({ top: 0, behavior: "auto" });
      syncSpy();
    });
    return () => cancelAnimationFrame(frame);
  }, [open]);

  const toggleCollapsed = (key: CatalogFacetGroup) => setCollapsed((current) => {
    const next = new Set(current);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  });
  const chipTitle = (state: CatalogFacetState) => t(
    state === "off" ? "filter.include" : state === "include" ? "filter.exclude" : "filter.clear",
  );
  const sortName = t(sortBy === "count" ? "filter.sortCount" : "filter.sortName");

  if (typeof document === "undefined") return null;

  return createPortal(
    <div className="filter-drawer">
      <AnimatePresence>
        {open && (
          <motion.div
            key="backdrop"
            className="filter-drawer-backdrop"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: reduceMotion ? 0 : 0.3 }}
            onClick={onClose}
            aria-hidden="true"
          />
        )}
        {open && (
          <motion.aside
            key="panel"
            ref={panelRef}
            className="filter-drawer-panel"
            role="dialog"
            aria-modal="true"
            aria-label={t("filter.title")}
            tabIndex={-1}
            initial={reduceMotion ? { opacity: 0 } : { x: "102%" }}
            animate={reduceMotion ? { opacity: 1 } : { x: 0 }}
            exit={reduceMotion ? { opacity: 0 } : { x: "102%" }}
            transition={{ duration: reduceMotion ? 0 : 0.38, ease: drawerEase }}
          >
            <div className="filter-drawer-header">
              <h2>
                <Settings2 aria-hidden="true" />
                {t("filter.title")}
              </h2>
              {totalSelected > 0 && <span className="filter-drawer-total">{totalSelected}</span>}
              <button
                ref={sortRef}
                className="filter-drawer-diamond filter-drawer-sort"
                type="button"
                onClick={() => setSortBy((current) => current === "count" ? "name" : "count")}
                aria-label={sortName}
                title={`${t("filter.sortLabel")}: ${sortName}`}
              >
                {sortBy === "count" ? <ArrowDown10 aria-hidden="true" /> : <ArrowDownAZ aria-hidden="true" />}
              </button>
              <button className="filter-drawer-diamond filter-drawer-close" type="button" onClick={onClose} aria-label={t("filter.close")}>
                <X aria-hidden="true" />
              </button>
            </div>

            <label className="filter-drawer-search">
              <Search aria-hidden="true" />
              <input
                type="search"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder={t("filter.search")}
              />
              {query && (
                <button type="button" onClick={() => setQuery("")} aria-label={t("filter.clear")}>
                  <X aria-hidden="true" />
                </button>
              )}
            </label>

            <nav className="filter-drawer-tabs filter-drawer-thin-x" aria-label={t("filter.title")}>
              {sections.map((section) => {
                const dimmed = q.length > 0 && section.matches.length === 0;
                const active = activeSection === section.key && !dimmed;
                return (
                  <button
                    className={`filter-drawer-tab facet-${section.key}${active ? " active" : ""}${dimmed ? " dimmed" : ""}`}
                    type="button"
                    ref={(element) => { tabRefs.current[section.key] = element; }}
                    onClick={() => jumpTo(section.key)}
                    title={t("filter.jumpToSection")}
                    key={section.key}
                  >
                    <span className="filter-drawer-pip" aria-hidden="true" />
                    {section.title}
                    <PolarityBadge include={filters[section.key].include.length} exclude={filters[section.key].exclude.length} />
                  </button>
                );
              })}
            </nav>

            <div
              className="filter-drawer-active filter-drawer-thin-x"
              hidden={!trayVisible}
              aria-label={t("filter.active")}
            >
              <span className="filter-drawer-active-label">{t("filter.active")}</span>
              <AnimatePresence
                initial={false}
                mode="popLayout"
                onExitComplete={() => {
                  if (trayLength.current === 0) setTrayVisible(false);
                }}
              >
                {trayItems.map(({ group, value, state }) => {
                  const label = labelOf(group, value);
                  return (
                    <motion.span
                      className="filter-drawer-tray-item"
                      layout
                      initial={reduceMotion ? false : { opacity: 0, scale: 0.4 }}
                      animate={{ opacity: 1, scale: 1 }}
                      exit={reduceMotion
                        ? { opacity: 0 }
                        : { opacity: 0, scale: 0.4, transition: { duration: 0.18, ease: "easeIn" } }}
                      transition={reduceMotion
                        ? { duration: 0 }
                        : {
                          layout: { type: "spring", stiffness: 600, damping: 40 },
                          scale: { type: "spring", stiffness: 550, damping: 16 },
                          opacity: { duration: 0.15 },
                        }}
                      key={`${group}-${value}`}
                    >
                      <StatePulse state={state} reduceMotion={reduceMotion}>
                        <span className={`filter-drawer-tag ${state}`}>
                          <button
                            type="button"
                            title={t(state === "include" ? "filter.exclude" : "filter.include")}
                            onClick={() => onChange(setCatalogFacetState(
                              filters,
                              group,
                              value,
                              state === "include" ? "exclude" : "include",
                            ))}
                          >
                            {state === "include"
                              ? <Plus strokeWidth={2.5} aria-hidden="true" />
                              : <Minus strokeWidth={2.5} aria-hidden="true" />}
                            <span className="filter-drawer-tag-label">{label}</span>
                          </button>
                          <button
                            className="filter-drawer-tag-remove"
                            type="button"
                            onClick={() => onChange(setCatalogFacetState(filters, group, value, "off"))}
                            aria-label={t("filter.remove", { label })}
                          >
                            <X aria-hidden="true" />
                          </button>
                        </span>
                      </StatePulse>
                    </motion.span>
                  );
                })}
              </AnimatePresence>
              <button className="filter-drawer-clear-all" type="button" onClick={() => onChange(emptyCatalogFacetFilters())}>
                <X aria-hidden="true" />
                {t("filter.clearAll")}
              </button>
            </div>

            <div className="filter-drawer-content filter-drawer-thin-y" ref={contentRef} onScroll={syncSpy}>
              {facets && !anyMatches && <p className="filter-drawer-empty">{t("filter.noValues")}</p>}
              {sections.map((section) => {
                if (section.matches.length === 0) return null;
                const initial = initialVisible[section.key] ?? defaultVisible;
                const shown = q
                  ? section.matches.length
                  : Math.min(visibleCount[section.key] ?? initial, section.matches.length);
                const left = section.matches.length - shown;
                // Searching shows the matches of folded groups too.
                const isCollapsed = !q && collapsed.has(section.key);
                const Icon = groupIcons[section.key] ?? Tag;
                return (
                  <section
                    className={`filter-drawer-section facet-${section.key}`}
                    ref={(element) => { sectionRefs.current[section.key] = element; }}
                    key={section.key}
                  >
                    <button
                      className="filter-drawer-heading"
                      type="button"
                      aria-expanded={!isCollapsed}
                      onClick={() => toggleCollapsed(section.key)}
                    >
                      <span className="filter-drawer-facet-badge" aria-hidden="true"><Icon /></span>
                      {section.title}
                      <span className="filter-drawer-count">{q ? section.matches.length : section.total}</span>
                      <PolarityBadge include={filters[section.key].include.length} exclude={filters[section.key].exclude.length} />
                      <ChevronDown className="filter-drawer-chevron" aria-hidden="true" />
                    </button>
                    <div className={`filter-drawer-fold${isCollapsed ? " collapsed" : ""}`} inert={isCollapsed}>
                      <div>
                        <div className="filter-drawer-chips">
                          {section.matches.slice(0, shown).map((option) => {
                            const state = catalogFacetState(filters, section.key, option.key);
                            return (
                              <FilterChip
                                state={state}
                                text={option.text}
                                count={option.count}
                                title={chipTitle(state)}
                                reduceMotion={reduceMotion}
                                onClick={() => onChange(cycleCatalogFacet(filters, section.key, option.key))}
                                key={option.key}
                              />
                            );
                          })}
                          {!q && left > 0 && (
                            <button
                              className="filter-drawer-pill filter-drawer-expand"
                              type="button"
                              onClick={() => setVisibleCount((current) => ({ ...current, [section.key]: shown + initial }))}
                            >
                              {t("filter.showMore", { count: Math.min(initial, left) })}
                              <ChevronDown aria-hidden="true" />
                            </button>
                          )}
                          {!q && left > initial && (
                            <button
                              className="filter-drawer-pill filter-drawer-expand"
                              type="button"
                              onClick={() => setVisibleCount((current) => ({ ...current, [section.key]: Number.MAX_SAFE_INTEGER }))}
                            >
                              {t("filter.showAll", { count: section.matches.length })}
                            </button>
                          )}
                          {!q && shown > initial && (
                            <button
                              className="filter-drawer-pill filter-drawer-expand"
                              type="button"
                              onClick={() => {
                                setVisibleCount((current) => ({ ...current, [section.key]: initial }));
                                scrollToSection(section.key, "auto");
                              }}
                            >
                              {t("filter.showLess")}
                              <ChevronDown className="filter-drawer-less" aria-hidden="true" />
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  </section>
                );
              })}
              <div ref={runwayRef} aria-hidden="true" />
            </div>
          </motion.aside>
        )}
      </AnimatePresence>
    </div>,
    document.body,
  );
}

/** One value: a click cycles off, include, exclude; the mark pops in. */
function FilterChip({
  state,
  text,
  count,
  title,
  reduceMotion,
  onClick,
}: {
  state: CatalogFacetState;
  text: string;
  count: number;
  title: string;
  reduceMotion: boolean;
  onClick: () => void;
}) {
  return (
    <button
      className={`filter-drawer-pill ${state}`}
      type="button"
      onClick={onClick}
      aria-pressed={state !== "off"}
      title={title}
    >
      <AnimatePresence initial={false} mode="popLayout">
        {state !== "off" && (
          <motion.span
            className="filter-drawer-pill-mark"
            initial={reduceMotion ? false : { scale: 0 }}
            animate={{ scale: 1 }}
            exit={reduceMotion ? { opacity: 0 } : { scale: 0, opacity: 0 }}
            transition={reduceMotion ? { duration: 0 } : { type: "spring", stiffness: 600, damping: 28 }}
            key={state}
          >
            {state === "include"
              ? <Plus strokeWidth={2.5} aria-hidden="true" />
              : <Minus strokeWidth={2.5} aria-hidden="true" />}
          </motion.span>
        )}
      </AnimatePresence>
      <span className="filter-drawer-pill-label">{text}</span>
      <span className="filter-drawer-pill-count">{count}</span>
    </button>
  );
}

/**
 * Turning a chosen value between include and exclude pulses its chip. The
 * chip is not mounted again, so the button keeps keyboard focus.
 */
function StatePulse({
  state,
  reduceMotion,
  children,
}: {
  state: CatalogFacetState;
  reduceMotion: boolean;
  children: ReactNode;
}) {
  const [scope, animate] = useAnimate<HTMLSpanElement>();
  const previous = useRef(state);
  useEffect(() => {
    if (previous.current === state) return;
    previous.current = state;
    if (!reduceMotion && scope.current) {
      void animate(scope.current, { scale: [1.15, 1] }, { type: "spring", stiffness: 500, damping: 20 });
    }
  }, [animate, reduceMotion, scope, state]);
  return <span className="filter-drawer-pulse" ref={scope}>{children}</span>;
}

/**
 * The included and excluded counts as one capsule: include on the theme's
 * primary, exclude on its error red. A lone include shows a plain count; the
 * "+" shows only beside an exclude.
 */
export function PolarityBadge({ include, exclude }: { include: number; exclude: number }) {
  const { t } = usePresentation();
  if (include <= 0 && exclude <= 0) return null;
  return (
    <span className="filter-polarity" aria-label={t("filter.includedExcluded", { include, exclude })}>
      {include > 0 && <span className="include">{exclude > 0 ? `+${include}` : include}</span>}
      {exclude > 0 && <span className="exclude">−{exclude}</span>}
    </span>
  );
}

export function CatalogActiveFilters({
  facetName,
  filters,
  onChange,
}: {
  facetName: CatalogFacetName;
  filters: CatalogFacetFilters;
  onChange: (filters: CatalogFacetFilters) => void;
}) {
  const { t } = usePresentation();
  const active = facetGroups.flatMap(({ key }) => [
    ...filters[key].include.map((value) => ({ group: key, value, state: "include" as const })),
    ...filters[key].exclude.map((value) => ({ group: key, value, state: "exclude" as const })),
  ]).map((chip) => ({ ...chip, name: facetName(chip.group, chip.value) }));
  if (!active.length) return null;

  return (
    <div className="catalog-active-filters" aria-busy={active.some(({ name }) => name === undefined) || undefined}>
      <strong>{t("filter.active")}</strong>
      <div>
        {active.map(({ group, value, state, name }) => (
          <CatalogFilterChip
            label={name ?? value}
            pending={name === undefined}
            state={state}
            onCycle={() => onChange(setCatalogFacetState(
              filters,
              group,
              value,
              state === "include" ? "exclude" : "include",
            ))}
            onRemove={() => onChange(setCatalogFacetState(filters, group, value, "off"))}
            key={`${group}:${value}`}
          />
        ))}
      </div>
      <button type="button" onClick={() => onChange(emptyCatalogFacetFilters())}>
        <span aria-hidden="true">↻</span> {t("filter.clearAll")}
      </button>
    </div>
  );
}

export function CatalogFilterTrigger({
  filters,
  onOpen,
}: {
  filters: CatalogFacetFilters;
  onOpen: () => void;
}) {
  const { t } = usePresentation();
  const counts = catalogFacetCounts(filters);
  const total = counts.include + counts.exclude;
  return (
    <button
      className={`catalog-filter-trigger ${total > 0 ? "active" : ""}`}
      type="button"
      aria-haspopup="dialog"
      onClick={onOpen}
    >
      <SlidersHorizontal aria-hidden="true" />
      <span>{t("filter.title")}</span>
      {total === 0 ? <strong>{t("filter.any")}</strong> : <PolarityBadge include={counts.include} exclude={counts.exclude} />}
    </button>
  );
}
