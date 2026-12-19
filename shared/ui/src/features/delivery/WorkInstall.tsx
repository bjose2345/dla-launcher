import { useQueryClient } from "@tanstack/react-query";
import { CloudDownload, LoaderCircle } from "lucide-react";
import { useState } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";
import { installFromThisPc } from "../scanner/installFromThisPc";
import { refusalKey } from "../scanner/scanFindings";
import type { ScanFindingRefusal, ScanInstallGateway, WorkOnThisPc } from "../scanner/types";
import { DeliveryJobControls } from "./DeliveryJobControls";
import { problemText } from "./deliveryText";
import { useAddonInstall } from "./useAddonInstall";
import { useDelivery } from "./useDelivery";
import { useStartInstall } from "./useStartInstall";
import { latestJob, type DeliveryGateway, type DeliveryJob, type DeliveryView } from "./types";

/**
 * Install from DLA on a work's page: offered when the work has no local
 * copy, it then shows the download's progress, and once installed points to
 * the Library.
 */
export function WorkInstall({
  workCode,
  workTitle,
  gateway,
  installs,
  hasLocalCopy,
  onOpenInstallation,
}: {
  workCode: string;
  workTitle?: string;
  gateway: DeliveryGateway;
  /** Installs an add-on's base from this PC when "Install both" finds it there. */
  installs?: ScanInstallGateway;
  hasLocalCopy: boolean;
  onOpenInstallation: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const delivery = useDelivery(gateway);
  const view = delivery.data;
  const install = useStartInstall(gateway, view);
  const [refused, setRefused] = useState<ScanFindingRefusal | "failed" | null>(null);
  const installBase = async (base: WorkOnThisPc): Promise<boolean> => {
    setRefused(null);
    const result = await installFromThisPc(installs!, base, queryClient).catch(() => null);
    if (!result || result.kind === "refused") setRefused(result?.refusal ?? "failed");
    return result?.kind === "installing" || result?.kind === "added";
  };
  const addon = useAddonInstall({
    workCode,
    workTitle: workTitle || workCode,
    gateway,
    download: install.start,
    installHere: installs ? installBase : undefined,
  });
  if (!view?.available) return null;
  const job = latestJob(view, workCode);

  if (job?.status === "installed") {
    return <DeliveryInstalled installationId={job.installationId} onOpenInstallation={onOpenInstallation} />;
  }
  if (job) {
    return (
      <div className="delivery-work-panel">
        <WorkDeliveryJob gateway={gateway} job={job} view={view} onOpenInstallation={onOpenInstallation} />
      </div>
    );
  }
  if (hasLocalCopy) return null;
  const busy = install.pending || addon.asking;
  return (
    <div className="delivery-work-panel">
      <DownloadButton
        label={t("delivery.install")}
        busy={busy}
        signedOut={signedOut(view)}
        onClick={() => void addon.install("archive")}
      />
      <p className="delivery-work-hint">{t("delivery.installHint")}</p>
      {install.failure && <p className="delivery-problem" role="alert">{problemText(t, install.failure.problem)}</p>}
      {refused && (
        <p className="delivery-problem" role="alert">
          {t(refused === "failed" ? "scanner.status.failed" : refusalKey(refused))}
        </p>
      )}
      {addon.dialog}
    </div>
  );
}

/** A kept sign-in still being restored or retried counts as signed in, so the Elite note does not flash at start. */
export function signedOut(view: DeliveryView): boolean {
  return !view.account && !view.pendingSignIn;
}

export function DownloadButton({
  label,
  busy,
  signedOut: showsRequirement,
  disabled = false,
  className = "",
  onClick,
}: {
  label: string;
  busy: boolean;
  signedOut: boolean;
  disabled?: boolean;
  className?: string;
  onClick: () => void;
}) {
  const { t } = usePresentation();
  return (
    <button
      className={`work-local-button work-local-button-delivery${className ? ` ${className}` : ""}`}
      type="button"
      disabled={busy || disabled}
      aria-busy={busy}
      onClick={onClick}
    >
      <span className="work-local-button-delivery-label">
        {busy ? <LoaderCircle className="app-spin delivery-spin" aria-hidden="true" /> : <CloudDownload aria-hidden="true" />}
        {label}
        <span aria-hidden="true">→</span>
      </span>
      {showsRequirement && <small>{t("delivery.installRequirement")}</small>}
    </button>
  );
}

export function DeliveryInstalled({
  installationId,
  onOpenInstallation,
}: {
  installationId: string | null;
  onOpenInstallation: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <div className="delivery-installed" role="status">
      <p>{t("delivery.status.installed")}</p>
      {installationId && (
        <button className="delivery-link" type="button" onClick={() => onOpenInstallation(installationId)}>
          {t("delivery.openLibrary")}
        </button>
      )}
    </div>
  );
}

export function WorkDeliveryJob({
  gateway,
  job,
  view,
  onOpenInstallation,
}: {
  gateway: DeliveryGateway;
  job: DeliveryJob;
  view: DeliveryView;
  onOpenInstallation: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <>
      <DeliveryJobControls gateway={gateway} job={job} progress={view.progress} />
      {job.status === "needs_review" && job.installationId && (
        <button className="delivery-link" type="button" onClick={() => onOpenInstallation(job.installationId!)}>
          {t("library.setUp")}
        </button>
      )}
    </>
  );
}
