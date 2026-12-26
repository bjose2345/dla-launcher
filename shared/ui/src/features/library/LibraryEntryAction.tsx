import { FolderOpen, ListChecks, Play } from "lucide-react";

import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { mediaActionMessageKey } from "./mediaSession";
import { launchActivityIsActive, type LaunchActionKind } from "./types";

/** The word for what a work's main button does. */
export function launchLabelKey(action: LaunchActionKind | null, opensFolder = false): MessageKey {
  if (action === "launch_executable") return "detail.play";
  if (action) return mediaActionMessageKey(action);
  return opensFolder ? "addon.openFolder" : "library.setUp";
}

export function LaunchIcon({ action, opensFolder = false }: { action: LaunchActionKind | null; opensFolder?: boolean }) {
  if (action) return <Play fill="currentColor" aria-hidden="true" />;
  return opensFolder ? <FolderOpen aria-hidden="true" /> : <ListChecks aria-hidden="true" />;
}

/** The main button of a work in the grid and the list. */
export function LibraryEntryAction({
  entry,
  busy,
  title,
  className,
  onActivate,
}: {
  entry: LibraryCollectionEntry;
  busy: boolean;
  /** Named after the button's word for a screen reader. */
  title?: string;
  className: string;
  onActivate: () => void;
}) {
  const { t } = usePresentation();
  const { action, latestLaunch, opensFolder } = entry;
  const running = latestLaunch !== null && launchActivityIsActive(latestLaunch.status);
  const label = busy
    ? t("detail.launching")
    : running
      ? t("library.launchStatus.running")
      : t(entry.resume ? "library.home.resume" : launchLabelKey(action, opensFolder));
  return (
    <button
      className={className}
      type="button"
      aria-label={title ? t("library.launchFor", { action: label, title }) : undefined}
      disabled={busy || running}
      onClick={onActivate}
    >
      <LaunchIcon action={action} opensFolder={opensFolder} />
      {label}
    </button>
  );
}
