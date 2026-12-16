# Keithley 237 High-Voltage SMU — Communication Reference (IEEE-488.1 DDC)

## Native DDC Protocol (Not SCPI)
The Keithley 236 / 237 / 238 family uses native IEEE-488.1 **Device-Dependent Commands (DDC)** terminated by the execute character **`X`**. Default GPIB address is **`16`** (`GPIB0::16::INSTR`).

## Core Verified Commands
| Purpose | Command | Notes |
| --- | --- | --- |
| Model & Firmware ID | `U0X` | Returns e.g. `237A10` (does not support `*IDN?`) |
| Standby (Emergency OFF) | `N0X` | Unconditionally permitted by Pandora safety gate |
| Operate (Output ON) | `N1X` | Requires closed hardware interlock for HV |
| Source & Function | `F0,0X` / `F1,0X` | `F0,0` = DC V-src/I-meas; `F1,0` = DC I-src/V-meas; `,1` = Sweep |
| Sense Mode | `O0X` / `O1X` | `O0X` = Local (2-wire); `O1X` = Remote (4-wire Kelvin) |
| 1100 V Range Control | `V0X` / `V1X` | `V0X` disables 1100 V range; `V1X` enables 1100 V (HV-gated) |
| Compliance & Meas Range | `L<level>,<range>X` | `range=0` selects autorange |
| Bias Level & Delay | `B<level>,<range>,<delay_ms>X` | `range=0` selects autorange; delay in ms |
| Integration Time | `S0X`..`S3X` | `S0`=416 µs (4-dig), `S1`=4 ms, `S2`=16.67 ms (60 Hz), `S3`=20 ms (50 Hz) |
| Output Data Format | `G5,0,0X` | Source(1)+Measure(4), ASCII with `N`/`O` compliance prefix, 1 DC line/talk |
| Immediate Bus Trigger | `H0X` | Triggers one Source-Delay-Measure cycle |
| Linear / Log Sweep | `Q1,...X` / `Q2,...X` | Up to 1000 points stored in internal sweep buffer |
| Error / Machine Status | `U1X` / `U3X` | `U1X` reports `ERS...` (including Interlock Open bit 3) |

## Reading Format (`G5,0,0X`)
- Normal: `NSDCV+1.0000E+01,NMDCI+1.23456E-03,B0000`
- Compliance / Overlimit: `OSDCV+5.0000E+02,OMDCI+1.00000E-02,B0000` (`O` prefix flags hardware compliance).
