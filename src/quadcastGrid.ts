/** The LED grid of the QuadCast 2 S: 12 columns around the body (column 0 at the back, column 6 at the front) of 9 rows.
 *  The paint colours are indexed by LED index, which follows the wiring; the editor and the preview work in
 *  (column, row from the top). Same wiring as `led_index` in src-tauri/src/quadcast/proto.rs. */
export const QC_COLUMNS = 12;
export const QC_ROWS = 9;
export const QC_LEDS = QC_COLUMNS * QC_ROWS;

/** The LED at `col` and `row` (from the top). Odd columns run top to bottom, even columns bottom to top. */
export function ledIndex(col: number, row: number): number {
  return col * QC_ROWS + (col % 2 === 1 ? row : QC_ROWS - 1 - row);
}

/** The column on the other side of the front centre (column 6); the back (0) and the front itself map to themselves. */
export const mirrorCol = (col: number): number => (QC_COLUMNS - col) % QC_COLUMNS;

export const BLACK = "#000000";

export const blankPaint = (): string[] => Array.from({ length: QC_LEDS }, () => BLACK);

export const isHex = (v: unknown): v is string => typeof v === "string" && /^#[0-9a-f]{6}$/i.test(v);

const channel = (hex: string, i: number) => parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16) || 0;

/** `a` at t = 0 to `b` at t = 1, as "#rrggbb". */
export function mixHex(a: string, b: string, t: number): string {
  return (
    "#" +
    [0, 1, 2]
      .map((i) =>
        Math.round(channel(a, i) + (channel(b, i) - channel(a, i)) * t)
          .toString(16)
          .padStart(2, "0"),
      )
      .join("")
  );
}

/** Paints (`col`, `row`) and, with `mirror`, its mirror image around the front. Returns `paint` itself when nothing changes. */
export function paintCell(paint: string[], col: number, row: number, hex: string, mirror: boolean): string[] {
  const targets = mirror ? [col, mirrorCol(col)] : [col];
  let out = paint;
  for (const c of targets) {
    const i = ledIndex(c, row);
    if (out[i] !== hex) {
      if (out === paint) out = [...paint];
      out[i] = hex;
    }
  }
  return out;
}

/** Every LED from the function of its (column, row). */
const build = (colour: (col: number, row: number) => string): string[] => {
  const out = blankPaint();
  for (let col = 0; col < QC_COLUMNS; col++) for (let row = 0; row < QC_ROWS; row++) out[ledIndex(col, row)] = colour(col, row);
  return out;
};

export const fillAll = (hex: string): string[] => build(() => hex);

/** What the Solid effect shows: `top` on rows 0-3, `bottom` on rows 5-8 and an even mix on row 4. */
export const topBottom = (top: string, bottom: string): string[] =>
  build((_, row) => (row < 4 ? top : row > 4 ? bottom : mixHex(top, bottom, 0.5)));

/** `a` at the top row to `b` at the bottom row. */
export const verticalGradient = (a: string, b: string): string[] => build((_, row) => mixHex(a, b, row / (QC_ROWS - 1)));

/** `a` at the front centre to `b` at the back, the same on both sides, so the join behind the mic is seamless. */
export const aroundGradient = (a: string, b: string): string[] =>
  build((col) => mixHex(a, b, Math.abs(col - QC_COLUMNS / 2) / (QC_COLUMNS / 2)));

export const samePaint = (a: string[], b: string[]): boolean => a.length === b.length && a.every((c, i) => c === b[i]);

/** The cells on the straight line from one cell to another, both included (so a fast drag leaves no gaps). */
export function cellsBetween(c0: number, r0: number, c1: number, r1: number): [number, number][] {
  const n = Math.max(Math.abs(c1 - c0), Math.abs(r1 - r0));
  const out: [number, number][] = [];
  for (let s = 0; s <= n; s++) {
    const t = n === 0 ? 0 : s / n;
    out.push([Math.round(c0 + (c1 - c0) * t), Math.round(r0 + (r1 - r0) * t)]);
  }
  return out;
}
