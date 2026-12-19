// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MotionGlobalConfig } from "motion/react";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { CatalogFilterTrigger, CatalogFiltersDrawer } from "./CatalogFiltersDrawer";
import {
  emptyCatalogFacetCatalog,
  emptyCatalogFacetFilters,
  setCatalogFacetState,
} from "./catalogFilters";
import type { CatalogFacet, CatalogFacetCatalog, CatalogFacetFilters } from "./types";

beforeAll(() => {
  MotionGlobalConfig.skipAnimations = true;
});

afterAll(() => {
  MotionGlobalConfig.skipAnimations = false;
});

afterEach(() => {
  cleanup();
});

describe("CatalogFiltersDrawer groups", () => {
  it("lists the groups in the website's order with voice actors last, and leaves out a group without values", () => {
    const facets = everyGroup();
    renderDrawer(facets, emptyCatalogFacetFilters());

    expect(tabNames()).toEqual([
      "Age", "Languages", "Categories", "Sites", "Genres", "Filetypes", "Miscellaneous", "DRM", "Circles", "Voice actors",
    ]);
    expect(sectionTitles()).toEqual(tabNames());
    cleanup();

    renderDrawer({ ...facets, drms: [], sites: [] }, emptyCatalogFacetFilters());
    expect(tabNames()).not.toContain("DRM");
    expect(tabNames()).not.toContain("Sites");
    expect(document.querySelector(".filter-drawer-section.facet-drms")).toBeNull();
  });

  it("keeps a group the catalog does not list while one of its values is chosen", () => {
    renderDrawer(
      emptyCatalogFacetCatalog(),
      setCatalogFacetState(emptyCatalogFacetFilters(), "sites", "AIx", "exclude"),
    );
    expect(chips(section("sites")).map(chipText)).toEqual(["AIx0"]);
    expect(chips(section("sites"))[0]!.className).toContain("exclude");
  });

  it("shows each group's number of values, the chips with their catalog totals, and cycles a chip", () => {
    const onChange = vi.fn();
    const filters = setCatalogFacetState(emptyCatalogFacetFilters(), "sites", "AI", "include");
    renderDrawer(siteCatalog(), filters, onChange);

    const sites = section("sites");
    expect(sites.querySelector(".filter-drawer-count")?.textContent).toBe("3");
    expect(chips(sites).map(chipText)).toEqual(["Maniax7", "AIx2", "AI1"]);
    expect(chips(sites).map((chip) => chip.getAttribute("aria-pressed"))).toEqual(["false", "false", "true"]);
    expect(chips(sites).map((chip) => chip.title)).toEqual(["Click to include", "Click to include", "Click to exclude"]);

    fireEvent.click(within(sites).getByRole("button", { name: /^AIx/ }));
    expect(onChange).toHaveBeenLastCalledWith(setCatalogFacetState(filters, "sites", "AIx", "include"));
    fireEvent.click(within(sites).getByRole("button", { name: /^AI1/ }));
    expect(onChange).toHaveBeenLastCalledWith(setCatalogFacetState(filters, "sites", "AI", "exclude"));
  });

  it("lists voice actors by their Japanese names and adds one to the selection", () => {
    const onChange = vi.fn();
    const facets = {
      ...emptyCatalogFacetCatalog(),
      voiceActors: [facet("モモ", 2), facet("こやまはな", 1)],
    };
    const selected = setCatalogFacetState(emptyCatalogFacetFilters(), "voiceActors", "モモ", "include");
    renderDrawer(facets, selected, onChange);

    expect(sectionTitles()).toEqual(["Voice actors"]);
    fireEvent.click(within(section("voiceActors")).getByRole("button", { name: /こやまはな/ }));
    expect(onChange).toHaveBeenCalledWith(setCatalogFacetState(selected, "voiceActors", "こやまはな", "include"));
  });
});

describe("CatalogFiltersDrawer DRM", () => {
  it("names the package's DRM labels as the website does and shows an unknown one as given", () => {
    const onChange = vi.fn();
    const facets = {
      ...emptyCatalogFacetCatalog(),
      drms: [facet("PlayDRM", 168), facet("SoftDenchi", 36), facet("Serial", 14), facet("Mystery", 1)],
    };
    renderDrawer(facets, emptyCatalogFacetFilters(), onChange);

    const drms = section("drms");
    expect(drms.querySelector(".filter-drawer-facet-badge svg")?.getAttribute("class")).toContain("shield");
    expect(chips(drms).map(chipText)).toEqual(["PlayDRM168", "SoftDenchi36", "Serial14", "Mystery1"]);
    fireEvent.click(within(drms).getByRole("button", { name: /^Serial/ }));
    expect(onChange).toHaveBeenLastCalledWith(
      setCatalogFacetState(emptyCatalogFacetFilters(), "drms", "Serial", "include"),
    );
  });
});

