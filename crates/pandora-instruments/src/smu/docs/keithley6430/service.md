# Keithley 6430 — Service & Diagnostics

## Routine Verification Checks
1. **Open-Circuit Offset Check (PreAmp)**: Cap the triax Input/Output connector with a shielded metal cap, select the `1 pA` range at `NPLC = 10`, and verify dark offset current is `< 1 fA` after warm-up (1 hour minimum).
2. **PreAmp Cable Inspection**: Inspect the multi-pin Remote PreAmp interconnect cable for bent pins or loose locking collars; intermittent PreAmp communication causes range clamping at 1 µA.
3. **Compliance Flag Verification**: Bit 3 (`0x08`) of the 5th CSV field in `:READ?` reports active compliance limiting.

## Emergency Safe-State Sequence
1. `:ABOR`
2. `:OUTP OFF`
3. IEEE-488 Device Clear (`DCL`)
4. `*RST` and `*CLS`
