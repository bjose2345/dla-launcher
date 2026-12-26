import type { CatalogWork } from "./types";

export function visualImageUrls(
  work: Pick<CatalogWork, "mainImageUrls" | "thumbnailUrls">,
): string[] {
  return [...new Set([...work.mainImageUrls, ...[...work.thumbnailUrls].reverse()])];
}

/**
 * A work's small pictures for a place of about 60 px: the store's own
 * thumbnail before the reduced covers, which stay behind it for when it is
 * gone. Its `@2x` is 200 px and the plain one 100 px; a larger one is only
 * another chance.
 */
export function storeThumbnailsFirst(urls: readonly string[]): string[] {
  return [...urls].sort((a, b) => storeThumbnailRank(a) - storeThumbnailRank(b));
}

function storeThumbnailRank(url: string): number {
  // The launcher's cover address holds the store's one with its `@` and `/` encoded.
  const [, size] = /(?<!(?:\/|%2F)no)_img_sam([^/]*)\.\w+$/i.exec(url) ?? [];
  if (size === undefined) return 3;
  return /^(?:@|%40)2x$/i.test(size) ? 0 : size === "" ? 1 : 2;
}
