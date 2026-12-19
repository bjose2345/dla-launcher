import type { CatalogFacetFilters, CatalogWork } from "../catalog/types";

export type SearchIndexState = "missing" | "building" | "ready" | "stale" | "failed";
export type SearchQueryKind = "text" | "archive_hash";
export type SearchSuggestionKind = "voice_actor" | "site" | "tag" | "circle";
export type SearchSort = "relevance" | "release_desc" | "release_asc" | "title_asc" | "title_desc" | "favorites";
export type SearchDrm = "any" | "drm_free" | "has_drm";
export type SearchRebuildStage =
  | "queued"
  | "indexing"
  | "committing"
  | "cleaning"
  | "completed"
  | "cancelled"
  | "failed";

export interface SearchIndexStatus {
  state: SearchIndexState;
  schemaVersion: number;
  catalogSnapshotId: string;
  indexedDocuments: number;
  generation: string;
  indexPath: string;
  detail: string;
  /** Optional package fields the indexed catalog carried. */
  catalogFields: SearchCatalogFields;
}

export interface SearchCatalogFields {
  favorites: boolean;
  drm: boolean;
}

export interface SearchRebuildProgress {
  operationId: string;
  stage: SearchRebuildStage;
  indexedDocuments: number;
  totalDocuments: number;
  detail: string;
}

export interface SearchCacheCleanupReport {
  removedIncompleteGenerations: number;
  removedCompleteGenerations: number;
  reclaimedBytes: number;
  retainedCompleteGenerations: number;
}

export interface SearchRequest {
  /** Empty when the filters alone choose the works. */
  text: string;
  facets: CatalogFacetFilters;
  sort?: SearchSort;
  drm?: SearchDrm;
  limit: number;
  offset: number;
}

export interface SearchResultItem {
  work: CatalogWork;
  score: number;
}

export interface SearchResponse {
  items: SearchResultItem[];
  total: number;
  limit: number;
  offset: number;
  queryKind: SearchQueryKind;
}

export interface SearchSuggestion {
  kind: SearchSuggestionKind;
  key: string;
  label: string;
  labelEnglish: string;
  count: number;
}

export interface SearchGateway {
  status(): Promise<SearchIndexStatus>;
  rebuild(): Promise<SearchRebuildProgress>;
  cancelRebuild(operationId: string): Promise<boolean>;
  readRebuildProgress(): Promise<SearchRebuildProgress | null>;
  cleanupCache(): Promise<SearchCacheCleanupReport>;
  subscribeRebuildProgress(
    listener: (progress: SearchRebuildProgress) => void,
  ): Promise<() => void>;
  search(request: SearchRequest): Promise<SearchResponse>;
  suggestions(text: string, limit: number): Promise<SearchSuggestion[]>;
}

