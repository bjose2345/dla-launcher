// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  CATALOG_FILTERS_STORAGE_KEY,
  CatalogFacetFiltersProvider,
  emptyCatalogFacetCatalog,
  emptyCatalogFacetFilters,
  useCatalogFacetFilters,
  type CatalogFacetCatalog,
  type CatalogFacetFilters,
  type CatalogGateway,
  type CatalogWork,
} from "../catalog";
import { CloseLauncherDialog, type CloseLauncherGateway } from "../library/CloseLauncherDialog";
import type { LauncherCloseRequest } from "../library/types";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { SearchModal } from "./SearchModal";
import type {
  SearchCatalogFields,
  SearchGateway,
  SearchIndexStatus,
  SearchRebuildProgress,
  SearchRequest,
  SearchResponse,
  SearchSuggestion,
} from "./types";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
  readPageFilters = () => readStoredFilters();
});

describe("SearchModal index lifecycle", () => {
  it("shows measured rebuild progress and cancels the active operation", async () => {
    const progress: SearchRebuildProgress = {
      operationId: "rebuild-1",
      stage: "indexing",
      indexedDocuments: 256,
      totalDocuments: 1_012,
      detail: "Indexing catalog works",
    };
    const gateway = searchGateway({
      status: indexStatus("building"),
      progress,
    });

    renderSearch(gateway);

    const progressbar = await screen.findByRole("progressbar", {
      name: "Search index rebuild progress",
    });
    expect(progressbar.getAttribute("aria-valuenow")).toBe("25");
    expect(screen.getByText("256 of 1,012 works indexed")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Cancel rebuild" }));
    await waitFor(() => expect(gateway.cancelRebuild).toHaveBeenCalledWith("rebuild-1"));
  });

  it("cleans old derived generations without hiding the ready index", async () => {
    const gateway = searchGateway({ status: indexStatus("ready"), progress: null });
    renderSearch(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Clean old search data" }));

    await waitFor(() => expect(gateway.cleanupCache).toHaveBeenCalledOnce());
    expect(await screen.findByText("Removed 2 old search generations")).toBeTruthy();
    expect(screen.getByText("1,012 works indexed")).toBeTruthy();
  });

  it("keeps the cancelled state visible when the previous index is still ready", async () => {
    const gateway = searchGateway({
      status: indexStatus("ready"),
      progress: {
        operationId: "rebuild-2",
        stage: "cancelled",
        indexedDocuments: 512,
        totalDocuments: 1_012,
        detail: "Search rebuild cancelled",
      },
    });
    renderSearch(gateway);

    expect(await screen.findByText("Search preparation cancelled")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Continue rebuild" })).toBeTruthy();
    expect(screen.getByText("1,012 works indexed")).toBeTruthy();
  });
});

describe("SearchModal results", () => {
  it("closes inside the transition a result's cover grows in", async () => {
    const browser = document as unknown as { startViewTransition?: unknown };
    let update: (() => Promise<void>) | undefined;
    browser.startViewTransition = (callback: () => Promise<void>) => {
      update = callback;
      return { finished: Promise.resolve() };
    };
    try {
      const gateway = searchGateway({ status: indexStatus("ready"), progress: null });
      vi.mocked(gateway.search).mockResolvedValue({
        items: [{ work: work("RJ01000001"), score: 1 }],
        total: 1,
        limit: 24,
        offset: 0,
        queryKind: "text",
      });
      vi.mocked(gateway.suggestions).mockResolvedValue([]);
      const onClose = vi.fn();
      const onOpenWork = vi.fn();
      renderSearch(gateway, { onClose, onOpenWork });

      fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "title" } });
      const card = await screen.findByRole("button", { name: "Open details for Title RJ01000001" });
      const cover = card.querySelector<HTMLElement>(".work-card-image")!;
      fireEvent.click(card);

      // The old page is captured with the search open and the card's cover named.
      expect(onClose).not.toHaveBeenCalled();
      expect(onOpenWork).not.toHaveBeenCalled();
      expect(cover.style.getPropertyValue("view-transition-name")).toBe("work-cover");

      await update!();
      expect(onClose).toHaveBeenCalledOnce();
      expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
    } finally {
      delete browser.startViewTransition;
      delete document.documentElement.dataset.coverTransition;
    }
  });
});

