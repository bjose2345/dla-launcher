import { Minus, Plus, X } from "lucide-react";
import type { ReactNode } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";

import type { CatalogFacetState } from "./types";

export function CatalogFilterChip({
  label,
  display: shown = label,
  pending = false,
  count,
  state,
  onCycle,
  onRemove,
}: {
  label: string;
  /** What the chip shows in place of the plain label, such as marked text. */
  display?: ReactNode;
  /** The name is still loading: the chip keeps its place and shows no name yet. */
  pending?: boolean;
  count?: number;
  state: CatalogFacetState;
  onCycle: () => void;
  onRemove?: () => void;
}) {
  const { locale, t } = usePresentation();
  const display = pending ? <i className="catalog-filter-chip-pending" aria-hidden="true" /> : shown;
  const stateIcon = state === "include"
    ? <Plus aria-hidden="true" />
    : state === "exclude"
      ? <Minus aria-hidden="true" />
      : null;

  if (onRemove) {
    return (
      <span className={`catalog-filter-chip selected ${state}`}>
        <button
          type="button"
          onClick={onCycle}
          title={t(state === "include" ? "filter.exclude" : "filter.include")}
        >
          {stateIcon}
          <span>{display}</span>
        </button>
        <button type="button" onClick={onRemove} aria-label={t("filter.remove", { label })}>
          <X aria-hidden="true" />
        </button>
      </span>
    );
  }

  return (
    <button
      type="button"
      className={`catalog-filter-chip ${state}`}
      aria-pressed={state !== "off"}
      onClick={onCycle}
      title={t(state === "off" ? "filter.include" : state === "include" ? "filter.exclude" : "filter.clear")}
    >
      {stateIcon}
      <span>{display}</span>
      {count !== undefined && <small>{count.toLocaleString(locale)}</small>}
    </button>
  );
}
