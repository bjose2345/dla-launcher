import { useState, type ReactNode } from "react";

import type { WorkOnThisPc } from "../scanner/types";
import { AddonInstallDialog, type InstallSource } from "./AddonInstallDialog";
import type { AddonInstallQuestion, DeliveryGateway } from "./types";

/**
 * Installs a work from this PC or the Archive, asking first when it is an
 * add-on whose base is not installed and nothing installs it (ADR 0107).
 * "Install both" installs the base from where the question says, then the
 * work; the base's stopped download or waiting entry goes on rather than a
 * second one starting. A failed read of the question installs as before:
 * the install queues still hold an add-on to its base.
 */
export function useAddonInstall({
  workCode,
  workTitle,
  gateway,
  here,
  download,
  installHere,
}: {
  workCode: string;
  workTitle: string;
  gateway?: DeliveryGateway;
  /** What of this work is on this PC. */
  here?: WorkOnThisPc | null;
  /** Queues downloads, `first` before the work; true once queued. */
  download: (workCode: string, first?: string) => Promise<boolean>;
  /** Installs from this PC, this work's copy or its base's; true once added or queued. */
  installHere?: (target: WorkOnThisPc, thisWork: boolean) => Promise<boolean>;
}): { install: (source: InstallSource) => Promise<void>; asking: boolean; dialog: ReactNode } {
  const [asking, setAsking] = useState(false);
  const [open, setOpen] = useState<{ question: AddonInstallQuestion; source: InstallSource } | null>(null);

  const installWork = async (source: InstallSource) => {
    if (source === "archive") await download(workCode);
    else if (here && installHere) await installHere(here, true);
  };

  const installBoth = async (question: AddonInstallQuestion, source: InstallSource) => {
    const fromHere = question.baseSource === "this_pc" && question.baseOnThisPc && installHere;
    if (!fromHere && source === "archive") {
      await download(workCode, question.base.code);
      return;
    }
    const base = fromHere
      ? await installHere(question.baseOnThisPc!, false)
      : await download(question.base.code);
    if (base) await installWork(source);
  };

  // A page that cannot install from this PC gets the base where it can.
  const reachable = (question: AddonInstallQuestion): AddonInstallQuestion => (
    question.baseSource === "this_pc" && !(installHere && question.baseOnThisPc)
      ? { ...question, baseSource: question.baseAvailable ? "archive" : "nowhere" }
      : question
  );

  const install = async (source: InstallSource) => {
    if (!gateway?.readAddonInstallQuestion) {
      await installWork(source);
      return;
    }
    setAsking(true);
    const question = await gateway.readAddonInstallQuestion(workCode).catch(() => null);
    setAsking(false);
    if (question) setOpen({ question: reachable(question), source });
    else await installWork(source);
  };

  const dialog = open ? (
    <AddonInstallDialog
      question={open.question}
      addon={{ title: workTitle, source: open.source }}
      onCancel={() => setOpen(null)}
      onBoth={() => {
        setOpen(null);
        void installBoth(open.question, open.source);
      }}
    />
  ) : null;

  return { install, asking, dialog };
}
