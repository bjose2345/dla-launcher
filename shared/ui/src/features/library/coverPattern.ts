/**
 * The picture a work without a cover gets: a grid of quarter discs, laid out
 * from the work's own name, so that works without covers can be told apart
 * and each keeps its picture from one day to the next.
 */
export const COVER_PATTERN_COLUMNS = 8;
export const COVER_PATTERN_ROWS = 6;

export interface CoverPatternCell {
  column: number;
  row: number;
  /** The corner of the cell the quarter disc is centred on, clockwise from the top left. */
  corner: 0 | 1 | 2 | 3;
  tone: "a" | "b";
  /** 0 leaves the cell empty. */
  strength: number;
}

function seeded(seed: string): () => number {
  let state = 2166136261;
  for (const character of seed) {
    state ^= character.codePointAt(0) ?? 0;
    state = Math.imul(state, 16777619);
  }
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return ((state >>> 0) % 10_000) / 10_000;
  };
}

export function coverPattern(seed: string): CoverPatternCell[] {
  const next = seeded(seed);
  const cells: CoverPatternCell[] = [];
  for (let row = 0; row < COVER_PATTERN_ROWS; row++) {
    for (let column = 0; column < COVER_PATTERN_COLUMNS; column++) {
      const corner = Math.floor(next() * 4) as CoverPatternCell["corner"];
      const tone = next() < 0.5 ? "a" : "b";
      const empty = next() < 0.25;
      const strength = Math.round((0.35 + next() * 0.55) * 100) / 100;
      cells.push({ column, row, corner, tone, strength: empty ? 0 : strength });
    }
  }
  return cells;
}

/** The quarter disc of a cell as an SVG path, in cells as the unit. */
export function coverPatternPath(cell: CoverPatternCell): string {
  const right = cell.corner === 1 || cell.corner === 2;
  const bottom = cell.corner === 2 || cell.corner === 3;
  const x = cell.column + (right ? 1 : 0);
  const y = cell.row + (bottom ? 1 : 0);
  const across = right ? -1 : 1;
  const down = bottom ? -1 : 1;
  const sweep = across * down > 0 ? 1 : 0;
  return `M${x} ${y}h${across}a1 1 0 0 ${sweep} ${-across} ${down}z`;
}
