import { Coins, Heart } from "lucide-react";

import { usePresentation } from "../../preferences/PresentationProvider";
import { patreonPageUrl, patronPlansUrl } from "./deliveryText";

/**
 * The ways to become an Elite member: DLA's page on Patreon and the plans
 * on the website, each opened in the browser. As two buttons where the
 * person decides, or as one line under a notice.
 */
export function EliteWays({
  layout,
  onOpen,
  patreonUrl = patreonPageUrl,
}: {
  layout: "buttons" | "line";
  onOpen: (url: string) => void;
  patreonUrl?: string;
}) {
  const { t, locale } = usePresentation();
  const openPatreon = () => onOpen(patreonUrl);
  const openPlans = () => onOpen(patronPlansUrl(locale));

  if (layout === "line") {
    return (
      <p className="delivery-ways-line">
        {patreonUrl ? (
          <>
            <button className="delivery-link" type="button" onClick={openPatreon}>{t("delivery.joinPatreon")}</button>
            <span aria-hidden="true">·</span>
          </>
        ) : null}
        <button className="delivery-link" type="button" onClick={openPlans}>{t("delivery.payCrypto")}</button>
      </p>
    );
  }
  return (
    <div className="delivery-ways">
      {patreonUrl ? (
        <button className="delivery-way" type="button" onClick={openPatreon}>
          <strong><Heart aria-hidden="true" />{t("delivery.joinPatreon")}</strong>
          <span>{t("delivery.joinPatreonHelp")}</span>
        </button>
      ) : null}
      <button className="delivery-way" type="button" onClick={openPlans}>
        <strong><Coins aria-hidden="true" />{t("delivery.payCrypto")}</strong>
        <span>{t("delivery.payCryptoHelp")}</span>
      </button>
    </div>
  );
}
