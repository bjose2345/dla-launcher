// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { Installation } from "../library/types";
import type { ScanInstallGateway, UpdateOnThisPc } from "../scanner/types";
import { DeliverySignInProvider } from "./DeliverySignInProvider";
import { GameUpdateNotice } from "./GameUpdateNotice";
import type { DeliveryGateway, DeliveryJob, DeliveryView } from "./types";

afterEach(() => {
  cleanup();
});

const installation = {
  rootPath: "/games/.dla-downloads/RJ00000107",
  detection: {
    packageInspection: {
      catalogRelease: { romPosition: 0, romCount: 2, name: "x.zip", version: "1.11", updateDate: "2026-11-12" },
    },
  },
} as unknown as Installation;
const latest = { date: "2026-12-01", version: "1.12" };

function view(overrides: Partial<DeliveryView> = {}): DeliveryView {
  return { revision: 1, available: true, account: "dla-user", installFolder: "/games", jobs: [], progress: null, ...overrides };
}

function gateways(delivery: DeliveryView) {
  return {
    library: {
      readInstallation: vi.fn().mockResolvedValue(installation),
      readPreparedPackage: vi.fn().mockResolvedValue({ installationId: "installation-1" }),
    },
    delivery: {
      read: vi.fn().mockResolvedValue(delivery),
      subscribe: vi.fn().mockReturnValue(() => undefined),
      signIn: vi.fn().mockResolvedValue({ ...delivery, account: "dla-user", revision: 2 }),
      updateInstallation: vi.fn().mockResolvedValue({ ...delivery, revision: 3 }),
    } as unknown as DeliveryGateway,
  };
}

function Providers({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={client}>
      <PresentationProvider>{children}</PresentationProvider>
    </QueryClientProvider>
  );
}

const archiveOnThisPc: UpdateOnThisPc = {
  sessionId: "session-1",
  key: "package:entry:new",
  name: "RJ00000107 new.zip",
  folder: "/home/user/My Works",
  release: { day: "2026-12-01", version: "1.12" },
};

function scanner(found: UpdateOnThisPc | null) {
  const view = { revision: 1, installFolder: null, installs: [] };
  return {
    readInstalls: vi.fn().mockResolvedValue(view),
    subscribeInstalls: vi.fn().mockResolvedValue(() => undefined),
    findUpdateOnThisPc: vi.fn().mockResolvedValue(found),
    updateFromFinding: vi.fn().mockResolvedValue({ ...view, revision: 2 }),
  } as unknown as ScanInstallGateway;
}

function renderNotice(
  gateway: ReturnType<typeof gateways>,
  newest: typeof latest | null = latest,
  showsProgress = false,
  onThisPc: { installs?: ScanInstallGateway; onFindOnThisPc?: () => void } = {},
) {
  return render(
    <Providers>
      <DeliverySignInProvider gateway={gateway.delivery}>
        <GameUpdateNotice
          installationId="installation-1"
          workCode="RJ00000107"
          latest={newest}
          downloadBytes={1503238553}
          showsProgress={showsProgress}
          installs={onThisPc.installs}
          onFindOnThisPc={onThisPc.onFindOnThisPc}
          gateway={gateway.library}
          deliveryGateway={gateway.delivery}
        />
      </DeliverySignInProvider>
    </Providers>,
  );
}