describe("CatalogFiltersDrawer badges", () => {
  it("draws one capsule: a plain include count alone, and +include beside -exclude", () => {
    let filters = setCatalogFacetState(emptyCatalogFacetFilters(), "genres", "g01", "include");
    const { rerender } = renderDrawer(manyGenres(3), filters);

    let badge = tab("Genres").querySelector(".filter-polarity");
    expect(badgeParts(badge)).toEqual([["include", "1"]]);
    expect(section("genres").querySelector(".filter-polarity")?.outerHTML).toBe(badge?.outerHTML);
    expect(document.querySelector(".filter-drawer-total")?.textContent).toBe("1");
    expect(document.querySelector(".filter-drawer-header .filter-polarity")).toBeNull();

    filters = setCatalogFacetState(filters, "genres", "g02", "exclude");
    filters = setCatalogFacetState(filters, "genres", "g03", "include");
    rerender(drawer(manyGenres(3), filters));
    badge = tab("Genres").querySelector(".filter-polarity");
    expect(badgeParts(badge)).toEqual([["include", "+2"], ["exclude", "−1"]]);
    expect(badge?.getAttribute("aria-label")).toBe("2 included, 1 excluded");
    expect(document.querySelector(".filter-drawer-total")?.textContent).toBe("3");
    expect(tab("Age").querySelector(".filter-polarity")).toBeNull();

    const pills = chips(section("genres"));
    expect(pills.map((pill) => pill.className.split(" ").at(-1))).toEqual(["include", "exclude", "include"]);
    const tray = document.querySelector<HTMLElement>(".filter-drawer-active")!;
    expect([...tray.querySelectorAll(".filter-drawer-tag")].map((tag) => tag.className))
      .toEqual(["filter-drawer-tag include", "filter-drawer-tag include", "filter-drawer-tag exclude"]);
  });

  it("puts the same capsule on the toolbar button, and Any without a choice", () => {
    render(
      <PresentationProvider>
        <CatalogFilterTrigger filters={emptyCatalogFacetFilters()} onOpen={vi.fn()} />
      </PresentationProvider>,
    );
    expect(screen.getByRole("button").textContent).toBe("FiltersAny");
    cleanup();

    let filters = setCatalogFacetState(emptyCatalogFacetFilters(), "genres", "g01", "include");
    filters = setCatalogFacetState(filters, "circles", "c01", "exclude");
    render(
      <PresentationProvider>
        <CatalogFilterTrigger filters={filters} onOpen={vi.fn()} />
      </PresentationProvider>,
    );
    expect(badgeParts(screen.getByRole("button").querySelector(".filter-polarity")))
      .toEqual([["include", "+1"], ["exclude", "−1"]]);
  });
});

