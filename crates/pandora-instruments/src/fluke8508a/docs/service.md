# Fluke 8508A — Service & Safety Notes

- **Warm-Up**: Allow at least 4 hours of warm-up at `23 °C ± 1 °C` before primary verification runs.
- **Self-Test**: `*TST?` runs the internal self-test (`0` = pass) followed by `ERR?` error-queue drain.
- **Safe Parking**: Between runs or after a fault, Pandora parks the meter on `DCV 1000,RESL6,FAST_OFF,FILT_OFF` to keep the high-voltage divider engaged.
- **Input Ceilings**: Never exceed `±1050 V` DC, `1050 V rms` / `2 × 10^7 V·Hz` ACV, or `20 A` on the high-current terminal.
