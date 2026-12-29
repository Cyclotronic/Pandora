# Fluke 5450A Resistance Calibrator — Service & Calibration Reference

## Volatile 2-Wire Enhancement (24-Hour Accuracy)
1. Ensure rear-panel `CALIBRATION` switch is `DISABLE` (`STAT;` chars 24..28 blank).
2. Connect the 2-wire DMM/leads to `OUTPUT HI/LO`.
3. Select `SHORT;` and `2 WIRE COMP ON;`.
4. Read the short resistance on the DMM, then send:
   `ENTRY MODE;` -> `ENTRY <dmm_short_ohms>;` -> `ENTER;` -> `ENTRY MODE;` -> `ENTER;`.
5. The temporary lead-resistance offset persists until power-cycle and is valid for 24 hours.

## Non-Volatile SPCAL EAROM Adjustment
1. Place rear-panel switch to `SP CAL` and `CALIBRATION` switch to `ENABLE` (`STAT;` reports `SPCAL`).
2. For each cardinal resistance (or `SHORT` with `2 WIRE COMP ON` for 2-wire zero):
   - Select the resistance (`OUTPUT <nominal>;` or `SHORT;`).
   - Measure the true resistance with a primary resistance standard / bridge / reference DMM.
   - Send `ENTRY MODE;` -> `ENTRY <actual_ohms>;` -> `ENTER;`.
   - Confirm the displayed shift and read back `VALUE;` in `OUTPUT` mode.
3. Return the rear-panel `CALIBRATION` switch to `DISABLE` when finished to hardware-protect EAROM.
