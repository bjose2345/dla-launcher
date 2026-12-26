// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { TranslatedWorksProvider } from "../translation/TranslatedWorks";
import type { TranslationGateway } from "../translation/types";
import { LibraryCoverFlags } from "./LibraryCoverFlags";

afterEach(() => {
  cleanup();
});

describe("LibraryCoverFlags", () => {
  it("puts EN beside what the work is when the Archive has a translation", async () => {
    const gateway = {
      translatedWorks: vi.fn().mockResolvedValue({ RJ000112: "2026-11-03T10:50:49Z" }),
    } as unknown as TranslationGateway;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { container } = render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <TranslatedWorksProvider gateway={gateway}>
            <LibraryCoverFlags kind="apps" code="RJ000112" />
            <LibraryCoverFlags kind="apps" code="RJ01" />
          </TranslatedWorksProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );

    await screen.findByText("EN");
    const [translated, untranslated] = Array.from(container.querySelectorAll(".library-cover-flags"));
    expect(Array.from(translated!.children, (flag) => flag.textContent)).toEqual(["Apps", "EN"]);
    expect(untranslated!.children).toHaveLength(1);
  });

  it("checks an add-on that is in its game, in words too", () => {
    render(
      <PresentationProvider>
        <LibraryCoverFlags kind="apps" code={null} addonType="patch" inGame />
      </PresentationProvider>,
    );
    expect(screen.getByRole("img", { name: "Patch, installed" })).toBeTruthy();
  });

  it.each([
    ["other", "dlc", "DLC"],
    ["other", "patch", "Patch"],
    ["other", "live2d_patch", "Live2D patch"],
    ["other", "ai_translation", "AI translation"],
    ["other", undefined, "Unknown content"],
    ["audio", "dlc", "DLC"],
    ["images", "dlc", "DLC"],
    ["apps", "patch", "Patch"],
    ["audio", undefined, "Audio"],
  ] as const)("says what a work of kind %s and add-on type %s is: %s", (kind, addonType, says) => {
    const { container } = render(
      <PresentationProvider><LibraryCoverFlags kind={kind} code={null} addonType={addonType} /></PresentationProvider>,
    );
    const tag = container.querySelector(".library-flag")!;
    expect(tag.textContent).toBe(says);
    expect(tag.classList.contains("relation-tinted")).toBe(addonType !== undefined);
  });
});
