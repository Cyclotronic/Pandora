# Keithley Model 182 / 182-M — Operation Reference

The Keithley Model 182 / 182-M is a 6½-digit Sensitive Digital Voltmeter (Nanovoltmeter)
designed for ultra-low-level DC voltage measurements down to 1 nV resolution.

## Measurement Ranges & Protection
- **Ranges**: `3 mV` (1 nV), `30 mV` (10 nV), `300 mV` (100 nV), `3 V` (1 µV), `30 V` (10 µV).
- **Input Resistance**: `> 10 GΩ` on all five ranges.
- **Input Protection Ceiling**: `±40 V` peak HI-LO continuous on all ranges. Never apply voltages above 40 V peak.

## Low-Thermal Metrology Best Practices
- Allow at least 2 hours warm-up (5 hours for highest nanovolt stability).
- Use shielded low-thermal copper interconnects and minimize air drafts across input junctions.
- Always acquire a **Zero-Point Null (`REL`, `Z1X`)** on a low-thermal short before measuring sub-100 mV levels.
- When calibrating `< 100 mV` ranges using an external precision divider (Keithley 262 or DIY divider), apply **polarity reversal (`+V` / `-V`)** so `V_corr = (+V - (-V)) / 2` cancels constant thermal EMF offsets.

## External Technical Reference
- Keithley 182-M review & manual archive: https://xdevs.com/review/k182m/
- Keithley 262 Precision Divider reference: https://xdevs.com/fix/kei262/
