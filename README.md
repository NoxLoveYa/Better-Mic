# Better Mic

Cleans up your microphone and hands your voice to Discord, OBS or a game, through a virtual cable. For Windows 10 (1809)
and 11 on x64.

![Voice: what your microphone hears, and what others hear](docs/images/voice.png)
![Filters](docs/images/filters.png)
![Lights of the QuadCast 2 S](docs/images/lights.png)

- **Tune to my voice**: you are silent, talk, whisper, shout and type for a few seconds each, and it sets the filters from that.
- **Filters**: noise remover (RNNoise, or NVIDIA on an RTX card), hum remover, gate, expander, equaliser, compressor, upward
  compressor, limiter, gain, delay and polarity, in any order. Presets are small files you can share.
- **Lights** of the HyperX QuadCast 2 S: colours, effects, painting, your voice, and red while you are muted.

## Start

1. Run `Better-Mic-Setup-1.0.0.exe`. It installs for you alone and needs no administrator rights. It is not signed, so
   Windows may warn before the first start.
2. Better Mic offers to install [VB-Cable](https://vb-audio.com/Cable/), the virtual cable, when it is missing. That one asks
   for administrator rights.
3. In Discord, OBS or the game, choose **CABLE Output** as the microphone.

It starts with Windows, which you can turn off in Settings. `Ctrl+S` saves the preset, `Ctrl+Z` undoes, and a double click on
a slider puts it back.

**From 0.3.0 or older:** quit the old one first (icon beside the clock), as it keeps the cable for itself. Your presets are where
they were, and your settings are taken over at the first start. The old files stay as they are.

Everything is in `%APPDATA%\dev.bettermic.app`: `settings.json`, and `presets\`.

## Build it

This version is written in [Blood](https://github.com/anomalyco/blood), with [blood-ui-kit](https://github.com/NoxLoveYa/blood-ui-kit)
for the window. You need [Blood 0.0.24](https://github.com/anomalyco/blood/releases/tag/v0.0.24) with Clang and the Build
Tools of Visual Studio, and [Inno Setup 6](https://jrsoftware.org/isdl.php) for the installer.

```
blood pkg fetch              # once
.\build.ps1                  # the program into out\stage, the installer into out\setup
blood test mic               # filters, lights, tuning, files
blood test app               # what the app does, without a screen or a device
setup\test.ps1               # installs, updates and removes it for real, under another name
```

To try a build beside the Better Mic you use, give it a folder of its own: with `BETTER_MIC_HOME` set it keeps its files
there, does not touch the start with Windows and takes over no old settings.

[docs/HOW-IT-WORKS.md](docs/HOW-IT-WORKS.md) says how it is built, what is not in Blood and why, and how it compares with 0.3.0.

## Thanks to

RNNoise by Jean-Marc Valin and nnnoiseless by Joe Neeman: the noise remover is a port of it, and the licence of its weights is in
[mic/dsp/RNNOISE-COPYING.txt](mic/dsp/RNNOISE-COPYING.txt). VB-Cable is by VB-Audio, who live from donations.
The installer puts [the licences](setup/Licences.txt) beside the program.
