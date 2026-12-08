import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";
import {
  BLACK,
  QC_COLUMNS,
  QC_ROWS,
  aroundGradient,
  cellsBetween,
  fillAll,
  ledIndex,
  paintCell,
  samePaint,
  topBottom,
  verticalGradient,
} from "../quadcastGrid";
import { useStore } from "../store";

const SWATCHES = ["#ffffff", "#000000", "#ff3b3b", "#ff9f1c", "#ffe14d", "#3bff6a", "#2ee6d6", "#3b82ff", "#8a3bff", "#ff3bd0"];
/** Strokes (and fills) Undo can go back through. */
const HISTORY = 50;
/** Painting reaches the mic and the saved settings at most this often while a stroke is going on. */
const THROTTLE_MS = 50;
const RECENT = 8;
const CELL_ID = (col: number, row: number) => `qc-cell-${col}-${row}`;

/** Kept outside the component, so the brush and the recent colours survive a visit to the Filters tab. */
let recentColours: string[] = [];
let lastBrush = "#ffffff";

type Tool = "brush" | "eraser" | "picker";

/** The unrolled mic is 12 columns wide: its left and right edges are the back, its middle (column 6) the front. */
export function GridEdges() {
  return (
    <div className="qc-edges" aria-hidden="true">
      <span className="back">back</span>
      <span className="front">front</span>
      <span className="back">back</span>
    </div>
  );
}

/** The cell under the element, if it is one of the grid's cells. */
function cellOf(el: Element | null): [number, number] | null {
  const cell = el?.closest<HTMLElement>("[data-col]");
  return cell ? [Number(cell.dataset.col), Number(cell.dataset.row)] : null;
}

interface Props {
  /** The saved paint, 108 "#rrggbb" by LED index. */
  paint: string[];
  /** The zone colours the quick fills are made from. */
  top: string;
  bottom: string;
  /** `settled` is false for the updates sent mid-stroke: they go to the mic but need not be saved yet. */
  onChange: (paint: string[], settled: boolean) => void;
}

/** The painter: an unrolled 12 x 9 grid of the mic's LEDs (it is the preview, too), a brush, an eraser, an eyedropper,
 *  mirroring around the front, fills and an undo history. */
