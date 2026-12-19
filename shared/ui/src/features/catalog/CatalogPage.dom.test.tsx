// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MotionGlobalConfig } from "motion/react";
import { useState } from "react";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { CatalogFacetFiltersProvider } from "./CatalogFacetFiltersProvider";
import { CatalogPage } from "./CatalogPage";
import {
  CATALOG_FILTERS_STORAGE_KEY,
  emptyCatalogFacetCatalog,
  emptyCatalogFacetFilters,
} from "./catalogFilters";
import { defaultCatalogRouteState } from "./query";
import type {
  CatalogBrowsePage,
  CatalogBrowseRequest,
  CatalogContext,
  CatalogContextRequest,
  CatalogFacet,
  CatalogFacetCatalog,
  CatalogGateway,
  CatalogRouteState,
  CatalogWork,
} from "./types";

beforeAll(() => {
  MotionGlobalConfig.skipAnimations = true;
});

afterAll(() => {
  MotionGlobalConfig.skipAnimations = false;
});

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

Object.defineProperty(HTMLElement.prototype, "scrollTo", {
  configurable: true,
  value: vi.fn(),
});

describe("CatalogPage empty states", () => {
  it("welcomes the user when the active catalog contains no works", async () => {
    const gateway = catalogGateway(emptyContext(), emptyPage());

    renderCatalog(gateway, { ...defaultCatalogRouteState });

    expect(await screen.findByRole("heading", { name: "No catalog imported yet" })).toBeTruthy();
    expect(screen.getByText("Import a .dla catalog package to start browsing works.")).toBeTruthy();
    expect(screen.queryByText("No matching works")).toBeNull();
    expect(gateway.browse).not.toHaveBeenCalled();
  });

  it("keeps filter guidance when a populated catalog has no matching works", async () => {
    const context = augustContext();
    const gateway = catalogGateway(context, { ...emptyPage(), snapshot: context.snapshot });

    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });

    expect(await screen.findByText("No matching works")).toBeTruthy();
    expect(screen.getByText("Change or clear an active catalog filter.")).toBeTruthy();
    expect(screen.queryByText("No catalog imported yet")).toBeNull();
  });
});

describe("CatalogPage filter lists", () => {
  it("lists every value with its catalog total whatever is chosen, read once", async () => {
    storeFilters({ circles: ["GOOD COMPASS"] });
    const gateway = catalogGateway(augustContext(), listing(["RJ01000001"]));

    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });
    const drawer = await openDrawer();

    expect(chipTexts(drawer, "categories")).toEqual(["Role-playing40", "Voice / ASMR9"]);
    expect(chipTexts(drawer, "circles")).toEqual(["GOOD COMPASS3", "Other circle2"]);
    fireEvent.click(chipOf(drawer, "categories", /^Role-playing/));
    fireEvent.click(chipOf(drawer, "categories", /^Voice \/ ASMR/));
    fireEvent.click(chipOf(drawer, "categories", /^Voice \/ ASMR/));
    await waitFor(() => expect(lastContextRequest(gateway)?.facets.categories).toEqual({
      include: ["role_playing"],
      exclude: ["SOU"],
    }));

    expect(chipTexts(drawer, "categories")).toEqual(["Role-playing40", "Voice / ASMR9"]);
    expect(chipTexts(drawer, "circles")).toEqual(["GOOD COMPASS3", "Other circle2"]);
    expect(gateway.facets).toHaveBeenCalledOnce();
    expect(Object.keys(await vi.mocked(gateway.context!).mock.results.at(-1)!.value)).not.toContain("facets");
  });

  it("names a chosen value from the whole catalog, in the row and the drawer", async () => {
    storeFilters({ categories: ["role_playing"], circles: ["GOOD COMPASS"] });
    const gateway = catalogGateway(augustContext(), { ...emptyPage(), snapshot: augustContext().snapshot });

    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });

    const row = await waitForElement(".catalog-active-filters");
    expect(await within(row).findByRole("button", { name: "Remove Role-playing filter" })).toBeTruthy();
    expect(row.textContent).not.toContain("role_playing");
    const drawer = await openDrawer();
    expect(chipOf(drawer, "categories", /^Role-playing/).getAttribute("aria-pressed")).toBe("true");
    expect(drawer.textContent).not.toContain("role_playing");
  });
});