describe("CatalogFiltersDrawer lists", () => {
  it("shows 24 chips, then more in steps, all at once, and back to 24", () => {
    renderDrawer(manyGenres(60), emptyCatalogFacetFilters());
    const genres = section("genres");
    expect(chips(genres)).toHaveLength(24);
    expect(expandButtons(genres)).toEqual(["+ 24 more", "Show all 60"]);

    fireEvent.click(within(genres).getByRole("button", { name: "+ 24 more" }));
    expect(chips(genres)).toHaveLength(48);
    expect(expandButtons(genres)).toEqual(["+ 12 more", "Show less"]);

    fireEvent.click(within(genres).getByRole("button", { name: "+ 12 more" }));
    expect(chips(genres)).toHaveLength(60);
    fireEvent.click(within(genres).getByRole("button", { name: "Show less" }));
    expect(chips(genres)).toHaveLength(24);
  });

  it("shows 50 circles before the first step", () => {
    const facets = {
      ...emptyCatalogFacetCatalog(),
      circles: Array.from({ length: 120 }, (_, index) => facet(`c${String(index).padStart(3, "0")}`, 200 - index)),
    };
    renderDrawer(facets, emptyCatalogFacetFilters());
    expect(chips(section("circles"))).toHaveLength(50);
    expect(expandButtons(section("circles"))).toEqual(["+ 50 more", "Show all 120"]);
  });

  it("sorts by name on the header's button, and back by works", () => {
    renderDrawer(siteCatalog(), emptyCatalogFacetFilters());
    const sort = screen.getByRole("button", { name: "Popular" });
    expect(sort.title).toBe("Sort: Popular");

    fireEvent.click(sort);
    expect(screen.getByRole("button", { name: "A-Z" }).title).toBe("Sort: A-Z");
    expect(chips(section("sites")).map(chipText)).toEqual(["AI1", "AIx2", "Maniax7"]);
  });

  it("searches every group, dims a tab without matches, and says so when nothing matches", () => {
    renderDrawer(siteCatalog(), emptyCatalogFacetFilters());
    const box = screen.getByRole("searchbox");
    expect(box.getAttribute("placeholder")).toBe("Search everything: tags, genres, circles…");

    fireEvent.change(box, { target: { value: "AI" } });
    expect(chips(section("sites")).map(chipText)).toEqual(["AIx2", "AI1"]);
    expect(section("sites").querySelector(".filter-drawer-count")?.textContent).toBe("2");
    expect(tab("Categories").className).toContain("dimmed");
    expect(document.querySelector(".filter-drawer-section.facet-categories")).toBeNull();
    fireEvent.change(box, { target: { value: "ai adu" } });
    expect(chips(section("sites")).map(chipText)).toEqual(["AIx2"]);

    fireEvent.change(box, { target: { value: "nothing like this" } });
    expect(screen.getByText("Nothing matches yet.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Click to remove" }));
    expect((box as HTMLInputElement).value).toBe("");
  });

  it("folds a group on its heading", () => {
    renderDrawer(siteCatalog(), emptyCatalogFacetFilters());
    const heading = within(section("sites")).getByRole("button", { name: /^Sites/ });
    fireEvent.click(heading);
    expect(heading.getAttribute("aria-expanded")).toBe("false");
    expect(section("sites").querySelector(".filter-drawer-fold")?.className).toContain("collapsed");
    expect(section("sites").querySelector(".filter-drawer-fold")?.hasAttribute("inert")).toBe(true);
  });
});

describe("CatalogFiltersDrawer chosen row and closing", () => {
  it("turns a chosen value round, removes it, and clears everything", () => {
    const onChange = vi.fn();
    let filters = setCatalogFacetState(emptyCatalogFacetFilters(), "sites", "AIx", "include");
    filters = setCatalogFacetState(filters, "categories", "SOU", "exclude");
    renderDrawer(siteCatalog(), filters, onChange);
    const tray = screen.getByLabelText("Active", { selector: ".filter-drawer-active" });
    expect(tray.hidden).toBe(false);
    expect(tray.querySelector(".filter-drawer-active-label")?.textContent).toBe("Active");
    expect([...tray.querySelectorAll(".filter-drawer-tag-label")].map((label) => label.textContent))
      .toEqual(["AIx", "Voice / ASMR"]);

    fireEvent.click(within(tray).getByRole("button", { name: "AIx" }));
    expect(onChange).toHaveBeenLastCalledWith(setCatalogFacetState(filters, "sites", "AIx", "exclude"));
    fireEvent.click(within(tray).getByRole("button", { name: "Remove Voice / ASMR filter" }));
    expect(onChange).toHaveBeenLastCalledWith(setCatalogFacetState(filters, "categories", "SOU", "off"));
    fireEvent.click(within(tray).getByRole("button", { name: "Clear all" }));
    expect(onChange).toHaveBeenLastCalledWith(emptyCatalogFacetFilters());
  });

  it("hides the chosen row without a choice", () => {
    renderDrawer(siteCatalog(), emptyCatalogFacetFilters());
    expect(document.querySelector<HTMLElement>(".filter-drawer-active")?.hidden).toBe(true);
  });

  it("closes on its button, on Escape and on the page behind it", async () => {
    const onClose = vi.fn();
    renderDrawer(siteCatalog(), emptyCatalogFacetFilters(), vi.fn(), onClose);
    expect(screen.getByRole("dialog", { name: "Filters" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Close filters" }));
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.click(document.querySelector(".filter-drawer-backdrop")!);
    expect(onClose).toHaveBeenCalledTimes(3);
  });

  it("starts each opening with no search text, every group open and its first chips, at the top", async () => {
    const view = renderDrawer(manyGenres(60), emptyCatalogFacetFilters());
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "g0" } });
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } });
    fireEvent.click(within(section("genres")).getByRole("button", { name: "+ 24 more" }));
    fireEvent.click(within(section("genres")).getByRole("button", { name: /^Genres/ }));
    fireEvent.click(screen.getByRole("button", { name: "Popular" }));

    view.rerender(drawer(manyGenres(60), emptyCatalogFacetFilters(), vi.fn(), vi.fn(), false));
    await act(async () => undefined);
    expect(screen.queryByRole("dialog")).toBeNull();
    view.rerender(drawer(manyGenres(60), emptyCatalogFacetFilters(), vi.fn(), vi.fn(), true));

    expect((screen.getByRole("searchbox") as HTMLInputElement).value).toBe("");
    expect(within(section("genres")).getByRole("button", { name: /^Genres/ }).getAttribute("aria-expanded")).toBe("true");
    expect(chips(section("genres"))).toHaveLength(24);
    expect(screen.getByRole("button", { name: "A-Z" })).toBeTruthy();
  });
});

