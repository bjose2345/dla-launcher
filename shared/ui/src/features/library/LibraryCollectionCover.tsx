import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { LibraryArtwork } from "./LibraryArtwork";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryCoverFlags } from "./LibraryCoverFlags";
import { libraryContentKind, libraryDisplayTitle, resumePercent } from "./libraryHome";
import { effectiveIdentity } from "./libraryPresentation";
import { NowPlayingBars } from "./NowPlayingBars";
import { useOwnWork } from "./ownWorkDetails";
import { launchActivityIsActive, type InstallationHealthState } from "./types";

/** A work's cover in the grid, which brings it to the featured card. */
export function LibraryCollectionCover({
  entry,
  selected,
  onSelect,
  stacked,
}: {
  entry: LibraryCollectionEntry;
  selected: boolean;
  onSelect: (installationId: string) => void;
  /** Its place in a stack: 0 in front. */
  stacked?: { depth: number; leaving: boolean; onLeft: () => void };
}) {
  const { locale, t } = usePresentation();
  const own = useOwnWork();
  const { action, installation, work } = entry;
  const title = libraryDisplayTitle(installation, work, locale !== "ja-JP");
  const kind = libraryContentKind(installation, action);
  const progress = resumePercent(entry.resume);
  const behind = stacked !== undefined && stacked.depth > 0;
  return (
    <button
      className={stacked?.leaving ? "library-collection-cover is-leaving" : "library-collection-cover"}
      type="button"
      data-depth={stacked?.depth}
      inert={behind}
      aria-current={(selected && !behind) || undefined}
      onClick={() => onSelect(installation.id)}
      onAnimationEnd={(event) => {
        if (event.target === event.currentTarget) stacked?.onLeft();
      }}
    >
      <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
      <span className="library-collection-shade" aria-hidden="true" />
      <LibraryCoverFlags
        kind={kind}
        code={effectiveIdentity(installation)}
        addonType={entry.addonBase?.relationType}
        inGame={entry.inGame}
      />
      <CollectionStateChip entry={entry} stacked={stacked !== undefined} />
      <NowPlayingBars installationId={installation.id} alwaysVisible={kind === "audio"} />
      {progress !== null ? (
        <span className="library-collection-progress" aria-label={t("library.shelf.progress", { percent: progress })}>
          <i style={{ width: `${progress}%` }} />
        </span>
      ) : null}
    </button>
  );
}

function CollectionStateChip({ entry, stacked }: { entry: LibraryCollectionEntry; stacked: boolean }) {
  const { t } = usePresentation();
  const state = collectionState(entry);
  // An add-on is never opened itself, so in its game's stack it would stay new for good.
  if (!state || (stacked && entry.addonBase && state === "new")) return null;
  return (
    <span className={`library-collection-state library-collection-state-${state}`}>
      {state === "running" ? <i className="library-collection-state-dot" aria-hidden="true" /> : null}
      {t(stateLabels[state])}
    </span>
  );
}

type CollectionState =
  | "running"
  | "review"
  | "new"
  | Exclude<InstallationHealthState, "unknown" | "healthy" | "needs_review">;

const stateLabels: Record<CollectionState, MessageKey> = {
  running: "library.launchStatus.running",
  review: "library.status.needsReview",
  new: "library.state.new",
  missing_files: "library.maintenance.state.missing_files",
  modified_files: "library.maintenance.state.modified_files",
  moved: "library.maintenance.state.moved",
  inaccessible: "library.maintenance.state.inaccessible",
  repairable: "library.maintenance.state.repairable",
};

export function collectionState(entry: LibraryCollectionEntry): CollectionState | null {
  if (entry.latestLaunch && launchActivityIsActive(entry.latestLaunch.status)) return "running";
  if (entry.health && !["unknown", "healthy", "needs_review"].includes(entry.health.state)) {
    return entry.health.state as CollectionState;
  }
  if (entry.installation.status === "needs_review") return "review";
  if (!entry.resume && !entry.latestLaunch) return "new";
  return null;
}