describe("CatalogPage drawer stays open", () => {
  it("keeps the drawer, its scroll, text, order, folds, steps and focus over a slow reload", async () => {
    const gateway = catalogGateway(augustContext(), listing(["RJ01000001", "RJ01000002"]));
    const slow = deferred<CatalogContext>();
    vi.mocked(gateway.context!).mockImplementation(async (request: CatalogContextRequest) => (
      request.facets.genres.include.length > 0 ? slow.promise : augustContext()
    ));
    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    fireEvent.click(within(drawer).getByRole("button", { name: "Popular" }));
    fireEvent.click(within(sectionOf(drawer, "circles")).getByRole("button", { name: /^Circles/ }));
    fireEvent.click(within(sectionOf(drawer, "genres")).getByRole("button", { name: "+ 6 more" }));
    fireEvent.change(within(drawer).getByRole("searchbox"), { target: { value: "g" } });
    fireEvent.change(within(drawer).getByRole("searchbox"), { target: { value: "" } });
    const content = drawer.querySelector<HTMLElement>(".filter-drawer-content")!;
    content.scrollTop = 120;
    const chip = chipOf(drawer, "genres", /^g03/);
    chip.focus();
    fireEvent.click(chip);

    await waitFor(() => expect(lastContextRequest(gateway)?.facets.genres.include).toEqual(["g03"]));
    const pending = screen.getByRole("dialog", { name: "Filters" });
    expect(pending).toBe(drawer);
    expect(screen.getByText("Title RJ01000001")).toBeTruthy();
    expect(document.querySelector(".catalog-loading")).toBeNull();
    expectKept();

    await act(async () => slow.resolve(augustContext()));
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
    expectKept();

    function expectKept() {
      expect(chip.isConnected).toBe(true);
      expect(chip.getAttribute("aria-pressed")).toBe("true");
      expect(document.activeElement).toBe(chip);
      expect(content.scrollTop).toBe(120);
      expect(within(drawer).getByRole("button", { name: "A-Z" })).toBeTruthy();
      expect(within(sectionOf(drawer, "circles")).getByRole("button", { name: /^Circles/ }).getAttribute("aria-expanded"))
        .toBe("false");
      expect(sectionOf(drawer, "genres").querySelectorAll(".filter-drawer-pill:not(.filter-drawer-expand)")).toHaveLength(30);
    }
  });

  it("stays open when a choice leaves no works, and the choice can be undone there", async () => {
    const gateway = catalogGateway(augustContext(), listing(["RJ01000001"]));
    vi.mocked(gateway.browse).mockImplementation(async (request: CatalogBrowseRequest) => (
      request.facets.categories.include.length > 0
        ? { ...emptyPage(), snapshot: augustContext().snapshot }
        : listing(["RJ01000001"])
    ));
    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    const chip = chipOf(drawer, "categories", /^Voice \/ ASMR/);
    fireEvent.click(chip);
    expect(await screen.findByText("No matching works")).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);

    fireEvent.click(chip);
    fireEvent.click(chip);
    expect(chip.getAttribute("aria-pressed")).toBe("false");
    expect(await screen.findByText("Title RJ01000001")).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
  });

  it("stays open when the reload fails, under the error", async () => {
    const gateway = catalogGateway(augustContext(), listing(["RJ01000001"]));
    vi.mocked(gateway.context!).mockImplementation(async (request: CatalogContextRequest) => {
      if (request.facets.categories.include.length > 0) throw new Error("catalog unavailable");
      return augustContext();
    });
    renderCatalog(gateway, { ...defaultCatalogRouteState, month: "2026-08" });
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    fireEvent.click(chipOf(drawer, "categories", /^Role-playing/));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
    expect(chipOf(drawer, "categories", /^Role-playing/).getAttribute("aria-pressed")).toBe("true");
  });

  it("stays open over a month or timeline change", async () => {
    const gateway = catalogGateway(augustContext(), listing(["RJ01000001"]));
    let changeRoute: (change: Partial<CatalogRouteState>) => void = () => undefined;
    function RoutedCatalog() {
      const [route, setRoute] = useState<CatalogRouteState>({ ...defaultCatalogRouteState, month: "2026-08" });
      changeRoute = (change) => setRoute((current) => ({ ...current, ...change }));
      return <CatalogPage filters={route} gateway={gateway} onRouteChange={(change) => changeRoute(change)} />;
    }
    renderWith(<RoutedCatalog />);
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    act(() => changeRoute({ month: "2026-07", page: 1 }));
    await waitFor(() => expect(vi.mocked(gateway.browse).mock.calls.some(([request]) => request.month === "2026-07"))
      .toBe(true));
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);

    act(() => changeRoute({ timeline: "release", month: "", page: 1 }));
    await waitFor(() => expect(lastContextRequest(gateway)?.timeline).toBe("release"));
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
  });
});

