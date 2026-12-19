# ADR-0006: Client memory — measurements and renderer

Status: measured, decision on further reduction open · Date: 2026-12-19

## Context
PRD §13 caps client RAM at 150 MiB; the product goal is a client that costs as little
as possible, above all while a game runs. These numbers say where the memory goes.

## Setup
Windows 10 Pro 19045, Ryzen 7 7800X3D, NVIDIA GPU, release builds, server on
localhost, one other user talking. "Task Manager" is the *private working set*
(`\Process(*)\Working Set - Private`), the value Task Manager shows; "commit" is
private bytes. Measured 4–6 s after start (`mem.ps1`: start, wait, minimize, restore).

## Measurements

| Build / state | Task Manager | Commit | Threads |
|---|---:|---:|---:|
| `teamsay-spike connect` (audio + network, no window) | **2.6 MiB** | 3.8 MiB | 32 |
| Desktop, glow, not connected | 35.7 MiB | 72 MiB | 15 |
| Desktop, glow, connected, audio running | 46–51 MiB | 82 MiB | 21 |
| Same, window minimized | 46–50 MiB | 81–86 MiB | 21 |
| Desktop, **wgpu** (DX12), not connected | 183 MiB | 466 MiB | 37 |
| Desktop without egui's bundled fonts (glow, connected) | 47 MiB | 82 MiB | 21 |

Binary: 14.2 MiB with glow, 20.6 MiB with wgpu.

## Findings
- Voice and network cost ~3 MiB. Almost everything else is the window: OpenGL driver,
  winit, egui. Minimizing does not release it.
- wgpu costs ~4× more than glow; glow stays.
- egui's bundled fonts (Ubuntu, Hack, emoji) were not used; removing them changed
  little (~1–3 MiB) but is kept — Inter covers Latin and Cyrillic.

## Options to go further (not decided)
1. **Tray mode that drops the window.** While hidden to the tray, destroy the window and
   its GL context and keep only audio + network (~3 MiB + tray icon); recreate the window
   when opened. eframe cannot recreate its window, so this means driving egui-winit +
   egui_glow from our own winit loop. Biggest win for the "game is running" case.
2. **Software renderer** (CPU raster into a `softbuffer` window): avoids the GPU driver
   entirely; expected ~10–20 MiB with the window open, some CPU per repaint. The existing
   crate (`egui_software_backend` 0.0.3) targets egui 0.34 and is experimental — it would
   need porting to 0.38.
3. Both.
