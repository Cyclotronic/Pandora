# Keithley Model 2002 Service & Calibration Reference

Service, self-test, and software calibration reference for the Keithley Model 2002 Multimeter, verified against the Model 2002 Calibration Manual (`2002-905-01`) and Repair Manual (`2002-902-01B`).

---

## 1. Warm-Up & Environmental Requirements

- **Warm-up period**: Minimum **4 hours** powered on before comprehensive calibration (`2002-905-01` §2.3).
- **Ambient environment**: `23 °C ± 5 °C` (`TCAL ± 1 °C` for 24-hour / 90-day accuracy specs), relative humidity `< 80%`.
- **Option slot cover**: Must remain in the exact same position (installed or removed) during calibration and normal operation because airflow alters internal thermal equilibrium.
- **Line power**: `90–134 V` or `180–250 V` at `50`, `60`, or `400 Hz` (self-selecting).

---

## 2. Calibration Locks & Protection

The Keithley 2002 uses a recessed front-panel **CAL** switch to protect non-volatile calibration constants:

- **Comprehensive calibration unlock**: Momentarily press the recessed front-panel `CAL` switch while powered on. Query status over GPIB with `:CAL:PROT:SWIT?` (`0` = locked, `1` = unlocked).
- **Low-level calibration unlock**: Hold the `CAL` switch pressed during power-on (factory/board-level service only). Query status with `:CAL:PROT:LLEV:SWIT?` (`0` = locked, `1` = unlocked).
- **Read-only queries**: `:CAL:PROT:SWIT?`, `:CAL:PROT:LLEV:SWIT?`, `:CAL:PROT:DATA?`, `:CAL:PROT:DATE?`, and `:CAL:PROT:NDUE?` work even while calibration is locked.
- **AC self-calibration (`:CAL:UNPR:ACC`)**: Unprotected; does **not** require unlocking the `CAL` switch (~6 minutes).
- **Remote lock**: Send `:CAL:PROT:LOCK` to re-lock calibration over GPIB.

---

## 3. IEEE-488 Bus Calibration Commands (`2002-905-01` Table 2-1)

Always back up existing calibration constants via `:CAL:PROT:DATA?` before initiating any protected calibration sequence.

| Command | Step / Stimulus | Notes |
| :--- | :--- | :--- |
| `:CAL:PROT:INIT` | Initiate protected cal | Must be sent after unlocking `CAL` switch. |
| `:CAL:PROT:DC:ZERO` | Low-thermal short (`HI`, `LO`, `S+`, `S-`) | Allow >= 3 minutes thermal stabilization (e.g. Keithley 8610 short). |
| `:CAL:PROT:DC:V2 <V>` | `+2.0 V` DC (`0.95..2.05 V`) | External sense off. |
| `:CAL:PROT:DC:V20 <V>` | `+20.0 V` DC (`9.5..20.5 V`) | External sense off. |
| `:CAL:PROT:DC:OHM1M <Ω>` | `1 MΩ` standard | 4-wire / calibrator external sense per manual. |
| `:CAL:PROT:DC:OHM200K <Ω>` | `200 kΩ` standard | 4-wire. |
| `:CAL:PROT:DC:OHM20K <Ω>` | `20 kΩ` standard | 4-wire. |
| `:CAL:PROT:DC:OHM2K <Ω>` | `2 kΩ` standard | 4-wire. |
| `:CAL:PROT:DC:OHM200 <Ω>` | `200 Ω` standard | 4-wire. |
| `:CAL:PROT:DC:OHM20 <Ω>` | `20 Ω` standard | 4-wire. |
| `:CAL:PROT:DC:A200U <A>` | `200 µA` DC | Current input terminals. |
| `:CAL:PROT:DC:A2M <A>` | `2 mA` DC | Current input terminals. |
| `:CAL:PROT:DC:A20M <A>` | `20 mA` DC | Current input terminals. |
| `:CAL:PROT:DC:A200M <A>` | `200 mA` DC | Current input terminals. |
| `:CAL:PROT:DC:A2 <A>` | `2 A` DC (or `1 A` per calibrator limit) | Current input terminals. |
| `:CAL:PROT:DC:OPEN` | Open circuit | Disconnect all leads from front and rear terminals. |
| `:CAL:UNPR:ACC` | AC self-calibration | Open inputs; ~6 minutes; no AC calibrator needed. |
| `:CAL:PROT:DATE <yr>,<mo>,<day>` | Record calibration date | Query with `:CAL:PROT:DATE?`. |
| `:CAL:PROT:NDUE <yr>,<mo>,<day>` | Record next due date | Query with `:CAL:PROT:NDUE?`. |
| `:CAL:PROT:SAVE` | Commit to EEPROM | Permanently updates calibration constants. |
| `:CAL:PROT:LOCK` | Re-lock calibration | Disables protected calibration commands. |

---

## 4. Built-In Self-Test & Servicing Notes

- **Built-in self-test**: Send `*TST?` (`0` = pass; non-zero = fault) followed by draining `:SYST:ERR?`.
- **NVRAM / Memory Options**: `2002/MEM1` (`32 kB`) and `2002/MEM2` (`128 kB`) use battery-backed non-volatile RAM (DS1243Y / DS1248Y timekeeper/NVSRAM depending on board revision); always archive `:CAL:PROT:DATA?` before hardware servicing.
- **Current fuses**: Front and rear `2 A / 250 V` fuses protect the `I` input; inspect before diagnosing open current ranges.
