# Keithley 6430 Sub-Femtoamp Remote SourceMeter — Operation Guide

## Overview
The **Keithley 6430** is a precision sub-femtoamp SourceMeter capable of measuring currents down to **10 aA (0.01 fA)** when paired with its **Remote PreAmp**, or down to **10 pA** in **Mainframe-Only** mode.

| Configuration | Max Voltage | Max Current | Power SOA | Min I Resolution | Input Resistance (V-Meas) |
|---|---:|---:|---:|---:|---:|
| **Mainframe Only** | ±210 V | ±105 mA | 2.2 W | 10 pA | >10 GΩ |
| **Mainframe + Remote PreAmp** | ±210 V | ±105 mA | 2.2 W | 10 aA (1 pA range) | >10¹⁶ Ω |

## PreAmp & Low-Current Best Practices
- Mount the **Remote PreAmp** directly at the test fixture or probe station to minimize cable capacitance and triboelectric noise.
- Use **low-noise triax cable** with driven **Guard** connected to the fixture inner shield; never short Guard to LO or chassis earth.
- Allow adequate settling time (`settling_ms` and higher `NPLC`) on sub-pA ranges (1 pA – 100 pA ranges can require 0.5 s – 5 s settling depending on fixture capacitance).
- Enable **4-Wire Kelvin** remote sensing when sourcing higher currents (>10 mA) to eliminate lead resistance errors.
- Keep the test fixture lid closed and dark (light-tight) to prevent photoelectric currents in semiconductor junctions.
