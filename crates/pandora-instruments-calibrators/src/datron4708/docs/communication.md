# Datron / Wavetek 4708 & 4808 IEEE-488 Command Reference

R2D2 IEEE-488 command reference for Datron / Wavetek 4708 and 4808 Autocal Multifunction Standards. The 4708 User's Handbook and the 4800/4805/4808 User's Handbook each describe remote operation in Section 5, with command codes in Table 5.4. The 4808 specification sheet establishes range and option limits. Use the handbook for the connected model and issue for syntax, register meanings and output interlocks. [Datron handbook sources](https://xdevs.com/fix/w4808/) · [4808 User's Handbook](https://xdevs.com/doc/Datron/4808/WAV_4800_4805_4808_User.pdf)

> [!CAUTION]
> Do not send `*IDN?`, `*RST`, `*OPC?`, or `*CLS` to a Datron 4708 or 4808. Any unrecognized character sets `STB` bit 7 (`0x80` = syntax/option error), sounds the low-pitch warning tone, and causes the entire command string to be ignored. Use `V3=` as the safe identity query.

---

## 1. Bus Framing & Deterministic Execution Order

- The manuals accept an equals sign as a programming-string terminator, or LF with EOI. The project's framing sends `=` and asserts EOI on the final byte. `O0F0R6M+10.000000=` illustrates a standby DCV programming string for the 10 V range.
- Deterministic internal execution order: Regardless of the order codes appear in a single string, the instrument executes them in this fixed sequence:
  ```text
  K -> L -> Q -> W -> I -> O0 -> G -> D -> F -> R -> M -> A -> S -> H -> T -> O1 -> C -> P -> U -> V -> X
  ```
- Function + range atomic switching: When switching function or range in `O0=` standby, combine function and range into a single `FxRx=` string (e.g. `F2R1=` for `100 µA` DCI, `F3R1=` for `100 µA` ACI, `F0R6=` for `10 V` DCV, `F4R2=` for `10 Ω` Resistance) so the instrument never evaluates a new function against an incompatible prior range (`R6..R8`). Sending `F0..F4` automatically drops the output to `O0` (Standby) and cancels any active Spot Frequency (`T0`, reverting to `1 kHz`).
- Two-step high-voltage (`> 110 V` DC or `> 75 V` RMS AC) activation rule:
  1. First, send Function + Range + Value with output off: e.g. `O0F0R8M+1000.000=`.
  2. Wait for the `3 s` HV safety delay (`D0`, active after any Function or Range change unless overridden by `D1`), then send `O1=` as a separate command string.

---

## 2. IEEE-488 Commands Used by the Project

| Group | Code | Meaning & Constraints |
| :--- | :--- | :--- |
| **Output State** | `O0` / `O1` | `O0` = Output OFF (Standby), `O1` = Output ON (Operate) |
| **Function** | `F0`..`F4` | `F0` DCV, `F1` ACV, `F2` DCI, `F3` ACI, `F4` Resistance |
| **Range** | `R0` | Autorange (invalid with cardinal `A0`/`A1`/`A2`) |
| | `R1` | `100 µV` / `100 µA` (not valid in `F1` ACV) |
| | `R2` | `1 mV` / `1 mA` / `10 Ω` |
| | `R3` | `10 mV` / `10 mA` / `100 Ω` |
| | `R4` | `100 mV` / `100 mA` / `1 kΩ` |
| | `R5` | `1 V` / `1 A` / `10 kΩ` |
| | `R6` | `10 V` / (`10 A` Opt 60 on 4808) / `100 kΩ` |
| | `R7` | `100 V` / `1 MΩ` |
| | `R8` | `1000 V` / `10 MΩ` |
| | `R9` | `100 MΩ` (`F4` Resistance) |
| **Main Value** | `M±<val>` | Output amplitude (decimal, scientific `1.62E-3`, or engineering). Enforce **BCD digit limits per range** to avoid `Error 5` / `STB 0x80`: `F0` DCV allows `4.5d` on `100 µV` (`R1`), `5.5d` on `1 mV` (`R2`), `6.5d` on `10 mV` (`R3`), and `7.5d` on `100 mV..1000 V` (`R4..R8`, capped at `1100 V` on both 4708 and 4808); `F1` ACV allows `4.5d` on `1 mV` (`R2`), `5.5d` on `10 mV` (`R3`), and `6.5d` on `100 mV..1000 V` (`R4..R8`); `F2` DCI allows `4.5d` on `100 µA` (`R2`), `5.5d` on `1 mA` (`R3`), `6.5d` on `10 mA` (`R4`), and `7.5d` on `100 mA..1 A` (`R5..R6`); `F3` ACI allows `6.5d`; `F4` Resistance uses cardinal `A0`/`A1` only. |
| **Cardinal** | `A0` / `A1` / `A2` | `0` (Zero), `+Full Range`, `-Full Range` (fixed range `R1..R9` only) |
| **Frequency** | `H<val>` | Frequency in Hz (3 significant digits, `10 Hz`–`1 MHz`) |
| **Spot Freq** | `T0`..`T5` | `T0` cancels the spot selection. `T1..T5` select stored frequencies. The 4800-series handbook marks this function for the 4808 within that series. |
| **Sense** | `S0` / `S1` | `S0` Local 2W (required on `F2`/`F3` current, `F0`/`F1` `R1..R4 <= 100 mV`, and `F1` ACV `>= 100 V` `R7..R8` as well as 2-wire `RS2` HV `100 V..1000 V` with `I+`/`I-` left open); `S1` Remote 4W (`F0` DCV `R5..R7` `1 V..200 V`, `F1` ACV `1 V` & `10 V` `R5..R6`, and `F4` 4W Resistance) |
| **Guard** | `G0` / `G1` | `G0` Local Guard, `G1` Remote Guard |
| **Safety Delay** | `D0` / `D1` | `D0` keeps the 3 s high-voltage delay active. A function or range change reinstates it. `D1` bypasses it and is outside the normal workflow. |
| **Terminator** | `K0`..`K7` | `K0` CR+LF+EOI, `K1` CR+LF, `K2` CR+EOI, `K3` CR, `K4` LF+EOI, `K5` LF, `K6` EOI only, `K7` none |
| **Notation** | `L0`..`L3` | `L0` Sci+Legend, `L1` Sci no legend, `L2` Eng+Legend, `L3` Eng no legend |
| **SRQ Mask** | `Q0`..`Q2` | `Q0` all states, `Q1` Overload/Fail only, `Q2` no SRQs |
| **Spec Query** | `P0` / `P1` / `P2` | Query 24 h / 90 d / 1 yr relative tolerance (`pu`) |
| **Limit Query** | `U0..U2` / `U3..U5` | Query 24 h / 90 d / 1 yr Lower (`U0..U2`) / Upper (`U3..U5`) absolute output limits |
| **State Recall** | `V0` | Query active output value (e.g. `" +1.0000000E+01V \r\n"`; returns true cardinal resistance in `F4`) |
| | `V1` | Query active frequency setting |
| | `V2` | Query status word: `" R5F0O0G0S0W0Q0D0L0K0\r\n"` (lowercase `r` when in autorange `R0`) |
| | `V3` | Query firmware part and issue. Read this with the front-panel and option record when selecting a model. The response does not identify the installed option set. |
| | `V4`..`V8` | Query stored spot frequencies `F1..F5` |
| **Adjustment Mode** | `W0` / `W1` | `W0` Adjustment Disable (read-only **Calibration**); `W1` Adjustment Enable (writes non-volatile memory; requires rear `RUN / CALIBRATION ENABLE` keyswitch in `ENABLE`) |
| **Adjustment Trigger** | `C0`..`C5` | `C1` (`SET` non-nominal value), `C2` (`STD` master reference), and `C3` (`±0` / Zero / Pre-adjust) act as **preselectors** armed before **`C0` (`CAL` execution trigger)** computes and writes the non-volatile adjustment constant (`M<measured>` supplies the external standard reading when `C1` is active). `C4` (DC Coarse Linearity) and `C5` (DC Linearity) are service pre-adjustment steps. |
| **Aide-Memoire** | `I<16 chars>` | Store 16-char adjustment stamp in NVM (requires `W1` sent in a *prior* command string) |
| **NVM Stores** | `X0`..`X8` | Read zero, gain, master-reference factor, offsets, linearity, divider setting, or user message by code without modifying NVM. Interpret each result in the current function and selected store. The 4800-series handbook also lists `X9` for recalling the store selection. |

---

## 3. Serial Poll Status Byte (`STB`) & Error Codes

| `STB` Bit | Mask | Meaning |
| :--- | :--- | :--- |
| `7` (`b8`) | `0x80` | Syntax or unimplemented option error (`1` = entire command string ignored) |
| `6` (`b7`) | `0x40` | `RQS` (Request Service) |
| `5` (`b6`) | `0x20` | Mode flag: `0` = bits `0..3` are status flags; `1` = bits `0..4` encode an Error/Fail state |
| `0..3` (when bit 5 = `0`) | `0x01..0x08` | `bit 0`: Output ON (`O1`), `bit 1`: Main reg at limit, `bit 2`: Aux reg at limit, `bit 3`: HV active |

- Front-panel / status errors: `Error 1`..`Error 9`, `Error EF`, `Error OL` (current/compliance overload, which automatically drops `100 V` / `1000 V` to `O0`), and `FAIL 1`..`FAIL 10`.

---

## 4. Model Options Summary (4808 vs 4708)

- Datron 4808: Opt 10 (DCV `<= 200 V`), Opt 20 (ACV `<= 200 V`), Opt 30 (`1000 V` DCV/ACV), Opt 40 (DCI/ACI `<= 2 A`), Opt 50 (Resistance `10 Ω..100 MΩ` cardinal), Opt 60 (`10 A` / `11 A` via Model 4600), Opt 70 (`10 Hz..30 MHz` Wideband).
- Datron 4708: Opt 10 (DCV `100 µV..1000 V`), Opt 20 (ACV `1 mV..1000 V`), Opt 30 (DCI/ACI `100 µA..1 A` + Resistance `10 Ω..100 MΩ`).

The 4808 book describes option dependencies separately from function limits. Option 30 extends the voltage functions that are installed. Option 40 provides current for the corresponding voltage options. Option 60 adds the external 4600 and depends on Option 40. Option 70 depends on Option 20 and uses a separate wideband path. Match options to the chassis and the affected section of the specification. [4808 specifications, Section 6.3](https://testequipment.center/Product_Documents/Datron-4808-Specifications-5E381.pdf)

## 5. Calibration (Verification), Routine Adjustment, Lead Setups & Diagnostics

Following BIPM / VIM / GUM terminology strictly:
- **Calibration** (Handbook Section 7): Read-only metrological verification against a traceable reference standard (`HP 3458A`, `Fluke 5790A`, `Fluke 752A`, or characterized current shunt) with `W0` active — zero writes to non-volatile memory (`CAL RAM`).
- **Adjustment** (Handbook Section 8): Closed-loop procedure that computes and writes new correction constants into non-volatile memory (`W1` armed with the rear `RUN / CALIBRATION ENABLE` keyswitch in `ENABLE`).

### Routine Adjustment Sequence (`W1` + `C1`/`C2`/`C3` Preselectors -> `C0`)
1. **`C1` / `C2` / `C3` Preselectors + `C0` Execution**:
   - `C3` selects Zero / Pre-adjustment (`±0` / zero balance), followed by `C0=` to store the zero constant.
   - `C2` selects Master Reference (`STD` `10 V` / `10 kΩ` transfer), and `C1` (`SET`) enters non-nominal standard reading mode (`M<measured>`), followed by `C0=` (`CAL` trigger) to commit the gain/transfer constant to `CAL RAM`.
   - `C4` (DC Coarse Linearity) and `C5` (DC Linearity) belong to service pre-adjustment (Maintenance Handbook) rather than routine closed-box adjustment.
2. **Mandatory 4W-Before-2W Resistance Adjustment (`F4`)**:
   - Four-wire Kelvin cardinal resistance (`S1=`, `0 Ω` short and `10 Ω..100 MΩ` `R2..R9`) **must be adjusted before** two-wire resistance / lead-compensation zero (`S0=`), because two-wire compensation references the stored 4-wire cardinal resistance constants.

### Authentic 2×3 Front Terminal Block & Lead Configurations
The Datron 4708 / 4808 front output block arranges six binding posts in a 2×3 matrix: **`I+`, `I-`, `Guard`** across the upper row and **`Hi`, `Lo`, `⏚` (Chassis Earth)** across the lower row (supplemented by the Option 70 Wideband `50 Ω Type-N` port or external Model 4600 `10 A` transconductance amplifier where installed):
1. **`RS1` — 4-Wire Kelvin DCV (`1 V..200 V`) & Low/Mid ACV (`1 V..20 V`, `R5..R6`, `S1=`)**: `Hi -> 3458A INPUT HI`, `Lo -> INPUT LO`, `I+ -> INPUT HI` (4-wire sense), `I- -> INPUT LO` (4-wire sense), `Guard -> GUARD`.
2. **`RS1-2W` — Low-Voltage DCV/ACV (`<= 100 mV`, `R1..R4`) & 2-Wire Resistance (`10 Ω..100 MΩ`, `S0=`)**: `Hi -> INPUT HI`, `Lo -> INPUT LO` (`I+` & `I-` open).
3. **`RS1-4W` — 4-Wire Cardinal Resistance (`0 Ω` & `10 Ω..100 MΩ`, `F4`, `S1=`)**: `Hi -> INPUT HI`, `Lo -> INPUT LO`, `I+ -> HI SENSE`, `I- -> LO SENSE`, `Guard -> GUARD`.
4. **`RS2` — High-Voltage DCV & ACV (`100 V..1000 V`, `R7..R8`, `S0=`, Two-Step `O1=`)**: `Hi -> 3458A INPUT HI` (or `Fluke 5790A INPUT 1 / INPUT 2`), `Lo -> INPUT LO`, with **`I+` & `I-` explicitly OPEN** (full lethal potential is present on `I+`, `I-`, `Hi`, and `Lo`).
5. **`RS3` — Direct & Alternating Current (`100 µA..1 A` / `2 A`, `F2`/`F3`, `S0=`)**: `Datron I+ -> 3458A AMPS (I)`, `Datron I- -> 3458A INPUT LO` (or `Datron I+ -> Shunt I+`, `Datron I- -> Shunt I-` across an external 4-wire current shunt / Fluke `A40B` / Model `4600` for `> 1 A` or `5790A` ACI).

### Remote Diagnostics vs. Front-Panel Stage 1 Self-Test (§2.3)
- Over IEEE-488 (`REM`), safe non-invasive diagnostics query `V3=`, `V2=`, `V0=`, and `STB` error bits in `O0=` standby.
- Per Maintenance Handbook §2.3, the comprehensive **Stage 1 Watchdog / High-Voltage Trip / Cal-RAM Self-Test** (`TEST` key -> `SAFEtY` -> `Reset` -> `PASS`) is hardware-inhibited while IEEE-488 `REM` is asserted; release the bus to Local (`GTL`) first to run the front-panel self-test.

Use Section 7 of the appropriate user's handbook for independent specification **Calibration** (verification) and Section 8 for routine **Adjustment**. For the 4808, use the 347-page Wavetek PN 850267 scan. [PN 850267](https://xdevs.com/docs/Wavetek/4800/4800_OM_64.pdf) · [Calibration reference](../../../../../docs/commands/calibrator-calibration-reference.md)