describe("SearchModal suggestions", () => {
  it("lists voice actors, then tags, then circles, marking what was typed", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([
      suggestion("voice_actor", "星野さき", "", 26),
      suggestion("voice_actor", "星野るり", "", 4),
      suggestion("tag", "ファンタジー", "Fantasy", 900),
      suggestion("circle", "FANTASY KILN", "", 6),
    ]);
    renderSearch(gateway);

    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });

    const rows = await screen.findAllByRole("region");
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
      "Search by voice actor",
      "Search by tag",
      "Search by circle",
    ]);
    expect(screen.queryByRole("region", { name: "Search by site" })).toBeNull();
    await waitFor(() => expect(gateway.suggestions).toHaveBeenCalledWith("fantasy", 8));
    expect(within(rows[0]!).getAllByRole("button").map((chip) => chip.textContent)).toEqual(["星野さき26", "星野るり4"]);
    expect(within(rows[1]!).getByRole("button").textContent).toBe("Fantasy900");
    expect(within(rows[1]!).getByText("Fantasy").tagName).toBe("MARK");
    expect([...rows[2]!.querySelectorAll("mark")].map((mark) => mark.textContent)).toEqual(["FANTASY"]);
    expect(rows[0]!.querySelector("mark")).toBeNull();
  });

  it("offers AI and AIx in their own row before the tags, while AI still searches the text", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([
      suggestion("site", "AI", "", 2),
      suggestion("site", "AIx", "", 439),
      ...Array.from({ length: 8 }, (_, index) => suggestion("tag", `AI作品${index}`, `AI work ${index}`, 50 - index)),
    ]);
    renderSearch(gateway);
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "AI" } });

    const rows = await screen.findAllByRole("region");
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual(["Search by site", "Search by tag"]);
    expect(within(rows[0]!).getAllByRole("button").map((chip) => chip.textContent)).toEqual(["AI2", "AIx439"]);
    expect(within(rows[1]!).getAllByRole("button")).toHaveLength(8);
    await waitFor(() => expect(lastRequest(gateway)?.text).toBe("AI"));
    expect(lastRequest(gateway)?.facets.sites).toEqual({ include: [], exclude: [] });

    fireEvent.click(within(rows[0]!).getByRole("button", { name: /^AIx/ }));
    expect((box as HTMLInputElement).value).toBe("");
    await waitFor(() => expect(lastRequest(gateway)).toMatchObject({
      text: "",
      facets: { sites: { include: ["AIx"], exclude: [] }, miscellanies: { include: [], exclude: [] } },
    }));
    const active = await activeFilters();
    expect(within(active).getByRole("button", { name: "Remove AIx filter" })).toBeTruthy();
  });

  it("hides a kind without matches and asks nothing for one typed letter", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("circle", "GOOD COMPASS", "", 3)]);
    renderSearch(gateway);
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "g" } });
    await waitFor(() => expect(gateway.search).toHaveBeenCalled());
    expect(gateway.suggestions).not.toHaveBeenCalled();

    fireEvent.change(box, { target: { value: "good" } });
    const rows = await screen.findAllByRole("region");
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual(["Search by circle"]);
  });

  it("turns a chosen name into a filter, clears the text and lists the works it has", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("voice_actor", "星野さき", "", 26)]);
    renderSearch(gateway);
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "hoshino" } });
    fireEvent.click(await screen.findByRole("button", { name: /星野さき/ }));

    expect((box as HTMLInputElement).value).toBe("");
    await waitFor(() => expect(lastRequest(gateway)).toMatchObject({
      text: "",
      facets: { voiceActors: { include: ["星野さき"], exclude: [] } },
      sort: "relevance",
      drm: "any",
    }));
    const active = await activeFilters();
    expect(within(active).getByRole("button", { name: "Remove 星野さき filter" })).toBeTruthy();
    expect(screen.queryByText("Start typing to search")).toBeNull();
    expect(await screen.findByText("26 results")).toBeTruthy();
  });
});

