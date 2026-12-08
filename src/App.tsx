import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useStore, type Tab } from "./store";
import { AddFilter } from "./components/AddFilter";
import { FilterCard } from "./components/FilterCard";
import { Icon } from "./components/Icon";
import { Meters } from "./components/Meters";
import { NvidiaPrompt } from "./components/NvidiaPrompt";
import { PresetMenu } from "./components/PresetMenu";
import { QuadcastTab } from "./components/QuadcastTab";
import { Select } from "./components/Select";
import { TitleBar } from "./components/TitleBar";
import { Toast } from "./components/Toast";
import { TuneWizard } from "./components/TuneWizard";

export default function App() {
  const s = useStore();
  const [dragFrom, setDragFrom] = useState<number | null>(null);
  const init = useRef(false);

  useEffect(() => {
    if (init.current) return;
    init.current = true;
    useStore.getState().init();
  }, []);

  const cableFound = s.devices?.outputs.some((d) => /CABLE Input/i.test(d.name));
  // Keyboard focus can't reach the app behind the Auto-tune modal. (Set on each element, not a wrapper: #root is a flex column.)
  const behind = s.tuneOpen || undefined;
  const allFolded = s.chain.length > 0 && s.chain.every((f) => s.collapsed[f.id]);
  // The QuadCast tab only exists while the mic is plugged in (the store drops back to Filters when it goes away).
  const hasQuadcast = s.quadcastStatus.connected;
  const tab = hasQuadcast ? s.tab : "filters";

  /** Left/Right (and Home/End) move between the tabs and focus the new one, as in the ARIA tabs pattern. */
  const onTabKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const order: Tab[] = ["filters", "quadcast"];
    const i = order.indexOf(tab);
    const next =
      e.key === "ArrowRight" ? order[(i + 1) % order.length]
      : e.key === "ArrowLeft" ? order[(i + order.length - 1) % order.length]
      : e.key === "Home" ? order[0]
      : e.key === "End" ? order[order.length - 1]
      : null;
    if (!next) return;
    e.preventDefault();
    s.setTab(next);
    document.getElementById(`tab-${next}`)?.focus();
  };

  return (
    <>
      <TitleBar />
      <NvidiaPrompt />
      <TuneWizard />
      {hasQuadcast && (
        <div className="tabs" role="tablist" aria-label="Sections" inert={behind} onKeyDown={onTabKey}>
          <button
            role="tab"
            id="tab-filters"
            aria-selected={tab === "filters"}
            aria-controls="tabpanel"
            tabIndex={tab === "filters" ? 0 : -1}
            onClick={() => s.setTab("filters")}
          >
            Filters
          </button>
          <button
            role="tab"
            id="tab-quadcast"
            aria-selected={tab === "quadcast"}
            aria-controls="tabpanel"
            tabIndex={tab === "quadcast" ? 0 : -1}
            onClick={() => s.setTab("quadcast")}
          >
            QuadCast 2 S
          </button>
        </div>
      )}
      {tab === "filters" && (
        <div className="toolbar" inert={behind}>
          <PresetMenu />
          <button className="tune-btn" onClick={s.openTune} title="Measure your voice and build a preset from it">
            <Icon name="tune" />
            <span className="btn-text">Auto-tune</span>
          </button>
          <span className="spacer" />
          <button className="ghost" onClick={() => s.setAllCollapsed(!allFolded)}>
            {allFolded ? "Expand all" : "Collapse all"}
          </button>
          <AddFilter />
        </div>
      )}
      <div
        className="scroll"
        inert={behind}
        {...(hasQuadcast ? { role: "tabpanel", id: "tabpanel", "aria-labelledby": `tab-${tab}` } : {})}
      >
        <div className="app">
          {s.error && (
            <div className="banner error" onClick={s.dismissError}>
              {s.error}
            </div>
          )}
          {tab === "quadcast" ? (
            <QuadcastTab />
          ) : (
            <>
              {s.devices && !cableFound && (
                <div className="banner warn">
                  <span>
                    VB-Cable (virtual microphone driver) isn't installed. It's donationware from vb-audio.com; the installer
                    asks for administrator rights.
                  </span>
                  <button onClick={s.installCable} disabled={s.installingCable}>
                    {s.installingCable ? "Installing…" : "Download & install VB-Cable"}
                  </button>
                </div>
              )}

              <section className="panel devices">
                <label>
                  <span className="label">Microphone</span>
                  <Select
                    disabled={s.running}
                    value={s.input ?? ""}
                    options={(s.devices?.inputs ?? []).map((d) => ({ value: d.id, label: d.name }))}
                    onChange={s.setInput}
                    placeholder={s.devices ? "No microphone found" : "Loading…"}
                  />
                </label>
                <label>
                  <span className="label">Output (virtual cable)</span>
                  <Select
                    disabled={s.running}
                    value={s.output ?? ""}
                    options={(s.devices?.outputs ?? []).map((d) => ({ value: d.id, label: d.name }))}
                    onChange={s.setOutput}
                    placeholder={s.devices ? "No output device found" : "Loading…"}
                  />
                </label>
                <button onClick={() => s.refreshDevices()} disabled={s.running} title="Rescan audio devices" aria-label="Refresh devices">
                  <Icon name="reset" />
                  <span className="btn-text">Refresh</span>
                </button>
              </section>

              <span className="label chain-label">Signal chain · applied top to bottom</span>

              <ol className="chain">
                <li className="terminal">Microphone in</li>
                {s.chain.map((f, i) => (
                  <FilterCard
                    key={f.id}
                    filter={f}
                    index={i}
                    count={s.chain.length}
                    onDragStart={() => setDragFrom(i)}
                    onDrop={() => {
                      if (dragFrom !== null && dragFrom !== i) s.moveFilter(dragFrom, i);
                      setDragFrom(null);
                    }}
                  />
                ))}
                <li className="terminal">Virtual cable out</li>
              </ol>
            </>
          )}
        </div>
      </div>
      <footer className="footer" inert={behind}>
        <Toast />
        <Meters />
      </footer>
    </>
  );
}
