# Security Policy

## Supported versions

Security fixes are made against the current default branch. Once stable release
lines exist, the release notes will state which versions continue to receive
fixes.

## Reporting a vulnerability

Do not disclose a suspected vulnerability in a public issue. Use the
repository's private vulnerability reporting page:

https://github.com/Cyclotronic/cal5700/security/advisories/new

Include the affected version and operating system, transport backend, clear
reproduction steps, and expected impact. Do not include credentials, private
network addresses, or serial-numbered calibration archives.

## Safety and security boundaries

`cal5700` is a local desktop application that initiates outbound connections
only to user-configured instrument endpoints (system VISA runtime, TCP socket to
a Prologix Ethernet or VXI-11 LAN gateway, local serial port, or the in-memory
virtual bench). It opens no listening network ports.

Instrument write safety is enforced at the session layer before bytes reach a
transport backend:

- Read-only mode permits identification and status queries while refusing
  output, calibration, and service commands (`OPER`, `OUT`, `CAL_*`, `FORMAT`,
  `WIZARD`, `SETCCO`, `ACAL`, and `*IDN?` on HPL 3458A sessions).
- Setpoints above `100 V` require explicit operator high-voltage unlock.
- `FORMAT ALL` and `FORMAT EVERYTHING` are refused unconditionally in all modes.
- Guarded `SETCCO` restores verify backup SHA-256 digests and serial numbers,
  refuse simulator-origin manifests on physical instruments, capture a
  pre-restore snapshot first, and relock `WIZARD` on scope exit.
