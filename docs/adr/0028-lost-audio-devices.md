# ADR-0028: Audio starts again after its device was lost

Status: accepted, 2026-12-26

## Context

cpal stops a stream for good when its device disappears or, on macOS, changes its sample
rate (`DeviceNotAvailable`, `StreamInvalidated`). A Bluetooth headset does the latter when
its microphone starts. TeamSay only counted these errors: the connection stayed and the
user was not heard, without a word about it.

## Decision

- The streams mark themselves as lost on these errors. While connected, the client looks
  every half a second and starts the audio again, the same way as after a change in the settings.
- The first try comes after 0.5 s, the pause then doubles up to 16 s. Opening a headset can
  itself change its rate, so tries without a pause could go on for ever.
- It never gives up: a headset plugged in again is used again. The same goes for audio that
  did not start when connecting.
- The user is told once when it fails, and when it works again or other devices are used.
  A restart on the same devices is silent.
- The microphone check does not restart: it ends with a message.

## Not checked

With real Bluetooth headsets on a Mac.