describe("SearchModal filters and controls", () => {
  it("starts without the catalog page's filters and never changes them", async () => {
    const page = emptyCatalogFacetFilters();
    page.categories.include = ["role_playing"];
    page.genres.include = ["ファンタジー"];
    page.circles.exclude = ["GOOD COMPASS"];
    storeFilters(page);
    const stored = window.localStorage.getItem(CATALOG_FILTERS_STORAGE_KEY);
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("tag", "ホラー", "Horror", 12)]);
    renderSearch(gateway, { withPageFilters: true });
    const box = await screen.findByRole("searchbox");

    expect(await screen.findByText("Start typing to search")).toBeTruthy();
    expect(document.querySelector(".search-active-filters")).toBeNull();
    fireEvent.change(box, { target: { value: "horror" } });
    fireEvent.click(await screen.findByRole("button", { name: /ホラー|Horror/ }));
    await waitFor(() => expect(lastRequest(gateway)?.facets).toEqual({
      ...emptyCatalogFacetFilters(),
      genres: { include: ["ホラー"], exclude: [] },
    }));
    expect(vi.mocked(gateway.search).mock.calls.every(([request]) => (
      request.facets.categories.include.length === 0 && request.facets.circles.exclude.length === 0
    ))).toBe(true);
    expect(pageFilters()).toEqual(page);

    const active = await activeFilters();
    fireEvent.click(within(active).getByRole("button", { name: "Clear all" }));
    expect(await screen.findByText("Start typing to search")).toBeTruthy();
    expect(pageFilters()).toEqual(page);
    expect(window.localStorage.getItem(CATALOG_FILTERS_STORAGE_KEY)).toBe(stored);
  });

  it("keeps its own filters with the typed text over a close and a reopen", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("circle", "GOOD COMPASS", "", 3)]);
    const view = renderSearch(gateway);
    const box = await screen.findByRole("searchbox");
    fireEvent.change(box, { target: { value: "good" } });
    fireEvent.click(await screen.findByRole("button", { name: /GOOD COMPASS/ }));
    fireEvent.change(box, { target: { value: "night" } });

    view.reopen(false);
    expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull();
    view.reopen(true);

    expect((await screen.findByRole("searchbox") as HTMLInputElement).value).toBe("night");
    const active = await activeFilters();
    expect(within(active).getByRole("button", { name: "Remove GOOD COMPASS filter" })).toBeTruthy();
    expect(pageFilters()).toEqual(emptyCatalogFacetFilters());
  });

  it("names a chosen filter from the whole catalog, read once", async () => {
    const names = emptyCatalogFacetCatalog();
    names.genres = [{ key: "ファンタジー", label: "ファンタジー", labelEnglish: "Fantasy", count: 900 }];
    names.sites = [{ key: "AIx", label: "AIx", labelEnglish: "AIx", count: 3 }];
    const catalog = catalogNames(names);
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([
      suggestion("site", "AIx", "AIx", 3),
      suggestion("tag", "ファンタジー", "Fantasy", 900),
    ]);
    renderSearch(gateway, { catalogGateway: catalog });
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "fan" } });
    fireEvent.click(await screen.findByRole("button", { name: /^Fantasy/ }));
    fireEvent.change(box, { target: { value: "aix" } });
    fireEvent.click(await screen.findByRole("button", { name: /^AIx/ }));

    const active = await activeFilters();
    await waitFor(() => expect(active.getAttribute("aria-busy")).toBeNull());
    expect(within(active).getAllByRole("button", { name: /^Remove / }).map((button) => button.getAttribute("aria-label")))
      .toEqual(["Remove AIx filter", "Remove Fantasy filter"]);
    expect(catalog.facets).toHaveBeenCalledOnce();
    expect(catalog.browse).not.toHaveBeenCalled();
  });

  it("keeps a chosen filter's place without its key while the names load", async () => {
    const names = emptyCatalogFacetCatalog();
    names.circles = [{ key: "good_compass", label: "GOOD COMPASS", labelEnglish: "", count: 3 }];
    let answer: (facets: CatalogFacetCatalog) => void = () => undefined;
    const catalog = catalogNames(names);
    catalog.facets.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([{ ...suggestion("circle", "GOOD COMPASS", "", 3), key: "good_compass" }]);
    renderSearch(gateway, { catalogGateway: catalog });

    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "good" } });
    fireEvent.click(await screen.findByRole("button", { name: /GOOD COMPASS/ }));
    const active = await activeFilters();
    expect(active.querySelectorAll(".catalog-filter-chip.selected")).toHaveLength(1);
    expect(active.textContent).not.toContain("good_compass");
    expect(active.getAttribute("aria-busy")).toBe("true");

    await act(async () => answer(names));
    expect(await within(active).findByRole("button", { name: "Remove GOOD COMPASS filter" })).toBeTruthy();
    expect(active.getAttribute("aria-busy")).toBeNull();
  });

  it("reads the names once a suggestion can be chosen, not on every keystroke and not for a plain search", async () => {
    const gateway = readyGateway();
    const catalog = catalogNames(emptyCatalogFacetCatalog());
    renderSearch(gateway, { catalogGateway: catalog });
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "f" } });
    await waitFor(() => expect(lastRequest(gateway)?.text).toBe("f"));
    expect(await screen.findByText("26 results")).toBeTruthy();
    expect(catalog.facets).not.toHaveBeenCalled();

    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("tag", "ファンタジー", "Fantasy", 900)]);
    for (const typed of ["fa", "fan", "fant", "fanta"]) {
      fireEvent.change(box, { target: { value: typed } });
      await waitFor(() => expect(lastRequest(gateway)?.text).toBe(typed));
    }
    await screen.findByRole("region", { name: "Search by tag" });
    expect(catalog.facets).toHaveBeenCalledOnce();
  });

  it("falls back to the chosen key only for a value the catalog does not name", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.suggestions).mockResolvedValue([suggestion("circle", "GONE", "", 1)]);
    renderSearch(gateway, { catalogGateway: catalogNames(emptyCatalogFacetCatalog()) });

    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "gone" } });
    fireEvent.click(await screen.findByRole("button", { name: /GONE/ }));
    const active = await activeFilters();
    expect(await within(active).findByRole("button", { name: "Remove GONE filter" })).toBeTruthy();
  });

  it("shows the count, the measured time and the page only when there is more than one", async () => {
    const gateway = readyGateway();
    vi.mocked(gateway.search).mockImplementation(async (request) => response(request, 151));
    renderSearch(gateway);
    const box = await screen.findByRole("searchbox");

    fireEvent.change(box, { target: { value: "fantasy" } });
    const summary = await waitFor(() => {
      const found = document.querySelector(".search-result-summary");
      expect(found?.textContent).toContain("151 results");
      return found!;
    });
    const parts = [...summary.children].map((part) => part.textContent);
    expect(parts[0]).toBe("151 results");
    expect(parts[1]).toMatch(/^\d+\.\d\d s$/);
    expect(parts[2]).toBe("page 1 of 7");

    vi.mocked(gateway.search).mockImplementation(async (request) => response(request, 1));
    fireEvent.change(box, { target: { value: "fantasy days" } });
    await waitFor(() => expect(document.querySelector(".search-result-summary strong")?.textContent).toBe("1 result"));
    expect(document.querySelector(".search-result-summary")?.children).toHaveLength(2);
  });

  it("offers the catalog orders after Relevance and leaves out Most favorited without favorites", async () => {
    const gateway = readyGateway({ favorites: true, drm: false });
    renderSearch(gateway);
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });

    fireEvent.click(await screen.findByRole("button", { name: /Sort\s*Relevance/ }));
    const menu = await screen.findByRole("menu", { name: "Sort by" });
    expect(within(menu).getAllByRole("menuitemradio").map((item) => item.textContent)).toEqual([
      "Relevance",
      "Newest",
      "Oldest",
      "Title A–Z",
      "Title Z–A",
      "Most favorited",
    ]);
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: "Title A–Z" }));
    await waitFor(() => expect(lastRequest(gateway)?.sort).toBe("title_asc"));
    expect(screen.queryByRole("radiogroup", { name: "DRM" })).toBeNull();

    cleanup();
    const plain = readyGateway({ favorites: false, drm: false });
    renderSearch(plain);
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });
    fireEvent.click(await screen.findByRole("button", { name: /Sort\s*Relevance/ }));
    const plainMenu = await screen.findByRole("menu", { name: "Sort by" });
    expect(within(plainMenu).queryByRole("menuitemradio", { name: "Most favorited" })).toBeNull();
  });

  it("chooses DRM-free, any or DRM works on the website's tri-state pill when the catalog knows DRM", async () => {
    const gateway = readyGateway({ favorites: false, drm: true });
    renderSearch(gateway);
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });

    const drm = await screen.findByRole("radiogroup", { name: "DRM" });
    const checked = () => within(drm).getAllByRole("radio").map((zone) => [
      zone.getAttribute("aria-label"),
      zone.getAttribute("title"),
      zone.getAttribute("aria-checked"),
    ]);
    expect(checked()).toEqual([
      ["DRM-free", "DRM-free", "false"],
      ["Any", "Any", "true"],
      ["Has DRM", "Has DRM", "false"],
    ]);
    expect(drm.tabIndex).toBe(0);
    expect(within(drm).getAllByRole("radio").map((zone) => zone.tabIndex)).toEqual([-1, -1, -1]);
    expect(drm.closest(".search-tri-state")?.getAttribute("data-value")).toBe("any");
    await waitFor(() => expect(lastRequest(gateway)?.drm).toBe("any"));

    fireEvent.click(within(drm).getByRole("radio", { name: "DRM-free" }));
    await waitFor(() => expect(lastRequest(gateway)?.drm).toBe("drm_free"));
    expect(drm.closest(".search-tri-state")?.getAttribute("data-value")).toBe("without");
    fireEvent.click(within(drm).getByRole("radio", { name: "Has DRM" }));
    await waitFor(() => expect(lastRequest(gateway)?.drm).toBe("has_drm"));
    expect(within(drm).getByRole("radio", { name: "Has DRM" }).getAttribute("aria-checked")).toBe("true");
  });

  it("moves the DRM pill one step with the arrows and to either end with Home and End", async () => {
    const gateway = readyGateway({ favorites: false, drm: true });
    renderSearch(gateway);
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });
    const drm = await screen.findByRole("radiogroup", { name: "DRM" });
    const chosen = () => within(drm).getByRole("radio", { checked: true }).getAttribute("aria-label");

    fireEvent.keyDown(drm, { key: "ArrowLeft" });
    expect(chosen()).toBe("DRM-free");
    await waitFor(() => expect(lastRequest(gateway)?.drm).toBe("drm_free"));
    fireEvent.keyDown(drm, { key: "ArrowDown" });
    expect(chosen()).toBe("DRM-free");
    fireEvent.keyDown(drm, { key: "ArrowRight" });
    expect(chosen()).toBe("Any");
    fireEvent.keyDown(drm, { key: "ArrowUp" });
    expect(chosen()).toBe("Has DRM");
    await waitFor(() => expect(lastRequest(gateway)?.drm).toBe("has_drm"));
    fireEvent.keyDown(drm, { key: "Home" });
    expect(chosen()).toBe("DRM-free");
    fireEvent.keyDown(drm, { key: "End" });
    expect(chosen()).toBe("Has DRM");
    fireEvent.keyDown(drm, { key: "Enter" });
    expect(chosen()).toBe("Has DRM");
  });

  it("leaves the DRM pill out when the catalog says nothing about DRM", async () => {
    const gateway = readyGateway({ favorites: true, drm: false });
    renderSearch(gateway);
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });

    await waitFor(() => expect(lastRequest(gateway)?.text).toBe("fantasy"));
    expect(screen.queryByRole("radiogroup", { name: "DRM" })).toBeNull();
    expect(lastRequest(gateway)?.drm).toBe("any");
  });
});

