# Privacy

`Pandora` (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`) contains no telemetry,
analytics, crash uploader, background update daemon, or maintainer-operated
network endpoint.

Network and serial traffic occurs only when the operator connects to a
configured instrument endpoint (system VISA, Prologix Ethernet/USB, or VXI-11
LAN gateway), explicitly enables the local embedded web console (`--web`), or
clicks `Check GitHub for Updates` in the `About` dialog (which sends a single
read-only `GET` request to `https://api.github.com/repos/Cyclotronic/Pandora/releases/latest`
with no bench or instrument data).
Calibration backups (`.cal5700.json`, `.3458a.json`), `CAL? 72` drift CSVs and
archived sessions (`cal72_logs/`, `archive_<UTC>/`), CSV/JSON exports, PDF
certificates, local state files (`Pandora-57xx.local.json`, `Pandora-Datron.local.json`,
`Pandora-3458A.local.json`), portable configuration bundles (`*.config.json`), and optional GPIB `.jsonl` bus
traces are written only to local directories chosen by the operator. Web Control
PINs are stored solely as salted `SHA-256` digests, never in plaintext.

Calibration backups, PDF reports, and `.jsonl` bus logs record instrument model
and serial numbers as returned by the connected hardware, along with configured
gateway hostnames or VISA resource strings. Review and redact those files before
attaching them to a public issue if serial numbers, hostnames, or network
addresses are sensitive in your environment.
