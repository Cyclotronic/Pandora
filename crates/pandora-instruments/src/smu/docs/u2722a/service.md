# Keysight / Agilent U2722A — Service & Diagnostics Reference

## Preconditions
- Disconnect DUT leads from the 3-channel terminal block before running `*TST?`.
- Verify USBTMC driver enumeration in the host VISA runtime (Windows/Linux).

## Diagnostics
- `*IDN?` — confirms `Agilent Technologies,U2722A` or `Keysight Technologies,U2722A` and firmware revision.
- `*TST?` — executes internal self-test (`0` = pass).
- `SYST:ERR?` — drains SCPI error queue (`+0,"No error"`).
- `OUTP? (@1:3)` — confirms all 3 channel output relays are `0,0,0` (OFF).

## Recovery
- Issue `OUTP OFF, (@1:3)` followed by `*CLS` to clear latched status/errors.
- Calibration commands (`:CAL:*`) are blocked in `SmuCharacterization` mode.
