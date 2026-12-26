// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { CatalogWork } from "../catalog/types";
import { AccountButton } from "./AccountButton";
import { DeliverySignInProvider } from "./DeliverySignInProvider";
import { patreonPageUrl } from "./deliveryText";
import { DownloadsPage } from "./DownloadsPage";
import { transferHistory } from "./transferHistory";
import type { DeliveryEvents, DeliveryGateway, DeliveryJob, DeliveryProgress, DeliveryView } from "./types";

afterEach(cleanup);

function job(id: string, workCode: string, status: DeliveryJob["status"], change: Partial<DeliveryJob> = {}): DeliveryJob {
  return {
    id,
    workCode,
    releaseDate: "2018-11-30",
    version: "",
    updateDate: "",
    archives: [{ fileName: `${workCode}.zip`, size: 1_000_000, sha256: "a".repeat(64), remotePath: null, complete: false }],
    installFolder: "/games",
    status,
    receivedBytes: status === "downloading" || status === "paused" ? 400_000 : 0,
    problem: null,
    detail: null,
    installationId: status === "installed" || status === "needs_review" ? `installation-${id}` : null,
    createdAt: "2026-10-08T09:00:00Z",
    updatedAt: "2026-10-08T09:00:00Z",
    ...change,
  };
}

function progress(jobId: string, phase: DeliveryProgress["phase"], receivedBytes = 400_000): DeliveryProgress {
  return { jobId, workCode: "RJ01000001", phase, receivedBytes, totalBytes: 1_000_000 };
}

function deliveryView(change: Partial<DeliveryView> = {}): DeliveryView {
  return { revision: 0, available: true, account: "demo", installFolder: "/games", jobs: [], progress: null, ...change };
}

function renderDownloads(
  view: DeliveryView,
  {
    pictures = {},
    corner = false,
    before,
  }: {
    pictures?: Record<string, string[]>;
    /** Also the top bar's account button, as the shell has it. */
    corner?: boolean;
    before?: (client: QueryClient) => void;
  } = {},
) {
  let events: DeliveryEvents | null = null;
  let current = view;
  const after = (change: (jobs: DeliveryJob[]) => DeliveryJob[]) => {
    current = { ...current, revision: current.revision + 1, jobs: change(current.jobs) };
    return Promise.resolve(current);
  };
  const gateway = {
    read: vi.fn(() => Promise.resolve(current)),
    subscribe: (next: DeliveryEvents) => {
      events = next;
      return () => undefined;
    },
    signIn: vi.fn(),
    signOut: vi.fn(),
    pause: vi.fn((id: string) => after((jobs) => jobs.map((each) => (each.id === id ? { ...each, status: "paused" } : each)))),
    resume: vi.fn((id: string) => after((jobs) => jobs.map((each) => (each.id === id ? { ...each, status: "queued" } : each)))),
    cancel: vi.fn((id: string) => after((jobs) => jobs.filter((each) => each.id !== id))),
    remove: vi.fn((id: string) => after((jobs) => jobs.filter((each) => each.id !== id))),
    chooseInstallFolder: vi.fn(),
  } as unknown as DeliveryGateway & Record<"pause" | "resume" | "cancel" | "remove", ReturnType<typeof vi.fn>>;
  const catalogGateway = {
    readWorks: vi.fn(async (codes: string[]) => codes.map((code) => ({
      code,
      title: `Title ${code}`,
      mainImageUrls: pictures[code] ?? [],
      thumbnailUrls: [],
    }) as unknown as CatalogWork)),
  };
  // What carries the cover's name at the moment the page is asked for.
  const named: Array<string | null> = [];
  const onOpenWork = vi.fn(() => {
    named.push(
      document.querySelector('[style*="view-transition-name"]')?.querySelector("img")?.getAttribute("alt") ?? null,
    );
  });
  const onOpenCatalog = vi.fn();
  const onOpenSettings = vi.fn();
  const onOpenExternal = vi.fn();
  // As the app has it: nothing is read again only because time passed.
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Number.POSITIVE_INFINITY } } });
  before?.(client);
  const page = (
    <DownloadsPage
      gateway={gateway}
      catalogGateway={catalogGateway}
      onOpenWork={onOpenWork}
      onOpenInstallation={() => undefined}
      onOpenCatalog={onOpenCatalog}
      onOpenSettings={onOpenSettings}
      onOpenExternal={onOpenExternal}
    />
  );
  const tree = (shown: boolean) => (
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <DeliverySignInProvider gateway={gateway}>
          {corner ? <div className="corner"><AccountButton gateway={gateway} /></div> : null}
          {shown ? page : null}
        </DeliverySignInProvider>
      </PresentationProvider>
    </QueryClientProvider>
  );
  const rendered = render(tree(true));
  return {
    gateway,
    onOpenWork,
    onOpenCatalog,
    onOpenSettings,
    onOpenExternal,
    named,
    leave: () => rendered.rerender(tree(false)),
    show: () => rendered.rerender(tree(true)),
    emit: (next: DeliveryView) => act(() => events!.onChange(next)),
    /** What the launcher shows changes without an event, as a Library review does. */
    quietly: (change: (jobs: DeliveryJob[]) => DeliveryJob[]) => {
      current = { ...current, jobs: change(current.jobs) };
    },
  };
}

