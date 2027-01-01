# Datron / Wavetek 4708 and 4808: service

Diagnostics, backups and adjustment. These go beyond sourcing; read the Operation tab first. Command codes are in the Communication tab.

## Diagnostics (no stored change)

- Standby self-diagnostics run with the output off (`O0=`). They check communication, read the status byte for active fail codes, probe functions `F0` to `F4` (and the `1000 V` range, in standby only) to see which options are installed, and check the `X0=` and `X1=` stores for integrity. They finish by restoring `O0=`, `F0=` and `R6=`.
- Over the bus the safe queries are `V3=`, `V2=`, `V0=` and the status byte, in `O0=` standby.
- The front-panel Stage 1 self-test (`TEST` key) is blocked while the bus holds the unit in remote. Release it to local first (Communication tab).

## Backup (read-only)

- The backup puts the unit in standby, then reads the stores `X0=` to `X6=` for a fixed list of ranges per function, and the calibration stamp `X8=`. The lists are: DCV `R1` to `R8`, ACV `R2` to `R8`, DCI and ACI `R1` to `R6` on the 4808 and `R1` to `R5` on the 4708, and the resistance ranges for the detected base. A range that returns a syntax or option error is skipped.
- The result is a manifest with the model, firmware, resistance range base and capture time, sealed with a SHA-256 digest that can be re-checked. The digest covers model, firmware, `X8=`, resistance range base and the entries; the capture time is in the manifest but not in the digest.

## Adjustment (protected writes)

Adjustment writes new constants to the instrument's non-volatile memory. Verification alone (`W0` active) writes nothing.

- Preconditions: the rear `RUN / CALIBRATION ENABLE` keyswitch must be in `ENABLE`. The application sends `O0=` then `W1=`; if the unit rejects `W1=` it clears the interface and reports that the switch is locked. It also checks that `W1` shows in the `V2=` status word.
- Steps, each followed by a status-byte and `V2=` check: `C3` zero, `C2` standard, `C1` set value with `M<measured>`, then `C0=` to commit. `C4` and `C5` are service linearity steps. The calibration stamp is written with `I` plus 16 characters.
- Four-wire resistance is adjusted before two-wire resistance, because the two-wire compensation uses the four-wire constants.
- Leaving adjustment mode: `O0=` then `W0=`, checked with the status byte.
- Connections for each adjustment are in the Help & Wiring guide (tab "2. 2×3 Wiring Diagrams (RS1 / RS2 / RS3)") and the Communication tab.
