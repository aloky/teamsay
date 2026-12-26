# Memory and CPU next to Discord and TeamSpeak

**Preliminary.** A few short measurements on one computer. [Check it yourself](#check-it-yourself):
it takes a minute, and your numbers are welcome in an
[issue](https://github.com/aloky/teamsay/issues).

![Memory in use on Windows, connected, nobody talking: TeamSay 0.10.0 4.1 MB, TeamSpeak 3.6.2 66 MB, Discord 1.0.9275 316 MB. On disk: 13, 237 and 484 MB](../site/assets/memory.png)

Measured on 2026-12-26: Ryzen 7 7800X3D, 31 GB RAM, Windows 10 Pro 19045. Every program is
signed in or connected to a server, **nobody talks**. All processes of a program are added up. Memory is
the private working set, which Task Manager shows as "Memory".

| | Memory | CPU, % of one core | On disk | Processes |
|---|---:|---:|---:|---:|
| TeamSay 0.10.0, window open | 4.0–4.2 MB | 0.3 | 13 MB | 1 |
| TeamSay 0.10.0, in the tray | 2.1 MB | 0.1–0.7 | 13 MB | 1 |
| TeamSpeak 3.6.2, window open | 66 MB | 2.0–3.7 | 237 MB | 1 |
| Discord 1.0.9275 | 316 MB | 0.5 | 484 MB | 6 |

Servers with one client connected: TeamSay 2.0 MB, TeamSpeak 3.13.9 14.7 MB.

**In a conversation** TeamSay 0.10.0 takes 4.7–4.9 MB and 0.8–1.9 % of one core: window open, the microphone
sends all the time through noise suppression and echo cancellation, and one other person is heard. The
other person was a program that sent very quiet noise; it got 2096 to 2100 of 2100 packets.

TeamSay 0.2.0 took 3.3–3.6 MB with its window and 1.6 MB in the tray. Since then came noise suppression, echo
cancellation, equal loudness, drawn characters and the lobbies.

## Read with care

- TeamSay: three runs, each freshly started, 15–18 s each. TeamSpeak: three to four runs of 30–45 s. Discord
  and the servers: one run each.
- Discord had been running for days, and its window was left as it was. TeamSay and TeamSpeak were
  freshly started, with their servers on the same computer.
- TeamSpeak had its window for the privilege key open. Its very first start, with the windows of the first
  setup, took 106 MB; that is not in the table.
- CPU use this low varies from run to run; do not read much into it.
- The programs do not do the same: Discord also has video, screen sharing, text history and bots.
- The private working set is what a program holds in RAM now, not all it has asked for. Private bytes:
  TeamSay 8.4 MB (6.6 MB in the tray, 9.1 MB in a conversation), Discord 569 MB.

## Not measured yet

- **The others in a conversation**: CPU and memory of TeamSpeak and Discord with somebody talking.
- Voice delay, sound quality and behaviour on a bad network, compared with the others.

## Check it yourself

On Windows 10 or 11:

1. Start the programs, connect each to a server and leave them alone for a minute.
2. Download [measure.ps1](../scripts/measure.ps1), look through it (it only reads what Windows
   reports) and run it in the folder where it is:

   ```powershell
   powershell -ExecutionPolicy Bypass -File measure.ps1
   ```

It finds TeamSay, TeamSpeak 3 and Discord among the running programs. For others give the names of their
processes: `-Programs teamsay,mumble`. For a longer run: `-Seconds 300`.

Without a script: in Task Manager, "Details", add up "Memory (private working set)" of all processes
with the program's name.

Discord and TeamSpeak are trademarks of their owners, who have nothing to do with TeamSay.
