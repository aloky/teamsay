# Memory and CPU next to Discord and TeamSpeak

Measured on 2026-12-26: Ryzen 7 7800X3D, 31 GB RAM, Windows 10 Pro 19045. Every program is
connected to a server, **nobody talks**. All processes of a program are added up; memory is the
private working set (what Task Manager shows), averaged over 40–60 s; CPU is process time over the
same period.

| | Memory | CPU, % of one core | On disk | Processes | Threads |
|---|---:|---:|---:|---:|---:|
| TeamSay 0.2.0, window open | 3.3 MB | 0.5 | 11 MB | 1 | 19 |
| TeamSay 0.2.0, in the tray | 1.6 MB | 0.7 | 11 MB | 1 | 14 |
| TeamSpeak 3.6.2, window open | 106 MB | 1.7 | 237 MB | 2 | 135 |
| Discord 1.0.9275, as it was running | 316 MB | 0.5 | 484 MB | 6 | 180 |

Servers, one client connected: TeamSay 1.8 MB, TeamSpeak 3.13.9 14.7 MB.

## Read with care

- One measurement each. CPU use this low varies from run to run; the difference is not a result.
- Discord had been running for days, its window was left as it was. TeamSay and TeamSpeak were
  freshly started, with a server on the same computer.
- The programs do not do the same: Discord also has video, screen sharing, text history and bots.
- Private working set is what a program holds in RAM now. TeamSay gives pages back when its
  window closes; its private bytes were 7.3 MB with the window and 5.6 MB in the tray
  (TeamSpeak 229 MB, Discord 569 MB).

## Not measured yet

- **During a conversation**: CPU and memory with somebody talking.
- Voice delay, sound quality and behaviour on a bad network, compared with the others.
