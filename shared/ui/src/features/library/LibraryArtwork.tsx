import { WorkCardImage } from "../catalog/WorkCardImage";
import type { CatalogWork } from "../catalog";
import { COVER_PATTERN_COLUMNS, COVER_PATTERN_ROWS, coverPattern, coverPatternPath } from "./coverPattern";
import type { LibraryContentKind } from "./libraryHome";

export function LibraryArtwork({
  kind,
  title,
  work,
  cover,
}: {
  kind: LibraryContentKind;
  title: string;
  work?: Pick<CatalogWork, "code" | "mainImageUrls" | "thumbnailUrls">;
  /** The cover the user chose for a work outside the catalog. */
  cover?: string | null;
}) {
  if (!work && cover) {
    return (
      <span className="library-artwork" data-library-kind={kind}>
        <WorkCardImage code={cover} title={title} mainImageUrls={[cover]} thumbnailUrls={[]} />
      </span>
    );
  }
  if (work) {
    return (
      <span className="library-artwork" data-library-kind={kind}>
        <WorkCardImage
          code={work.code}
          title={title}
          mainImageUrls={work.mainImageUrls}
          thumbnailUrls={work.thumbnailUrls}
        />
      </span>
    );
  }

  return (
    <span className="library-artwork library-artwork-fallback" data-library-kind={kind}>
      <svg
        viewBox={`0 0 ${COVER_PATTERN_COLUMNS} ${COVER_PATTERN_ROWS}`}
        preserveAspectRatio="xMidYMid slice"
        aria-hidden="true"
      >
        {coverPattern(title).map((cell) => (cell.strength > 0 ? (
          <path
            className={cell.tone === "a" ? "library-artwork-tone-a" : "library-artwork-tone-b"}
            d={coverPatternPath(cell)}
            opacity={cell.strength}
            key={`${cell.column}-${cell.row}`}
          />
        ) : null))}
      </svg>
    </span>
  );
}
