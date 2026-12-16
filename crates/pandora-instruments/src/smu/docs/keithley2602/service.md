# Keithley 2602 Dual-Channel System SourceMeter — Service & Diagnostics Reference

## Preconditions
- Disconnect DUT leads from both `smua` and `smub` rear screw-terminal blocks before diagnostics.
- Verify `smua.source.output` and `smub.source.output` are `0` (OFF).

## Diagnostics
- `*IDN?` — confirms model (`2602` / `2602A` / `2602B`) and firmware version.
- `print(errorqueue.count)` and `print(errorqueue.next())` — inspect and drain TSP error queue.
- `print(digio.readport())` — verify fixture Output Enable / handler bit states.

## Persistent Write Boundaries
- Calibration table writes (`smua.cal.*`, `smub.cal.*`) are blocked by Pandora's `SmuCharacterization` transport gate.
