import { useQuery, useQueryClient } from "@tanstack/react-query";
import { PackageOpen } from "lucide-react";

import { basename } from "../../basename";
import { Notice } from "../../app/Notice";
import { SidebarActivity } from "../../app/SidebarActivity";
import { useNewlySettled } from "../../app/useNewlySettled";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { CatalogDetailGateway } from "../catalog/types";
import { catalogKeys } from "../catalog/catalogQueryKeys";
import { workTitle } from "../catalog/localizedNames";
import {
  packagePreparationPercent,
  unpackingSetupText,
  usePackagePreparationProgress,
  type PackagePreparationProgressGateway,
} from "../library/usePackagePreparationProgress";
import type { ScanInstall, ScanInstallGateway } from "./types";
import { acceptScanInstallView, useScanInstalls } from "./useScanInstalls";

const SETTLED: readonly ScanInstall["status"][] = ["installed", "needs_review", "failed"];

/**
 * An archive the scanner is installing, in the sidebar while the rest of the
 * app stays usable, and a notice when it is done.
 */
export function ScanInstallActivity({
  gateway,
  progressGateway,
  catalogGateway,
  scannerOnScreen = false,
  onOpenScanner,
  onShowInLibrary,
}: {
  gateway: ScanInstallGateway;
  progressGateway: PackagePreparationProgressGateway;
  catalogGateway: Pick<CatalogDetailGateway, "readWorks">;
  /** The Scanner page shows the install itself, so the sidebar entry steps aside. */
  scannerOnScreen?: boolean;
  onOpenScanner: () => void;
  onShowInLibrary: (installationId: string) => void;
}) {
  const { locale, t } = usePresentation();
  const queryClient = useQueryClient();
  const installs = useScanInstalls(gateway);
  const progress = usePackagePreparationProgress(progressGateway);
  const list = installs.data?.installs ?? [];
  const running = list.find((install) => install.status === "installing") ?? null;
  const waiting = list.filter((install) => install.status === "queued").length;
  const [finished, dismiss] = useNewlySettled(
    installs.data?.installs,
    (install: ScanInstall) => install.installationId,
    (install) => install.status,
    SETTLED,
  );

  const codes = [...new Set([running?.workCode, finished?.workCode].filter((code): code is string => !!code))];
  const works = useQuery({
    queryKey: catalogKeys.works(codes),
    queryFn: () => catalogGateway.readWorks(codes),
    enabled: codes.length > 0,
    staleTime: 5 * 60_000,
  });
  const title = (install: ScanInstall) => {
    const work = works.data?.find((item) => item.code === install.workCode);
    if (work) return workTitle(work, locale !== "ja-JP");
    const name = basename(install.name);
    return name.replace(/(\.part\d+)?\.(zip|rar|exe)$/i, "");
  };
  const current = running && progress.data?.installationId === running.installationId ? progress.data : null;
  const taken = finished?.status === "failed" ? finished.conflict : null;
  const showInLibrary = (installationId: string) => ({
    label: t("scanner.notice.openLibrary"),
    onClick: () => {
      onShowInLibrary(installationId);
      dismiss();
    },
  });
  const percent = current ? packagePreparationPercent(current) : null;

  return (
    <>
      {running ? (
        <SidebarActivity
          icon={PackageOpen}
          title={title(running)}
          label={t("scanner.activity.label", { title: title(running) })}
          percent={percent}
          hidden={scannerOnScreen}
          onOpen={onOpenScanner}
        >
          <span>
            {unpackingSetupText(t, current, percent) ?? (percent === null
              ? t("scanner.status.installing")
              : t("scanner.status.installingPercent", { percent }))}
          </span>
          {waiting > 0 ? <span>{t("scanner.activity.waiting", { count: waiting.toLocaleString(locale) })}</span> : null}
        </SidebarActivity>
      ) : null}
      {finished ? (
        <Notice
          tone={finished.status === "failed" ? "problem" : "success"}
          title={t(finished.status === "installed"
            ? "scanner.notice.installed"
            : finished.status === "needs_review"
              ? "scanner.notice.installedReview"
              : "scanner.notice.installFailed", { title: title(finished) })}
          detail={taken
            ? t("folderTaken.message", { name: taken.folderName })
            : finished.status === "failed" && finished.detail
              ? t("common.technicalDetail", { detail: finished.detail })
              : undefined}
          actions={taken
            ? [
              ...(taken.keepBothName ? [{
                label: t("folderTaken.keepBoth"),
                primary: true,
                onClick: () => {
                  void gateway.installArchive(finished.installationId, "keep_both")
                    .then((view) => acceptScanInstallView(queryClient, view));
                  dismiss();
                },
              }] : []),
              showInLibrary(finished.installationId),
            ]
            : finished.status === "failed"
              ? [{ label: t("scanner.activity.openScanner"), onClick: () => { onOpenScanner(); dismiss(); } }]
              : [{ ...showInLibrary(finished.installationId), primary: true }]}
          onClose={dismiss}
        />
      ) : null}
    </>
  );
}
