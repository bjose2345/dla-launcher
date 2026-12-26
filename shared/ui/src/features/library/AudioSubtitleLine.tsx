import type { SubtitleRow } from "./audioSubtitles";

/**
 * The subtitle line over the audio page's picture (ADR 0110): the line
 * showing now, with "Both" the Japanese small above it, and with "Kanji +
 * romaji" the romaji small under the Japanese. It takes no pointer, so the
 * waveform under it stays a seek bar.
 */
export function AudioSubtitleLine({ rows }: { rows: readonly SubtitleRow[] }) {
  if (rows.length === 0) return null;
  return (
    <div className="audio-subtitle-line" aria-hidden="true">
      {rows.map((row) => (
        <p
          key={`${row.small ? "small" : "main"}:${row.lang ?? ""}:${row.text}`}
          className={`audio-subtitle-text${row.small ? " is-japanese" : ""}`}
          lang={row.lang ?? undefined}
        >
          {row.reading ? (
            <>
              <span>{row.text}</span>
              <span className="audio-subtitle-reading" lang="ja-Latn">{row.reading}</span>
            </>
          ) : row.text}
        </p>
      ))}
    </div>
  );
}
