# Fluke 5450A Resistance Calibrator — IEEE-488 Communication Reference

## Interface Profile
- IEEE-488.1 (1978): `SH1, AH1, T8, L4, SR0, RL1, PP0, DC1, DT0, C0`.
- Does **not** support SCPI `*IDN?` or `ID?`. Use `STAT;` (or `STATUS;`) for identification and state inspection.
- Commands are case-insensitive, ignore spaces, are separated by `,` or `;`, and terminate with `CR`, `LF`, and/or `EOI`.
- Talker replies terminate with `LF + EOI`.

## Core Commands
- `STAT;` / `STATUS;` — returns fixed 50-character status string (display, mode, multiplier, units, cal switch, ext guard, 2-wire comp, personality, error flag `00`/`01`).
- `VALUE;` / `?;` — returns characterized resistance in ohms (`1E50` when `OPEN`).
- `OUTPUT <ohms>;` — selects a cardinal resistance.
- `SHORT;` — selects near-0 Ω short.
- `OPEN;` — disconnects resistor network (safe standby state).
- `2 WIRE COMP ON;` / `2 WIRE COMP OFF;` — controls 2-wire compensation.
- `EXT GUARD ON;` / `EXT GUARD OFF;` — controls external guard.
- `CLEAR;` — resets to `OUTPUT MODE`, `OPEN`, `X1`, `PPM`, `2 WIRE COMP OFF`, `EXT GUARD OFF`.

## Calibration / Entry Commands (Write-Gated)
- `ENTRY MODE;`, `ENTRY <number>;`, `ENTER;`, `DELETE;`, `PERSONALITY <string>;`.
- **Safety note**: When the rear-panel `CALIBRATION` switch is `ENABLE` (`CAL` or `SPCAL` in `STAT;`), `ENTER;` overwrites non-volatile EAROM!
