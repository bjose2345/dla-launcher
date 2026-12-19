import { CheckCircle2, Info } from "lucide-react";

import { useImageSourceChain } from "../../app/useImageSourceChain";
import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { ArchiveImagePlaceholder } from "../catalog/ArchiveImagePlaceholder";
import { localizedName } from "../catalog/localizedNames";
import type { AddonBaseShown } from "./addons";
import type { AddonNeed, AddonWork, InstalledAddon } from "./types";

/** The base's title as the interface language shows it, or its code when the catalog has none. */
export function addonBaseTitle(base: AddonWork, preferEnglish: boolean): string {
  return localizedName(base.title || base.code, base.titleEnglish, preferEnglish);
}

/** A message that names the base, its title opening the base's page. */
function NamingBase({
  messageKey,
  base,
  onOpenBase,
}: {
  messageKey: MessageKey;
  base: AddonWork;
  onOpenBase?: (code: string) => void;
}) {
  const { locale, t } = usePresentation();
  const title = addonBaseTitle(base, locale !== "ja-JP");
  const [before, after = ""] = t(messageKey).split("{base}");
  return (
    <>
      {before}
      {onOpenBase
        ? <button className="addon-base-link" type="button" onClick={() => onOpenBase(base.code)}>{title}</button>
        : <strong>{title}</strong>}
      {after}
    </>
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

/**
 * "Requires" and the base's thumbnail on an add-on's Library card, made like
 * the row of a base's installed add-ons.
 */
export function RequiredBaseRow({ base, onOpen }: { base: AddonWork; onOpen: (code: string) => void }) {
  const { locale, t } = usePresentation();
  const title = addonBaseTitle(base, locale !== "ja-JP");
  return (
    <div className="addon-row" role="group" aria-label={t("addon.requires")}>
      <span className="addon-row-label" aria-hidden="true">{t("addon.requires")}</span>
      <button className="addon-row-thumb" type="button" title={title} aria-label={title} onClick={() => onOpen(base.code)}>
        <AddonThumb urls={base.thumbnailUrls} />
      </button>
    </div>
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
        <NamingBase messageKey="scanner.addon.requires" base={need.base} onOpenBase={onOpenBase} />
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
  return (
    <p className="addon-notice" role="note">
      <Info aria-hidden="true" />
      <span>
        <NamingBase messageKey={hasReadme ? "addon.copyWithReadme" : "addon.copy"} base={base} onOpenBase={onOpenBase} />
      </span>
    </p>
  );
}

/** The add-ons of a base work that the Library has installed, small, each opening its entry. */
export function InstalledAddonsRow({
  addons,
  onOpen,
}: {
  addons: InstalledAddon[];
  onOpen: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  if (!addons.length) return null;
  return (
    <div className="addon-row" role="group" aria-label={t("addon.installedAddons")}>
      <span className="addon-row-label" aria-hidden="true">{t("addon.installedAddons")}</span>
      {addons.map((addon) => {
        const title = localizedName(addon.title || addon.code, addon.titleEnglish, locale !== "ja-JP");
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
          </button>
        );
      })}
    </div>
  );
}

function AddonThumb({ urls }: { urls: string[] }) {
  const { source, advance } = useImageSourceChain(urls);
  if (!source) return <ArchiveImagePlaceholder className="addon-row-placeholder" label="" />;
  return <img src={source} alt="" loading="lazy" decoding="async" onError={advance} />;
}