describe("GameUpdateNotice", () => {
  const updateWindow = () => screen.getByRole("dialog", { name: "Update to version 1.12" });
  const confirm = () => fireEvent.click(within(updateWindow()).getByRole("button", { name: "Update" }));

  it("says a newer version is out and updates from the Archive after saying what is kept", async () => {
    const gateway = gateways(view());
    renderNotice(gateway);

    expect(await screen.findByText("Version 1.12 is out")).toBeTruthy();
    expect(screen.getByText(/You have 1\.11\. The new one came out /)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Update" }));

    const question = updateWindow();
    expect(question.textContent).toContain("You have 1.11.");
    expect(within(question).getByRole("button", { name: /The Archive.*Downloads 1\.4 GiB with your Elite account\./ }))
      .toHaveProperty("ariaPressed", "true");
    expect(question.textContent).toContain("Your saves, backed up first");
    expect(question.textContent).toContain("The version you have now (1.11)");
    expect(screen.getByRole("radio", { name: "Keep it until I delete it" })).toHaveProperty("checked", true);
    expect(gateway.delivery.updateInstallation).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("radio", { name: "Delete it once the new version is in place" }));
    confirm();

    await waitFor(() => expect(gateway.delivery.updateInstallation).toHaveBeenCalledWith("installation-1", false));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("keeps the window open and says why when the update could not start", async () => {
    const gateway = gateways(view());
    vi.mocked(gateway.delivery.updateInstallation!).mockRejectedValue({
      problem: "not_in_archive",
      detail: "the Archive has no newer release of this work",
    });
    renderNotice(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Update" }));
    confirm();

    expect((await screen.findByRole("alert")).textContent).toContain("no newer release");
    expect(gateway.delivery.updateInstallation).toHaveBeenCalledWith("installation-1", true);
    expect(updateWindow()).toBeTruthy();
  });

  it("draws nothing without a newer release, while a job for the work runs, or where the Archive cannot be reached", async () => {
    const none = gateways(view());
    const first = renderNotice(none, { date: "2026-11-12", version: "1.11" });
    await waitFor(() => expect(none.library.readInstallation).toHaveBeenCalled());
    expect(first.container.textContent).toBe("");
    first.unmount();

    const running = gateways(view({
      jobs: [{ id: "job", workCode: "RJ00000107", status: "downloading" } as unknown as DeliveryJob],
    }));
    const second = renderNotice(running);
    await waitFor(() => expect(running.library.readInstallation).toHaveBeenCalled());
    expect(second.container.textContent).toBe("");
    second.unmount();

    const unreachable = gateways(view({ available: false }));
    const third = renderNotice(unreachable);
    await waitFor(() => expect(unreachable.library.readInstallation).toHaveBeenCalled());
    expect(third.container.textContent).toBe("");
  });

  it("updates from an archive on this computer without asking for an account", async () => {
    const gateway = gateways(view({ account: null }));
    const installs = scanner(archiveOnThisPc);
    renderNotice(gateway, latest, false, { installs });

    await waitFor(() => expect(installs.findUpdateOnThisPc).toHaveBeenCalledWith("installation-1"));
    fireEvent.click(await screen.findByRole("button", { name: "Update" }));

    const question = updateWindow();
    expect(within(question).getByRole("button", {
      name: /This PC.*RJ00000107 new\.zip in My Works\. The file stays where it is\./,
    })).toHaveProperty("ariaPressed", "true");
    expect(within(question).getByRole("button", { name: /Sign in to the Archive/ }))
      .toHaveProperty("ariaPressed", "false");
    confirm();

    await waitFor(() => expect(installs.updateFromFinding).toHaveBeenCalledWith("session-1", "package:entry:new", true));
    expect(gateway.delivery.updateInstallation).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("offers a scan of this computer, and the sign-in, when the new version is not at hand", async () => {
    const gateway = gateways(view({ account: null }));
    const installs = scanner(null);
    const onFindOnThisPc = vi.fn();
    renderNotice(gateway, latest, false, { installs, onFindOnThisPc });

    await waitFor(() => expect(installs.findUpdateOnThisPc).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "Update" }));

    const question = updateWindow();
    expect(within(question).getByRole("button", { name: /Sign in to the Archive.*Downloads it with your Elite account/ }))
      .toBeTruthy();
    fireEvent.click(within(question).getByRole("button", { name: /Find it on this PC.*Scans your folder/ }));

    expect(onFindOnThisPc).toHaveBeenCalled();
    expect(gateway.delivery.updateInstallation).not.toHaveBeenCalled();
  });

  it("signs in through the launcher's one sign-in window, then downloads as answered", async () => {
    const gateway = gateways(view({ account: null }));
    renderNotice(gateway);

    fireEvent.click(await screen.findByRole("button", { name: "Update" }));
    fireEvent.click(screen.getByRole("radio", { name: "Delete it once the new version is in place" }));
    confirm();

    const signIn = await screen.findByRole("dialog", { name: "Sign in to the Archive" });
    expect(screen.getAllByRole("dialog", { name: "Sign in to the Archive" })).toHaveLength(1);
    fireEvent.change(within(signIn).getByLabelText("Username"), { target: { value: "dla-user" } });
    fireEvent.change(within(signIn).getByLabelText("Password"), { target: { value: "correct-horse-7319" } });
    fireEvent.click(within(signIn).getByRole("button", { name: "Sign in" }));

    await waitFor(() => expect(gateway.delivery.updateInstallation).toHaveBeenCalledWith("installation-1", false));
    expect(gateway.delivery.signIn).toHaveBeenCalledWith("dla-user", "correct-horse-7319", false);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("downloads for someone signed in, and still offers a scan of this computer", async () => {
    const gateway = gateways(view());
    const onFindOnThisPc = vi.fn();
    renderNotice(gateway, latest, false, { installs: scanner(null), onFindOnThisPc });

    fireEvent.click(await screen.findByRole("button", { name: "Update" }));
    const question = updateWindow();
    expect(within(question).getByRole("button", { name: /The Archive/ })).toHaveProperty("ariaPressed", "true");
    fireEvent.click(within(question).getByRole("button", { name: /Find it on this PC/ }));

    expect(onFindOnThisPc).toHaveBeenCalled();
  });

  it("says how an update under way stands where no download box is beside it", async () => {
    const running = gateways(view({
      jobs: [{
        id: "job",
        workCode: "RJ00000107",
        status: "installing",
        archives: [],
        receivedBytes: 0,
        createdAt: "2026-12-02T10:00:00Z",
      } as unknown as DeliveryJob],
    }));
    renderNotice(running, latest, true);

    expect(await screen.findByText("Updating to version 1.12")).toBeTruthy();
    expect(screen.getByRole("status").textContent).toContain("Installing");
    expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
  });
});
