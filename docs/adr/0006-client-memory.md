# ADR-0006: Client memory — measurements and renderer

Status: accepted — tray mode with own winit loop; OpenGL replaced in [ADR-0016](0016-drawing-without-a-graphics-driver.md) · Date: 2026-12-19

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

## Options considered
1. **Tray mode that drops the window.** While hidden, destroy the window and its GL
   context and keep only audio + network; recreate the window when opened. eframe cannot
   recreate its window, so this means driving egui-winit + egui_glow from our own loop.
2. **Software renderer** (CPU raster into a `softbuffer` window): no GPU driver; the
   existing crate (`egui_software_backend` 0.0.3) targets egui 0.34 and is experimental.
3. Both.

## Decision
Option 1. `apps/desktop` drops eframe and runs its own loop: winit 0.30, glutin 0.32,
egui_glow 0.38, tray icon via `tray-icon` 0.24 (0.28 needs Rust 1.92).

- Closing the window (X) or minimizing it hides TeamSay to the tray (both switchable in
  "Settings"). The window, GL context, painter and egui state are destroyed; voice and
  network keep running. The tray menu has open, mute, deafen and exit.
- After the window is destroyed, and once 3 s after it opens (startup touches memory
  later frames never use), the process calls `K32EmptyWorkingSet`. Pages the process
  still needs fault back in from the standby list.
- `--tray` starts without ever creating a window.
- One instance per Windows user: a named pipe `\\.\pipe\teamsay-<USERNAME>`; a second
  start asks the first to open its window and exits.

### Security note: `unsafe`
The workspace forbids `unsafe`. `apps/desktop` overrides it to `deny` and allows it in two
modules only, each block with a `SAFETY` comment:
- `gl.rs` — creating the GL context and surface (`glutin` and `glow` constructors are
  `unsafe`; eframe did the same internally);
- `platform.rs` — `GetCurrentProcess` + `K32EmptyWorkingSet` (Windows only).

### Rendering cost
No vsync: the window paints only on input and state changes, and with vsync the NVIDIA
driver busy-waited in SwapBuffers (~10 % of a core with the window idle). Instead the
shell caps painting at 60 fps, since egui asks for back-to-back frames during hover
animations. CPU numbers: [ADR-0008](0008-p0-measurements.md).

### Cost
- No accesskit (screen reader support) — eframe enabled it; can be added back via
  egui-winit's `accesskit` feature when needed.
- Reopening the window creates a new GL context (delay not measured yet).
- Commit (private bytes) stays at 63–70 MiB in the tray: the NVIDIA OpenGL driver stays
  loaded in the process. Those pages are out of RAM (pagefile-backed) until touched.

## Measurements after the change
Same setup, connected, one peer; `close.ps1` / `tray.ps1` in the session scratchpad.

| State | Task Manager | Commit |
|---|---:|---:|
| Window open, 15 s after start (with the 3 s trim) | **17 MiB** | 87 MiB |
| Window open, before the trim was added | 47–51 MiB | 84 MiB |
| Window reopened from the tray | 22 MiB | 87 MiB |
| In the tray (window closed or minimized) | **1.4–2.6 MiB** | 63–71 MiB |
| Started with `--tray`, window never opened | 2.8 MiB | — |

The PRD §13 cap (150 MiB) holds in every state.