describe("CatalogPage route after a choice", () => {
  type Undo = "remove" | "clear all";

  for (const undo of ["remove", "clear all"] as const satisfies readonly Undo[]) {
    it(`keeps the player's page and month after a choice undone (${undo}) before its context arrives`, async () => {
      const slow = deferred<CatalogContext>();
      const view = routedCatalog((request) => (chosesVoice(request) ? slow.promise : Promise.resolve(augustContext())));
      await screen.findByText("Title RJ01000001");
      const drawer = await openDrawer();

      fireEvent.click(chipOf(drawer, "categories", /^Voice \/ ASMR/));
      await waitFor(() => expect(lastContextRequest(view.gateway)?.facets.categories.include).toEqual(["SOU"]));
      undoChoice(drawer, undo);
      expect(chipOf(drawer, "categories", /^Voice \/ ASMR/).getAttribute("aria-pressed")).toBe("false");

      await expectRouteKept(view);
      await act(async () => slow.resolve(julyOnlyContext()));
      await expectRouteKept(view);
    });
  }

  it("keeps the player's page and month after a choice whose context failed was undone", async () => {
    const view = routedCatalog((request) => (
      chosesVoice(request) ? Promise.reject(new Error("catalog unavailable")) : Promise.resolve(augustContext())
    ));
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    fireEvent.click(chipOf(drawer, "categories", /^Voice \/ ASMR/));
    expect(await screen.findByRole("alert")).toBeTruthy();
    undoChoice(drawer, "remove");
    await screen.findByText("Title RJ01000001");

    await expectRouteKept(view);
  });

  it("resets the page once for a choice that loaded, not again on the next page", async () => {
    const view = routedCatalog((request) => Promise.resolve(chosesVoice(request) ? julyAndAugustContext() : augustContext()));
    await screen.findByText("Title RJ01000001");
    act(() => view.changeRoute({ page: 3 }));
    const drawer = await openDrawer();

    fireEvent.click(chipOf(drawer, "categories", /^Voice \/ ASMR/));
    await waitFor(() => expect(view.route().page).toBe(1));
    await waitFor(() => expect(vi.mocked(view.gateway.browse).mock.calls.some(([request]) => (
      request.facets.categories.include.includes("SOU")
    ))).toBe(true));

    await expectRouteKept(view);
  });

  function chosesVoice(request: CatalogContextRequest): boolean {
    return request.facets.categories.include.includes("SOU");
  }

  function undoChoice(drawer: HTMLElement, undo: Undo) {
    const tray = drawer.querySelector<HTMLElement>(".filter-drawer-active")!;
    fireEvent.click(within(tray).getByRole("button", { name: undo === "remove" ? "Remove Voice / ASMR filter" : "Clear all" }));
  }

  async function expectRouteKept(view: RoutedView) {
    act(() => view.changeRoute({ page: 2 }));
    await waitFor(() => expect(vi.mocked(view.gateway.browse).mock.calls.some(([request]) => (
      request.month === "2026-08" && request.offset === 24
    ))).toBe(true));
    expect(view.route()).toMatchObject({ month: "2026-08", page: 2 });

    act(() => view.changeRoute({ month: "2026-07", page: 1 }));
    await waitFor(() => expect(vi.mocked(view.gateway.browse).mock.calls.some(([request]) => request.month === "2026-07"))
      .toBe(true));
    await act(async () => undefined);
    expect(view.route()).toMatchObject({ month: "2026-07", page: 1 });

    act(() => view.changeRoute({ month: "2026-08", page: 1 }));
    await act(async () => undefined);
  }
});