function drawer(
  facets: CatalogFacetCatalog,
  filters: CatalogFacetFilters,
  onChange: (filters: CatalogFacetFilters) => void = vi.fn(),
  onClose: () => void = vi.fn(),
  open = true,
) {
  return (
    <PresentationProvider>
      <CatalogFiltersDrawer
        open={open}
        facets={facets}
        facetName={(_group, key) => key}
        filters={filters}
        onChange={onChange}
        onClose={onClose}
      />
    </PresentationProvider>
  );
}

function renderDrawer(
  facets: CatalogFacetCatalog,
  filters: CatalogFacetFilters,
  onChange: (filters: CatalogFacetFilters) => void = vi.fn(),
  onClose: () => void = vi.fn(),
) {
  return render(drawer(facets, filters, onChange, onClose));
}

function facet(key: string, count: number, labelEnglish = key): CatalogFacet {
  return { key, label: key, labelEnglish, count };
}

function siteCatalog(): CatalogFacetCatalog {
  return {
    ...emptyCatalogFacetCatalog(),
    categories: [{ key: "SOU", label: "ボイス・ASMR", labelEnglish: "Voice / ASMR", count: 9 }],
    sites: [facet("Maniax", 7), facet("AIx", 2), facet("AI", 1)],
    genres: [{ key: "AI作品", label: "AI作品", labelEnglish: "AI work", count: 4 }],
  };
}

function manyGenres(count: number): CatalogFacetCatalog {
  return {
    ...emptyCatalogFacetCatalog(),
    ages: [facet("r18", 90)],
    genres: Array.from({ length: count }, (_, index) => facet(`g${String(index + 1).padStart(2, "0")}`, 100 - index)),
  };
}

function everyGroup(): CatalogFacetCatalog {
  return {
    ages: [facet("r18", 9)],
    languages: [facet("JPN", 9, "Japanese")],
    categories: [facet("SOU", 9, "Voice / ASMR")],
    sites: [facet("Maniax", 9)],
    genres: [facet("ファンタジー", 9, "Fantasy")],
    fileTypes: [facet("WAV", 9)],
    miscellanies: [facet("DLP", 9, "DLPlay Available")],
    drms: [facet("PlayDRM", 9)],
    circles: [facet("GOOD COMPASS", 9)],
    voiceActors: [facet("モモ", 9)],
  };
}

function tabNames(): string[] {
  const tabs = within(screen.getByRole("navigation", { name: "Filters" })).getAllByRole("button");
  return tabs.map((tab) => tab.textContent?.replace(/[+−\d]+$/u, "") ?? "");
}

function tab(name: string): HTMLElement {
  return within(screen.getByRole("navigation", { name: "Filters" })).getByRole("button", { name: new RegExp(`^${name}`) });
}

function sectionTitles(): string[] {
  return [...document.querySelectorAll(".filter-drawer-heading")]
    .map((heading) => [...heading.childNodes].find((node) => node.nodeType === Node.TEXT_NODE)?.textContent ?? "");
}

function section(group: string): HTMLElement {
  const found = document.querySelector<HTMLElement>(`.filter-drawer-section.facet-${group}`);
  if (!found) throw new Error(`no ${group} section`);
  return found;
}

function chips(container: HTMLElement): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>(".filter-drawer-pill:not(.filter-drawer-expand)")];
}

function chipText(chip: HTMLElement): string {
  return chip.textContent ?? "";
}

function expandButtons(container: HTMLElement): string[] {
  return [...container.querySelectorAll(".filter-drawer-expand")].map((button) => button.textContent ?? "");
}

function badgeParts(badge: Element | null | undefined): string[][] {
  return [...(badge?.children ?? [])].map((part) => [part.className, part.textContent ?? ""]);
}
