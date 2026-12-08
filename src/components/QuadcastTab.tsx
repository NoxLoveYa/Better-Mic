import { memo, useEffect, useState, type CSSProperties, type KeyboardEvent } from "react";
import { useShallow } from "zustand/react/shallow";
import { api, type QuadcastEffect, type QuadcastStatus } from "../api";
import { useStore } from "../store";
import { BLACK, QC_COLUMNS, QC_LEDS, QC_ROWS, ledIndex, topBottom } from "../quadcastGrid";
import { GridEdges, PaintEditor } from "./QuadcastPaint";

interface EffectInfo {
  id: QuadcastEffect;
  label: string;
  hint: string;
}

/** The picker's groups, in display order (which is also the order of the arrow keys). */
const GROUPS: { label: string; effects: EffectInfo[] }[] = [
  {
    label: "Static",
    effects: [
      { id: "solid", label: "Solid", hint: "One colour for the top and one for the bottom, blended in the middle." },
      { id: "paint", label: "Paint", hint: "Colour each LED yourself on the grid. Brightness still applies." },
    ],
  },
  {
    label: "Animated",
    effects: [
      { id: "breathing", label: "Breathing", hint: "The zone colours fade in and out." },
      { id: "rainbow", label: "Rainbow", hint: "A rainbow band travels around the mic." },
      { id: "wave", label: "Wave", hint: "A rainbow flows down the mic." },
      { id: "aurora", label: "Aurora", hint: "Slow green, teal and purple curtains drift around the mic." },
      { id: "fire", label: "Fire", hint: "Flames flicker up from the bottom of the mic." },
      { id: "lava", label: "Lava lamp", hint: "Soft blobs of colour A rise and sink over a dim colour B." },
      { id: "plasma", label: "Plasma", hint: "Flowing plasma in every colour, wrapped around the mic." },
      { id: "twinkle", label: "Twinkle", hint: "Stars of colour A fade in and out over a dim colour B." },
      { id: "rain", label: "Rain", hint: "Drops of colour A fall down the mic, leaving fading tails." },
      { id: "spiral", label: "Spiral", hint: "Stripes of colour A and B turn around the mic like a barber pole." },
      { id: "comet", label: "Comet", hint: "A comet of colour A circles the mic, its tail fading through colour B." },
    ],
  },
  {
    label: "Voice",
    effects: [{ id: "voice", label: "Voice", hint: "Lights fill from the bottom as you speak, using the level after your filters." }],
  },
  {
    label: "Off",
    effects: [{ id: "off", label: "Mic's own", hint: "Better Mic stops sending colours, so the mic shows the lighting stored in it." }],
  },
];

const EFFECTS = GROUPS.flatMap((g) => g.effects);

/** Effects with a top and a bottom colour. */
const ZONE_COLOURS: QuadcastEffect[] = ["solid", "breathing", "voice", "paint"];
/** Effects with colours A and B (the same two colour fields). */
const AB_COLOURS: QuadcastEffect[] = ["lava", "twinkle", "rain", "spiral", "comet"];
/** Effects with a speed, and with "React to voice". */
const ANIMATED: QuadcastEffect[] = ["breathing", "rainbow", "wave", "aurora", "fire", "lava", "plasma", "twinkle", "rain", "spiral", "comet"];

function statusLine(s: QuadcastStatus, effect: QuadcastEffect): { text: string; tone: "live" | "error" | "idle" } {
  if (s.error) return { text: s.error, tone: "error" };
  if (!s.connected) return { text: "QuadCast 2 S not connected", tone: "idle" };
  if (effect === "off") return { text: "Connected. The mic is showing its own lighting.", tone: "idle" };
  if (s.controlling) return { text: "Connected. Better Mic is controlling the LEDs.", tone: "live" };
  return { text: "Connected. Taking over the LEDs…", tone: "idle" };
}

/** The colours the mic's LEDs show right now (108 [r, g, b] by LED index), while `live`. The backend only sends them
 *  while asked: that is while the tab is open and the window is visible. */
function useLedFrames(live: boolean): number[][] | null {
  const [frame, setFrame] = useState<number[][] | null>(null);
  useEffect(() => {
    // Whatever frame is left from an earlier run is stale: show none until a new one arrives.
    setFrame(null);
    if (!live) return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    api
      .onQuadcastFrame((f) => {
        if (alive && Array.isArray(f) && f.length === QC_LEDS) setFrame(f);
      })
      .then((u) => (alive ? (unlisten = u) : u()))
      .catch(() => {});
    const sync = () => void api.quadcastPreview(!document.hidden).catch(() => {});
    sync();
    document.addEventListener("visibilitychange", sync);
    // Back from the tray: the backend turned it off when the window hid.
    window.addEventListener("focus", sync);
    return () => {
      alive = false;
      unlisten?.();
      document.removeEventListener("visibilitychange", sync);
      window.removeEventListener("focus", sync);
      api.quadcastPreview(false).catch(() => {});
    };
  }, [live]);
  return live ? frame : null;
}

