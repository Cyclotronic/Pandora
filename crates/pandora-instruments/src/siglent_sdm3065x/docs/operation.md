# Siglent SDM3065X — Operation Reference

The Siglent **SDM3065X** (and scanner-card variant **SDM3065X-SC**) is a 6½-digit
dual-display bench digital multimeter supporting DC/AC voltage, DC/AC current,
2-wire and 4-wire resistance, capacitance, frequency/period, continuity, diode,
and temperature measurements.

## Ranges & Input Ceilings
- **DC Voltage:** `200 mV`, `2 V`, `20 V`, `200 V`, `1000 V` (max `±1000 V`)
- **AC Voltage (True-RMS):** `200 mV`, `2 V`, `20 V`, `200 V`, `750 V` (max `750 V rms`, `3 Hz–300 kHz`)
- **DC / AC Current:** `200 µA`, `2 mA`, `20 mA`, `200 mA`, `2 A`, `10 A` (max `10 A` fused)
- **Resistance (2W / 4W):** `200 Ω`, `2 kΩ`, `20 kΩ`, `200 kΩ`, `2 MΩ`, `10 MΩ`, `100 MΩ`

## Integration Time (NPLC) & Auto-Zero
- Supported discrete NPLC settings: `0.005`, `0.05`, `0.5`, `1`, `10`, `100` PLC (default `10`).
- Auto-zero (`ZERO:AUTO ON`) is recommended for metrology-grade DCV, DCI, and resistance runs.
- On the `200 mV` and `2 V` DCV ranges, `>10 GΩ` input impedance (`VOLT:DC:IMP 10G`) minimizes source loading.
