# ADR-0027: Echo cancellation and equal loudness

Status: accepted · Date: 2026-12-26

## Context
Somebody with speakers sends everybody's words back to them. And microphones differ: some people are
hard to hear, others too loud, and setting a volume for each by hand is a chore.

## Decision
- **AEC3**, the echo canceller of WebRTC, through `sonora`, its version in Rust: no C++ to build. It
  needs Rust 1.91.
- The playout thread gives the encoder thread a copy of everything it plays, sounds of the app too.
  AEC3 finds out by itself how much later the echo comes.
- It works **before noise suppression** and before the loudness is measured: an echo must not open the
  microphone. Not while muted; what it has learnt about the room is kept.
- The microphone check does without it: there the user wants to hear themselves.
- **Equal loudness is made where one listens**, not where one talks: it also helps with people who
  have an older version. Each voice is brought towards -23 dBFS, by 12 dB at most, up slowly and down
  quickly. Pauses and noise do not count. The volume chosen by hand comes on top.
- The size of a talking avatar still shows how loudly somebody talks, not how loudly they are played.
- Both are **on by default**, also for those who update, each with a switch.

## Limits
- 9 ms more delay while echo cancellation is on.
- When both talk at once and the speakers are much louder than the user, the user gets quieter.
- Nobody is made louder than by 12 dB.

## Verification
Two voices of Windows in a simulated room (reflections for 100 ms), on one computer:

| The echo comes after | First second | From the 5th second on |
|---|---|---|
| 40 ms | -20 → -58 dB | -22 → -76 dB |
| 120 ms | -20 → -59 dB | -24 → -76 dB |
| 250 ms | -21 → -51 dB | -23 → -76 dB |

- The user talking alone lost 0.8 dB. The processor needed 0.4 % of one core.
- Not measured with real speakers and microphones yet.
