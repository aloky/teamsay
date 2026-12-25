# ADR-0019: Overlay over games

Status: accepted · Date: 2026-12-26

## Context
In a game nobody sees who is talking. Overlays usually draw inside the game by loading code into
its process and hooking its graphics calls. That covers exclusive full screen too, but can crash
the game, needs code for every graphics API, and anti-cheat systems may treat it as a cheat.

## Decision
- **A window of our own** above the others: `WS_EX_TOPMOST`, layered with an alpha for each
  pixel, transparent to clicks, never activated, not in the taskbar. The game's process is not
  touched.
- **Shows** those who talk, or everyone in the channel, at most 10, in a corner of the screen where
  the user is working. Hidden while TeamSay itself is in front, in an AFK channel and offline.
  Off until chosen in the settings.
- **Drawn** by the same rasteriser as the window (ADR-0016). It knows no transparency of the
  whole picture, so the picture is painted on black and on white, and the difference is the alpha.
- **Only when something changed.** Ten times a second the client looks who is talking, which
  now also happens in the tray while the overlay is on.
- Plain Win32 calls in `platform.rs` instead of a winit window: winit activates a window when it
  is shown again, which would take the focus from the game.

## Measured
Windows 10, release build, in the tray, four people shown, 30 s: 3.2 MB private working set,
4.2 MB private bytes, 0.4 % of a core. Without the overlay: 1.6 MB.

## Limits
- Exclusive full screen covers it; games need the borderless window mode.
- Windows only. On macOS the setting is not shown.
- Not tested with real games yet.

## Verification
- The derived alpha, both sides, two scales; settings survive a restart.
- By a script: shown over the running program, which keeps the focus; a click at its place
  reaches the window below.