describe("CatalogPage without a context capability", () => {
  it("shows the listing it went back to when a choice is undone before its answer", async () => {
    const slow = deferred<CatalogBrowsePage>();
    const gateway: CatalogGateway = {
      browse: vi.fn(async (request: CatalogBrowseRequest) => (
        request.facets.categories.include.length > 0 ? slow.promise : listing(["RJ01000001"])
      )),
      facets: vi.fn().mockResolvedValue(wholeCatalog()),
    };
    renderWith(<CatalogPage filters={{ ...defaultCatalogRouteState }} gateway={gateway} />);
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    fireEvent.click(chipOf(drawer, "categories", /^Role-playing/));
    await waitFor(() => expect(vi.mocked(gateway.browse).mock.calls.at(-1)?.[0].facets.categories.include)
      .toEqual(["role_playing"]));
    undoChoice(drawer);
    await act(async () => slow.resolve(listing(["RJ01000009"])));

    expect(screen.getByText("Title RJ01000001")).toBeTruthy();
    expect(screen.queryByText("Title RJ01000009")).toBeNull();
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);

    function undoChoice(open: HTMLElement) {
      const tray = open.querySelector<HTMLElement>(".filter-drawer-active")!;
      fireEvent.click(within(tray).getByRole("button", { name: "Remove Role-playing filter" }));
    }
  });

  it("keeps the drawer open while the listing reloads", async () => {
    const slow = deferred<CatalogBrowsePage>();
    const gateway: CatalogGateway = {
      browse: vi.fn(async (request: CatalogBrowseRequest) => (
        request.facets.categories.include.length > 0 ? slow.promise : listing(["RJ01000001"])
      )),
      facets: vi.fn().mockResolvedValue(wholeCatalog()),
    };
    renderWith(<CatalogPage filters={{ ...defaultCatalogRouteState }} gateway={gateway} />);
    await screen.findByText("Title RJ01000001");
    const drawer = await openDrawer();

    const chip = chipOf(drawer, "categories", /^Role-playing/);
    chip.focus();
    fireEvent.click(chip);
    await waitFor(() => expect(vi.mocked(gateway.browse).mock.calls.at(-1)?.[0].facets.categories.include)
      .toEqual(["role_playing"]));
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
    expect(screen.getByText("Title RJ01000001")).toBeTruthy();

    await act(async () => slow.resolve(listing(["RJ01000009"])));
    expect(await screen.findByText("Title RJ01000009")).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "Filters" })).toBe(drawer);
    expect(document.activeElement).toBe(chip);
  });

  it("names a chosen value through one unfiltered browse without a facets read", async () => {
    storeFilters({ categories: ["role_playing"], circles: ["GOOD COMPASS"] });
    const shown = { ...emptyPage(), total: 0, snapshot: { id: "catalog", realWorks: 1, syntheticWorks: 0 } };
    const everything = { ...shown, facets: wholeCatalog() };
    const gateway: CatalogGateway = {
      browse: vi.fn(async (request: CatalogBrowseRequest) => (
        request.facets.circles.include.length > 0 ? shown : everything
      )),
    };
    renderWith(<CatalogPage filters={{ ...defaultCatalogRouteState }} gateway={gateway} />);

    const row = await waitForElement(".catalog-active-filters");
    expect(await within(row).findByRole("button", { name: "Remove Role-playing filter" })).toBeTruthy();
    expect(gateway.browse).toHaveBeenCalledWith(expect.objectContaining({
      facets: emptyCatalogFacetFilters(),
      limit: 1,
    }));
  });
});

interface RoutedView {
  gateway: CatalogGateway;
  route: () => CatalogRouteState;
  changeRoute: (change: Partial<CatalogRouteState>) => void;
}

function routedCatalog(context: (request: CatalogContextRequest) => Promise<CatalogContext>): RoutedView {
  const gateway = catalogGateway(augustContext(), listing(["RJ01000001"]));
  vi.mocked(gateway.browse).mockImplementation(async (request: CatalogBrowseRequest) => ({
    ...listing([`RJ0100${String(request.offset + 1).padStart(4, "0")}`].map((code) => code)),
    total: 60,
    unfilteredTotal: 60,
    offset: request.offset,
    hasMore: request.offset + 24 < 60,
  }));
  vi.mocked(gateway.context!).mockImplementation(context);
  let current: CatalogRouteState = { ...defaultCatalogRouteState, month: "2026-08" };
  let change: (next: Partial<CatalogRouteState>) => void = () => undefined;
  function RoutedCatalog() {
    const [route, setRoute] = useState<CatalogRouteState>(current);
    current = route;
    change = (next) => setRoute((before) => ({ ...before, ...next }));
    return <CatalogPage filters={route} gateway={gateway} onRouteChange={(next) => change(next)} />;
  }
  renderWith(<RoutedCatalog />);
  return { gateway, route: () => current, changeRoute: (next) => change(next) };
}

async function openDrawer(): Promise<HTMLElement> {
  fireEvent.click(await screen.findByRole("button", { name: /^Filters/ }));
  const drawer = screen.getByRole("dialog", { name: "Filters" });
  await waitFor(() => expect(drawer.querySelector(".filter-drawer-section")).toBeTruthy());
  return drawer;
}

function sectionOf(drawer: HTMLElement, group: string): HTMLElement {
  const found = drawer.querySelector<HTMLElement>(`.filter-drawer-section.facet-${group}`);
  if (!found) throw new Error(`no ${group} section`);
  return found;
}

