# Datron / Wavetek Model 1271 — Service & Verification Reference

## Warm-Up & Selfcal
- Allow at least **4 hours** of continuous warm-up in a `23 °C ± 1 °C` laboratory environment
  before precision 8½-digit verification.
- Keep `SELFCORR ON` during normal metrology operation so internal Selfcal corrections are applied.

## Non-Disruptive Diagnostics
- `*TST?` runs the internal self-test and returns `0` when all checks pass.
- `ERR?` drains any queued syntax, range, or hardware fault messages without altering calibration
  memory.

## Safety & Parking
- Always park the instrument on `DCV 1000,RESL6,FAST_OFF,FILT_OFF` between automated runs or
  after an error so the front-end attenuator is protected against unexpected voltages.
