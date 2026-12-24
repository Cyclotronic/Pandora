# Keithley 2635A Low-Current System SourceMeter — Service & Diagnostics Reference

## Preconditions
- Cap rear triax connectors with clean dust/shield caps when checking open-circuit zero-current floor (< 20 fA typical).
- Confirm hardware Safety Interlock continuity before testing the `200 V` range.

## Diagnostics
- `*IDN?` — confirms `MODEL 2635A` and firmware revision.
- `print(errorqueue.count)` / `print(errorqueue.next())` — check for error `5042` (cannot perform requested action while interlock is open) or compliance trips.
- Verify low-current zero offset with open triax fixture before guarded leakage sweeps.

## Persistent Write Boundaries
- `smua.cal.*` commands are blocked by Pandora's `SmuCharacterization` safety gate.
