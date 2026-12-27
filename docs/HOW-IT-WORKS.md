# How it works

| Folder | What is in it |
|---|---|
| `app/` | The window, the tray icon, and the rules between them. `state.blood` holds the rules and touches no device. |
| `mic/dsp/` | The filters, RNNoise, the change of rate. Pure numbers. |
| `mic/win/` | Devices of Windows (WASAPI), the engine, NVIDIA, USB, installing the cable. |
| `mic/light/`, `mic/tune/`, `mic/save/` | The lights, the tuning, the files. |
| `setup/` | What the installer of blood-ui-kit needs to know. |
| `tools/` | `chain` runs filters over a file, `live` drives the engine from a terminal, `compare` measures against 0.3.0. |

## The way of the sound

One thread takes 10 ms from the microphone and runs it through the filters. Each output has a thread of its own, with
about 12 ms waiting before it. The two devices never run at quite the same speed, so the rate is trimmed by up to half a percent.
If an output comes within 3 ms of running empty, 5 ms more wait there from then on, up to 32 ms. Settings shows how long it is now.

The cable is opened in exclusive mode when nothing else has it, because then "share your screen with sound" does not pick your
voice up again. Otherwise it is shared, and Settings says that an echo can happen.

A microphone or an output that is unplugged is waited for and never swapped for another.

## What is not in Blood, and why

| What | Why |
|---|---|
| `mic/native/data.c`, `app/native/icons.c` | A few lines of C that put a file into the program: the weights of RNNoise, and the icons. Blood 0.0.24 can't embed a file. No sound and no logic is in C. |
| PowerShell in `mic/win/extras.blood` | Downloads the installers of VB-Audio and NVIDIA, checks who signed them and starts them with administrator rights. It runs only when you press "Install". |
| `setup/*.iss`, `*.ps1` | Inno Setup does the installing, and the scripts build. |
| `tools/*.py`, `tools/compare/original/` | For development: the icon, and the comparison with the Rust version. Not in the program. |

The noise remover of NVIDIA is NVIDIA's own library. It is loaded from its folder when it is installed and chosen.

## Compared with 0.3.0

`tools/compare/compare.py` builds the filters and the engine of 0.3.0 from its commit and measures both. On one PC (Ryzen 7
9800X3D, Windows 11), from one real output through the engine to another:

| | 0.3.0 | 1.0.0 |
|---|---|---|
| Delay, from start to start of the engine | 81 to 100 ms | 81 to 100 ms |
| 1 kHz tone above everything else | 64 to 95 dB | 88 to 95 dB |
| 5 kHz | 39 to 91 dB | 87 to 90 dB |
| 12 kHz | 38 to 84 dB, 1.0 to 1.8 dB too quiet | 84 to 85 dB, at the right level |
| All filters, for 10 ms of sound | 0.045 ms | 0.052 ms |

The delay is of the whole measurement, with the player and the recorder in it, so only the difference counts. 0.3.0 changes the
rate with straight lines between samples, which costs it treble; 1.0.0 uses a windowed sinc.

`tools/cable/test.ps1` does it with the real cable, on a build machine of GitHub (Windows Server 2025), where another cable of
VB-Audio stands in for the microphone. There Better Mic installs VB-Cable by its own button and finds it without a restart, says
so when Windows refuses it the microphone and goes on once it may, and holds the cable so that nothing else plays into it. What
came out of "CABLE Output", ten times in turn:

| | 0.3.0 | 1.0.0 |
|---|---|---|
| Delay of the whole measurement, which takes 73 to 129 ms by itself | 137 to 152 ms | 131 to 155 ms |
| 1 kHz tone above everything else | 63 to 70 dB, once 28 dB | 64 to 77 dB |
| 5 kHz | 36 to 58 dB, 0.3 dB too quiet | 51 to 61 dB, at the right level |
| 12 kHz | 25 to 45 dB, 1.7 to 2 dB too quiet | 41 to 53 dB, at the right level |

The 28 dB are a gap in the sound: that machine shares its processor with others. 1.0.0 had such gaps too, in 2 of 9 turns.
Since the wait at an output grows before it runs empty and not after, 20 turns had none in the tones; in one of them 13 ms were
missing just before. So on a PC that is this short of time a gap stays possible.

Each filter gives the same sound as before: over a recording of speech the difference is at least 105 dB below the signal, and
seven of the eleven give the same to the last bit. `mic/dsp/golden_tests.blood` holds samples of the old output and
checks them with every test run.
