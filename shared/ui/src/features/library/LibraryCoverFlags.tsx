import { usePresentation } from "../../preferences/PresentationProvider";
import { relationFamily } from "../catalog/RelatedWorks";
import { ArchiveTranslationBadge } from "../translation/TranslatedWorks";
import { AddonInMark } from "./AddonParts";
import { addonTypeKey } from "./addons";
import type { AddonRelationType } from "./types";
import { libraryContentKindLabel, type LibraryContentKind } from "./libraryHome";

/**
 * What a work is, as its tag says it: an add-on says which add-on it is,
 * whatever its files are.
 */
export function LibraryKindTag({ kind, addonType, className }: {
  kind: LibraryContentKind;
  addonType?: AddonRelationType;
  className: string;
}) {
  const { t } = usePresentation();
  return addonType ? (
    <span className={`${className} relation-tinted`} data-family={relationFamily(addonType)}>
      {t(addonTypeKey(addonType))}
    </span>
  ) : <span className={className}>{libraryContentKindLabel(kind, t)}</span>;
}

/**
 * The flags in a cover's top-left corner, side by side as the catalog's are:
 * what the work is, then EN when the Archive has a translation of it, and a
 * check on an add-on that is in its game.
 */
export function LibraryCoverFlags({ kind, code, addonType, inGame }: {
  kind: LibraryContentKind;
  code: string | null;
  /** What an add-on is. */
  addonType?: AddonRelationType;
  /** The add-on is in its game. */
  inGame?: boolean;
}) {
  return (
    <span className="library-cover-flags">
      <LibraryKindTag kind={kind} addonType={addonType} className="library-flag" />
      <ArchiveTranslationBadge code={code} className="library-flag is-translation" />
      {addonType && inGame ? <AddonInMark relationType={addonType} className="library-cover-in" /> : null}
    </span>
  );
}
