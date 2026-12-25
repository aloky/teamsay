# ADR-0016: The window is drawn without a graphics driver

Date: 2026-12-26. Status: accepted. Replaces the OpenGL part of
[ADR-0006](0006-client-memory.md).

## Context

The client should take almost no memory and little disk space. ADR-0006 showed that nearly all
of its memory was the OpenGL driver, which stays loaded even with the window closed.

## Decision

- egui still lays the interface out and turns it into triangles. `raster.rs` (about 400 lines,
  no `unsafe`) fills them on the CPU, `softbuffer` puts the picture into the window.
  glow, glutin and egui_glow are gone.
- A frame is drawn only when something changed: input, a network event, somebody starts or
  stops talking, the ping. Ten times a second the client checks whether that is so.
- The window has no system frame; the title bar and its buttons are ours. Windows keeps the
  shadow, macOS a transparent title bar.
- Fonts contain only the needed characters (Latin, Cyrillic, Greek) and icons.
- Release builds use fat LTO and one codegen unit; interface and TLS helper crates are
  optimised for size, audio and drawing for speed.

## Measurements

Windows 10, release build, connected to a server on the same computer, audio running, window
360×640 at 100 % scale. "Task Manager" is the private working set.

| | OpenGL (ADR-0006) | Now |
|---|---:|---:|
| Window open, Task Manager | 17–22 MiB | 3–6 MiB |
| Window open, commit | 84–87 MiB | 7–9 MiB |
| Tray, Task Manager | 1.4–2.6 MiB | 1.3–1.5 MiB |
| Tray, commit | 63–71 MiB | 6–7 MiB |
| Window open and idle, CPU | not measured the same way | 0–0.6 % of a core |
| Size of the program | 14.4 MB | 10.7 MB |

While the pointer moves over the window it repaints and takes more: 8–14 % of a core in two
measurements. Left alone it painted twice in 12 s.

## Consequences

- Drawing costs CPU time in proportion to the window's size; a large window at a high scale has
  not been measured. The small default window suits this.
- Only what egui's triangles can express is drawn: no blur, no shaders.
- Not measured on macOS.
