import { describe, expect, it } from "vitest";

import { translate, type MessageKey } from "../i18n/catalogs";
import { heldText, requestFailedText } from "./requestFailed";

const t = (key: MessageKey, values?: Record<string, string | number>) => translate("en-US", key, values);

describe("requestFailedText", () => {
  it("tells the player to wait for a fix, an add-on or an update by the code the command answers with", () => {
    expect(requestFailedText(t, "held_by_fix")).toBe("Wait for the fix to finish.");
    expect(requestFailedText(t, "held_by_addon")).toBe("Wait for the add-on to finish.");
    expect(requestFailedText(t, new Error("held_by_update"))).toBe("Wait for the update to finish.");
  });

  it("keeps every other failure as the request's own text", () => {
    expect(requestFailedText(t, "the game's folder is gone")).toBe("Request failed: the game's folder is gone");
    expect(requestFailedText(t, "a fix is being applied: held_by_fix")).toBe(
      "Request failed: a fix is being applied: held_by_fix",
    );
    expect(heldText(t, null)).toBeNull();
    expect(heldText(t, undefined)).toBeNull();
    expect(heldText(t, "constructor")).toBeNull();
  });
});
