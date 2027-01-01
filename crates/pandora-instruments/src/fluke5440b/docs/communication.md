# Fluke 5440A / 5440B — IEEE-488.1 Communication Reference

- Uses Fluke 5440 device-dependent messages (not SCPI; never send `*IDN?`).
- **Status & Queries**: `GVRS` (software version `dd.dd`), `GSTS` (Setup Status Byte `0..255`), `GERR` (Remote Error code), `GOUT` (output voltage), `GDNG` (long-term operation state), `GSPB` (Serial Poll Status Byte; bit 4 / 16 = settled, bit 5 / 32 = error).
- **Output Control**: `SOUT <volts>` (fixed-point, max 8 significant digits), `OPER`, `STBY`, `RESET`, `BSTO`, `ISNS`/`ESNS`, `IGRD`/`EGRD`, `DIVY`/`DIVN`.
- **Pacing**: 127-character input buffer; allow inter-command pacing (~180 ms) and ~5 s after `RESET` on live hardware.