describe("SearchModal layers", () => {
  it("closes an open order menu on Escape before the window", async () => {
    const onClose = vi.fn();
    renderSearch(readyGateway(), { onClose });
    fireEvent.change(await screen.findByRole("searchbox"), { target: { value: "fantasy" } });
    fireEvent.click(await screen.findByRole("button", { name: /Sort\s*Relevance/ }));
    const menu = await screen.findByRole("menu", { name: "Sort by" });

    fireEvent.keyDown(within(menu).getAllByRole("menuitemradio")[0]!, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "Sort by" })).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("puts the close question over the open window with the keys, and gives them back on Escape", async () => {
    const onClose = vi.fn();
    let ask: ((request: LauncherCloseRequest) => void) | undefined;
    const closeGateway = {
      subscribeCloseRequest: vi.fn(async (listener: (request: LauncherCloseRequest) => void) => {
        ask = listener;
        return () => undefined;
      }),
      acknowledgeCloseRequest: vi.fn().mockResolvedValue(undefined),
      closeLauncherAndGames: vi.fn().mockResolvedValue(undefined),
      readInstallation: vi.fn(),
    } satisfies CloseLauncherGateway;
    render(
      <QueryClientProvider client={testQueryClient()}>
        <PresentationProvider>
          <CatalogFacetFiltersProvider>
            <SearchModal
              open
              gateway={readyGateway()}
              catalogGateway={catalogNames(emptyCatalogFacetCatalog())}
              onClose={onClose}
              onOpenWork={() => undefined}
            />
          </CatalogFacetFiltersProvider>
          <CloseLauncherDialog gateway={closeGateway} />
        </PresentationProvider>
      </QueryClientProvider>,
    );
    const box = await screen.findByRole("searchbox");
    await waitFor(() => expect(document.activeElement).toBe(box));
    await waitFor(() => expect(ask).toBeDefined());

    act(() => ask!({ installationIds: [] }));
    const question = screen.getByRole("alertdialog", { name: "Close DLA Launcher?" });
    const searchLayer = screen.getByRole("dialog", { name: "Search" });
    const questionLayer = question.closest(".delivery-dialog-backdrop")!;
    expect(searchLayer.parentElement).toBe(document.body);
    expect(questionLayer.parentElement).toBe(document.body);
    expect(searchLayer.compareDocumentPosition(questionLayer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    const cancel = within(question).getByRole("button", { name: "Cancel" });
    const confirm = within(question).getByRole("button", { name: "Close" });
    await waitFor(() => expect(document.activeElement).toBe(cancel));
    confirm.focus();
    fireEvent.keyDown(confirm, { key: "Tab" });
    expect(document.activeElement).toBe(cancel);

    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    expect(closeGateway.closeLauncherAndGames).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "Search" })).toBe(searchLayer);
    expect(document.activeElement).toBe(box);

    fireEvent.keyDown(box, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });
});

