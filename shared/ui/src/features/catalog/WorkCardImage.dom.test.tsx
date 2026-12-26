// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { WorkCardImage } from "./WorkCardImage";

afterEach(cleanup);

it("keeps a picture in sight that has loaded, and waits for the next address after one fails", () => {
  const image = (urls: string[]) => (
    <PresentationProvider>
      <WorkCardImage code="RJ09000001" title="Sample" mainImageUrls={urls} thumbnailUrls={[]} />
    </PresentationProvider>
  );
  const state = () => screen.getByRole("img").parentElement!.className;
  const first = "https://img.example.test/a.webp";
  const second = "https://img.example.test/b.webp";
  const { rerender } = render(image([first, second]));
  expect(state()).toContain("loading");
  fireEvent.load(screen.getByRole("img"));
  expect(state()).toContain("loaded");

  // The same address in a new list is the same picture: it loads no second time.
  rerender(image([first, second]));
  expect(state()).toContain("loaded");

  fireEvent.error(screen.getByRole("img"));
  expect(screen.getByRole("img").getAttribute("src")).toBe(second);
  expect(state()).toContain("loading");
});
