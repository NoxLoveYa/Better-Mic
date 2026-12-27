"""Writes mic/dsp/golden_tests.blood: what the Rust filters of Better Mic 0.3.0 make of a fixed sound.

    py tools/golden.py <reference.exe>

The reference is the original `src-tauri/src/dsp` (commit da76d72) behind a `reference <in.f32> <preset.json> <out.f32>`
command, the same one `tools/chain` answers to.
"""
import json, os, subprocess, sys, tempfile
import numpy as np

SR = 48000
n = np.arange(SR * 2)
t = n / SR
# A buzzing voice that comes and goes over hum and hiss.
voice = sum(np.sin(2 * np.pi * 140 * k * t) / k for k in range(1, 12)) * 0.18
voice *= np.maximum(0.0, np.sin(2 * np.pi * 1.5 * t)) ** 2
x = voice + 0.01 * np.sin(2 * np.pi * 50 * t) + ((n * 7919) % 2003 / 1001.5 - 1.0) * 0.004
CHAINS = {
    "dehum": [("dehum", {"frequency": "50"})],
    "denoise": [("denoise", {})],
    "gate": [("gate", {})],
    "expander": [("expander", {})],
    "eq3": [("eq3", {"low": 4.0, "mid": -3.0, "high": 5.0})],
    "compressor": [("compressor", {"threshold": -30.0, "ratio": 6.0})],
    "upward": [("upward", {})],
    "limiter": [("limiter", {"threshold": -12.0})],
    "gain": [("gain", {"gain": 3.0})],
    "delay": [("delay", {"delay": 12.0})],
    "polarity": [("polarity", {})],
}
CHAINS["all"] = [c for k in ("dehum", "denoise", "gate", "eq3", "compressor", "limiter") for c in CHAINS[k]]
out = ["/// Written by tools/golden.py from the Rust version of Better Mic 0.3.0. Do not change by hand.", "namespace mic.dsp", "",
       "priv struct Golden { name: str, preset: str, samples: Vec<f32> }", "", "priv fn goldens() -> Vec<Golden> {", "    ["]
with tempfile.TemporaryDirectory() as d:
    x.astype("<f4").tofile(f"{d}/in")
    for name, chain in CHAINS.items():
        preset = json.dumps([{"id": str(i), "kind": k, "enabled": True, "params": p} for i, (k, p) in enumerate(chain)], separators=(",", ":"))
        open(f"{d}/p", "w").write(preset)
        subprocess.run([sys.argv[1], f"{d}/in", f"{d}/p", f"{d}/out"], check=True, stdout=subprocess.DEVNULL)
        y = np.fromfile(f"{d}/out", "<f4")[1500::1999]
        text = preset.replace('"', '\\"')
        out += [f"        Golden {{ name: \"{name}\", preset: \"{text}\", samples: [" + ", ".join(np.format_float_positional(v, precision=7, unique=False, trim="0") for v in y) + "] },"]
out += ["    ]", "}", ""]
open(os.path.join(os.path.dirname(__file__), "../mic/dsp/golden_tests.blood"), "w", newline="\n").write("\n".join(out))