import { FolderOpen, List, SquareStack } from "lucide-react";
import { useEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";

import { AnchoredPopover } from "../../app/AnchoredPopover";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { AddonInMark, AddonThumb } from "./AddonParts";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryCollectionCover } from "./LibraryCollectionCover";
import { LibraryKindTag } from "./LibraryCoverFlags";
import { libraryContentKind, libraryDisplayTitle } from "./libraryHome";

/** Two cards show behind the front one, and the one after them waits to come into sight. */
const DEPTHS = 3;

/** A game and its add-ons as a stack of covers in one card's place (ADR 0125). */
export function LibraryCardStack({
  game,
  addons,
  frontId,
  selectedId,
  lastInRow,
  onTurn,
  onSelect,
  onBrowse,
}: {
  game: LibraryCollectionEntry;
  addons: LibraryCollectionEntry[];
  frontId: string;
  selectedId: string | null;
  /** The front card leaves to the inner side, where the page does not cut it off. */
  lastInRow: boolean;
  onTurn: (installationId: string) => void;
  onSelect: (installationId: string) => void;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  const titleOf = (entry: LibraryCollectionEntry) => (
    libraryDisplayTitle(entry.installation, entry.work, locale !== "ja-JP")
  );
  const [open, setOpen] = useState(false);
  const [turned, setTurned] = useState(false);
  const tools = useRef<HTMLDivElement>(null);
  const listButton = useRef<HTMLButtonElement>(null);
  const [shown, setShown] = useState<{ frontId: string; leavingId: string | null }>({ frontId, leavingId: null });
  if (shown.frontId !== frontId) setShown({ frontId, leavingId: shown.frontId });

  const cards = [game, ...addons];
  const front = Math.max(0, cards.findIndex((card) => card.installation.id === frontId));
  const next = cards[(front + 1) % cards.length]!;
  const nextLabel = t("addon.nextCard", { title: titleOf(next) });
  const close = () => {
    setOpen(false);
    listButton.current?.focus({ preventScroll: true });
  };
  const pick = (installationId: string) => {
    close();
    onTurn(installationId);
    onSelect(installationId);
  };

  return (
    <>
      <div className="library-card-deck" data-inward={lastInRow || undefined}>
        {cards.map((card, index) => {
          const { id } = card.installation;
          const depth = (index - front + cards.length) % cards.length;
          const leaving = depth > 0 && shown.leavingId === id;
          if (depth > DEPTHS && !leaving) return null;
          return (
            <LibraryCollectionCover
              entry={card}
              selected={selectedId === id}
              onSelect={onSelect}
              stacked={{
                depth: Math.min(depth, DEPTHS),
                leaving,
                onLeft: () => setShown((held) => (held.leavingId === id ? { ...held, leavingId: null } : held)),
              }}
              key={id}
            />
          );
        })}
      </div>
      <div className="library-stack-tools" ref={tools}>
        <button
          className="library-stack-next"
          type="button"
          title={nextLabel}
          onClick={() => {
            setTurned(true);
            onTurn(next.installation.id);
          }}
        >
          <SquareStack aria-hidden="true" />
          <span>
            {front
              ? `${front.toLocaleString(locale)} / ${addons.length.toLocaleString(locale)}`
              : pluralText(t, locale, addons.length, "addon.installedCountOne", "addon.installedCount")}
          </span>
          <span className="library-unseen">{`, ${nextLabel}`}</span>
        </button>
        <button
          className="library-stack-all"
          type="button"
          ref={listButton}
          title={t("addon.showAll")}
          aria-label={t("addon.showAll")}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          <List aria-hidden="true" />
        </button>
      </div>
      <span className="library-unseen" role="status">{turned ? titleOf(cards[front]!) : ""}</span>
      {open ? (
        <StackList
          anchorRef={tools}
          label={t("addon.ofGame", { title: titleOf(game) })}
          addons={addons}
          titleOf={titleOf}
          frontId={frontId}
          onClose={() => setOpen(false)}
          onLeave={close}
          onPick={pick}
          onBrowse={onBrowse ? (installationId) => {
            pick(installationId);
            onBrowse(installationId);
          } : undefined}
        />
      ) : null}
    </>
  );
}

function StackList({
  anchorRef,
  label,
  addons,
  titleOf,
  frontId,
  onClose,
  onLeave,
  onPick,
  onBrowse,
}: {
  anchorRef: RefObject<HTMLElement | null>;
  label: string;
  addons: LibraryCollectionEntry[];
  titleOf: (entry: LibraryCollectionEntry) => string;
  frontId: string;
  /** Closed by a press elsewhere, which takes the focus along. */
  onClose: () => void;
  /** Closed by the keyboard: the focus goes back to the button. */
  onLeave: () => void;
  onPick: (installationId: string) => void;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  const list = useRef<HTMLUListElement>(null);
  const picks = () => [...list.current?.querySelectorAll<HTMLElement>(".library-stack-pick") ?? []];

  useEffect(() => {
    const entries = picks();
    (entries.find((entry) => entry.hasAttribute("aria-current")) ?? entries[0])?.focus();
  }, []);

  const move = (event: KeyboardEvent) => {
    if (event.key === "Tab") {
      const buttons = [...list.current?.querySelectorAll("button") ?? []];
      if (document.activeElement !== (event.shiftKey ? buttons[0] : buttons.at(-1))) return;
      event.preventDefault();
      onLeave();
      return;
    }
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const entries = picks();
    const at = entries.findIndex((entry) => entry.closest("li")!.contains(document.activeElement));
    entries[(at + step + entries.length) % entries.length]?.focus();
  };

  return (
    <AnchoredPopover
      anchorRef={anchorRef}
      className="library-stack-list"
      role="dialog"
      ariaLabel={label}
      align="end"
      gap={6}
      minimumWidth={280}
      maximumWidth={340}
      onClose={() => (list.current?.contains(document.activeElement) ? onLeave() : onClose())}
    >
      <strong>{pluralText(t, locale, addons.length, "addon.installedCountOne", "addon.installedCount")}</strong>
      <ul ref={list} onKeyDown={move}>
        {addons.map((addon) => {
          const { id } = addon.installation;
          const title = titleOf(addon);
          return (
            <li key={id}>
              <button
                className="library-stack-pick"
                type="button"
                title={title}
                aria-current={frontId === id || undefined}
                onClick={() => onPick(id)}
              >
                <span className="library-stack-thumb">
                  <AddonThumb urls={addon.work?.thumbnailUrls ?? []} />
                </span>
                <b>{title}</b>
                <span className="library-stack-about">
                  <LibraryKindTag
                    kind={libraryContentKind(addon.installation, addon.action)}
                    addonType={addon.addonBase?.relationType}
                    className="library-list-kind"
                  />
                  {addon.addonBase && addon.inGame ? (
                    <AddonInMark relationType={addon.addonBase.relationType} className="library-list-in" />
                  ) : null}
                </span>
              </button>
              {onBrowse ? (
                <button
                  className="library-stack-folder"
                  type="button"
                  title={t("addon.openFolder")}
                  aria-label={t("library.launchFor", { action: t("addon.openFolder"), title })}
                  onClick={() => onBrowse(id)}
                >
                  <FolderOpen aria-hidden="true" />
                </button>
              ) : null}
            </li>
          );
        })}
      </ul>
    </AnchoredPopover>
  );
}
