import type { CSSProperties, KeyboardEvent } from "react";
import { useShallow } from "zustand/react/shallow";
import type { QuadcastConfig, QuadcastEffect, QuadcastStatus } from "../api";
import { useStore } from "../store";

const EFFECTS: { id: QuadcastEffect; label: string; hint: string }[] = [
  { id: "off", label: "Mic's own", hint: "Better Mic stops sending colours, so the mic shows the lighting stored in it." },
  { id: "solid", label: "Solid", hint: "One colour for the top and one for the bottom, blended in the middle." },
  { id: "breathing", label: "Breathing", hint: "The zone colours fade in and out." },
  { id: "rainbow", label: "Rainbow", hint: "A rainbow band travels around the mic." },
  { id: "wave", label: "Wave", hint: "A rainbow flows down the mic." },
  { id: "voice", label: "Voice", hint: "Lights fill from the bottom as you speak, using the level after your filters." },
];

const USES_COLOUR: QuadcastEffect[] = ["solid", "breathing", "voice"];
const ANIMATED: QuadcastEffect[] = ["breathing", "rainbow", "wave"];

function statusLine(s: QuadcastStatus, effect: QuadcastEffect): { text: string; tone: "live" | "error" | "idle" } {
  if (s.error) return { text: s.error, tone: "error" };
  if (!s.connected) return { text: "QuadCast 2 S not connected", tone: "idle" };
  if (effect === "off") return { text: "Connected. The mic is showing its own lighting.", tone: "idle" };
  if (s.controlling) return { text: "Connected. Better Mic is controlling the LEDs.", tone: "live" };
  return { text: "Connected. Taking over the LEDs…", tone: "idle" };
}

/** The mic body has 9 LED rows: rows 0-3 are the top zone, row 4 blends both colours, rows 5-8 are the bottom zone. */
const LED_ROWS = 9;
const BODY_TOP = 8;
const BODY_HEIGHT = 118;
const ROW_H = BODY_HEIGHT / LED_ROWS;

/** Even mix of two "#rrggbb" colours, as the LEDs' middle row does. */
function mixHex(a: string, b: string): string {
  const ch = (hex: string, i: number) => parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16) || 0;
  return (
    "#" +
    [0, 1, 2]
      .map((i) =>
        Math.round((ch(a, i) + ch(b, i)) / 2)
          .toString(16)
          .padStart(2, "0"),
      )
      .join("")
  );
}

/** A flat drawing of the mic. Its top and bottom zones show the zone colours, the middle row their blend; the
 *  colourless effects show a rainbow. */
