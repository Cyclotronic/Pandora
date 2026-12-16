# Keithley 2400 SourceMeter — Service & Diagnostics Reference

## Preconditions
- Disconnect all DUT leads from Front and Rear terminals before running built-in diagnostics (`*TST?`).
- Confirm Front/Rear terminal switch position matches `:ROUT:TERM?` (`FRON` or `REAR`).

## Read-Only Diagnostics
- `*IDN?` — verify model (`MODEL 2400`), firmware revision, and serial presence.
- `*TST?` — non-destructive power-on self-test (`0` = pass).
- `:SYST:ERR?` — drain SCPI error queue.
- `:OUTP:STAT?` — verify confirmed hardware output relay state (`0` = OFF, `1` = ON).

## Persistent Write Boundaries
- Calibration commands (`:CAL:*`) are unconditionally blocked by Pandora's `SmuCharacterization` transport safety gate.
- If communication is lost mid-sweep, Pandora marks hardware `STATE UNKNOWN` and requires operator verification before re-enabling output.
