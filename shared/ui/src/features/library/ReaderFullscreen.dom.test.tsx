// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { openPdfDocument } from "./pdfDocument";
import { ReaderOverlay } from "./ReaderOverlay";
import { ReaderProvider, useReader } from "./ReaderProvider";
import type { LibraryGateway, MediaSession } from "./types";

vi.mock("./pdfDocument", () => ({ openPdfDocument: vi.fn() }));

let fullscreenElement: Element | null = null;
const requestFullscreen = vi.fn(async function request(this: Element) {
  fullscreenElement = this;
  document.dispatchEvent(new Event("fullscreenchange"));
});
const exitFullscreen = vi.fn(async () => {
  fullscreenElement = null;
  document.dispatchEvent(new Event("fullscreenchange"));
});

beforeEach(() => {
  fullscreenElement = null;
  requestFullscreen.mockClear();
  exitFullscreen.mockClear();
  Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => fullscreenElement });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exitFullscreen });
  Object.defineProperty(HTMLElement.prototype, "requestFullscreen", { configurable: true, value: requestFullscreen });
  vi.mocked(openPdfDocument).mockResolvedValue({
    pageCount: 3,
    pageSize: () => Promise.resolve({ width: 595, height: 842 }),
    render: () => Promise.resolve(document.createElement("canvas")),
    destroy: () => undefined,
  });
});

afterEach(() => {
  cleanup();
  for (const name of ["fullscreenEnabled", "fullscreenElement", "exitFullscreen"]) Reflect.deleteProperty(document, name);
  Reflect.deleteProperty(HTMLElement.prototype, "requestFullscreen");
  window.localStorage.clear();
});

const PAGES = [
  { name: "the picture viewer", action: "read_images", openIn: "viewer", settings: "View", panel: "View settings" },
  { name: "the comic reader", action: "read_images", openIn: "reader", settings: "Reading", panel: "Reading settings" },
  { name: "the PDF reader", action: "open_document", openIn: "viewer", settings: "Reading", panel: "Reading settings" },
] as const;

describe.each(PAGES)("$name in the window's full screen", (page) => {
  it("enters with its button and leaves with it, with F and with Escape, and stays open", async () => {
    const own = appWindow();
    const { gateway, overlay } = await openPage(page, own);
    const waysOut = [
      () => click(screen.getByRole("button", { name: "Exit fullscreen" })),
      () => press("f"),
      () => press("Escape"),
    ];
    for (const [index, wayOut] of waysOut.entries()) {
      await click(screen.getByRole("button", { name: "Fullscreen" }));
      expect(own.isFull()).toBe(true);
      expect(overlay.dataset.fullscreen).toBe("");

      await wayOut();
      expect(own.giveBack).toHaveBeenCalledTimes(index + 1);
      expect(overlay.dataset.fullscreen).toBeUndefined();
      expect(overlay.isConnected).toBe(true);
    }
    expect(requestFullscreen).not.toHaveBeenCalled();
    expect(gateway.closeMediaSession).not.toHaveBeenCalled();
  });

  it("closes an open panel, then full screen, then itself with Escape", async () => {
    const own = appWindow();
    const { gateway, overlay } = await openPage(page, own);
    await press("f");
    await click(screen.getByRole("button", { name: page.settings }));
    expect(screen.getByRole("region", { name: page.panel })).toBeTruthy();

    await press("Escape");
    expect(screen.queryByRole("region", { name: page.panel })).toBeNull();
    expect(own.isFull()).toBe(true);

    await press("Escape");
    expect(own.isFull()).toBe(false);
    expect(overlay.isConnected).toBe(true);

    await press("Escape");
    expect(gateway.closeMediaSession).toHaveBeenCalledWith("session-1");
    await waitFor(() => expect(overlay.isConnected).toBe(false));
  });

  it("gives the window back when it closes while full screen", async () => {
    const own = appWindow();
    const { overlay } = await openPage(page, own);
    await press("f");
    await click(within(overlay).getByRole("button", { name: "Back to Library" }));
    await waitFor(() => expect(overlay.isConnected).toBe(false));
    expect(own.giveBack).toHaveBeenCalledTimes(1);
    expect(document.querySelector("[data-fullscreen]")).toBeNull();
  });

  it("follows a window that left full screen by other means", async () => {
    const own = appWindow();
    const { overlay } = await openPage(page, own);
    await press("f");
    await own.leaveByOtherMeans();
    expect(overlay.dataset.fullscreen).toBeUndefined();
    expect(screen.getByRole("button", { name: "Fullscreen" })).toBeTruthy();
  });

  it("uses the page's own full screen where the gateway has no window for it", async () => {
    const { gateway, overlay } = await openPage(page);
    await click(screen.getByRole("button", { name: "Fullscreen" }));
    expect(fullscreenElement).toBe(overlay);
    expect(overlay.dataset.fullscreen).toBeUndefined();
    await click(screen.getByRole("button", { name: "Exit fullscreen" }));
    expect(fullscreenElement).toBeNull();

    await press("f");
    await press("Escape");
    expect(fullscreenElement).toBeNull();
    expect(gateway.closeMediaSession).not.toHaveBeenCalled();

    await press("f");
    await click(within(overlay).getByRole("button", { name: "Back to Library" }));
    await waitFor(() => expect(overlay.isConnected).toBe(false));
    expect(fullscreenElement).toBeNull();
  });
});

