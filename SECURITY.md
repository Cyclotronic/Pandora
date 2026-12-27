# Security Policy

## Supported versions

Security and hardware-safety fixes are made against `main`. Only `v0.2.1` and
newer releases are supported for live bench use.

> [!CAUTION]
> Versions `0.2.0` and earlier are superseded due to an HP 3458A input
> protection defect in `57xxCal`: when high-voltage unlock was enabled, ACV
> tables inherited from the Fluke 5700A/5720A manual (`750 V` RMS / `1,061 V`
> peak on `AC1100V` and `1,000 V` RMS / `1,414 V` peak in verification) could
> exceed the HP 3458A `700 V` RMS / `1,000 V` peak rating (`1,200 V` peak
> non-destructive), and VXI-11 sessions could refuse `STBY` after a read
> timeout. Anyone who downloaded `v0.2.0` or earlier source or binaries should
> update to `v0.2.1` immediately.

## Reporting a vulnerability

Do not disclose a suspected vulnerability in a public issue. Use the
repository's private vulnerability reporting page:

https://github.com/Cyclotronic/Pandora/security/advisories/new

Include the affected version and operating system, transport backend, clear
reproduction steps, and expected impact. Do not include credentials, private
network addresses, or serial-numbered calibration archives.

## Safety and security boundaries

`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A` run locally and initiate outbound connections only to
user-configured instrument endpoints (system VISA runtime, TCP socket to a
Prologix Ethernet or VXI-11 LAN gateway, local serial port, or the in-memory
virtual bench), plus an optional operator-initiated `GET` to
`https://api.github.com/repos/Cyclotronic/Pandora/releases/latest` when `Check
GitHub for Updates` is clicked. None of the binaries open a listening network port
unless `--web` (or `--headless`, or the in-app Web Server toggle) is explicitly
enabled.

When `--web` is enabled:

- Default bind addresses are loopback-only (`127.0.0.1:6380`, automatically stepping across `6381..=6389` when sibling Pandora tools run concurrently).
- As installed, no Control PIN is set: state and control routes work without
  sign-in, and operators may bind beyond loopback (`0.0.0.0`) with or without a
  PIN (note that on a LAN without a PIN, any host that can reach the port can
  start a run or change calibrator outputs).
- An optional Control PIN can be configured (`--set-pin` or `Web & OS Service`)
  and is stored only as a salted `SHA-256` digest. Once a Control PIN is
  configured, every state and control route refuses unauthenticated requests
  (`401`), except physical Emergency Standby (`POST /api/emergency-standby`),
  which remains available at all times without a PIN so an energized calibrator
  can always be returned to `STBY`. Cross-origin `POST` requests are refused by
  `Origin` and `Host` header checks regardless of PIN configuration.

Instrument write safety is enforced at the session layer before bytes reach a
transport backend:

- Read-only mode permits identification and status queries while refusing
  output, calibration, and service commands (`OPER`, `OUT`, `CAL_*`, `FORMAT`,
  `ACAL`, and `*IDN?` on HPL 3458A sessions).
- Setpoints above `100 V` require explicit operator high-voltage unlock.
- `FORMAT ALL` and `FORMAT EVERYTHING` are refused unconditionally in all modes.