function MicPreview({ cfg }: { cfg: QuadcastConfig }) {
  const rainbow = cfg.effect === "rainbow" || cfg.effect === "wave";
  const off = cfg.effect === "off";
  const top = rainbow ? "url(#qc-rainbow)" : cfg.upper;
  const middle = rainbow ? "url(#qc-rainbow)" : mixHex(cfg.upper, cfg.lower);
  const bottom = rainbow ? "url(#qc-rainbow)" : cfg.lower;
  const style: CSSProperties = off
    ? {}
    : { opacity: 0.15 + 0.85 * (cfg.brightness / 100) ** 2.2, filter: `drop-shadow(0 0 10px ${rainbow ? "#8aa" : cfg.upper}66)` };
  // The zones as [first row, row count, fill].
  const zones: [number, number, string][] = [
    [0, 4, top],
    [4, 1, middle],
    [5, 4, bottom],
  ];
  return (
    <svg className="qc-mic" viewBox="0 0 120 200" role="img" aria-label="QuadCast 2 S with its top and bottom lighting zones">
      <defs>
        <linearGradient id="qc-rainbow" x1="0" y1="0" x2="0" y2="1">
          {["#ff3b3b", "#ffd23b", "#3bff6a", "#3bd7ff", "#7a3bff", "#ff3bd0"].map((c, i, a) => (
            <stop key={c} offset={`${(i / (a.length - 1)) * 100}%`} stopColor={c} />
          ))}
        </linearGradient>
        <clipPath id="qc-body">
          <rect x="34" y="8" width="52" height="118" rx="26" />
        </clipPath>
      </defs>
      <g clipPath="url(#qc-body)" style={style}>
        {zones.map(([first, count, fill]) => (
          <rect
            key={first}
            x="34"
            y={BODY_TOP + first * ROW_H}
            width="52"
            height={count * ROW_H}
            fill={off ? "transparent" : fill}
          />
        ))}
      </g>
      {/* grille: dark lines between the LED rows, as on the real LED matrix */}
      <g clipPath="url(#qc-body)" stroke="rgba(9,11,14,0.55)" strokeWidth="1.5">
        {Array.from({ length: LED_ROWS - 1 }, (_, i) => (
          <path key={i} d={`M34 ${BODY_TOP + (i + 1) * ROW_H}h52`} />
        ))}
      </g>
      <rect x="34" y="8" width="52" height="118" rx="26" fill="none" stroke="rgba(255,255,255,0.28)" />
      {/* shock mount and stand */}
      <path d="M22 62v38a38 38 0 0 0 76 0V62" fill="none" stroke="rgba(255,255,255,0.28)" />
      <path d="M60 138v26M36 170h48" fill="none" stroke="rgba(255,255,255,0.28)" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

function ColourField({ label, value, onChange }: { label: string; value: string; onChange: (hex: string) => void }) {
  return (
    <label className="qc-colour">
      <span className="label">{label}</span>
      <span className="qc-colour-row">
        <input type="color" value={value} onChange={(e) => onChange(e.target.value)} aria-label={`${label} colour`} />
        <code>{value.toUpperCase()}</code>
      </span>
    </label>
  );
}

function Slider({ label, value, onChange }: { label: string; value: number; onChange: (v: number) => void }) {
  return (
    <label>
      <span>
        {label}
        <b>{value}%</b>
      </span>
      <input
        type="range"
        min={0}
        max={100}
        step={1}
        value={value}
        style={{ "--p": `${value}%` } as CSSProperties}
        onChange={(e) => onChange(Number(e.target.value))}
      />
    </label>
  );
}

export function QuadcastTab() {
  // Only what the tab shows: the whole store changes on every meter tick.
  const { cfg, status, setQuadcast, running } = useStore(
    useShallow((s) => ({ cfg: s.quadcast, status: s.quadcastStatus, setQuadcast: s.setQuadcast, running: s.running })),
  );
  const info = EFFECTS.find((e) => e.id === cfg.effect) ?? EFFECTS[0];
  const line = statusLine(status, cfg.effect);
  const on = cfg.effect !== "off";

  /** Arrow keys (and Home/End) move between the effects, select the new one and focus it, as in the ARIA radio group pattern. */
  const onEffectKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const i = EFFECTS.findIndex((x) => x.id === cfg.effect);
    const n = EFFECTS.length;
    const next =
      e.key === "ArrowRight" || e.key === "ArrowDown" ? EFFECTS[(i + 1) % n]
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? EFFECTS[(i + n - 1) % n]
      : e.key === "Home" ? EFFECTS[0]
      : e.key === "End" ? EFFECTS[n - 1]
      : null;
    if (!next) return;
    e.preventDefault();
    setQuadcast({ effect: next.id });
    document.getElementById(`qc-effect-${next.id}`)?.focus();
  };

  return (
    <>
      <div className={`qc-status ${line.tone}`} role="status">
        <span className={`dot${line.tone === "live" ? " live" : ""}`} />
        <span>{line.text}</span>
      </div>

      <div className="qc-grid">
        <div className="qc-controls">
          <section className="panel">
            <span className="label">Effect</span>
            <div className="qc-effects" role="radiogroup" aria-label="Lighting effect" onKeyDown={onEffectKey}>
              {EFFECTS.map((e) => (
                <button
                  key={e.id}
                  id={`qc-effect-${e.id}`}
                  role="radio"
                  aria-checked={cfg.effect === e.id}
                  tabIndex={cfg.effect === e.id ? 0 : -1}
                  className={cfg.effect === e.id ? "toggled" : ""}
                  onClick={() => setQuadcast({ effect: e.id })}
                >
                  {e.label}
                </button>
              ))}
            </div>
            <p className="qc-hint">
              {info.hint}
              {cfg.effect === "voice" && !running && " Press Start to see it react."}
            </p>
          </section>

          {on && (
            <section className="panel qc-options">
              {USES_COLOUR.includes(cfg.effect) && (
                <div className="qc-colours">
                  <ColourField label="Top" value={cfg.upper} onChange={(upper) => setQuadcast({ upper })} />
                  <ColourField label="Bottom" value={cfg.lower} onChange={(lower) => setQuadcast({ lower })} />
                  <div className="qc-switch" onClick={() => setQuadcast({ link: !cfg.link })}>
                    <button role="switch" aria-checked={cfg.link} aria-label="Link zones" className="switch" />
                    <span>Link zones</span>
                  </div>
                </div>
              )}
              <div className="params">
                <Slider label="Brightness" value={cfg.brightness} onChange={(brightness) => setQuadcast({ brightness })} />
                {ANIMATED.includes(cfg.effect) && (
                  <Slider label="Speed" value={cfg.speed} onChange={(speed) => setQuadcast({ speed })} />
                )}
              </div>
              <div className="qc-switch" onClick={() => setQuadcast({ muteIndicator: !cfg.muteIndicator })}>
                <button role="switch" aria-checked={cfg.muteIndicator} aria-label="Mute indicator" className="switch" />
                <span>
                  Turn red while muted
                  <small>Overrides the effect while Better Mic's Mute is on.</small>
                </span>
              </div>
            </section>
          )}
        </div>

        <MicPreview cfg={cfg} />
      </div>
    </>
  );
}
