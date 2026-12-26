import { ChevronDown, ChevronUp, FolderOpen } from "lucide-react";
import { useEffect, useRef } from "react";

import { formatByteSize } from "../../formatByteSize";
import { usePresentation } from "../../preferences/PresentationProvider";
import { ArchiveTranslationBadge } from "../translation/TranslatedWorks";
import { AddonInMark } from "./AddonParts";
import { LibraryArtwork } from "./LibraryArtwork";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryKindTag } from "./LibraryCoverFlags";
import type { ManageTab } from "./LibraryManageDrawer";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import { libraryContentKind, libraryDisplayCode } from "./libraryHome";
import { effectiveIdentity } from "./libraryPresentation";
import { useOwnWork } from "./ownWorkDetails";

const FIRST_ADDONS = 3;

/** How many of a game's add-ons stand in the list; a fourth takes the place of the button that would show it. */
export function shownAddons(open: boolean, count: number): number {
  return open || count <= FIRST_ADDONS + 1 ? count : FIRST_ADDONS;
}

interface AddonRowActions {
  onSelect: (installationId: string) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}

/** A game's add-ons under its row, on a line that comes down from it. */
export function LibraryAddonRows({
  game,
  addons,
  open,
  onOpen,
  selectedId,
  ...actions
}: AddonRowActions & {
  /** The game's title. */
  game: string;
  addons: Array<{ entry: LibraryCollectionEntry; title: string }>;
  open: boolean;
  onOpen: (open: boolean) => void;
  selectedId: string | null;
}) {
  const { locale, t } = usePresentation();
  const rows = useRef<HTMLUListElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const pressed = useRef(false);
  const shown = addons.slice(0, shownAddons(open, addons.length));

  // The button goes down with the rows it shows, and the focus may stand on a row it hides.
  useEffect(() => {
    if (!pressed.current) return;
    pressed.current = false;
    if (open) {
      rows.current?.querySelectorAll<HTMLElement>(".library-addon-title")[FIRST_ADDONS]?.focus({ preventScroll: true });
    } else {
      toggle.current?.focus({ preventScroll: true });
      toggle.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [open]);

  return (
    <ul className="library-addon-rows" ref={rows} aria-label={t("addon.ofGame", { title: game })}>
      {shown.map(({ entry, title }) => (
        <li key={entry.installation.id}>
          <LibraryAddonRow
            entry={entry}
            title={title}
            selected={selectedId === entry.installation.id}
            {...actions}
          />
        </li>
      ))}
      {addons.length > FIRST_ADDONS + 1 ? (
        <li>
          <button
            className="library-addon-more"
            type="button"
            ref={toggle}
            aria-expanded={open}
            onClick={() => {
              pressed.current = true;
              onOpen(!open);
            }}
          >
            {open ? <ChevronUp aria-hidden="true" /> : <ChevronDown aria-hidden="true" />}
            {open
              ? t("detail.showLess")
              : t("addon.installedMore", { count: (addons.length - shown.length).toLocaleString(locale) })}
          </button>
        </li>
      ) : null}
    </ul>
  );
}

function LibraryAddonRow({
  entry,
  title,
  selected,
  onSelect,
  onManage,
  onOpenWork,
  onBrowse,
}: AddonRowActions & {
  entry: LibraryCollectionEntry;
  title: string;
  selected: boolean;
}) {
  const { locale, t } = usePresentation();
  const own = useOwnWork();
  const { addonBase, installation, work } = entry;
  const { id } = installation;
  const code = libraryDisplayCode(installation, own.details(id));
  const kind = libraryContentKind(installation, entry.action);
  return (
    <article className="library-addon-row" data-library-kind={kind} data-selected={selected || undefined}>
      <span className="library-addon-cover">
        <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(id)} />
      </span>
      <div className="library-addon-copy">
        <button
          className="library-addon-title"
          type="button"
          title={title}
          aria-current={selected || undefined}
          onClick={() => onSelect(id)}
        >
          {title}
        </button>
        <span className="library-list-about">
          <LibraryKindTag kind={kind} addonType={addonBase?.relationType} className="library-list-kind" />
          <ArchiveTranslationBadge code={effectiveIdentity(installation)} className="library-flag is-translation" />
          {addonBase && entry.inGame ? (
            <AddonInMark relationType={addonBase.relationType} className="library-list-in" />
          ) : null}
          {code ? <code>{code}</code> : null}
          {typeof entry.sizeBytes === "number" ? <span>{formatByteSize(entry.sizeBytes, locale)}</span> : null}
          {entry.update ? <span className="library-collection-update">{t("update.mark")}</span> : null}
        </span>
      </div>
      <div className="library-list-actions">
        {onBrowse ? (
          <button
            className="library-addon-folder"
            type="button"
            aria-label={t("library.launchFor", { action: t("addon.openFolder"), title })}
            onClick={() => {
              onSelect(id);
              onBrowse(id);
            }}
          >
            <FolderOpen aria-hidden="true" />
            {t("addon.openFolder")}
          </button>
        ) : null}
        <LibraryWorkMenu
          className="library-list-menu"
          title={title}
          onOpenWork={work
            ? () => void onOpenWork(work.code)
            : own.openPage ? () => own.openPage!(id) : undefined}
          ownWork={!work}
          onManage={(tab) => void onManage(id, tab)}
          onBrowse={onBrowse ? () => onBrowse(id) : undefined}
        />
      </div>
    </article>
  );
}
