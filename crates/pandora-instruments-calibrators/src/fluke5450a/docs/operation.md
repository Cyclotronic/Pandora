# Fluke 5450A Resistance Calibrator — Operation Reference

## Output Capabilities
- **19 valid states**: `OPEN` (disconnected / safe standby), `SHORT` (near-0 Ω), and **17 cardinal resistances**:
  `1 Ω, 1.9 Ω, 10 Ω, 19 Ω, 100 Ω, 190 Ω, 1 kΩ, 1.9 kΩ, 10 kΩ, 19 kΩ, 100 kΩ, 190 kΩ, 1 MΩ, 1.9 MΩ, 10 MΩ, 19 MΩ, 100 MΩ`.
  (There is no `190 MΩ` output.)
- **Characterized Value Readback**: Because cardinal resistors can differ from nominal by up to ±1000 ppm (`1 Ω`, `1.9 Ω`) or ±500 ppm (`10 Ω`, `19 Ω`, `100 MΩ`), always query `VALUE;` after selecting an output and use the returned EAROM-characterized value as the reference resistance.

## Terminal & Compensation Modes
- **4-Wire Kelvin** (`2 WIRE COMP OFF;`): Connect `OUTPUT HI/LO` and `SENSE HI/LO`.
- **2-Wire Compensated** (`2 WIRE COMP ON;`): Connect `OUTPUT HI/LO` only. Above `190 kΩ`, 2-wire accuracy equals 4-wire accuracy.
- **External Guard** (`EXT GUARD ON;` / `EXT GUARD OFF;`): Connects guard terminal for high-resistance shielding (max `60 V` DC LO-to-GD with `EXT GUARD ON`, `2 V` DC otherwise).

## Protection Limits (`I_max` / `V_max`)
- Exceeding `I_max` or `V_max` can permanently shift internal resistance values and require recalibration (`SHORT`: 500 mA / 0.25 V; `1 Ω`: 400 mA / 0.4 V; `1.9 Ω`: 300 mA / 0.57 V; `10 Ω`: 100 mA / 1 V; `100 Ω`: 25 mA / 2.5 V; `100 kΩ .. 100 MΩ`: max 50 V DC).
- Warm-up time: 2 hours from 18..28 °C (4 hours from 0..40 °C).
