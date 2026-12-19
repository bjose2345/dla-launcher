import { errorMessage } from "../../app/errorMessage";
import type { AddonBaseState, AddonWork } from "../library/types";
import type { WorkOnThisPc } from "../scanner/types";

export type DeliveryStatus =
  | "queued"
  | "downloading"
  | "installing"
  | "paused"
  | "installed"
  | "needs_review"
  | "failed";

export type DeliveryProblem =
  | "sign_in_required"
  | "credentials"
  | "sign_in_ended"
  | "account_refused"
  | "too_many_attempts"
  | "unreachable"
  | "not_in_archive"
  | "forbidden"
  | "allowance"
  | "busy"
  | "disk_space"
  | "corrupt"
  | "install_folder"
  | "install"
  | "unavailable"
  | "needs_base";

export type DeliveryPhase = "locating" | "checking" | "receiving" | "verifying" | "unpacking" | "installing";

export interface DeliveryArchive {
  fileName: string;
  size: number;
  sha256: string;
  remotePath: string | null;
  complete: boolean;
}

export interface DeliveryJob {
  id: string;
  workCode: string;
  releaseDate: string;
  version: string;
  updateDate: string;
  archives: DeliveryArchive[];
  installFolder: string;
  status: DeliveryStatus;
  receivedBytes: number;
  problem: DeliveryProblem | null;
  detail: string | null;
  installationId: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface DeliveryProgress {
  jobId: string;
  workCode: string;
  phase: DeliveryPhase;
  receivedBytes: number;
  totalBytes: number;
}

export interface DeliveryView {
  /** Counts changes on the Rust side; the higher revision is the newer view. */
  revision: number;
  /** Whether this build can reach DLA at all. */
  available: boolean;
  account: string | null;
  installFolder: string | null;
  jobs: DeliveryJob[];
  progress: DeliveryProgress | null;
  /** Whether the sign-in window offers "Stay signed in" (ADR 0101, ADR 0102). */
  canStaySignedIn?: boolean;
  /** The remembered sign-in ended and the member has not seen it yet. */
  signedOutNotice?: boolean;
  /** When the remembered sign-in ends (RFC 3339), while signed in with one. */
  signedInUntil?: string | null;
  /** Whether the account menu offers "Sign out of all devices" (ADR 0102). */
  canSignOutEverywhere?: boolean;
  /**
   * While signed out: a kept sign-in still being restored at start
   * (`restoring`), or one waiting for DLA to be reached (`retrying`).
   */
  pendingSignIn?: "restoring" | "retrying" | null;
}

/** A refused command: a stable code plus untranslated technical detail. */
export interface DeliveryFailure {
  problem: DeliveryProblem;
  detail: string;
}

export interface DeliveryEvents {
  onChange(view: DeliveryView): void;
  onProgress(progress: DeliveryProgress): void;
}

/** Asked before an add-on is installed while its base is not, nor being installed (ADR 0107). */
export interface AddonInstallQuestion {
  base: AddonWork;
  baseState?: AddonBaseState;
  /** The Archive can give the base: a complete release, or a stopped download of it. */
  baseAvailable: boolean;
  /** Where "Install both" gets the base. */
  baseSource?: "this_pc" | "archive" | "nowhere";
  /** How the base is installed from this PC, when that is its source. */
  baseOnThisPc?: WorkOnThisPc | null;
}

export interface DeliveryGateway {
  read(): Promise<DeliveryView>;
  /** With `staySignedIn`, the sign-in is kept for two weeks on this computer. */
  signIn(username: string, password: string, staySignedIn: boolean): Promise<DeliveryView>;
  signOut(): Promise<DeliveryView>;
  /**
   * Ends every sign-in of the account, on this computer and elsewhere. Fails
   * without changing anything when DLA does not answer.
   */
  signOutEverywhere?(): Promise<DeliveryView>;
  /** The member saw that the remembered sign-in ended. */
  dismissSignedOut?(): Promise<DeliveryView>;
  install(workCode: string): Promise<DeliveryView>;
  /** The question to ask before installing an add-on; null when Install goes ahead as it is. */
  readAddonInstallQuestion?(workCode: string): Promise<AddonInstallQuestion | null>;
  /**
   * Brings an installed work to the newest release the Archive has. The
   * version in use is kept beside the new one, or deleted once the new one
   * is in place.
   */
  updateInstallation?(installationId: string, keepOld: boolean): Promise<DeliveryView>;
  pause(jobId: string): Promise<DeliveryView>;
  resume(jobId: string): Promise<DeliveryView>;
  cancel(jobId: string): Promise<DeliveryView>;
  remove(jobId: string): Promise<DeliveryView>;
  /** Resolves to null when the folder picker is closed. */
  chooseInstallFolder(): Promise<DeliveryView | null>;
  /** Free bytes where the install folder is; null when unknown. */
  installFolderFreeSpace?(): Promise<number | null>;
  subscribe(events: DeliveryEvents): () => void;
}

const PROBLEMS: readonly DeliveryProblem[] = [
  "sign_in_required",
  "credentials",
  "sign_in_ended",
  "account_refused",
  "too_many_attempts",
  "unreachable",
  "not_in_archive",
  "forbidden",
  "allowance",
  "busy",
  "disk_space",
  "corrupt",
  "install_folder",
  "install",
  "unavailable",
  "needs_base",
];

export function deliveryFailure(error: unknown): DeliveryFailure {
  if (typeof error === "object" && error !== null && "problem" in error) {
    const { problem, detail } = error as { problem: unknown; detail?: unknown };
    if (PROBLEMS.includes(problem as DeliveryProblem)) {
      return { problem: problem as DeliveryProblem, detail: typeof detail === "string" ? detail : "" };
    }
  }
  return { problem: "unavailable", detail: errorMessage(error) };
}

export function isActive(job: DeliveryJob): boolean {
  return job.status === "queued" || job.status === "downloading" || job.status === "installing";
}

/** The newest job for a work, if any. */
export function latestJob(view: DeliveryView | undefined, workCode: string): DeliveryJob | null {
  const jobs = (view?.jobs ?? []).filter((job) => job.workCode.toLowerCase() === workCode.toLowerCase());
  return jobs.reduce<DeliveryJob | null>(
    (latest, job) => (latest === null || job.createdAt >= latest.createdAt ? job : latest),
    null,
  );
}

export function totalBytes(job: DeliveryJob): number {
  return job.archives.reduce((sum, archive) => sum + archive.size, 0);
}

/** Bytes held for a job, from live progress while it runs. */
export function receivedBytes(job: DeliveryJob, progress: DeliveryProgress | null): number {
  return progress?.jobId === job.id ? progress.receivedBytes : job.receivedBytes;
}
