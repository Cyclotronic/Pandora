# HP / Agilent 4142B — Service & Diagnostics Reference

## Preconditions
- Disconnect all triax cables from Force, Sense, and GNDU terminals before running mainframe/module self-tests.
- Verify the rear-panel safety interlock circuit and protective earth ground before enabling HPSMU (`41420A`) or HVU (`41423A`) channels.

## Diagnostics & Verification
- `UNT?` — confirms installed plug-in module inventory and slot addresses (note 2-slot width for `41420A`, `41422A`, `41423A`).
- `ERR?` — inspects mainframe error register (interlock open, compliance overflow, invalid slot/range).
- `*TST?` — runs built-in mainframe and module self-test (`0` = pass).

## Recovery
- Issue `CL` followed by `DZ` (zero output) to return all channels to a known open-circuit safe state.
- Calibration writes are blocked in `SmuCharacterization` mode.
