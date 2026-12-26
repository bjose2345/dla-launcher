import { Grid3X3, List, LoaderCircle, RefreshCw, Rows3, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { filled } from "./AddonParts";
import { libraryViews, type LibraryView } from "./libraryHome";

const viewIcons: Record<LibraryView, LucideIcon> = { shelves: Rows3, grid: Grid3X3, list: List };

/** The Library's top line: how many works are installed, how they are shown, refresh and "+ Add". */
export function LibraryHomeBar({
  count,
  addons,
  view,
  onView,
  refreshing,
  onRefresh,
  children,
}: {
  /** The works the page shows; null until it is known. An empty Library says so itself. */
  count: number | null;
  /** The add-ons among them, named apart. */
  addons: number;
  view: LibraryView;
  onView: (view: LibraryView) => void;
  refreshing: boolean;
  onRefresh: () => void;
  children?: ReactNode;
}) {
  const { locale, t } = usePresentation();
  const counted = (number: number, one: MessageKey, many: MessageKey) => filled(t(number === 1 ? one : many), {
    count: <strong>{number.toLocaleString(locale)}</strong>,
  });
  return (
    <header className="library-home-bar">
      <h1 className="library-unseen">{t("library.title")}</h1>
      <p className="library-home-count">
        {count === null ? null : addons ? filled(t("library.home.countWithAddons"), {
          works: counted(count, "library.home.countWorksOne", "library.home.countWorks"),
          addons: counted(addons, "addon.installedCountOne", "addon.installedCount"),
        }) : count ? counted(count, "library.home.countOne", "library.home.count") : null}
      </p>
      <div className="library-home-tools">
        <span className="library-view-word" aria-hidden="true">{t("library.view.word")}</span>
        <div className="library-view-icons" role="group" aria-label={t("library.view.label")}>
          {libraryViews.map((name) => {
            const Icon = viewIcons[name];
            const label = t(`library.view.${name}`);
            return (
              <button
                type="button"
                key={name}
                title={label}
                aria-label={label}
                aria-pressed={view === name}
                onClick={() => onView(name)}
              >
                <Icon aria-hidden="true" />
              </button>
            );
          })}
        </div>
        <button
          className="library-home-refresh"
          type="button"
          title={t("library.refresh")}
          aria-label={t("library.refresh")}
          disabled={refreshing}
          onClick={onRefresh}
        >
          {refreshing
            ? <LoaderCircle className="app-spin" aria-hidden="true" />
            : <RefreshCw aria-hidden="true" />}
        </button>
        {children}
      </div>
    </header>
  );
}
