// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { MediaPlaybackProvider } from "../library/MediaPlaybackProvider";
import type { LibraryGateway, WorkAddons } from "../library/types";
import { CatalogFacetFiltersProvider, useCatalogFacetFilters } from "./CatalogFacetFiltersProvider";
import type { CatalogDetailGateway, CatalogFacetFilters, CatalogWorkDetail } from "./types";
import { WorkDetailPage } from "./WorkDetailPage";

beforeEach(() => {
  // jsdom draws nothing; the hero backdrop skips its canvas without a context.
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});

afterEach(() => {
  cleanup();
  window.localStorage.clear();
  vi.restoreAllMocks();
});

const CODE = "VJ90000001";

describe("the voice actor row of a work page", () => {
  it("names the voice actors in billing order, between product format and file format", async () => {
    renderPage(["智代", "モモ", "こやまはな"]);

    const row = await voiceActorRow();
    expect(within(row).getAllByRole("button").map((chip) => chip.textContent)).toEqual([
      "智代",
      "モモ",
      "こやまはな",
    ]);
    expect(rowLabels()).toEqual(expect.arrayContaining(["Product format", "Voice actors", "File format"]));
    const labels = rowLabels();
    expect(labels.indexOf("Voice actors")).toBe(labels.indexOf("Product format") + 1);
    expect(labels.indexOf("File format")).toBe(labels.indexOf("Voice actors") + 1);
  });

  it("opens the catalog filtered by the voice actor clicked", async () => {
    for (const name of ["智代", "モモ", "こやまはな"]) {
      const page = renderPage(["智代", "モモ", "こやまはな"]);

      const chip = within(await voiceActorRow()).getByRole("button", { name });
      expect(chip.title).toBe(`Filter catalog by ${name}`);
      fireEvent.click(chip);

      expect(page.onOpenCatalog).toHaveBeenCalledTimes(1);
      expect(page.filters().voiceActors).toEqual({ include: [name], exclude: [] });
      cleanup();
      window.localStorage.clear();
    }
  });

  it("has no voice actor row for a work without credits", async () => {
    renderPage([]);

    await screen.findByText("Product format");
    expect(rowLabels()).not.toContain("Voice actors");
    expect(rowLabels()).toContain("File format");
  });
});

describe("the page of an add-on", () => {
  it("keeps the title alone and puts what it is and its base in one Requires row of the Work data", async () => {
    const { onOpenWork } = renderPage([], {
      base: {
        code: "VJ90000002",
        title: "本編",
        titleEnglish: "Sample Base",
        relationType: "ai_translation",
        thumbnailUrls: [],
      },
      installedAddons: [],
      installedRelated: [],
    });

    const row = await screen.findByText("Requires", { selector: ".work-data-panel dt" });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("モモの花");
    expect(screen.queryByText(/to play/)).toBeNull();
    const requires = row.closest<HTMLElement>(".addon-requires-row")!;
    expect(requires.classList.contains("work-data-wide")).toBe(true);
    expect(requires.querySelector("dd")?.textContent).toBe("Sample Base→");
    expect(screen.queryByText("AI translation")).toBeNull();
    expect(document.querySelectorAll(".work-data-panel dt")[0]?.textContent).toBe("Released");

    fireEvent.click(within(requires).getByRole("button", { name: "Sample Base" }));
    expect(onOpenWork).toHaveBeenCalledWith("VJ90000002");
  });

  it("adds nothing for a work that is no add-on", async () => {
    renderPage([], { base: null, installedAddons: [], installedRelated: [] });

    await screen.findByText("Released", { selector: ".work-data-panel dt" });
    expect(document.querySelector(".addon-requires-row, .addon-tag")).toBeNull();
    expect(screen.queryByText("Requires")).toBeNull();
  });
});

function renderPage(voiceActors: string[], addons?: WorkAddons) {
  const onOpenCatalog = vi.fn();
  const onOpenWork = vi.fn();
  let filters: CatalogFacetFilters | undefined;
  const pending = () => new Promise<never>(() => {});
  const catalog: CatalogDetailGateway = {
    read: vi.fn().mockResolvedValue(work(voiceActors)),
    readWorks: vi.fn(pending),
    readRomContents: vi.fn(pending),
    readRecommendations: vi.fn(pending),
  };
  const methods = new Map<string, ReturnType<typeof vi.fn>>();
  const library = new Proxy({}, {
    get: (_target, method) => {
      const name = String(method);
      if (name === "then" || name.startsWith("subscribe")) return undefined;
      if (name === "readWorkAddons" && addons) return vi.fn().mockResolvedValue(addons);
      if (!methods.has(name)) methods.set(name, vi.fn(pending));
      return methods.get(name);
    },
  }) as LibraryGateway;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  function FilterProbe() {
    filters = useCatalogFacetFilters().filters;
    return null;
  }
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={library}>
            <CatalogFacetFiltersProvider>
              <FilterProbe />
              <WorkDetailPage
                code={CODE}
                gateway={catalog}
                libraryGateway={library}
                onBack={vi.fn()}
                onOpenCatalog={onOpenCatalog}
                onOpenWork={onOpenWork}
                onOpenScanner={vi.fn()}
                onOpenInstallation={vi.fn()}
                onOpenMedia={vi.fn()}
                onOpenExternal={vi.fn()}
              />
            </CatalogFacetFiltersProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return {
    onOpenCatalog,
    onOpenWork,
    filters: () => {
      if (!filters) throw new Error("the filters were never read");
      return filters;
    },
  };
}

async function voiceActorRow(): Promise<HTMLElement> {
  const label = await screen.findByText("Voice actors", { selector: ".work-metadata-label" });
  const row = label.closest<HTMLElement>(".work-metadata-row");
  if (!row) throw new Error("the label is not in a metadata row");
  return row;
}

function rowLabels(): string[] {
  return [...document.querySelectorAll(".work-metadata-row .work-metadata-label")]
    .map((label) => label.textContent ?? "");
}

function work(voiceActors: string[]): CatalogWorkDetail {
  return {
    code: CODE,
    sourceCode: CODE,
    title: "モモの花",
    titleEnglish: "The Momo Flower",
    addedDate: "2026-12-01",
    releaseDate: "2026-11-30",
    updatedDate: "2026-11-30",
    ageRating: "all_ages",
    releaseType: "release",
    mainImageUrls: [],
    thumbnailUrls: [],
    circles: [{ name: "モモ工房", nameEnglish: "" }],
    categories: [{ code: "SOU", name: "ボイス・ASMR", nameEnglish: "Voice / ASMR" }],
    tags: [],
    synthetic: true,
    latestUpdate: null,
    sampleImageUrls: [],
    fileFormats: [{ code: "WAV", name: "WAV", nameEnglish: "WAV" }],
    supportedLanguages: [],
    miscellanies: [],
    voiceActors,
    roms: [],
    relatedWorks: [],
    rating: null,
    descriptions: { included: false, versions: [] },
  };
}
