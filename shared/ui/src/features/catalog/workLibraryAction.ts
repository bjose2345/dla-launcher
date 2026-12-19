import { addonPrimaryAction } from "../library/addons";
import { effectiveIdentity } from "../library/libraryPresentation";
import type {
  Installation,
  LaunchActionKind,
  LibraryGateway,
  PreparedPackageInstallation,
} from "../library/types";

export interface WorkInstallationSnapshot {
  installation: Installation;
  prepared: PreparedPackageInstallation | null;
}

export type WorkLibraryAction =
  | { kind: "scan" }
  | { kind: "install"; installationId: string }
  | { kind: "review"; installationId: string }
  | { kind: "play"; installationId: string; action: LaunchActionKind }
  | { kind: "installed"; installationId: string };

export async function readWorkLibraryAction(
  gateway: LibraryGateway,
  workCode: string,
): Promise<WorkLibraryAction> {
  const installations = await gateway.listInstallationsForWork(workCode);
  const prepared = installations.length
    ? await gateway.readPreparedPackages(installations.map((installation) => installation.id))
    : [];
  const preparedByInstallation = new Map(prepared.map((item) => [item.installationId, item]));
  const snapshots = installations.map((installation) => ({
    installation,
    prepared: preparedByInstallation.get(installation.id) ?? null,
  }));
  return withAddonGate(gateway, workCode, resolveWorkLibraryAction(snapshots), snapshots);
}

async function withAddonGate(
  gateway: LibraryGateway,
  workCode: string | null,
  action: WorkLibraryAction,
  snapshots: WorkInstallationSnapshot[],
): Promise<WorkLibraryAction> {
  if ((action.kind !== "play" && action.kind !== "installed") || !workCode || !gateway.readWorkAddons) return action;
  const addons = await gateway.readWorkAddons(workCode).catch(() => null);
  return addons?.base ? addonLibraryAction(action, snapshots) : action;
}

/** An installed add-on starts only what the player chose for it (ADR 0106). */
function addonLibraryAction(
  action: Extract<WorkLibraryAction, { kind: "play" | "installed" }>,
  snapshots: WorkInstallationSnapshot[],
): WorkLibraryAction {
  const snapshot = snapshots.find((item) => item.installation.id === action.installationId);
  const chosen = snapshot ? addonPrimaryAction(snapshot.installation) : null;
  return chosen
    ? { kind: "play", installationId: action.installationId, action: chosen }
    : { kind: "installed", installationId: action.installationId };
}

/** What the Library can do for one entry, such as a work outside the catalog. */
export async function readInstallationLibraryAction(
  gateway: LibraryGateway,
  installationId: string,
): Promise<WorkLibraryAction> {
  const [installation, prepared] = await Promise.all([
    gateway.readInstallation(installationId),
    gateway.readPreparedPackage(installationId),
  ]);
  const snapshots = [{ installation, prepared }];
  return withAddonGate(gateway, effectiveIdentity(installation), resolveWorkLibraryAction(snapshots), snapshots);
}

export function resolveWorkLibraryAction(
  snapshots: WorkInstallationSnapshot[],
): WorkLibraryAction {
  const prepared = snapshots.find((snapshot) => snapshot.prepared !== null);
  if (prepared) {
    if (!installationWasReviewed(prepared)) {
      return { kind: "review", installationId: prepared.installation.id };
    }
    const action = installationAction(prepared);
    return action
      ? { kind: "play", installationId: prepared.installation.id, action }
      : { kind: "installed", installationId: prepared.installation.id };
  }

  const direct = snapshots.find((snapshot) => (
    snapshot.installation.detection.packageInspection === null
      && snapshot.installation.status === "ready"
      && snapshot.installation.overrides.reviewedAt !== null
      && installationHasAction(snapshot)
  ));
  if (direct) {
    return {
      kind: "play",
      installationId: direct.installation.id,
      action: installationAction(direct)!,
    };
  }

  const packageInstallation = snapshots.find((snapshot) => (
    snapshot.installation.detection.packageInspection?.safety === "safe"
  ));
  if (packageInstallation) {
    return { kind: "install", installationId: packageInstallation.installation.id };
  }

  const review = snapshots[0];
  return review
    ? { kind: "review", installationId: review.installation.id }
    : { kind: "scan" };
}

function installationHasAction(snapshot: WorkInstallationSnapshot): boolean {
  return installationAction(snapshot) !== null;
}

function installationAction(snapshot: WorkInstallationSnapshot): LaunchActionKind | null {
  if (snapshot.prepared) {
    return snapshot.prepared.preferredAction?.action ?? null;
  }
  return snapshot.installation.overrides.preferredAction?.action ?? null;
}

function installationWasReviewed(snapshot: WorkInstallationSnapshot): boolean {
  return snapshot.installation.status === "ready"
    && snapshot.installation.overrides.reviewedAt !== null;
}
