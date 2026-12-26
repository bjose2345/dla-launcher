import { act, fireEvent } from "@testing-library/react";
import { vi } from "vitest";

/** A click as a mouse makes it: the press gives the control the focus, which a test click does not. */
export async function clickWithPointer(control: Element): Promise<void> {
  await act(async () => {
    fireEvent.pointerDown(control);
    fireEvent.mouseDown(control);
    if (control instanceof HTMLElement) control.focus();
    fireEvent.pointerUp(control);
    fireEvent.mouseUp(control);
    fireEvent.click(control, { detail: 1 });
    if (vi.isFakeTimers()) await vi.advanceTimersByTimeAsync(0);
    else await new Promise((resolve) => setTimeout(resolve));
  });
}