export function PaintEditor({ paint, top, bottom, onChange }: Props) {
  const [tool, setTool] = useState<Tool>("brush");
  const [colour, setColourState] = useState(lastBrush);
  const [mirror, setMirror] = useState(false);
  const [recent, setRecent] = useState(recentColours);
  // The one cell in the tab order; the arrow keys move it.
  const [focus, setFocus] = useState<[number, number]>([QC_COLUMNS / 2, 4]);
  // While a stroke is going on, the grid shows this instead of the saved paint (which lags by up to THROTTLE_MS).
  const [stroke, setStroke] = useState<string[] | null>(null);
  const [depth, setDepth] = useState({ undo: 0, redo: 0 });

  const undoStack = useRef<string[][]>([]);
  const redoStack = useRef<string[][]>([]);
  /** The paint as the user sees it right now. */
  const current = useRef(paint);
  current.current = stroke ?? paint;
  const drag = useRef<{ start: string[]; work: string[]; last: [number, number]; hex: string } | null>(null);
  const send = useRef<{ last: number; timer: number; pending: string[] | null }>({ last: 0, timer: 0, pending: null });
  /** A stroke has sent updates that were not saved yet. */
  const sentMidStroke = useRef(false);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  const shown = stroke ?? paint;
  const hexOf = () => (tool === "eraser" ? BLACK : colour);

  const syncDepth = () => setDepth({ undo: undoStack.current.length, redo: redoStack.current.length });

  /** Sends the newest queued paint now. Mid-stroke sends are not settled: the final one, on pointer-up, is. */
  const flush = (settled = !drag.current) => {
    const s = send.current;
    if (s.timer) {
      window.clearTimeout(s.timer);
      s.timer = 0;
    }
    if (s.pending) {
      const p = s.pending;
      s.pending = null;
      s.last = performance.now();
      current.current = p;
      if (!settled) sentMidStroke.current = true;
      onChangeRef.current(p, settled);
    }
  };

  /** Sends `p` at most every THROTTLE_MS (the newest wins), or right now with `now`. */
  const queue = (p: string[], now = false) => {
    const s = send.current;
    s.pending = p;
    const wait = s.last + THROTTLE_MS - performance.now();
    if (now || wait <= 0) flush();
    else if (!s.timer) s.timer = window.setTimeout(flush, wait);
  };

  // Whatever is still waiting when the tab goes away is sent, so the mic and the saved settings get the final state.
  useEffect(() => () => flush(true), []);

  const remember = (hex: string) => {
    if (hex === BLACK) return;
    recentColours = [hex, ...recentColours.filter((c) => c !== hex)].slice(0, RECENT);
    setRecent(recentColours);
  };

  const setColour = (hex: string) => {
    lastBrush = hex;
    setColourState(hex);
    if (tool !== "brush") setTool("brush");
  };

  const record = (before: string[]) => {
    undoStack.current.push(before);
    if (undoStack.current.length > HISTORY) undoStack.current.shift();
    redoStack.current = [];
    syncDepth();
  };

  /** One undoable change of the whole grid (fills, a key press). */
  const apply = (next: string[], used?: string) => {
    const before = current.current;
    if (samePaint(before, next)) return;
    record(before);
    queue(next, true);
    if (used) remember(used);
  };

  const undo = () => {
    if (drag.current) return;
    const prev = undoStack.current.pop();
    if (!prev) return;
    flush();
    redoStack.current.push(current.current);
    queue(prev, true);
    syncDepth();
  };

  const redo = () => {
    if (drag.current) return;
    const next = redoStack.current.pop();
    if (!next) return;
    flush();
    undoStack.current.push(current.current);
    queue(next, true);
    syncDepth();
  };

  // Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z: this component only exists while the QuadCast tab shows the paint grid.
  const actions = useRef({ undo, redo });
  actions.current = { undo, redo };
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.defaultPrevented) return;
      // Text fields keep their own undo, and nothing behind an open dialog should change.
      const t = e.target instanceof HTMLElement ? e.target : null;
      if (t && (/^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) || t.isContentEditable)) return;
      const { tuneOpen, nvidiaPrompt } = useStore.getState();
      if (tuneOpen || nvidiaPrompt) return;
      const k = e.key.toLowerCase();
      if (k === "z" && !e.shiftKey) {
        e.preventDefault();
        actions.current.undo();
      } else if (k === "y" || (k === "z" && e.shiftKey)) {
        e.preventDefault();
        actions.current.redo();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  /** Paints one cell of the running stroke. */
  const dab = (col: number, row: number) => {
    const d = drag.current;
    if (!d) return;
    const next = paintCell(d.work, col, row, d.hex, mirror);
    if (next === d.work) return;
    d.work = next;
    setStroke(next);
    queue(next);
  };

  const pick = (col: number, row: number) => {
    setColour(current.current[ledIndex(col, row)]);
    setTool("brush");
  };

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    // A second finger or button must not start a second stroke over the running one.
    if (drag.current || !e.isPrimary) return;
    const cell = e.button === 0 ? cellOf(e.target as Element) : null;
    if (!cell) return;
    setFocus(cell);
    if (tool === "picker") return pick(...cell);
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { start: current.current, work: current.current, last: cell, hex: hexOf() };
    dab(...cell);
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    const cell = cellOf(document.elementFromPoint(e.clientX, e.clientY));
    if (!cell || (cell[0] === d.last[0] && cell[1] === d.last[1])) return;
    // A fast drag skips cells: fill in the line between.
    for (const [c, r] of cellsBetween(d.last[0], d.last[1], cell[0], cell[1])) dab(c, r);
    d.last = cell;
  };

  /** A whole drag is one stroke: one undo step, and the final state always reaches the mic. */
  const endStroke = () => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    if (!samePaint(d.work, d.start)) {
      record(d.start);
      remember(d.hex);
    }
    // Sends (and saves) the final state; also when the stroke ended where it began but sent updates on the way.
    if (!samePaint(d.work, d.start) || sentMidStroke.current) queue(d.work, true);
    sentMidStroke.current = false;
    setStroke(null);
  };

  const onGridKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const [col, row] = focus;
    let next: [number, number] | null = null;
    switch (e.key) {
      case "ArrowLeft": next = [Math.max(0, col - 1), row]; break;
      case "ArrowRight": next = [Math.min(QC_COLUMNS - 1, col + 1), row]; break;
      case "ArrowUp": next = [col, Math.max(0, row - 1)]; break;
      case "ArrowDown": next = [col, Math.min(QC_ROWS - 1, row + 1)]; break;
      case "Home": next = [0, e.ctrlKey ? 0 : row]; break;
      case "End": next = [QC_COLUMNS - 1, e.ctrlKey ? QC_ROWS - 1 : row]; break;
      case " ":
      case "Enter":
        e.preventDefault();
        if (tool === "picker") pick(col, row);
        else apply(paintCell(current.current, col, row, hexOf(), mirror), hexOf());
        return;
      default:
        return;
    }
    e.preventDefault();
    setFocus(next);
    document.getElementById(CELL_ID(...next))?.focus();
  };

  const toolButton = (id: Tool, label: string, title: string) => (
    <button aria-pressed={tool === id} className={tool === id ? "toggled" : ""} title={title} onClick={() => setTool(id)}>
      {label}
    </button>
  );

  return (
    <section className="panel qc-paint">
      <div className="qc-tools" role="group" aria-label="Painting tools">
        {toolButton("brush", "Brush", "Click or drag to paint")}
        {toolButton("eraser", "Eraser", "Click or drag to turn LEDs off")}
        {toolButton("picker", "Eyedropper", "Click an LED to take its colour")}
        <button
          aria-pressed={mirror}
          className={mirror ? "toggled" : ""}
          title="Also paint the matching LED on the other side of the front, so designs stay symmetric"
          onClick={() => setMirror(!mirror)}
        >
          Mirror
        </button>
        <span className="qc-tools-gap" />
        <button title="Undo (Ctrl+Z)" disabled={depth.undo === 0} onClick={undo}>
          Undo
        </button>
        <button title="Redo (Ctrl+Y)" disabled={depth.redo === 0} onClick={redo}>
          Redo
        </button>
      </div>

      <div className="qc-paint-body">
        <div className="qc-editor">
          <GridEdges />
          <div
            className="qc-led-grid editor"
            role="grid"
            aria-label="LED grid, 12 columns by 9 rows. The left and right edges are the back of the mic, the middle is the front."
            aria-rowcount={QC_ROWS}
            aria-colcount={QC_COLUMNS}
            data-tool={tool}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={(e) => {
              // The last move may not have been reported: finish the line to where the pointer was let go.
              onPointerMove(e);
              endStroke();
            }}
            onPointerCancel={endStroke}
            onLostPointerCapture={endStroke}
            onKeyDown={onGridKey}
            onFocus={(e) => {
              const cell = cellOf(e.target as Element);
              if (cell) setFocus(cell);
            }}
          >
            {Array.from({ length: QC_ROWS }, (_, row) => (
              <div className="qc-led-row" role="row" key={row}>
                {Array.from({ length: QC_COLUMNS }, (_, col) => {
                  const hex = shown[ledIndex(col, row)];
                  return (
                    <div
                      key={col}
                      id={CELL_ID(col, row)}
                      className={`qc-led${col === QC_COLUMNS / 2 ? " front" : ""}`}
                      role="gridcell"
                      data-col={col}
                      data-row={row}
                      tabIndex={focus[0] === col && focus[1] === row ? 0 : -1}
                      aria-label={`Column ${col + 1}, row ${row + 1}, ${hex}`}
                      style={{ "--led": hex } as CSSProperties}
                    />
                  );
                })}
              </div>
            ))}
          </div>
          <small className="qc-paint-hint">Click or drag to paint. Arrow keys and Space work too.</small>
        </div>

        <div className="qc-palette">
          <div className="qc-colour">
            <span className="label">Brush colour</span>
            <span className="qc-colour-row">
              <input type="color" value={colour} onChange={(e) => setColour(e.target.value)} aria-label="Brush colour" />
              <code>{colour.toUpperCase()}</code>
            </span>
          </div>
          <div className="qc-swatches" role="group" aria-label="Preset colours">
            {SWATCHES.map((hex) => (
              <button
                key={hex}
                className={`qc-swatch${hex === colour ? " on" : ""}`}
                style={{ "--sw": hex } as CSSProperties}
                aria-label={hex}
                title={hex.toUpperCase()}
                onClick={() => setColour(hex)}
              />
            ))}
          </div>
          {recent.length > 0 && (
            <div className="qc-recent">
              <span className="label">Recent</span>
              <div className="qc-swatches" role="group" aria-label="Recent colours">
                {recent.map((hex) => (
                  <button
                    key={hex}
                    className={`qc-swatch${hex === colour ? " on" : ""}`}
                    style={{ "--sw": hex } as CSSProperties}
                    aria-label={hex}
                    title={hex.toUpperCase()}
                    onClick={() => setColour(hex)}
                  />
                ))}
              </div>
            </div>
          )}
          <div className="qc-fills">
            <span className="label">Fill</span>
            <button onClick={() => apply(fillAll(colour), colour)} title="Fill every LED with the brush colour">
              Fill all
            </button>
            <button onClick={() => apply(topBottom(top, bottom))} title="The Top colour above the middle, the Bottom colour below, as in Solid">
              Top / bottom
            </button>
            <button onClick={() => apply(verticalGradient(top, bottom))} title="Top colour at the top, fading to the Bottom colour">
              Vertical gradient
            </button>
            <button onClick={() => apply(aroundGradient(top, bottom))} title="Top colour at the front, fading to the Bottom colour at the back">
              Gradient around
            </button>
          </div>
        </div>
      </div>
    </section>
  );
}