function renderSearch(
  gateway: SearchGateway,
  {
    onClose = () => undefined,
    onOpenWork = () => undefined,
    queryClient = testQueryClient(),
    catalogGateway = catalogNames(emptyCatalogFacetCatalog()),
    withPageFilters = false,
  }: {
    onClose?: () => void;
    onOpenWork?: (code: string) => void;
    queryClient?: QueryClient;
    catalogGateway?: Pick<CatalogGateway, "browse" | "facets">;
    withPageFilters?: boolean;
  } = {},
) {
  const tree = (open: boolean) => (
    <QueryClientProvider client={queryClient}>
      <PresentationProvider>
        <CatalogFacetFiltersProvider>
          <SearchModal
            open={open}
            gateway={gateway}
            catalogGateway={catalogGateway}
            onClose={onClose}
            onOpenWork={onOpenWork}
          />
          {withPageFilters ? <PageFiltersProbe /> : null}
        </CatalogFacetFiltersProvider>
      </PresentationProvider>
    </QueryClientProvider>
  );
  const view = render(tree(true));
  return { reopen: (open: boolean) => view.rerender(tree(open)) };
}

let readPageFilters: () => CatalogFacetFilters = () => readStoredFilters();

function PageFiltersProbe() {
  const { filters } = useCatalogFacetFilters();
  readPageFilters = () => filters;
  return null;
}

