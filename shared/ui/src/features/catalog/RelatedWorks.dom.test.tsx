// @vitest-environment jsdom

import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { RelatedWorks } from "./RelatedWorks";
import type { CatalogRelatedWork } from "./types";

afterEach(cleanup);

function related(code: string, relationTypeCode: string, direction: CatalogRelatedWork["direction"]): CatalogRelatedWork {
  return {
    code,
    title: `Work ${code}`,
    titleEnglish: "",
    relationTypeCode,
    relationTypeLabel: relationTypeCode,
    direction,
    thumbnailUrls: [],
  };
}

describe("RelatedWorks", () => {
  it("marks every related work the Library has installed, by any relation", () => {
    render(
      <PresentationProvider>
        <RelatedWorks
          works={[
            related("RJ09000001", "dlc", "parent"),
            related("RJ09000003", "dlc", "sibling"),
            related("RJ09000004", "bonus", "sibling"),
          ]}
          installed={new Set(["rj09000001", "rj09000004"])}
          onOpenWork={() => undefined}
        />
      </PresentationProvider>,
    );

    const card = (code: string) => screen.getByText(code).closest("button")!;
    expect(within(card("RJ09000001")).getByText("Installed")).toBeTruthy();
    expect(within(card("RJ09000004")).getByText("Installed")).toBeTruthy();
    expect(within(card("RJ09000003")).queryByText("Installed")).toBeNull();
  });

  it("marks nothing without an answer from the Library", () => {
    render(
      <PresentationProvider>
        <RelatedWorks works={[related("RJ09000001", "dlc", "parent")]} onOpenWork={() => undefined} />
      </PresentationProvider>,
    );

    expect(screen.queryByText("Installed")).toBeNull();
  });
});
