# Fluke 5700A / 5720A / 5730A (+ 5725A): service

Diagnostics, backups and protected writes. These actions go beyond sourcing; read the Operation tab first. Command details and timeouts are in the Communication tab.

## Diagnostics (no stored change)

- Self-diagnostics: the output is put in standby. The mainframe run sends `*TST?` and then `DIAG D5700` (or `DIAG ALL` with a 5725A attached); the 5725A-only runs send `DIAG DV5725` or `DIAG DI5725`. The run uses `DIAGFLT CONT` so all faults are collected. The status byte is polled about once a second, and the run can be cancelled.
- On a transport error or timeout the application clears the interface and stops sending, rather than adding commands to a stalled bus.
- Only if the unit halts on a fault despite `DIAGFLT CONT` does the application ask the operator whether to continue.
- Faults are read with `FAULT?` until it returns `0`; `EXPLAIN?` gives the text.

## Calibration check (no stored change)

- `CAL_CHK` runs the calibration check without committing anything to EEPROM. The application reads `CAL_RPT? CHECK`, parses the shifts from that report text, saves the report and appends the shifts to a history file. It does not send `CAL_SHIFT?` in this check.
- Constant lists (`CAL_CLST?`) can be read. A readable list is not a restore procedure.

## Backups

- Capture a `.cal5700.json` backup in the Cal Data Vault before enabling calibration writes.
- The application treats `CAL_SLST?` as optional on older firmware. Check it returned a complete list before relying on a backup that depends on it.

## Protected writes

These change stored calibration. Adjustment runs are unlocked with "Unlock Adjustments" (the "Adjustment Unlock Password" field). With the rear `CALIBRATION` switch in `NORMAL` the unit raises fault `845` on a store.

- `CAL_ZERO`: the application puts the unit in standby and sends `CAL_ZERO; *OPC`. It does not check the rear switch or ask for a password, and the button's hover text says neither is required. The printable help guide (Phase 1: Internal Zero Calibration) instructs setting the rear `CALIBRATION` switch to `ENABLE` first.
- `CAL_REF`, `CAL_ADJ` and `CAL_STORE`: artifact capture, the internal transfer, and the commit. `CAL_STORE` resets `TW1..TW60` to `1.0`, so it is done before any range adjustment.
- Range adjustment: `CAL_RNG`, trim with `INCR`, preview with `CAL_RNG NULL`, then `CAL_RNG STORE`. If the store fails the application returns the unit to standby.
- `FORMAT RNG` resets the range tweak constants to `1.0`.
- 5730A security: the application reads `CAL_SECURE?`, unlocks with the unit's configured passcode entered in `2. Calibrate & Verify`, checks that it reads `0`, and locks again with `CAL_SECURE ON`, checking it reads `1`.
- Service constant access (read and write of single constants) runs inside a guarded session that always closes on exit, even after an error. A written constant is read back from the EEPROM set to verify it.

The artifact connections for these steps are in the printable help guide (Phase 1 and Phase 2).

## Not performed

- `FORMAT ALL` and the other commands blocked in every mode are never sent.