function pageFilters(): CatalogFacetFilters {
  return readPageFilters();
}

function readStoredFilters(): CatalogFacetFilters {
  const stored = window.localStorage.getItem(CATALOG_FILTERS_STORAGE_KEY);
  return stored ? JSON.parse(stored) as CatalogFacetFilters : emptyCatalogFacetFilters();
}

function catalogNames(facets: CatalogFacetCatalog) {
  return {
    browse: vi.fn<CatalogGateway["browse"]>(),
    facets: vi.fn<NonNullable<CatalogGateway["facets"]>>().mockResolvedValue(facets),
  };
}

function testQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
}

function indexStatus(
  state: SearchIndexStatus["state"],
  catalogFields: SearchCatalogFields = { favorites: false, drm: false },
): SearchIndexStatus {
  return {
    state,
    schemaVersion: 3,
    catalogSnapshotId: "snapshot",
    indexedDocuments: state === "ready" ? 1_012 : 256,
    generation: "generation-1",
    indexPath: "/cache/search/catalog/generation-1",
    detail: state === "ready" ? "ready" : "building",
    catalogFields,
  };
}

function readyGateway(catalogFields?: SearchCatalogFields): SearchGateway {
  const gateway = searchGateway({ status: indexStatus("ready", catalogFields), progress: null });
  vi.mocked(gateway.search).mockImplementation(async (request) => response(request, 26));
  vi.mocked(gateway.suggestions).mockResolvedValue([]);
  return gateway;
}

