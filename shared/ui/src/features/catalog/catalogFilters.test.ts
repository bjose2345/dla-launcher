import { describe, expect, it } from "vitest";

import {
  catalogFacetCounts,
  catalogFacetState,
  catalogSiteAliases,
  cycleCatalogFacet,
  decodeCatalogFacetFilters,
  emptyCatalogFacetFilters,
  setCatalogFacetState,
} from "./catalogFilters";

describe("catalog facet filters", () => {
  it("cycles one value through include, exclude, and off", () => {
    const empty = emptyCatalogFacetFilters();
    const included = cycleCatalogFacet(empty, "genres", "睡眠");
    const excluded = cycleCatalogFacet(included, "genres", "睡眠");
    const cleared = cycleCatalogFacet(excluded, "genres", "睡眠");

    expect(catalogFacetState(included, "genres", "睡眠")).toBe("include");
    expect(catalogFacetState(excluded, "genres", "睡眠")).toBe("exclude");
    expect(catalogFacetState(cleared, "genres", "睡眠")).toBe("off");
  });

  it("keeps include and exclude mutually exclusive", () => {
    const included = setCatalogFacetState(emptyCatalogFacetFilters(), "ages", "r18", "include");
    const excluded = setCatalogFacetState(included, "ages", "r18", "exclude");

    expect(excluded.ages).toEqual({ include: [], exclude: ["r18"] });
    expect(catalogFacetCounts(excluded)).toEqual({ include: 0, exclude: 1 });
  });

  it("sanitizes persisted state without discarding valid groups", () => {
    const restored = decodeCatalogFacetFilters(JSON.stringify({
      ages: { include: [" R18 ", "r18", 7], exclude: ["r18", "r15"] },
      categories: { include: ["SOU"] },
      unknown: { include: ["ignored"] },
    }));

    expect(restored.ages).toEqual({ include: ["R18"], exclude: ["r15"] });
    expect(restored.categories.include).toEqual(["SOU"]);
    expect(restored.genres).toEqual({ include: [], exclude: [] });
  });

  it("selects several voice actors and restores filters stored before that group", () => {
    const one = setCatalogFacetState(emptyCatalogFacetFilters(), "voiceActors", "モモ", "include");
    const two = setCatalogFacetState(one, "voiceActors", "こやまはな", "include");

    expect(two.voiceActors).toEqual({ include: ["モモ", "こやまはな"], exclude: [] });
    expect(catalogFacetCounts(two)).toEqual({ include: 2, exclude: 0 });
    expect(decodeCatalogFacetFilters(JSON.stringify(two)).voiceActors.include).toEqual(["モモ", "こやまはな"]);
    expect(decodeCatalogFacetFilters(JSON.stringify({ circles: { include: ["架空工房A"] } })).voiceActors)
      .toEqual({ include: [], exclude: [] });
  });

  it("keeps included and excluded sites and restores filters stored before that group", () => {
    const either = setCatalogFacetState(
      setCatalogFacetState(emptyCatalogFacetFilters(), "sites", "AI", "include"),
      "sites",
      "AIx",
      "include",
    );
    const withoutHome = setCatalogFacetState(either, "sites", "Home", "exclude");

    expect(decodeCatalogFacetFilters(JSON.stringify(withoutHome)).sites)
      .toEqual({ include: ["AI", "AIx"], exclude: ["Home"] });
    expect(catalogFacetCounts(withoutHome)).toEqual({ include: 2, exclude: 1 });
    expect(decodeCatalogFacetFilters(JSON.stringify({ voiceActors: { include: ["モモ"] } })).sites)
      .toEqual({ include: [], exclude: [] });
  });

  it("keeps included and excluded DRM and restores filters stored before that group", () => {
    const either = setCatalogFacetState(
      setCatalogFacetState(emptyCatalogFacetFilters(), "drms", "PlayDRM", "include"),
      "drms",
      "Serial",
      "include",
    );
    const withoutViewer = setCatalogFacetState(either, "drms", "DLsiteViewer", "exclude");

    expect(decodeCatalogFacetFilters(JSON.stringify(withoutViewer)).drms)
      .toEqual({ include: ["PlayDRM", "Serial"], exclude: ["DLsiteViewer"] });
    expect(catalogFacetCounts(withoutViewer)).toEqual({ include: 2, exclude: 1 });
    expect(decodeCatalogFacetFilters(JSON.stringify({ sites: { include: ["AIx"] } })).drms)
      .toEqual({ include: [], exclude: [] });
  });

  it("finds AIx by the website's other names as they are typed from the start", () => {
    expect(catalogSiteAliases("AIx")).toEqual(["ai x", "ai adult"]);
    expect(catalogSiteAliases("AI")).toEqual([]);
    expect(catalogSiteAliases("Maniax")).toEqual([]);
  });

  it("falls back to empty filters for invalid storage", () => {
    expect(decodeCatalogFacetFilters("not json")).toEqual(emptyCatalogFacetFilters());
  });
});
