# HP / Agilent / Keysight 3458A: service

Diagnostics, backups and protected writes. Everything here goes beyond normal measuring; read the Operation tab first. Nothing on this page is sent unless the operator starts that action.

## Read-only diagnostics

- Service footprint: one snapshot of `ID?`, `REV?`, `OPT?`, `TEMP?`, `CALSTR?`, `CALNUM?`, `AUXERR?`, the error queue (`ERRSTR?`), and the constants `CAL? 2941`, `CAL? 2,1`, `CAL? 1,1` and `CAL? 72`.
- `AUXERR?` is decoded into named hardware error bits.
- Self-test: sends `TEST`, waits for the meter to report ready (about 80 s on hardware, with a 150 s ceiling), then reads `AUXERR?` and drains `ERRSTR?`. It can be cancelled while waiting.
- `CAL? 72` and `TEMP?` are the quantities used to watch the A3 converter over time.

## Backups (read-only)

- Constants backup: identification, `CALNUM?`, `CALSTR?`, `TEMP?` and the chosen `CAL? <index>` values, with the capture time.
- All constants: `CAL? 1,1` to `CAL? 253,1`. An index that is not implemented or times out is skipped after the error queue is drained, and the rest are still captured. The result is saved as a delimited text file.
- Calibration memory image: the 2 KB calibration memory is read as 2048 words with `MREAD`, from `0x60000` upward in steps of 2 (the last address is `0x60FFE`), and the high byte of each word is kept.

Take the calibration memory backup with the "CalRAM Backup" action under "Service" before any protected write.

## Protected writes

All of these change stored calibration and need the matching write gate to be unlocked. The application refuses them otherwise.

- External artifact adjustments: `CAL 0` (zero, with a low-thermal short on the active terminals), `CAL` with a `10 V` standard, and `CAL` with a `10 kΩ` standard. Each takes the meter's security code when one is set. The application prompts for each connection before it sends the command.
- Calibration string: `CALSTR` with a message of 1 to 75 printable ASCII characters. An empty message and the characters `'`, `"` and `;` are rejected.
- Calibration memory image write: a validated 2048-byte image is first staged in the meter's settings RAM, then written to calibration memory in four phases, checksum words last. Before writing, the application reads the current image and saves it as a timestamped backup; if the backup cannot be read or saved, nothing is written. After writing, it reads every byte back and compares; a difference is reported as an error with the first differing offset and the backup path. The separate Verify action remains available. The firmware major version is read first, and a firmware outside revisions 2 to 9 is refused. The write can be cancelled between steps.

Autocalibration (`ACAL`) also updates stored constants. It is described in the Operation tab.

## After a fault

- Read `ERRSTR?` until it returns code 0, and `AUXERR?` for hardware bits.
- The safe state used after a fault, and the emergency reset (`RESET`), are listed in the Operation tab.