function chipOf(drawer: HTMLElement, group: string, name: RegExp): HTMLElement {
  return within(sectionOf(drawer, group)).getByRole("button", { name });
}

function chipTexts(drawer: HTMLElement, group: string): string[] {
  return [...sectionOf(drawer, group).querySelectorAll(".filter-drawer-pill:not(.filter-drawer-expand)")]
    .map((chip) => chip.textContent ?? "");
}

function lastContextRequest(gateway: CatalogGateway): CatalogContextRequest | undefined {
  return vi.mocked(gateway.context!).mock.calls.at(-1)?.[0];
}

function storeFilters(chosen: { categories?: string[]; circles?: string[] }) {
  const filters = emptyCatalogFacetFilters();
  filters.categories.include = chosen.categories ?? [];
  filters.circles.include = chosen.circles ?? [];
  window.localStorage.setItem(CATALOG_FILTERS_STORAGE_KEY, JSON.stringify(filters));
}

function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

async function waitForElement(selector: string): Promise<HTMLElement> {
  return vi.waitFor(() => {
    const found = document.querySelector<HTMLElement>(selector);
    if (!found) throw new Error(`${selector} is not on screen`);
    return found;
  });
}

function renderWith(element: React.ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <CatalogFacetFiltersProvider>
          {element}
        </CatalogFacetFiltersProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

function renderCatalog(gateway: CatalogGateway, filters: typeof defaultCatalogRouteState) {
  renderWith(<CatalogPage filters={filters} gateway={gateway} onRouteChange={vi.fn()} />);
}

function catalogGateway(context: CatalogContext, page: CatalogBrowsePage): CatalogGateway {
  return {
    browse: vi.fn().mockResolvedValue(page),
    context: vi.fn().mockResolvedValue(context),
    facets: vi.fn().mockResolvedValue(wholeCatalog()),
  };
}

function facet(key: string, labelEnglish: string, count: number): CatalogFacet {
  return { key, label: key, labelEnglish, count };
}

function wholeCatalog(): CatalogFacetCatalog {
  return {
    ...emptyCatalogFacetCatalog(),
    categories: [facet("role_playing", "Role-playing", 40), facet("SOU", "Voice / ASMR", 9)],
    genres: Array.from({ length: 30 }, (_, index) => facet(`g${String(index + 1).padStart(2, "0")}`, "", 90 - index)),
    circles: [facet("GOOD COMPASS", "", 3), facet("Other circle", "", 2)],
  };
}

function julyOnlyContext(): CatalogContext {
  return { ...augustContext(), maxMonth: "2026-07", defaultMonth: "2026-07", months: [{ month: "2026-07", count: 1 }] };
}

function julyAndAugustContext(): CatalogContext {
  return { ...augustContext(), months: [{ month: "2026-07", count: 1 }, { month: "2026-08", count: 1 }] };
}

function emptyContext(): CatalogContext {
  return {
    minMonth: "",
    maxMonth: "",
    defaultMonth: "",
    months: [],
    snapshot: { id: "empty", realWorks: 0, syntheticWorks: 0 },
  };
}

function augustContext(): CatalogContext {
  return {
    minMonth: "2026-07",
    maxMonth: "2026-08",
    defaultMonth: "2026-08",
    months: [{ month: "2026-07", count: 1 }, { month: "2026-08", count: 2 }],
    snapshot: { id: "catalog", realWorks: 3, syntheticWorks: 0 },
  };
}

function emptyPage(): CatalogBrowsePage {
  return {
    items: [],
    total: 0,
    unfilteredTotal: 0,
    limit: 24,
    offset: 0,
    hasMore: false,
    categories: [],
    tags: [],
    facets: emptyCatalogFacetCatalog(),
    dayBuckets: [],
    snapshot: emptyContext().snapshot,
  };
}

function listing(codes: string[]): CatalogBrowsePage {
  return {
    ...emptyPage(),
    items: codes.map(work),
    total: codes.length,
    unfilteredTotal: codes.length,
    dayBuckets: [{ day: "2026-08-03", count: codes.length }],
    snapshot: augustContext().snapshot,
  };
}

function work(code: string): CatalogWork {
  return {
    code,
    sourceCode: code,
    title: `Title ${code}`,
    titleEnglish: "",
    addedDate: "2026-08-03T10:00:00.000Z",
    releaseDate: "2026-08-03",
    updatedDate: "",
    ageRating: "r18",
    releaseType: "",
    mainImageUrls: [],
    thumbnailUrls: [],
    circles: [{ name: "Circle", nameEnglish: "" }],
    categories: [],
    tags: [],
    synthetic: false,
  };
}
