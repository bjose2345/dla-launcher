import { useEffect, useRef } from "react";

/** The rows have to stand still this long: what only flies by is not read. */
const STILL_MS = 150;

/** Asks for the lengths of tracks once they stay in sight; `paths` are those not known yet. */
export function useLengthsInSight(paths: string[], onNeed: (paths: string[]) => void) {
  const nowRef = useRef({ paths, onNeed });
  nowRef.current = { paths, onNeed };
  const key = paths.join("\n");
  useEffect(() => {
    if (key === "") return undefined;
    const timer = setTimeout(() => nowRef.current.onNeed(nowRef.current.paths), STILL_MS);
    return () => clearTimeout(timer);
  }, [key]);
}
