import type { MessageKey } from "../i18n/catalogs";
import { errorMessage } from "./errorMessage";

type Translate = (key: MessageKey, values?: Record<string, string | number>) => string;

/** The codes a command answers with while a fix, an add-on or an update changes the game's files. */
const heldKeys = new Map<string, MessageKey>([
  ["held_by_fix", "common.waitForFix"],
  ["held_by_addon", "common.waitForAddon"],
  ["held_by_update", "common.waitForUpdate"],
]);

/** The player's words for a command refused because a fix, an add-on or an update changes the game's files. */
export function heldText(t: Translate, error: unknown): string | null {
  const key = error == null ? undefined : heldKeys.get(errorMessage(error));
  return key ? t(key) : null;
}

/** The text of a failed request, in the player's words when one of these holds the game. */
export function requestFailedText(t: Translate, error: unknown): string {
  return heldText(t, error) ?? t("common.requestFailed", { error: String(error) });
}