/** The mic unrolled: 12 columns by 9 rows of LED dots, as the mic shows them. */
function LedPreview({ live }: { live: boolean }) {
  const frame = useLedFrames(live);
  return (
    <div className="qc-preview">
      <GridEdges />
      <div
        className={`qc-led-grid${live ? "" : " idle"}`}
        role="img"
        aria-label={live ? "Live preview of the mic's LEDs, 12 columns by 9 rows" : "The mic shows its own lighting"}
      >
        {Array.from({ length: QC_ROWS }, (_, row) => (
          <div className="qc-led-row" key={row}>
            {Array.from({ length: QC_COLUMNS }, (_, col) => {
              const p = frame?.[ledIndex(col, row)];
              const css = p ? `rgb(${p[0]},${p[1]},${p[2]})` : BLACK;
              const style = { "--led": css, boxShadow: p && Math.max(p[0], p[1], p[2]) > 70 ? `0 0 7px ${css}` : undefined };
              return <i key={col} className={`qc-led${col === QC_COLUMNS / 2 ? " front" : ""}`} style={style as CSSProperties} />;
            })}
          </div>
        ))}
      </div>
      <small>{live ? "What the LEDs show right now." : "The mic shows its own lighting."}</small>
    </div>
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

export const QuadcastTab = memo(function QuadcastTab() {
  // Only what the tab shows: the whole store changes on every meter tick.
  const { cfg, status, setQuadcast, running } = useStore(
    useShallow((s) => ({ cfg: s.quadcast, status: s.quadcastStatus, setQuadcast: s.setQuadcast, running: s.running })),
  );
  const info = EFFECTS.find((e) => e.id === cfg.effect) ?? EFFECTS[EFFECTS.length - 1];
  const line = statusLine(status, cfg.effect);
  const on = cfg.effect !== "off";
  const painting = cfg.effect === "paint";
  const abColours = AB_COLOURS.includes(cfg.effect);
  const animated = ANIMATED.includes(cfg.effect);

  /** Picking Paint for the first time starts from the Solid look instead of a dark mic; a design the user made (even an all black one) is never replaced. */
  const choose = (id: QuadcastEffect) => {
    if (id === "paint" && !cfg.paintTouched) setQuadcast({ effect: id, paint: topBottom(cfg.upper, cfg.lower) });
    else setQuadcast({ effect: id });
  };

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
    choose(next.id);
    document.getElementById(`qc-effect-${next.id}`)?.focus();
  };

  return (
    <>
      <div className={`qc-status ${line.tone}`} role="status">
        <span className={`dot${line.tone === "live" ? " live" : ""}`} />
        <span>{line.text}</span>
      </div>

      <div className={`qc-grid${painting ? " solo" : ""}`}>
        <div className="qc-controls">
          <section className="panel">
            <span className="label">Effect</span>
            <div className="qc-effect-groups" role="radiogroup" aria-label="Lighting effect" onKeyDown={onEffectKey}>
              {GROUPS.map((g) => (
                <div key={g.label} className="qc-group" role="group" aria-label={g.label}>
                  <span className="qc-group-label" aria-hidden="true">
                    {g.label}
                  </span>
                  <div className="qc-effects">
                    {g.effects.map((e) => (
                      <button
                        key={e.id}
                        id={`qc-effect-${e.id}`}
                        role="radio"
                        aria-checked={cfg.effect === e.id}
                        tabIndex={cfg.effect === e.id ? 0 : -1}
                        className={cfg.effect === e.id ? "toggled" : ""}
                        onClick={() => choose(e.id)}
                      >
                        {e.label}
                      </button>
                    ))}
                  </div>
                </div>
              ))}
            </div>
            <p className="qc-hint">
              {info.hint}
              {cfg.effect === "voice" && !running && " Press Start to see it react."}
            </p>
          </section>

          {painting && (
            <PaintEditor
              paint={cfg.paint}
              top={cfg.upper}
              bottom={cfg.lower}
              onChange={(paint, settled) => setQuadcast({ paint }, { save: settled })}
            />
          )}

          {on && (
            <section className="panel qc-options">
              {(ZONE_COLOURS.includes(cfg.effect) || abColours) && (
                <div className="qc-colours">
                  <ColourField label={abColours ? "Colour A" : "Top"} value={cfg.upper} onChange={(upper) => setQuadcast({ upper })} />
                  <ColourField label={abColours ? "Colour B" : "Bottom"} value={cfg.lower} onChange={(lower) => setQuadcast({ lower })} />
                  <div className="qc-switch" onClick={() => setQuadcast({ link: !cfg.link })}>
                    <button role="switch" aria-checked={cfg.link} aria-label={abColours ? "Link colours" : "Link zones"} className="switch" />
                    <span>
                      {abColours ? "Link colours" : "Link zones"}
                      {abColours && cfg.link && <small>Turn it off to use two different colours.</small>}
                    </span>
                  </div>
                </div>
              )}
              <div className="params">
                <Slider label="Brightness" value={cfg.brightness} onChange={(brightness) => setQuadcast({ brightness })} />
                {animated && <Slider label="Speed" value={cfg.speed} onChange={(speed) => setQuadcast({ speed })} />}
              </div>
              {animated && (
                <div className="qc-switch" onClick={() => setQuadcast({ voice: !cfg.voice })}>
                  <button role="switch" aria-checked={cfg.voice} aria-label="React to voice" className="switch" />
                  <span>
                    React to voice
                    <small>
                      Your voice adds brightness and drives the effect, which stays visible in silence.
                      {cfg.voice && !running && " Press Start to feed it."}
                    </small>
                  </span>
                </div>
              )}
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

        {!painting && <LedPreview live={on} />}
      </div>
    </>
  );
});
