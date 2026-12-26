import { AlertTriangle, CheckCircle2, CircleDashed, Download, LoaderCircle, Undo2 } from "lucide-react";
import { useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { useModalDialog } from "../../app/useModalDialog";
import type { MessageKey } from "../../i18n/catalogs";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { localizedName } from "../catalog/localizedNames";
import type { AddonGame, AddonGameNote } from "./addonGame";
import { AddonBaseLine, AddonFileCount, AddonPlaceNotice, filled } from "./AddonParts";
import { MiddleCutName } from "./MiddleCutName";
import type { AddonGameView, AddonWork, GameAddon, InstalledAddon, NamedWork } from "./types";

export function namedWorkTitle(work: NamedWork, preferEnglish: boolean): string {
  return localizedName(work.title || work.code, work.titleEnglish, preferEnglish);
}

/** A button's words around the base's title, which gives way in the middle. */
export function BaseButtonLabel({ messageKey, base }: { messageKey: MessageKey; base: string }) {
  const { t } = usePresentation();
  return <span>{filled(t(messageKey), { base: <MiddleCutName name={base} /> })}</span>;
}

/** The add-on card's main button: puts it in, or says that a job on it runs. */
export function AddonGameButton({
  view,
  working,
  base,
  onInstall,
  onRemove,
}: {
  view: AddonGameView;
  working: AddonGame["working"];
  base: string;
  onInstall: () => void;
  /** Finishes one that was cut short. */
  onRemove: () => void;
}) {
  const { t } = usePresentation();
  return (
    <button
      className="library-feature-primary addon-game-button"
      type="button"
      disabled={working !== null}
      onClick={view.state === "unfinished" ? onRemove : onInstall}
    >
      {working ? (
        <>
          <LoaderCircle className="app-spin" aria-hidden="true" />
          <BaseButtonLabel
            messageKey={working.action === "install" ? "addon.game.installing" : "addon.game.removing"}
            base={base}
          />
        </>
      ) : view.state === "unfinished" ? (
        <><Undo2 aria-hidden="true" />{t("addon.game.remove")}</>
      ) : (
        <><Download aria-hidden="true" />{t("addon.game.install")}</>
      )}
    </button>
  );
}

/**
 * Where the add-on stands with its base; null for one the player copies
 * without a known place, and for one in the game, which the check under the
 * card's title says.
 */
export function AddonGameLine({
  view,
  base,
  onOpenBase,
}: {
  view: AddonGameView;
  base: AddonWork;
  onOpenBase: (code: string) => void;
}) {
  const { t } = usePresentation();
  switch (view.state) {
    case "ready":
      return (
        <AddonBaseLine message={t("addon.game.ready")} base={base} onOpenBase={onOpenBase}>
          <AddonFileCount adds={view.adds} replaces={view.replaces} />
        </AddonBaseLine>
      );
    case "in_game":
      return view.older
        ? <AddonBaseLine message={t("addon.game.inOlder")} base={base} onOpenBase={onOpenBase} />
        : null;
    case "already_in":
      return <AddonBaseLine done message={t("addon.place.alreadyIn")} base={base} onOpenBase={onOpenBase} />;
    case "unfinished":
      return <AddonBaseLine message={t("addon.game.unfinished")} base={base} onOpenBase={onOpenBase} />;
    case "by_hand":
      return view.place?.state === "placed"
        ? <AddonPlaceNotice place={view.place} base={base} onOpenBase={onOpenBase} />
        : null;
  }
}

function Notice({ icon, title, lines = [], action }: {
  icon: ReactNode;
  title?: string;
  lines?: string[];
  action?: { label: string; run: () => void };
}) {
  return (
    <div className="game-update-notice" role="status">
      {icon}
      <div>
        {title ? <strong>{title}</strong> : null}
        {lines.map((line) => <p key={line}>{line}</p>)}
      </div>
      {action ? <button className="app-button" type="button" onClick={action.run}>{action.label}</button> : null}
    </div>
  );
}

/** How the last job on an add-on ended, in the look of the card's other notices. */
function EndNotice({ notes, base }: { notes: AddonGameNote[]; base: string }) {
  const { locale, t } = usePresentation();
  if (!notes.length) return null;
  const done = notes.every((note) => note.done);
  return (
    <Notice
      icon={done ? <CheckCircle2 data-done="" aria-hidden="true" /> : <AlertTriangle aria-hidden="true" />}
      lines={notes.map((note) => t(note.messageKey, {
        base,
        other: note.other ? namedWorkTitle(note.other, locale !== "ja-JP") : "",
      }))}
    />
  );
}

/**
 * What a card says about jobs on add-ons: how the last one ended, and on the
 * game's own card also the one under way, one that was cut short, those that
 * went back by themselves, and one row for each add-on that the version of now
 * does not have yet, with a button where the launcher can put it in.
 */
export function AddonGameNotices({
  game,
  base,
  installed,
  onInstall,
  onRemove,
}: {
  game: AddonGame;
  base: string;
  /** The game's add-ons in the Library, to name one that is only going in. */
  installed: InstalledAddon[];
  onInstall: (addonInstallationId: string) => void;
  onRemove: (addon: GameAddon) => void;
}) {
  const { locale, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  const { gameAddons, working, notes, view } = game;
  const under = view === null && working
    ? gameAddons.find((addon) => addon.addonInstallationId === working.addonInstallationId)?.work
      ?? installed.find((addon) => addon.installationId === working.addonInstallationId)
    : undefined;
  const rows = working
    ? []
    : gameAddons.filter((addon) => addon.state !== "in_game");
  const back = working ? [] : gameAddons.filter((addon) => addon.back && addon.state === "in_game");
  if (!under && !rows.length && !notes.length && !back.length) return null;
  return (
    <div className="game-update addon-game-notes">
      {under ? (
        <Notice
          icon={<LoaderCircle className="app-spin" aria-hidden="true" />}
          title={t(working!.action === "install" ? "addon.game.installingAddon" : "addon.game.removingAddon", {
            addon: namedWorkTitle(under, preferEnglish),
          })}
        />
      ) : null}
      <EndNotice notes={notes} base={base} />
      {back.length ? (
        <Notice
          icon={<CheckCircle2 data-done="" aria-hidden="true" />}
          lines={[pluralText(t, locale, back.length, "addon.game.back", "addon.game.backMany", {
            addon: namedWorkTitle(back[0]!.work, preferEnglish),
            base,
          })]}
        />
      ) : null}
      {rows.map((addon) => {
        const title = namedWorkTitle(addon.work, preferEnglish);
        return addon.state === "unfinished" ? (
          <Notice
            key={addon.operationId}
            icon={<AlertTriangle aria-hidden="true" />}
            title={t("addon.game.unfinishedAddon", { addon: title })}
            action={{ label: t("addon.game.remove"), run: () => onRemove(addon) }}
          />
        ) : (
          <Notice
            key={addon.operationId}
            icon={<CircleDashed aria-hidden="true" />}
            title={t("addon.game.notInVersion", { addon: title })}
            action={addon.ready && addon.addonInstallationId
              ? { label: t("addon.game.install"), run: () => onInstall(addon.addonInstallationId!) }
              : undefined}
          />
        );
      })}
    </div>
  );
}

/** Asks before an add-on of a possibly other version goes in, or before one is taken out. Cancel has the focus. */
export function AddonGameQuestion({
  kind,
  base,
  onConfirm,
  onCancel,
}: {
  kind: "anyway" | "remove";
  base: string;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = usePresentation();
  const dialogRef = useRef<HTMLElement>(null);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const textId = useId();
  useModalDialog({ dialog: dialogRef, onClose: onCancel, initialFocus: () => cancelButton.current });
  const removing = kind === "remove";

  return createPortal(
    <div className="delivery-dialog-backdrop">
      <section
        ref={dialogRef}
        className="delivery-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={textId}
        tabIndex={-1}
      >
        <div className="delivery-dialog-body">
          <h2 id={titleId}>{t(removing ? "addon.game.removeQuestion.title" : "addon.game.anyway.title")}</h2>
          <p className="delivery-dialog-lead" id={textId}>
            {t(removing ? "addon.game.removeQuestion.text" : "addon.game.anyway.text", { base })}
          </p>
          <div className="delivery-dialog-actions">
            <button ref={cancelButton} className="app-button is-quiet" type="button" onClick={onCancel}>
              {t("common.cancel")}
            </button>
            <button className={`app-button ${removing ? "is-danger" : "is-primary"}`} type="button" onClick={onConfirm}>
              {t(removing ? "addon.game.removeQuestion.confirm" : "addon.game.anyway.confirm")}
            </button>
          </div>
        </div>
      </section>
    </div>,
    document.body,
  );
}
