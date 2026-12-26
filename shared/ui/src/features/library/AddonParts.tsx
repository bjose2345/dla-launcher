import { CheckCircle2, ChevronRight, FileText, FolderOpen, Info } from "lucide-react";
import { Fragment, type ReactNode, useMemo, useState } from "react";

import { useImageSourceChain } from "../../app/useImageSourceChain";
import type { MessageKey } from "../../i18n/catalogs";
import { listFormatter } from "../../i18n/formatters";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { ArchiveImagePlaceholder } from "../catalog/ArchiveImagePlaceholder";
import { localizedName } from "../catalog/localizedNames";
import { relationFamily } from "../catalog/RelatedWorks";
import { storeThumbnailsFirst } from "../catalog/workImages";
import { addonForKey, addonTypeKey, type AddonBaseShown } from "./addons";
import { MiddleCutName } from "./MiddleCutName";
import type { AddonFolder, AddonNeed, AddonRelationType, AddonWork, InstalledAddon, PlacedAddon } from "./types";

/** The base's title as the interface language shows it, or its code when the catalog has none. */
export function addonBaseTitle(base: AddonWork, preferEnglish: boolean): string {
  return localizedName(base.title || base.code, base.titleEnglish, preferEnglish);
}

/**
 * The base's title in a line of text, opening the base's page. One longer
 * than the line keeps to it, with the mark that follows.
 */
function BaseName({
  base,
  mark = "",
  onOpenBase,
}: {
  base: AddonWork;
  mark?: string;
  onOpenBase?: (code: string) => void;
}) {
  const { locale } = usePresentation();
  const title = addonBaseTitle(base, locale !== "ja-JP");
  if (!onOpenBase) return <><strong>{title}</strong>{mark}</>;
  return (
    <span className="addon-place-base">
      <button className="addon-base-link" type="button" onClick={() => onOpenBase(base.code)}>
        <MiddleCutName name={title} />
      </button>
      {mark}
    </span>
  );
}

/**
 * The "Requires" row of an add-on's Work data: the base's title and an
 * arrow, a link to the base's page made like the box's "In Library" link.
 */
export function AddonRequiresRow({ base, onOpenBase }: { base: AddonWork; onOpenBase: (code: string) => void }) {
  const { locale, t } = usePresentation();
  const title = addonBaseTitle(base, locale !== "ja-JP");
  return (
    <div className="work-data-wide addon-requires-row">
      <dt>{t("addon.requires")}</dt>
      <dd>
        <button
          className="addon-requires-link"
          type="button"
          title={title}
          onClick={() => onOpenBase(base.code)}
        >
          <span>{title}</span>
          <span aria-hidden="true">→</span>
        </button>
      </dd>
    </div>
  );
}

/** The check of an add-on that is in its game, for a card or a row in a list. */
export function AddonInMark({ relationType, className }: { relationType: AddonRelationType; className?: string }) {
  const { t } = usePresentation();
  const label = t("addon.installedInGame", { title: t(addonTypeKey(relationType)) });
  return (
    <span className={className} role="img" aria-label={label} title={label}>
      <CheckCircle2 aria-hidden="true" />
    </span>
  );
}

/** What an add-on is and to which game, under its title: a link to the game, with a check once the add-on is in it. */
export function AddonForLine({ base, inGame, onOpen }: {
  base: AddonWork;
  inGame: boolean;
  onOpen: (code: string) => void;
}) {
  const { locale, t } = usePresentation();
  const title = addonBaseTitle(base, locale !== "ja-JP");
  const line = t(addonForKey(base.relationType), { base: title });
  return (
    <button
      className="addon-for relation-tinted"
      data-family={relationFamily(base.relationType)}
      type="button"
      aria-label={inGame ? t("addon.installedInGame", { title: line }) : line}
      onClick={() => onOpen(base.code)}
    >
      {inGame ? <CheckCircle2 className="addon-for-mark" aria-hidden="true" /> : null}
      <span className="addon-for-words">
        {filled(t(addonForKey(base.relationType)), { base: <MiddleCutName name={title} /> })}
      </span>
      <ChevronRight aria-hidden="true" />
    </button>
  );
}

/**
 * "Requires <base>" on a Scanner or "+ Add" row, then where the base stands:
 * "In your Library" with a check once it is installed, the install queue's
 * own words while it waits or installs, "Not installed yet" or "Not in your
 * Library".
 */
