import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";

import { operationIsTerminal } from "../../app/operationStage";
import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { WindowGateway } from "../../preferences/windowSizing";
import { isActive as deliveryJobIsActive, type DeliveryGateway } from "../delivery/types";
import { useDelivery } from "../delivery/useDelivery";
import {
  usePackagePreparationProgress,
  type PackagePreparationProgressGateway,
} from "../library/usePackagePreparationProgress";
import {
  forgetListed,
  markAutomaticScan,
  readScannerMemory,
  rememberListed,
  rememberSeen,
  unseenFindings,
  useScannerMemory,
} from "./scannerMemory";
import {
  scanFindingsKey,
  scanInstallIsActive,
  scanIsActive,
  scannerLatestKey,
  type ScannerGateway,
} from "./types";
import { useScanInstalls } from "./useScanInstalls";

/** A look comes at most this often. */
export const LOOK_INTERVAL_MS = 60_000;

/**
 * Looks for new works in the default works folder by itself: when the
 * launcher starts, when the Scanner opens, and when the user comes back to the
 * window while the Scanner is on screen. A look that comes due while a scan,
 * an install or a download runs waits for it to end, and none comes sooner
 * than a minute after the last. It only finds: nothing is added without a
 * click. Returns how many works it found that the user has not had on screen.
 */
export function useLookForNewWorks({
  gateway,
  progressGateway,
  deliveryGateway,
  windowGateway,
  scannerOnScreen,
}: {
  /** Absent where the launcher has no scanner. */
  gateway: ScannerGateway | undefined;
  progressGateway: PackagePreparationProgressGateway | undefined;
  deliveryGateway: DeliveryGateway | undefined;
  windowGateway?: Pick<WindowGateway, "subscribeWindowFocus">;
  scannerOnScreen: boolean;
}): number {
  const { lookForNewWorks } = usePresentation();
  const looks = lookForNewWorks && Boolean(gateway?.startAutomaticScan);
  const queryClient = useQueryClient();
  const memory = useScannerMemory();
  const latest = useQuery({
    queryKey: scannerLatestKey,
    queryFn: () => gateway!.readLatest(),
    enabled: gateway !== undefined,
  });
  const installs = useScanInstalls(gateway);
  const preparation = usePackagePreparationProgress(progressGateway);
  const delivery = useDelivery(deliveryGateway);

  const latestView = latest.data;
  const busy = scanIsActive(latestView?.session.status)
    || Boolean(installs.data?.installs.some((install) => scanInstallIsActive(install.status)))
    || Boolean(preparation.data && !operationIsTerminal(preparation.data.stage))
    || Boolean(delivery.data?.jobs.some(deliveryJobIsActive));
  const known = latest.isFetched
    && installs.isFetched
    && (progressGateway === undefined || preparation.isFetched)
    && (deliveryGateway === undefined || delivery.isFetched);

  const [due, setDue] = useState(true);
  const lastLook = useRef(Number.NEGATIVE_INFINITY);
  const onScreen = useRef(scannerOnScreen);
  onScreen.current = scannerOnScreen;

  useEffect(() => {
    if (scannerOnScreen) setDue(true);
  }, [scannerOnScreen]);

  useGatewaySubscription<void>(
    windowGateway?.subscribeWindowFocus?.bind(windowGateway),
    () => {
      if (onScreen.current) setDue(true);
    },
    [windowGateway],
  );

  useEffect(() => {
    if (!due || !looks || !known || busy) return;
    setDue(false);
    if (Date.now() - lastLook.current < LOOK_INTERVAL_MS) return;
    lastLook.current = Date.now();
    void (async () => {
      try {
        const before = await queryClient.fetchQuery({
          queryKey: scannerLatestKey,
          queryFn: () => gateway!.readLatest(),
          staleTime: 0,
        });
        if (scanIsActive(before?.session.status)) return;
        if (before) rememberListed(before);
        const listedBefore = readScannerMemory().listed;
        if (listedBefore && listedBefore.root.id === before?.root.id) {
          // A scan rewrites what the last scan of its folder read, file by
          // file, so the list on screen is read whole before the look starts.
          // One that can no longer be read is forgotten, and the look goes on.
          await queryClient.fetchQuery({
            queryKey: scanFindingsKey(listedBefore.session.id),
            queryFn: () => gateway!.listFindings(listedBefore.session.id),
          }).catch(() => forgetListed(listedBefore.session.id));
        }
        const started = await gateway!.startAutomaticScan!();
        if (!started) return;
        markAutomaticScan(started.session.id);
        queryClient.setQueryData(scannerLatestKey, started);
      } catch {
        // A look that cannot start waits for the next occasion.
      }
    })();
  }, [due, looks, known, busy, gateway, queryClient]);

  useGatewaySubscription(
    gateway?.subscribeProgress.bind(gateway),
    (progress) => {
      // The Scanner page follows its scans while it is open; this follows them
      // to their end after it closed, so the next look is not held back.
      if (!scanIsActive(progress.status)) void queryClient.invalidateQueries({ queryKey: scannerLatestKey });
    },
    [gateway],
  );

  useEffect(() => {
    if (latestView) rememberListed(latestView);
  }, [latestView]);

  const listed = memory.listed;
  const lookRunning = Boolean(
    latestView && scanIsActive(latestView.session.status) && memory.automatic.includes(latestView.session.id),
  );
  const findings = useQuery({
    queryKey: scanFindingsKey(listed?.session.id),
    queryFn: () => gateway!.listFindings(listed!.session.id),
    enabled: looks && listed !== null && !lookRunning,
  });

  useEffect(() => {
    const list = findings.data;
    if (list && !(list.rootId in readScannerMemory().seen)) {
      rememberSeen(list.rootId, list.findings.map((finding) => finding.key));
    }
  }, [findings.data]);

  if (!looks || !findings.data) return 0;
  return unseenFindings(findings.data.findings, memory.seen[findings.data.rootId]).length;
}
