import { ActionMenu, type ActionMenuItem } from "../../app/ActionMenu";
import { markCoverSource } from "../../app/coverTransition";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { ManageTab } from "./LibraryManageDrawer";

/**
 * The cover of the work a menu belongs to: the first artwork around the
 * menu's button, leaving out a blurred copy that only decorates.
 */
function coverBeside(anchor: HTMLElement | null): HTMLElement | null {
  for (let around = anchor?.parentElement ?? null; around; around = around.parentElement) {
    const artworks = [...around.querySelectorAll<HTMLElement>(".library-artwork")];
    if (artworks.length > 0) {
      const shown = artworks.find((artwork) => !artwork.closest('[aria-hidden="true"]'));
      return shown?.querySelector<HTMLElement>(".work-card-image") ?? null;
    }
  }
  return null;
}

/** The "···" menu each Library work has, wherever the Library shows it. */
export function LibraryWorkMenu({
  title,
  className,
  onOpenWork,
  ownWork,
  onManage,
  onBrowse,
  playTime,
  onRemoveFix,
  addon = [],
  disabled,
}: {
  title: string;
  className?: string;
  onOpenWork?: () => void;
  /** The work is outside the catalog, so its page is the Library's own. */
  ownWork?: boolean;
  onManage: (tab: ManageTab) => void;
  onBrowse?: () => void;
  /** Where the menu sits beside the work's play time: hides it everywhere, or starts it from nothing. */
  playTime?: { shown: boolean; onShow: (shown: boolean) => void; onReset?: () => void };
  /** Takes off the fix applied to the game, at once. */
  onRemoveFix?: () => void;
  /** The folders and the removal of an add-on and its game. */
  addon?: ActionMenuItem[];
  /** A job on the work's files runs. */
  disabled?: boolean;
}) {
  const { t } = usePresentation();
  const items: ActionMenuItem[] = [
    ...(onOpenWork ? [{
      label: t(ownWork ? "workMenu.workPage" : "workMenu.catalogPage"),
      onSelect: (anchor: HTMLElement | null) => {
        markCoverSource(coverBeside(anchor));
        onOpenWork();
      },
    }] : []),
    { label: t("workMenu.edit"), onSelect: () => onManage("general") },
    ...(onBrowse ? [{ label: t("workMenu.browse"), onSelect: onBrowse }] : []),
    ...(playTime ? [{
      label: t(playTime.shown ? "workMenu.hidePlayTime" : "workMenu.showPlayTime"),
      onSelect: () => playTime.onShow(!playTime.shown),
    }] : []),
    ...(playTime?.onReset ? [{ label: t("workMenu.resetPlayTime"), onSelect: playTime.onReset, danger: true }] : []),
    ...(onRemoveFix ? [{ label: t("library.fix.remove"), onSelect: onRemoveFix }] : []),
    ...addon,
    { label: t("workMenu.remove"), onSelect: () => onManage("files"), danger: true },
  ];
  return <ActionMenu label={t("library.moreFor", { title })} items={items} className={className} disabled={disabled} />;
}