describe("An image set in full screen", () => {
  it("has the way out in the gallery too", async () => {
    const own = appWindow();
    await openPage(PAGES[0], own);
    await press("f");
    await press("g");
    expect(screen.getByRole("navigation", { name: "Folders" })).toBeTruthy();
    expect(own.isFull()).toBe(true);
    await click(screen.getByRole("button", { name: "Exit fullscreen" }));
    expect(own.isFull()).toBe(false);
    expect(screen.getByRole("navigation", { name: "Folders" })).toBeTruthy();
  });

  it("stays full screen while it moves to the comic reader and back", async () => {
    const own = appWindow();
    const { overlay } = await openPage(PAGES[0], own);
    await press("f");
    await click(screen.getByRole("button", { name: "View" }));
    await click(screen.getByRole("button", { name: "Comic reader" }));
    await screen.findByRole("button", { name: "Reading" });
    expect(own.isFull()).toBe(true);
    expect(overlay.dataset.fullscreen).toBe("");
    await click(screen.getByRole("button", { name: "Reading" }));
    await click(screen.getByRole("button", { name: "CG viewer" }));
    await screen.findByRole("button", { name: "View" });
    expect(own.enter).toHaveBeenCalledTimes(1);
    expect(own.giveBack).not.toHaveBeenCalled();
  });

  it("gives the window back when something opens outside the reader", async () => {
    const own = appWindow();
    await openPage(PAGES[0], own);
    await press("f");
    await act(async () => screen.getByRole("button", { name: "Open test work" }).focus());
    expect(own.isFull()).toBe(false);
  });
});

function appWindow() {
  let left: (() => void) | null = null;
  const giveBack = vi.fn(async () => {
    left = null;
  });
  const enter = vi.fn(async (onLeft: () => void) => {
    left = onLeft;
    return giveBack;
  });
  return { enter, giveBack, isFull: () => left !== null, leaveByOtherMeans: () => act(async () => left?.()) };
}

async function click(element: HTMLElement) {
  await act(async () => {
    fireEvent.click(element);
  });
}

async function press(key: string) {
  await act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key });
  });
}

async function openPage(page: (typeof PAGES)[number], own?: ReturnType<typeof appWindow>) {
  window.localStorage.setItem("dla-launcher:images:v1:installation-1", JSON.stringify({ openIn: page.openIn }));
  const opened = session(page.action);
  const gateway = {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    closeMediaSession: vi.fn().mockResolvedValue(opened),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    readInstallation: vi.fn().mockResolvedValue(null),
    readOwnWorkDetails: vi.fn().mockResolvedValue(null),
    mediaAssetUrl: vi.fn((id: string, ordinal: number) => `dla-media://localhost/${id}%2F${ordinal}`),
    mediaThumbnailUrl: vi.fn((id: string, ordinal: number) => `dla-media://localhost/${id}%2F${ordinal}?thumbnail`),
    enterWindowFullscreen: own?.enter,
  };
  // The reader lies inside the app's frame, which the player pages mark.
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <ReaderProvider gateway={gateway}>
            <div className="app-frame">
              <OpenWork />
              <ReaderOverlay gateway={gateway as unknown as LibraryGateway} />
            </div>
          </ReaderProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  await click(screen.getByRole("button", { name: "Open test work" }));
  const overlay = await screen.findByRole("dialog");
  await screen.findByRole("button", { name: page.settings });
  await waitFor(() => expect(overlay.querySelector(".reader")).toBe(document.activeElement));
  return { gateway, overlay };
}

function OpenWork() {
  const reader = useReader();
  return <button type="button" onClick={() => void reader.open("installation-1")}>Open test work</button>;
}

function session(action: "read_images" | "open_document"): MediaSession {
  const files = action === "read_images" ? ["Set/a/01.png", "Set/a/02.png", "Set/b/01.png"] : ["book.pdf"];
  return {
    id: "session-1",
    kind: "work",
    installationId: "installation-1",
    action,
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: files.map((relativePath, ordinal) => ({
      ordinal,
      installationId: "installation-1",
      workCode: null,
      relativePath,
      mediaType: action === "read_images" ? "image" : "pdf",
      sizeBytes: 128,
      discNumber: null,
      trackNumber: null,
      bonus: false,
    })),
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-08-15T00:00:00Z" },
    openedAt: "2026-08-15T00:00:00Z",
    updatedAt: "2026-08-15T00:00:00Z",
    endedAt: null,
    error: null,
  };
}