const section = (name: string) => screen.getByRole("region", { name: new RegExp(`^${name}`) });
const titles = (within: HTMLElement) => [...within.querySelectorAll(".downloads-title")].map((title) => title.textContent);

describe("DownloadsPage signed out", () => {
  it("shows one sign whose Sign in opens the launcher's sign-in window, and nothing else", async () => {
    const { onOpenExternal } = renderDownloads(
      deliveryView({ account: null, jobs: [job("1", "RJ01000001", "paused")] }),
      { corner: true },
    );

    const sign = (await screen.findByRole("heading", { name: "Sign in to download" })).closest("section")!;
    expect(sign.textContent).toContain("Downloads from the Archive need an Elite account.");
    expect(screen.getAllByRole("button", { name: "Sign in" })).toHaveLength(1);
    expect(screen.queryByText("Title RJ01000001")).toBeNull();
    expect(screen.queryByText("/games")).toBeNull();
    expect(screen.queryByRole("button", { name: "Download settings" })).toBeNull();
    expect(document.body.textContent).not.toContain("Not signed in");

    fireEvent.click(within(sign).getByRole("button", { name: "Join on Patreon" }));
    expect(onOpenExternal).toHaveBeenCalledWith(patreonPageUrl);
    expect(sign.textContent).toContain("No Elite account yet?");

    fireEvent.click(within(sign).getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("dialog", { name: "Sign in to the Archive" })).toBeTruthy();
  });

  it("never has two Sign in in the document while the page opens", async () => {
    const counts: number[] = [];
    const watch = new MutationObserver(() => {
      counts.push(screen.queryAllByRole("button", { name: "Sign in" }).length);
    });
    onTestFinished(() => watch.disconnect());
    watch.observe(document.body, { childList: true, subtree: true });

    renderDownloads(deliveryView({ account: null }), { corner: true });
    await screen.findByRole("heading", { name: "Sign in to download" });
    await act(async () => undefined);

    expect(Math.max(...counts)).toBe(1);
  });

  it("gives the top bar its Sign in back once the page is left", async () => {
    const { leave } = renderDownloads(deliveryView({ account: null }), { corner: true });
    await screen.findByRole("heading", { name: "Sign in to download" });
    expect(document.querySelector(".corner button")).toBeNull();

    leave();

    expect(await within(document.querySelector(".corner") as HTMLElement).findByRole("button", { name: "Sign in" })).toBeTruthy();
  });

  it("shows no sign while a kept sign-in is restored at start, then the downloads once it is", async () => {
    const restoring = deliveryView({ account: null, pendingSignIn: "restoring", jobs: [job("1", "RJ01000001", "paused")] });
    const { emit } = renderDownloads(restoring, { corner: true });

    expect(await screen.findByText("Signing in…")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Sign in to download" })).toBeNull();
    expect(screen.queryByText("Title RJ01000001")).toBeNull();
    // The corner keeps its own, as everywhere else.
    expect(within(document.querySelector(".corner") as HTMLElement).getByRole("button", { name: "Sign in" })).toBeTruthy();

    await emit({ ...restoring, revision: 1, account: "demo", pendingSignIn: null });

    expect(await screen.findByText("Title RJ01000001")).toBeTruthy();
    expect(screen.queryByText("Signing in…")).toBeNull();
  });

  it("keeps the downloads, and says so, while a kept sign-in waits", async () => {
    renderDownloads(deliveryView({
      account: null,
      pendingSignIn: "retrying",
      jobs: [job("1", "RJ01000001", "paused"), job("2", "RJ01000002", "installed")],
    }));

    expect(await screen.findByText("Couldn't sign in right now. The launcher keeps trying.")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Sign in to download" })).toBeNull();
    expect(await screen.findByText("Title RJ01000001")).toBeTruthy();
    expect(screen.getByText("Title RJ01000002")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Download settings" })).toBeTruthy();
  });

  it("says when the build cannot download at all", async () => {
    renderDownloads(deliveryView({ available: false, account: null }));

    expect(await screen.findByText("Download from the Archive isn't available in this build.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign in" })).toBeNull();
  });
});

describe("DownloadsPage signed in", () => {
  it("shows the running download on top with its speed, the fastest, the time left and a graph", async () => {
    const start = Date.now() - 4_000;
    const { gateway } = renderDownloads(
      deliveryView({ jobs: [job("1", "RJ01000001", "downloading")], progress: progress("1", "receiving") }),
      {
        before: (client) => {
          for (let second = 0; second <= 4; second += 1) {
            transferHistory(client).record(progress("1", "receiving", second * 100_000), start + second * 1000);
          }
        },
      },
    );

    const panel = await screen.findByRole("region", { name: "Current download" });
    expect(await within(panel).findByRole("button", { name: "Title RJ01000001" })).toBeTruthy();
    expect(within(panel).getByText("Downloading 40%")).toBeTruthy();
    expect(within(panel).getByText("391 KiB of 977 KiB")).toBeTruthy();
    const stats = Object.fromEntries([...panel.querySelectorAll(".downloads-stats div")]
      .map((stat) => [stat.querySelector("dt")!.textContent, stat.querySelector("dd")!.textContent]));
    expect(stats.Now).toMatch(/KiB\/s$/);
    expect(stats.Fastest).toBe("97.7 KiB/s");
    expect(stats.Left).toBe("under a minute");
    const graph = panel.querySelector("svg.downloads-graph")!;
    expect(graph.getAttribute("aria-hidden")).toBe("true");
    expect(graph.querySelectorAll(".downloads-graph-line")).toHaveLength(1);
    expect(within(panel).getByRole("progressbar", { name: "Download of RJ01000001" }).getAttribute("aria-valuenow")).toBe("40");
    expect(screen.queryByRole("region", { name: /^Up next/ })).toBeNull();

    const pause = within(panel).getByRole("button", { name: "Pause" });
    expect(pause.getAttribute("title")).toBe("Pause");
    expect(pause.textContent).toBe("");
    expect(within(panel).getByRole("button", { name: "Cancel" }).getAttribute("title")).toBe("Cancel");
    fireEvent.click(pause);
    await waitFor(() => expect(gateway.pause).toHaveBeenCalledWith("1"));
    expect(await within(panel).findByRole("button", { name: "Resume" })).toBeTruthy();
  });

  it("keeps what was measured when the page is left and opened again", async () => {
    const start = Date.now() - 4_000;
    const { leave, show } = renderDownloads(
      deliveryView({ jobs: [job("1", "RJ01000001", "downloading")], progress: progress("1", "receiving") }),
      {
        corner: true,
        before: (client) => {
          for (let second = 0; second <= 4; second += 1) {
            transferHistory(client).record(progress("1", "receiving", second * 100_000), start + second * 1000);
          }
        },
      },
    );
    await screen.findByRole("region", { name: "Current download" });

    leave();
    expect(screen.queryByRole("region", { name: "Current download" })).toBeNull();
    show();

    const panel = await screen.findByRole("region", { name: "Current download" });
    expect(within(panel).getByText("97.7 KiB/s")).toBeTruthy();
    expect(panel.querySelectorAll(".downloads-graph-line")).toHaveLength(1);
  });

  it("uses the same panel without a graph while the files are found, checked or unpacked", async () => {
    const { emit } = renderDownloads(deliveryView({
      jobs: [job("1", "RJ01000001", "downloading")],
      progress: progress("1", "verifying"),
    }));

    const panel = await screen.findByRole("region", { name: "Current download" });
    expect(within(panel).getByText("Verifying the download…")).toBeTruthy();
    expect(panel.querySelector(".downloads-graph")).toBeNull();
    expect(within(panel).queryByText("Now")).toBeNull();
    expect(within(panel).getByRole("button", { name: "Pause" })).toBeTruthy();

    await emit(deliveryView({
      revision: 1,
      jobs: [job("1", "RJ01000001", "installing")],
      progress: { ...progress("1", "unpacking"), receivedBytes: 50, totalBytes: 100 },
    }));

    expect(await within(panel).findByText("Unpacking 50%")).toBeTruthy();
    expect(panel.querySelector(".downloads-graph")).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Pause" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Cancel" })).toBeNull();
  });

  it("shows the newest paused download on top with Resume when nothing runs", async () => {
    const { gateway } = renderDownloads(deliveryView({
      jobs: [
        job("old", "RJ01000001", "paused", { updatedAt: "2026-10-08T09:00:00Z" }),
        job("new", "RJ01000002", "paused", { updatedAt: "2026-10-09T09:00:00Z" }),
      ],
    }));

    const panel = await screen.findByRole("region", { name: "Current download" });
    expect(await within(panel).findByText("Title RJ01000002")).toBeTruthy();
    expect(within(panel).getByText("Paused at 40%")).toBeTruthy();
    expect(within(panel).getByText("391 KiB of 977 KiB")).toBeTruthy();
    expect(panel.querySelector(".downloads-graph")).toBeNull();
    expect(titles(section("Up next"))).toEqual(["Title RJ01000001"]);

    fireEvent.click(within(panel).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(gateway.resume).toHaveBeenCalledWith("new"));
  });

  it("lists what waits in the order it starts, then paused and stopped downloads, with their actions", async () => {
    renderDownloads(deliveryView({
      jobs: [
        job("run", "RJ01000001", "downloading"),
        job("second", "RJ01000003", "queued", { createdAt: "2026-10-09T09:00:00Z" }),
        job("first", "RJ01000002", "queued", { createdAt: "2026-10-08T09:00:00Z" }),
        job("paused", "RJ01000004", "paused"),
        job("failed", "RJ01000005", "failed", { problem: "disk_space" }),
      ],
      progress: progress("run", "receiving"),
    }));

    await screen.findByText("Title RJ01000003");
    const upNext = section("Up next");
    expect(within(upNext).getByRole("heading").textContent).toBe("Up next 4");
    expect(titles(upNext)).toEqual(["Title RJ01000002", "Title RJ01000003", "Title RJ01000004", "Title RJ01000005"]);
    const failed = upNext.querySelectorAll(".downloads-item")[3] as HTMLElement;
    expect(failed.textContent).toContain("Stopped: Not enough free space in the install folder.");
    expect(within(failed).getByRole("button", { name: "Try again" })).toBeTruthy();
    expect(within(failed).getByRole("button", { name: "Cancel" })).toBeTruthy();
    const paused = upNext.querySelectorAll(".downloads-item")[2] as HTMLElement;
    expect(within(paused).getByRole("button", { name: "Resume" })).toBeTruthy();
    const waiting = upNext.querySelectorAll(".downloads-item")[0] as HTMLElement;
    expect(within(waiting).getByText("Waiting to start…")).toBeTruthy();
    expect(within(waiting).getByRole("button", { name: "Pause" })).toBeTruthy();
  });

  it("lists finished downloads newest first, each with its way on and Remove", async () => {
    renderDownloads(deliveryView({
      jobs: [
        job("a", "RJ01000001", "installed", { updatedAt: "2026-10-08T09:00:00Z" }),
        job("c", "RJ01000003", "needs_review", { updatedAt: "2026-10-09T09:00:00Z" }),
      ],
    }));

    await screen.findByText("Title RJ01000003");
    const finished = section("Finished");
    expect(within(finished).getByRole("heading").textContent).toBe("Finished 2");
    expect(titles(finished)).toEqual(["Title RJ01000003", "Title RJ01000001"]);
    expect(within(finished).getAllByRole("button", { name: "Remove from list" })).toHaveLength(2);
    const library = within(finished).getByRole("button", { name: "Open in Library" });
    const row = library.closest(".downloads-item") as HTMLElement;
    expect(library.parentElement).toBe(within(row).getByRole("button", { name: "Remove from list" }).parentElement);
    expect(within(finished).getByRole("button", { name: "Set up" })).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Current download" })).toBeNull();
  });

  it("clears installed rows, and keeps the ones that need a review", async () => {
    const { gateway } = renderDownloads(deliveryView({
      jobs: [
        job("installed", "RJ01000001", "installed"),
        job("review", "RJ01000002", "needs_review"),
        job("failed", "RJ01000004", "failed", { problem: "unreachable" }),
        job("paused", "RJ01000005", "paused"),
      ],
    }));

    fireEvent.click(await screen.findByRole("button", { name: "Clear list" }));

    await waitFor(() => expect(titles(section("Finished"))).toEqual(["Title RJ01000002"]));
    expect(gateway.remove.mock.calls.map(([id]) => id)).toEqual(["installed"]);
    // Nothing is left for it to clear; the row keeps its own Remove.
    expect(screen.queryByRole("button", { name: "Clear list" })).toBeNull();
    expect(within(section("Finished")).getByRole("button", { name: "Remove from list" })).toBeTruthy();
    expect(within(section("Finished")).getByRole("button", { name: "Set up" })).toBeTruthy();
    // The titles stay while the list changes.
    expect(screen.getByText("Title RJ01000004")).toBeTruthy();
    expect(screen.getByText("Title RJ01000005")).toBeTruthy();
  });

  it("reads the list again when opened, so a row set up in the Library meanwhile shows installed", async () => {
    const { gateway, leave, show, quietly } = renderDownloads(deliveryView({
      jobs: [job("review", "RJ01000002", "needs_review", { detail: "the launcher could not tell which program starts this work" })],
    }));
    expect(await screen.findByRole("button", { name: "Set up" })).toBeTruthy();
    expect(within(section("Finished")).getByText(/It needs a review before Play\./)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Clear list" })).toBeNull();

    leave();
    quietly((jobs) => jobs.map((each) => ({ ...each, status: "installed", detail: null })));
    show();

    expect(await within(section("Finished")).findByText("Installed. It's in the Library.")).toBeTruthy();
    expect(within(section("Finished")).getByRole("button", { name: "Open in Library" })).toBeTruthy();
    expect(within(section("Finished")).queryByRole("button", { name: "Set up" })).toBeNull();
    expect(gateway.read).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole("button", { name: "Clear list" }));
    await waitFor(() => expect(gateway.remove).toHaveBeenCalledWith("review"));
    expect(screen.queryByRole("region", { name: /^Finished/ })).toBeNull();
  });

  it("says there is nothing yet, with a way to the Catalog", async () => {
    const { onOpenCatalog } = renderDownloads(deliveryView());

    expect(await screen.findByText(/^Nothing here yet\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Browse the Catalog" }));
    expect(onOpenCatalog).toHaveBeenCalled();
    expect(screen.queryByRole("region", { name: /^Up next/ })).toBeNull();
    expect(screen.queryByRole("region", { name: /^Finished/ })).toBeNull();
  });

  it("leaves the folder to Settings, opened by the gear", async () => {
    const { onOpenSettings } = renderDownloads(deliveryView());

    const gear = await screen.findByRole("button", { name: "Download settings" });
    expect(gear.getAttribute("title")).toBe("Download settings");
    expect(screen.queryByText("/games")).toBeNull();
    expect(screen.queryByRole("button", { name: "Change" })).toBeNull();
    fireEvent.click(gear);
    expect(onOpenSettings).toHaveBeenCalled();
  });
});

describe("DownloadsPage cancel question", () => {
  const question = () => screen.queryByRole("alertdialog", { name: "Cancel this download?" });

  it("asks before deleting what arrived, with Keep it first and Escape keeping it", async () => {
    const { gateway } = renderDownloads(deliveryView({
      jobs: [job("1", "RJ01000001", "downloading")],
      progress: progress("1", "receiving"),
    }));
    const panel = await screen.findByRole("region", { name: "Current download" });

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    const dialog = question()!;
    expect(dialog.textContent).toContain("What was downloaded so far will be deleted.");
    const keep = within(dialog).getByRole("button", { name: "Keep it" });
    await waitFor(() => expect(document.activeElement).toBe(keep));
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(question()).toBeNull();

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    fireEvent.click(within(question()!).getByRole("button", { name: "Keep it" }));
    expect(question()).toBeNull();
    expect(gateway.cancel).not.toHaveBeenCalled();

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    fireEvent.click(within(question()!).getByRole("button", { name: "Cancel download" }));
    await waitFor(() => expect(gateway.cancel).toHaveBeenCalledWith("1"));
    expect(question()).toBeNull();
  });

  it("drops a cancelled download from the page at once: no row, no count, nothing finished", async () => {
    const { gateway, emit } = renderDownloads(deliveryView({
      jobs: [
        job("installed", "RJ01000001", "installed"),
        job("waiting", "RJ01000002", "queued"),
        job("paused", "RJ01000003", "paused", { receivedBytes: 5_000 }),
      ],
    }));
    const panel = await screen.findByRole("region", { name: "Current download" });
    const [waiting] = [...section("Up next").querySelectorAll<HTMLElement>(".downloads-item")];

    fireEvent.click(within(waiting!).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByText("Title RJ01000002")).toBeNull());
    expect(gateway.cancel).toHaveBeenCalledWith("waiting");
    expect(within(section("Finished")).getByRole("heading").textContent).toBe("Finished 1");

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    fireEvent.click(within(question()!).getByRole("button", { name: "Cancel download" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Current download" })).toBeNull());
    expect(screen.queryByText("Title RJ01000003")).toBeNull();
    expect(screen.queryByRole("region", { name: "Up next" })).toBeNull();
    expect(titles(section("Finished"))).toEqual(["Title RJ01000001"]);

    // A download cancelled while it runs leaves through the next change.
    await emit(deliveryView({ revision: 9, jobs: [job("installed", "RJ01000001", "installed"), job("run", "RJ01000004", "downloading")] }));
    await screen.findByText("Title RJ01000004");
    await emit(deliveryView({ revision: 10, jobs: [job("installed", "RJ01000001", "installed")] }));
    await waitFor(() => expect(screen.queryByText("Title RJ01000004")).toBeNull());
    expect(within(section("Finished")).getByRole("heading").textContent).toBe("Finished 1");
  });

  it("keeps the download and says why when its files cannot be deleted", async () => {
    const { gateway } = renderDownloads(deliveryView({ jobs: [job("waiting", "RJ01000002", "queued")] }));
    gateway.cancel.mockRejectedValueOnce({ problem: "install_folder", detail: "a file is in use" });
    const [waiting] = [...(await screen.findAllByText("Title RJ01000002"))].map((title) => title.closest<HTMLElement>(".downloads-item, .downloads-current"));

    fireEvent.click(within(waiting!).getByRole("button", { name: "Cancel" }));

    expect((await screen.findByRole("alert")).textContent).toContain("The install folder can't be used.");
    expect(screen.getByText("Title RJ01000002")).toBeTruthy();
  });

  it("asks the same from a row, and cancels at once what has received nothing", async () => {
    const { gateway } = renderDownloads(deliveryView({
      jobs: [
        job("run", "RJ01000001", "downloading"),
        job("waiting", "RJ01000002", "queued"),
        job("failed", "RJ01000003", "failed", { problem: "unreachable", receivedBytes: 5_000 }),
      ],
      progress: progress("run", "receiving"),
    }));
    await screen.findByText("Title RJ01000003");
    const [waiting, failed] = [...section("Up next").querySelectorAll<HTMLElement>(".downloads-item")];

    fireEvent.click(within(waiting!).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(gateway.cancel).toHaveBeenCalledWith("waiting"));
    expect(question()).toBeNull();

    fireEvent.click(within(failed!).getByRole("button", { name: "Cancel" }));
    expect(question()).toBeTruthy();
    fireEvent.click(within(question()!).getByRole("button", { name: "Cancel download" }));
    await waitFor(() => expect(gateway.cancel).toHaveBeenCalledWith("failed"));
  });

  it("closes without cancelling when the download changes meanwhile", async () => {
    const paused = deliveryView({ jobs: [job("1", "RJ01000001", "paused")] });
    const { gateway, emit } = renderDownloads(paused);
    const panel = await screen.findByRole("region", { name: "Current download" });

    fireEvent.click(within(panel).getByRole("button", { name: "Cancel" }));
    expect(question()).toBeTruthy();
    await emit({ ...paused, revision: 1, jobs: [job("1", "RJ01000001", "downloading")] });

    await waitFor(() => expect(question()).toBeNull());
    expect(gateway.cancel).not.toHaveBeenCalled();
  });
});

describe("DownloadsPage covers", () => {
  it("opens the work from its title with that row's cover named", async () => {
    const { onOpenWork, named } = renderDownloads(
      deliveryView({ jobs: [job("1", "RJ01000001", "installed"), job("2", "RJ01000002", "downloading")] }),
      { pictures: { RJ01000001: ["https://img.example/1.jpg"], RJ01000002: ["https://img.example/2.jpg"] } },
    );

    const title = await screen.findByRole("button", { name: "Title RJ01000001" });
    // A row shows two lines of a long title; the whole of it is the tooltip.
    expect(title.getAttribute("title")).toBe("Title RJ01000001");
    expect(await screen.findByAltText("Title RJ01000001")).toBeTruthy();
    fireEvent.click(title);
    fireEvent.click(screen.getByRole("button", { name: "Title RJ01000002" }));

    expect(onOpenWork.mock.calls).toEqual([["RJ01000001"], ["RJ01000002"]]);
    expect(named).toEqual(["Title RJ01000001", "Title RJ01000002"]);
  });

  it("opens the work from the cover too, which the keyboard and screen readers pass over", async () => {
    const { onOpenWork } = renderDownloads(
      deliveryView({ jobs: [job("1", "RJ01000001", "paused")] }),
      { pictures: { RJ01000001: ["https://img.example/1.jpg"] } },
    );

    const cover = (await screen.findByAltText("Title RJ01000001")).closest("button")!;
    expect(cover.closest(".downloads-current")).toBeTruthy();
    expect(cover.getAttribute("aria-hidden")).toBe("true");
    expect(cover.tabIndex).toBe(-1);
    fireEvent.click(cover);

    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
  });

  it("shows the no-cover picture for a work without one and names nothing when it opens", async () => {
    const { onOpenWork, named } = renderDownloads(deliveryView({ jobs: [job("1", "RJ01000001", "installed")] }));

    fireEvent.click(await screen.findByRole("button", { name: "Title RJ01000001" }));

    expect(document.querySelector(".downloads-cover .work-card-image-missing")).toBeTruthy();
    expect(onOpenWork).toHaveBeenCalledWith("RJ01000001");
    expect(named).toEqual([null]);
  });
});