function response(request: SearchRequest, total: number): SearchResponse {
  const count = Math.min(request.limit, Math.max(0, total - request.offset));
  return {
    items: Array.from({ length: count }, (_, index) => ({
      work: work(`RJ0100${String(request.offset + index).padStart(4, "0")}`),
      score: 1,
    })),
    total,
    limit: request.limit,
    offset: request.offset,
    queryKind: "text",
  };
}

function suggestion(
  kind: SearchSuggestion["kind"],
  label: string,
  labelEnglish: string,
  count: number,
): SearchSuggestion {
  return { kind, key: label, label, labelEnglish, count };
}

function lastRequest(gateway: SearchGateway): SearchRequest | undefined {
  return vi.mocked(gateway.search).mock.calls.at(-1)?.[0];
}

async function activeFilters(): Promise<HTMLElement> {
  return waitFor(() => {
    const found = document.querySelector<HTMLElement>(".search-active-filters");
    expect(found).toBeTruthy();
    return found!;
  });
}

function storeFilters(filters: CatalogFacetFilters): void {
  window.localStorage.setItem(CATALOG_FILTERS_STORAGE_KEY, JSON.stringify(filters));
}

function searchGateway({
  status,
  progress,
}: {
  status: SearchIndexStatus;
  progress: SearchRebuildProgress | null;
}): SearchGateway {
  return {
    status: vi.fn().mockResolvedValue(status),
    rebuild: vi.fn(),
    cancelRebuild: vi.fn().mockResolvedValue(true),
    readRebuildProgress: vi.fn().mockResolvedValue(progress),
    cleanupCache: vi.fn().mockResolvedValue({
      removedIncompleteGenerations: 1,
      removedCompleteGenerations: 1,
      reclaimedBytes: 1_024,
      retainedCompleteGenerations: 2,
    }),
    subscribeRebuildProgress: vi.fn().mockResolvedValue(() => undefined),
    search: vi.fn(),
    suggestions: vi.fn(),
  };
}

function work(code: string): CatalogWork {
  return {
    code,
    title: `Title ${code}`,
    titleEnglish: "",
    circles: [{ name: "Circle", nameEnglish: "" }],
    mainImageUrls: ["https://img.example/cover.jpg"],
    thumbnailUrls: [],
  } as unknown as CatalogWork;
}
