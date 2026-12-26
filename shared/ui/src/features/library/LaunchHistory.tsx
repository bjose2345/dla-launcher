import { usePresentation } from "../../preferences/PresentationProvider";

export function formatDuration(
  durationMs: number,
  t: ReturnType<typeof usePresentation>["t"],
): string {
  const seconds = Math.max(0, Math.floor(durationMs / 1000));
  if (seconds < 60) return t("unit.secondShort", { value: seconds });
  const minutes = Math.floor(seconds / 60);
  const remainder = seconds % 60;
  if (minutes < 60) {
    return `${t("unit.minuteShort", { value: minutes })} ${t("unit.secondShort", { value: remainder })}`;
  }
  const hours = Math.floor(minutes / 60);
  return `${t("unit.hourShort", { value: hours })} ${t("unit.minuteShort", { value: minutes % 60 })}`;
}
