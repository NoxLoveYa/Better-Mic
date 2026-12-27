"""Compares this Better Mic with 0.3.0, the version written in Rust, in sound, speed and delay.

    py tools/compare/compare.py build                       builds both, the old one from its commit
    py tools/compare/compare.py filters [speech.wav]        each filter over the same sound
    py tools/compare/compare.py live <A> <B> [chain] [n]    both engines on real devices, n times in turn
    py tools/compare/compare.py running <A> <B>             the same through the Better Mic that runs now
    py tools/compare/compare.py cable <A>                   what a virtual cable alone does to the sound

`live` plays test tones on output A; an engine takes what A plays through its filters to output B, and what B plays is
recorded. A and B are parts of names of two outputs that nothing else uses. `chain` is a preset file, "-" for none. When A or
B is an end of a virtual cable ("CABLE Input"), its other end is the microphone of the engine, or is recorded as another app
hears it.
Needs Python with numpy, Rust and Blood.
"""
import json, os, re, subprocess, sys, time, wave
import numpy as np

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
OUT, OLD = f"{ROOT}/out", f"{ROOT}/tools/compare/original"
COMMIT, SR = "da76d72", 48000
WORK = f"{OUT}/compare"
TONES = (1000, 5000, 12000)


def build():
    os.makedirs(f"{OUT}/original", exist_ok=True)
    tar = subprocess.run(["git", "archive", COMMIT, "src-tauri/src"], cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
    subprocess.run(["tar", "-xf", "-"], cwd=f"{OUT}/original", input=tar, check=True)
    # The one change: what an output plays may stand in for a microphone, or nothing could be measured.
    file = f"{OUT}/original/src-tauri/src/audio/engine.rs"
    text = open(file, encoding="utf-8").read()
    old = "in_dev.default_input_config()"
    assert text.count(old) == 1
    open(file, "w", encoding="utf-8", newline="\n").write(text.replace(old, old + ".or_else(|_| in_dev.default_output_config())"))
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", f"{OUT}/original/target"], cwd=OLD, check=True)
    for tool in ("chain", "live"):
        subprocess.run(["blood", "build", f"{tool}.main", "--release", "-o", f"out/{tool}.exe"], cwd=ROOT, check=True)


def preset(*filters):
    return [{"id": str(i), "kind": kind, "enabled": True, "params": params} for i, (kind, params) in enumerate(filters)]


CHAINS = {
    "denoise": preset(("denoise", {"method": "rnnoise", "intensity": 1})),
    "denoise60": preset(("denoise", {"intensity": 0.6})),
    "gate": preset(("gate", {})),
    "compressor": preset(("compressor", {"threshold": -30, "ratio": 4, "output_gain": 3})),
    "upward": preset(("upward", {})),
    "expander": preset(("expander", {})),
    "limiter": preset(("limiter", {"threshold": -12})),
    "eq3": preset(("eq3", {"low": 4, "mid": -3, "high": 6})),
    "gain": preset(("gain", {"gain": 7})),
    "polarity": preset(("polarity", {})),
    "delay": preset(("delay", {"delay": 123.4})),
    "dehum": preset(("dehum", {"frequency": "auto"})),
    "dehum50": preset(("dehum", {"frequency": "50", "harmonics": 8, "q": 12})),
    "all": preset(("dehum", {"frequency": "60"}), ("denoise", {}), ("expander", {}), ("eq3", {"low": 2, "high": 3}), ("gain", {"gain": 6}), ("compressor", {}), ("limiter", {})),
}


def voice(path):
    """Speech of 48 kHz, 16 bit, one channel; without a file a buzz that comes and goes stands in for it."""
    if path:
        with wave.open(path) as w:
            assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (SR, 1, 2), "48 kHz, 16 bit, one channel"
            return np.frombuffer(w.readframes(w.getnframes()), np.int16) / 32768.0
    t = np.arange(SR * 20) / SR
    v = sum(np.sin(2 * np.pi * 140 * k * t) / k for k in range(1, 30)) * 0.18
    return v * np.maximum(0.0, np.sin(2 * np.pi * 1.5 * t)) ** 2


def filters(path):
    s = voice(path)
    s = np.concatenate([np.zeros(SR * 5), s, np.zeros(SR // 2), s[: SR * 8] * 0.12, np.zeros(SR)])
    t = np.arange(len(s)) / SR
    hum = 0.01 * (np.sin(2 * np.pi * 60 * t) + 0.5 * np.sin(2 * np.pi * 120 * t) + 0.25 * np.sin(2 * np.pi * 180 * t))
    x = 0.7 * s + np.random.default_rng(7).normal(0, 0.004, len(s)) + hum
    x[: len(x) // 480 * 480].astype("<f4").tofile(f"{WORK}/in.f32")
    print("filter       largest difference   below the signal   ns per 10 ms, new and old")
    for name, chain in CHAINS.items():
        json.dump(chain, open(f"{WORK}/chain.json", "w"))
        got = []
        for exe in (f"{OUT}/chain.exe", f"{OUT}/original/target/release/filters.exe"):
            r = subprocess.run([exe, f"{WORK}/in.f32", f"{WORK}/chain.json", f"{WORK}/out.f32"], capture_output=True, text=True, check=True)
            got.append((np.fromfile(f"{WORK}/out.f32", "<f4").astype(float), int(r.stdout.split()[3])))
        (new, fast), (old, slow) = got
        d = new - old
        below = 10 * np.log10((old**2).sum() / max((d**2).sum(), 1e-300))
        print(f"{name:12} {np.abs(d).max():18.2e} {below:15.1f} dB {fast:12} {slow:8}")


def fade(x, n=480):
    x, w = x.copy(), np.linspace(0, 1, n)
    x[:n] *= w
    x[-n:] *= w[::-1]
    return x


def clean(x, f):
    """How far the tone stands above all else, in dB, and its height."""
    t = np.fft.rfft(x * np.hanning(len(x)))
    p, k = np.abs(t) ** 2, int(round(f * len(x) / SR))
    tone = p[k - 60 : k + 61].sum()
    p[k - 60 : k + 61] = 0
    return 10 * np.log10(tone / p.sum()), np.sqrt(np.mean(x**2) * 2)


def fault(x, f):
    """Where a tone breaks, for how long, and how loud it still is there."""
    n = SR // 200
    z = np.convolve(x * np.exp(-2j * np.pi * f * np.arange(len(x)) / SR), np.hanning(n) / n * 4, "same")[n:-n:48]
    turn = np.angle(z[1:] * np.conj(z[:-1])) / (2 * np.pi * f) * 1000
    turn -= np.median(turn)
    bad = np.flatnonzero((np.abs(turn) * f > 5) | (np.abs(z[1:]) < 0.9 * np.median(np.abs(z))))
    if not len(bad):
        return "no break, the tone wavers"
    return f"breaks for {len(bad)} ms from {bad[0] / 1000 + n / SR:.2f} s to {bad[-1] / 1000 + n / SR:.2f} s, at its lowest {np.abs(z).min() / np.median(np.abs(z)) * 100:.0f} %"


def other_end(name):
    """The microphone at the other end of a virtual cable, or None."""
    return re.sub("(?i)cable input", "Cable Output", name) if "cable input" in name.lower() else None


def measure(a, b, sound, to):
    ends = [other_end(b), to, "mic"] if other_end(b) else [b, to]
    subprocess.run([f"{OUT}/live.exe", "measure", sound, a, *ends], check=True)


def tones_file():
    t = np.arange(3 * SR) / SR
    noise = np.fft.irfft(np.fft.rfft(np.random.default_rng(1).standard_normal(SR)) * (np.fft.rfftfreq(SR, 1 / SR) < 20000))
    parts = [np.zeros(SR // 2), fade(noise / np.std(noise) * 0.08), np.zeros(SR // 4)]
    for f in TONES:
        parts += [fade(0.25 * np.sin(2 * np.pi * f * t)), np.zeros(SR // 4)]
    x = np.concatenate(parts + [np.zeros(SR // 2)]).astype("<f4")
    x.tofile(f"{WORK}/tones.f32")
    return x


def verdict(name, x):
    y = np.fromfile(f"{WORK}/{name}.f32", "<f4").astype(float)
    if np.abs(y).max() < 0.02:
        print(f"{name}  nothing came out", flush=True)
        return False
    late = int(np.argmax(np.abs(y) > 0.02)) - int(np.argmax(np.abs(x) > 0.02))
    out, good = [f"{name}  delay {late / SR * 1000:6.1f} ms"], True
    for i, f in enumerate(TONES):
        at = int((1.75 + i * 3.25 + 0.25) * SR) + late
        s, level = clean(y[at : at + int(2.5 * SR)], f)
        level = 20 * np.log10(level / 0.25)
        if s <= 40:
            out.append(fault(y[at : at + int(2.5 * SR)], f))
        good &= s > 40 and abs(level) < 1
        out.append(f"{f} Hz: clean {s:5.1f} dB, level {level:+5.2f} dB")
    print(" | ".join(out), flush=True)
    return good


def running(a, b):
    """The same sound through a Better Mic that already runs, from A to B without filters."""
    x = tones_file()
    measure(a, b, f"{WORK}/tones.f32", f"{WORK}/app.f32")
    return verdict("app", x)


def cable(a):
    x = tones_file()
    measure(a, a, f"{WORK}/tones.f32", f"{WORK}/bare.f32")
    return verdict("bare", x)


def live(a, b, chain, times):
    if chain is None:
        chain = f"{WORK}/chain.json"
        open(chain, "w").write("[]")
    settle = 1.5 if json.load(open(chain)) == [] else 4
    x, mic = tones_file(), other_end(a)
    for _ in range(times):
        for name, cmd in (("old", [f"{OUT}/original/target/release/engine.exe", "16", mic or a, b, chain]), ("new", [f"{OUT}/live.exe", "run", "16", mic or "=" + a, b, chain])):
            log = open(f"{WORK}/{name}.log", "w")
            p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=log)
            time.sleep(settle)
            measure(a, b, f"{WORK}/tones.f32", f"{WORK}/{name}.f32")
            p.wait()
            verdict(name, x)
            missed = re.findall(r"^(\d+) ms .* missed (\d+)", open(f"{WORK}/{name}.log").read(), re.M)
            for (_, was), (ms, now) in zip(missed, missed[1:]):
                if now != was:
                    print(f"     the output ran empty {int(now) - int(was)} times before {int(ms) / 1000:.1f} s of the run", flush=True)


if __name__ == "__main__":
    a = sys.argv[1:]
    os.makedirs(WORK, exist_ok=True)
    if a[:1] == ["build"]:
        build()
    elif a[:1] == ["filters"]:
        filters(a[1] if len(a) > 1 else None)
    elif a[:1] == ["live"] and len(a) >= 3:
        live(a[1], a[2], a[3] if len(a) > 3 and a[3] != "-" else None, int(a[4]) if len(a) > 4 else 2)
    elif a[:1] == ["running"] and len(a) == 3:
        sys.exit(0 if running(a[1], a[2]) else 1)
    elif a[:1] == ["cable"] and len(a) == 2:
        sys.exit(0 if cable(a[1]) else 1)
    else:
        sys.exit(__doc__)