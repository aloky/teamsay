# ADR-0010: Server certificates — trust on first use without a prompt

Status: accepted · Date: 2026-12-19 · Deviates from PRD §10 (see below)

## Context
Servers use a self-signed certificate created on first start. Until now the client
had to be given its SHA-256 fingerprint by hand before the first connection. PRD §10
asks for "a trusted CA, or a fingerprint explicitly confirmed at the first
connection (TOFU); on a certificate change, block automatic connection and warn the
user; never disable certificate verification".

The project owner asked for TeamSpeak's behaviour: enter the address (and a password,
later) and connect, with no confirmation window.

## Decision
- **First connection to an address**: the client accepts the certificate the server
  presents and remembers its fingerprint in `%APPDATA%\TeamSay\known_servers`
  (`host:port FINGERPRINT` per line; not secret). No prompt; the chat log shows
  "New server: its certificate is remembered (09:F0:20:07…)".
- **Later connections**: only the remembered certificate is accepted.
- **Changed certificate**: the connection is stopped and a warning shows the old and
  new fingerprints, explaining both causes (reinstalled server, or interception).
  Only the explicit button "Trust the new certificate" replaces the remembered
  fingerprint and reconnects; "Cancel" is the default. Nothing reconnects on its own.
- **Pinning up front stays possible**: a fingerprint typed in the connect dialog, a
  bookmark or `--connect ADDRESS FINGERPRINT` pins from the first connection.
- Addresses are normalised for the lookup (`Example.org` = `example.org:7443`).
- TLS verification is never off: in first-use mode the TLS 1.3 handshake signature is
  still checked against the presented certificate, so the server must hold its key.
  Only the decision *which* certificate to trust moves to first use.

## Deviation from PRD §10 and why
The PRD wants the first fingerprint explicitly confirmed. Without a prompt, an
attacker who intercepts **the very first** connection to a server can present their
own certificate and it will be remembered. A prompt rarely prevents this in practice
— users accept fingerprints they cannot check — while it costs every user a step
TeamSpeak and SSH (`StrictHostKeyChecking=accept-new`) do not ask for. Every later
connection is protected the same way in both designs, and the change warning is
kept as the PRD requires. Users who want first-connection protection paste the
fingerprint from the server owner.

## Verification
- Transport (real QUIC): first-use mode returns the server's fingerprint, which then
  pins successfully; a pinned mismatch fails with `CertificateChanged` carrying the
  expected and presented fingerprints.
- `known_servers` round-trips and skips malformed lines; address keys are normalised.
- By hand: first connection without a fingerprint connected and stored it; the
  reconnect used it; a server on the same address with a new certificate was refused
  by the client ("invalid peer certificate" in the server log), `known_servers` was
  left unchanged, and the warning window showed both fingerprints.
