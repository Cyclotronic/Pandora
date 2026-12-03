# Privacy

`cal5700` contains no telemetry, analytics, crash uploader, update service, or
maintainer-operated network endpoint.

Network and serial traffic occurs only when the operator connects to a
configured instrument endpoint (system VISA, Prologix Ethernet/USB, or VXI-11
LAN gateway). Calibration backups (`.cal5700.json`, `.3458a.json`), CSV/JSON
exports, PDF certificates, and optional GPIB `.jsonl` bus traces are written
only to local directories chosen by the operator.

Calibration backups, PDF reports, and `.jsonl` bus logs record instrument model
and serial numbers as returned by the connected hardware, along with configured
gateway hostnames or VISA resource strings. Review and redact those files before
attaching them to a public issue if serial numbers, hostnames, or network
addresses are sensitive in your environment.
