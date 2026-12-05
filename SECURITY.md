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

`57xxCal` and `3458aStudy` run locally and initiate outbound connections only to
user-configured instrument endpoints (system VISA runtime, TCP socket to a
Prologix Ethernet or VXI-11 LAN gateway, local serial port, or the in-memory
virtual bench). Neither binary opens a listening network port unless `--web` (or
`--headless`, or the in-app Web Server toggle) is explicitly enabled.

When `--web` is enabled:

- Default bind addresses are loopback-only (`127.0.0.1:8750` for `57xxCal` and
  `127.0.0.1:8758` for `3458aStudy`).
- Operators binding beyond loopback (`0.0.0.0`) should configure a Control PIN
  (`--set-pin` or `Configuration -> Web & Security`). PINs are stored only as
  salted `SHA-256` digests.
- When a PIN is configured, unauthenticated browsers are restricted to read-only
  telemetry, plotting, and CSV downloads; all mutating endpoints require a valid
  session token, except physical Emergency Standby (`POST /api/emergency-standby`),
  which remains available at all times so an energized calibrator can always be
  returned to `STBY`.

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
