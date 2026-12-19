// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { TriStateSlider } from "./TriStateSlider";

const zoneOffset = 40;
const chosenWidth = 96;
const iconWidth = 28;

function layout(element: HTMLElement) {
  const zones = [...(element.parentElement?.querySelectorAll('[role="radio"]') ?? [])];
  const place = zones.indexOf(element);
  return {
    left: place * zoneOffset,
    width: element.getAttribute("aria-checked") === "true" ? chosenWidth : iconWidth,
  };
}

const original = {
  left: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetLeft"),
  width: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth"),
};

beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "offsetLeft", {
    configurable: true,
    get(this: HTMLElement) {
      return layout(this).left;
    },
  });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return layout(this).width;
    },
  });
});

afterEach(() => {
  cleanup();
  if (original.left) Object.defineProperty(HTMLElement.prototype, "offsetLeft", original.left);
  if (original.width) Object.defineProperty(HTMLElement.prototype, "offsetWidth", original.width);
});

describe("TriStateSlider", () => {
  it("puts the thumb behind the chosen zone and follows it to another", () => {
    const slider = (value: "without" | "any" | "with") => (
      <TriStateSlider
        label="DRM"
        value={value}
        onChange={() => undefined}
        stateLabels={["DRM-free", "Any", "Has DRM"]}
        accent="warning"
        negAccent="success"
      />
    );
    const view = render(slider("any"));
    const thumb = view.container.querySelector<HTMLElement>(".search-tri-state-thumb")!;
    expect([thumb.style.left, thumb.style.width]).toEqual(["40px", "96px"]);

    view.rerender(slider("with"));
    expect([thumb.style.left, thumb.style.width]).toEqual(["80px", "96px"]);

    view.rerender(slider("without"));
    expect([thumb.style.left, thumb.style.width]).toEqual(["0px", "96px"]);
    const pill = view.container.querySelector(".search-tri-state")!;
    expect([pill.getAttribute("data-value"), pill.getAttribute("data-neg-accent"), pill.getAttribute("data-accent")])
      .toEqual(["without", "success", "warning"]);
  });
});
