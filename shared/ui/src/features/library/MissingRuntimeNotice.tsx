import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Download, LoaderCircle } from "lucide-react";

import { formatByteSize } from "../../formatByteSize";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { GameRuntime, LibraryGateway } from "./types";

const names: Record<GameRuntime, string> = {
  rpg_maker_xp: "RPG Maker XP",
  rpg_maker_vx: "RPG Maker VX",
  rpg_maker_vx_ace: "RPG Maker VX Ace",
};

/**
 * Says that a game needs a runtime the system lacks, before the player
 * meets the game's own message box, and installs it when asked. Draws
 * nothing for a game that lacks none.
 */
export function MissingRuntimeNotice({
  installationId,
  gateway,
}: {
  installationId: string;
  gateway: Pick<LibraryGateway, "readMissingRuntime" | "installMissingRuntime">;
}) {
  const { t, locale } = usePresentation();
  const queryClient = useQueryClient();
  const queryKey = ["library", "runtime", installationId] as const;
  // Read again each time the page shows: the player may have installed it
  // by hand meanwhile.
  const missing = useQuery({
    queryKey,
    queryFn: () => gateway.readMissingRuntime!(installationId),
    enabled: Boolean(gateway.readMissingRuntime),
    staleTime: 0,
  });
  const install = useMutation({
    mutationFn: () => gateway.installMissingRuntime!(installationId),
    onSuccess: (left) => queryClient.setQueryData(queryKey, left),
  });

  const runtime = missing.data;
  if (!runtime) return null;
  return (
    <div className="runtime-notice" role="status">
      <AlertTriangle aria-hidden="true" />
      <div>
        <strong>{t("runtime.missing.title", { name: names[runtime.runtime] })}</strong>
        <p>{t("runtime.missing.help", { size: formatByteSize(runtime.downloadBytes, locale) })}</p>
        {install.error ? (
          <p className="runtime-notice-problem" role="alert">
            {t("common.requestFailed", { error: String(install.error) })}
          </p>
        ) : null}
      </div>
      {gateway.installMissingRuntime ? (
        <button className="app-button" type="button" disabled={install.isPending} onClick={() => install.mutate()}>
          {install.isPending
            ? <LoaderCircle className="app-spin" aria-hidden="true" />
            : <Download aria-hidden="true" />}
          {t(install.isPending ? "runtime.missing.installing" : "runtime.missing.install")}
        </button>
      ) : null}
    </div>
  );
}
