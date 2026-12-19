import { useQuery } from "@tanstack/react-query";
import { useCallback } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { emptyCatalogFacetFilters } from "./catalogFilters";
import { catalogKeys } from "./catalogQueryKeys";
import { catalogRequest, defaultCatalogFilters } from "./query";
import {
  catalogFacetGroups,
  type CatalogFacet,
  type CatalogFacetCatalog,
  type CatalogFacetGroup,
  type CatalogGateway,
} from "./types";
import { ageRatingLabel } from "./workDetail";

/** A chosen filter value's name, or undefined while the catalog's names load. */
export type CatalogFacetName = (group: CatalogFacetGroup, key: string) => string | undefined;

type FacetIndex = Record<CatalogFacetGroup, ReadonlyMap<string, CatalogFacet>>;

interface IndexedFacets {
  lists: CatalogFacetCatalog;
  index: FacetIndex;
}

export interface CatalogFacetLists {
  /** Every value of each group with its works in the whole catalog; undefined until read. */
  facets: CatalogFacetCatalog | undefined;
  facetName: CatalogFacetName;
}

/**
 * The one source of the filter lists and of the names chosen values show
 * with, on every screen. The lists hold every value with its works in the
 * whole catalog, whatever is chosen (ADR 0104), so a catalog generation
 * reads them once. `wanted` says when a screen may need them.
 */
export function useCatalogFacets(
  gateway: Pick<CatalogGateway, "browse" | "facets">,
  wanted: boolean,
): CatalogFacetLists {
  const { locale, t } = usePresentation();
  const read = useQuery({
    queryKey: catalogKeys.facets,
    queryFn: () => readCatalogFacets(gateway),
    select: indexFacets,
    enabled: wanted,
  });
  const known = read.data?.index;
  const loading = read.isLoading;
  const facetName = useCallback<CatalogFacetName>((group, key) => {
    if (group === "ages") return catalogAgeName(key, t);
    const facet = known?.[group].get(key);
    if (facet) return catalogFacetLabel(group, facet, locale, t);
    if (group === "drms") return catalogDrmName(key, t);
    return loading ? undefined : key;
  }, [known, loading, locale, t]);
  return { facets: read.data?.lists, facetName };
}

/** A facet's name in the player's language. Age ratings and DRM are named by the launcher. */
export function catalogFacetLabel(
  group: CatalogFacetGroup,
  facet: CatalogFacet,
  locale: string,
  t: (key: MessageKey) => string,
): string {
  if (group === "ages") return catalogAgeName(facet.key, t);
  if (group === "drms") return catalogDrmName(facet.key, t);
  return locale === "ja-JP"
    ? facet.label || facet.labelEnglish || facet.key
    : facet.labelEnglish || facet.label || facet.key;
}

function catalogAgeName(key: string, t: (key: MessageKey) => string): string {
  return ageRatingLabel(key, { allAges: t("facet.allAges"), notCataloged: t("detail.notCataloged") });
}

const drmNames: Readonly<Record<string, MessageKey>> = {
  buddy: "drm.buddy",
  playdrm: "drm.playDrm",
  softdenchi: "drm.softDenchi",
  serial: "drm.serial",
  dlsiteviewer: "drm.dlsiteViewer",
};

/** The package names DRM by label; a label the launcher does not know shows as given. */
function catalogDrmName(key: string, t: (key: MessageKey) => string): string {
  const name = drmNames[key.toLowerCase()];
  return name ? t(name) : key;
}

// A browse with no month and no filter carries the same whole-catalog lists,
// for a gateway without its own read.
async function readCatalogFacets(gateway: Pick<CatalogGateway, "browse" | "facets">): Promise<CatalogFacetCatalog> {
  if (gateway.facets) return gateway.facets();
  const none = emptyCatalogFacetFilters();
  return (await gateway.browse(catalogRequest(defaultCatalogFilters, 0, "added", none, "", "", 1))).facets;
}

// An older catalog service may leave a group out; the screens read every group.
function indexFacets(read: Partial<CatalogFacetCatalog>): IndexedFacets {
  const lists = {} as CatalogFacetCatalog;
  const index = {} as Record<CatalogFacetGroup, Map<string, CatalogFacet>>;
  for (const group of catalogFacetGroups) {
    lists[group] = read[group] ?? [];
    index[group] = new Map(lists[group].map((facet) => [facet.key, facet]));
  }
  return { lists, index };
}