export function AddonBaseStatus({
  need,
  state = need.baseState,
  id,
  onOpenBase,
}: {
  need: AddonNeed;
  state?: AddonBaseShown;
  id?: string;
  onOpenBase?: (code: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <p className="addon-base-status" id={id}>
      <span>
        {filled(t("scanner.addon.requires"), { base: <BaseName base={need.base} onOpenBase={onOpenBase} /> })}
      </span>
      {" · "}
      {state === "installed" ? (
        <span className="addon-base-held">
          <CheckCircle2 aria-hidden="true" />
          {t("scanner.addon.baseHeld")}
        </span>
      ) : state === "queued" || state === "installing" ? (
        <span className="addon-base-installing">
          {t(state === "queued" ? "scanner.status.queued" : "scanner.status.installing")}
        </span>
      ) : (
        <span className="addon-base-missing">
          {t(state === "not_installed" ? "scanner.addon.baseNotInstalled" : "scanner.addon.baseMissing")}
        </span>
      )}
    </p>
  );
}

/** Why an add-on cannot be added yet, or null once its base is installed. */
export function addonWaitReason(
  t: ReturnType<typeof usePresentation>["t"],
  need: AddonNeed,
  state: AddonBaseShown,
  preferEnglish: boolean,
): string | null {
  if (state === "installed") return null;
  const base = addonBaseTitle(need.base, preferEnglish);
  return state === "queued" || state === "installing"
    ? t("scanner.addon.baseInstalling", { base })
    : t("scanner.addon.addBaseFirst", { base });
}

/** What to do with an installed add-on: its files go into the base, as its readme says. */
export function AddonNotice({
  base,
  hasReadme,
  onOpenBase,
}: {
  base: AddonWork;
  hasReadme: boolean;
  onOpenBase?: (code: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <AddonBaseLine message={t(hasReadme ? "addon.copyWithReadme" : "addon.copy")} base={base} onOpenBase={onOpenBase} />
  );
}

/** A message with parts of the screen in place of its `{names}`. */
export function filled(message: string, parts: Record<string, ReactNode>): ReactNode {
  return message.split(/\{(\w+)\}/).map((part, index) => (
    <Fragment key={index}>{index % 2 ? parts[part] : part}</Fragment>
  ));
}

const NAMED_ITEMS = 3;

/** The names of what to copy: all of up to three, else two and how many more. */
function CopiedItems({ items }: { items: string[] }) {
  const { locale, t } = usePresentation();
  if (items.length > NAMED_ITEMS) {
    return filled(t("addon.place.itemsMore"), {
      first: <MiddleCutName name={items[0]!} />,
      second: <MiddleCutName name={items[1]!} />,
      count: (items.length - 2).toLocaleString(locale),
    });
  }
  return listFormatter(locale).formatToParts(items).map((part, index) => (
    <Fragment key={index}>
      {part.type === "element" ? <MiddleCutName name={part.value} /> : part.value}
    </Fragment>
  ));
}

/** A line of the add-on's card that names its base, the title opening the base's page, and what is under it. */
export function AddonBaseLine({
  done = false,
  message,
  base,
  parts = {},
  onOpenBase,
  children,
}: {
  /** The files are in the game: a check in place of the note's mark. */
  done?: boolean;
  message: string;
  base: AddonWork;
  parts?: Record<string, ReactNode>;
  onOpenBase?: (code: string) => void;
  children?: ReactNode;
}) {
  // A line never starts with the mark that follows the title.
  const [, mark = ""] = /\{base\}([.。]?)/.exec(message) ?? [];
  return (
    <div className="addon-notice addon-place" role="note" data-done={done ? "" : undefined}>
      {done ? <CheckCircle2 aria-hidden="true" /> : <Info aria-hidden="true" />}
      <div>
        <p>
          {filled(message.replace(`{base}${mark}`, "{base}"), {
            ...parts,
            base: <BaseName base={base} mark={mark} onOpenBase={onOpenBase} />,
          })}
        </p>
        {children}
      </div>
    </div>
  );
}

/** How many files go in, and how many of the game's they replace. */
export function AddonFileCount({ adds, replaces }: { adds: number; replaces: number }) {
  const { locale, t } = usePresentation();
  return (
    <small>
      {pluralText(t, locale, adds + replaces, "library.home.filesOne", "library.home.files")}
      {" · "}
      {replaces === 0
        ? t("addon.place.replacesNone")
        : pluralText(t, locale, replaces, "addon.place.replacesOne", "addon.place.replaces")}
    </small>
  );
}

/** What to copy into the base and what that changes, or that it is in already (ADR 0120). */
export function AddonPlaceNotice({
  place,
  base,
  onOpenBase,
}: {
  place: PlacedAddon;
  base: AddonWork;
  onOpenBase: (code: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <AddonBaseLine
      done={place.alreadyIn}
      message={t(place.alreadyIn ? "addon.place.alreadyIn" : place.inside ? "addon.place.copyInside" : "addon.place.copy")}
      base={base}
      parts={{
        items: <CopiedItems items={place.items} />,
        folder: <MiddleCutName name={place.inside ?? ""} />,
      }}
      onOpenBase={onOpenBase}
    >
      {place.alreadyIn ? null : <AddonFileCount adds={place.adds} replaces={place.replaces} />}
    </AddonBaseLine>
  );
}

/** The folder buttons of a card whose add-on the player copies: its folder, or both folders once its place is known. */
export function AddonFolderButtons({
  place,
  onOpenPlace,
  onOpenFolder,
}: {
  /** Null where the launcher does not know where the files go. */
  place: { alreadyIn: boolean } | null;
  onOpenPlace: (folder: AddonFolder) => void;
  onOpenFolder?: () => void;
}) {
  const { t } = usePresentation();
  const folders: Array<{ label: MessageKey; open?: () => void }> = place === null
    ? [{ label: "addon.openFolder", open: onOpenFolder }]
    : [
        ...(place.alreadyIn ? [] : [{ label: "addon.place.addonFolder" as const, open: () => onOpenPlace("addon") }]),
        { label: "addon.place.gameFolder", open: () => onOpenPlace("game") },
      ];
  return folders.map(({ label, open }, index) => (
    <button
      className={index === 0 ? "library-feature-primary" : "app-button addon-readme"}
      type="button"
      key={label}
      onClick={open}
    >
      <FolderOpen aria-hidden="true" />
      {t(label)}
    </button>
  ));
}

export function AddonReadmeButton({ disabled, onOpen }: { disabled?: boolean; onOpen: () => void }) {
  const { t } = usePresentation();
  return (
    <button className="app-button addon-readme" type="button" disabled={disabled} onClick={onOpen}>
      <FileText aria-hidden="true" />
      {t("addon.readme")}
    </button>
  );
}

const SHOWN_ADDONS = 5;

/**
 * The add-ons of a base work that the Library has installed, each opening its
 * entry: one by its title, several as pictures, those that do not fit behind
 * a "+N" that shows them.
 */
export function InstalledAddonsRow({
  addons,
  inGame,
  onOpen,
}: {
  addons: InstalledAddon[];
  /** The installations of those that are in the game: a check in the thumbnail's corner. */
  inGame: ReadonlySet<string>;
  onOpen: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  const [all, setAll] = useState(false);
  if (!addons.length) return null;
  const named = (addon: InstalledAddon) => (
    localizedName(addon.title || addon.code, addon.titleEnglish, locale !== "ja-JP")
  );
  const shownName = (addon: InstalledAddon) => (
    inGame.has(addon.installationId) ? t("addon.installedInGame", { title: named(addon) }) : named(addon)
  );
  if (addons.length === 1) {
    const [addon] = addons;
    return (
      <div className="addon-row" role="group" aria-label={t("addon.installedAddons")}>
        <button
          className="addon-strip"
          type="button"
          aria-label={shownName(addon!)}
          onClick={() => onOpen(addon!.installationId)}
        >
          <span className="addon-row-thumb" title={shownName(addon!)}>
            <AddonThumb urls={addon!.thumbnailUrls} />
            {inGame.has(addon!.installationId) ? <CheckCircle2 className="addon-row-mark" aria-hidden="true" /> : null}
          </span>
          <span className="addon-strip-name">
            <small>{t("addon.installedAddon")}</small>
            <MiddleCutName name={named(addon!)} />
          </span>
        </button>
      </div>
    );
  }
  const shown = all || addons.length <= SHOWN_ADDONS ? addons : addons.slice(0, SHOWN_ADDONS - 1);
  const more = addons.length - shown.length;
  return (
    <div className="addon-row addon-row-many" role="group" aria-label={t("addon.installedAddons")}>
      <span className="addon-row-label">
        {t("addon.installedCount", { count: addons.length.toLocaleString(locale) })}
      </span>
      <span className="addon-row-thumbs">
        {shown.map((addon) => {
          const title = shownName(addon);
          return (
            <button
              className="addon-row-thumb"
              type="button"
              key={addon.installationId}
              title={title}
              aria-label={title}
              onClick={() => onOpen(addon.installationId)}
            >
              <AddonThumb urls={addon.thumbnailUrls} />
              {inGame.has(addon.installationId) ? <CheckCircle2 className="addon-row-mark" aria-hidden="true" /> : null}
            </button>
          );
        })}
        {more > 0 ? (
          <button
            className="addon-row-thumb addon-row-more"
            type="button"
            aria-label={t("addon.installedMore", { count: more.toLocaleString(locale) })}
            onClick={() => setAll(true)}
          >
            +{more.toLocaleString(locale)}
          </button>
        ) : null}
      </span>
    </div>
  );
}

export function AddonThumb({ urls }: { urls: string[] }) {
  const { source, advance } = useImageSourceChain(useMemo(() => storeThumbnailsFirst(urls), [urls]));
  if (!source) return <ArchiveImagePlaceholder className="addon-row-placeholder" label="" />;
  return <img src={source} alt="" loading="lazy" decoding="async" onError={advance} />;
}
