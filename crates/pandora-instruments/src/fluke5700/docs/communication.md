# Fluke 5700A / 5720A / 5730A (+ 5725A) IEEE-488 Command Reference

IEEE-488.2 command and protocol reference for the Fluke Series II 5700A/5720A and 5730A. Confirm the firmware and emulation mode before applying model-specific commands. See the [model and manual matrix](../../../../../docs/commands/calibrator-models.md) for the Series I and EP variants, and the [calibration reference](../../../../../docs/commands/calibrator-calibration-reference.md) for the relevant manual sections.

Primary sources are the Series II Operators Manual (PN 601622, Chapters 4, 5 and 7), the companion Programming Reference (PN 601655), and the 5730A Operators Manual (Chapters 5–7, including Table 6-5). Treat any firmware observation below as revision-specific. [Series II operator manual](https://assets.fluke.com/manuals/5700a___omeng0200.pdf) · [Series II programming guide](https://www.minerva-calibration.com/wp-content/uploads/2017/07/5700A-5720A-Remote-Programming-Reference-Guide.pdf) · [5730A manuals](https://www.fluke.com/en-us/product/calibration-tools/electrical-calibration/electrical-calibrators/5730a)

---

## 1. Identification, Status & Fault Queue

| Command / Query | Response / Effect | Notes |
| :--- | :--- | :--- |
| `*IDN?` | Identification fields include manufacturer, model, serial and revision | Check model emulation on the 5730A before using the reported model for limits. |
| `*OPT?` | Comma-separated descriptions of installed modules and attached amplifiers | The operator manuals show quoted descriptions such as `"5725A Attached"`. Preserve the raw reply when identifying an option. |
| `*OPC?` | Returns `1` when all prior ops finish | Use with `>= 60–600 s` timeout on `CAL_ZERO`, `CAL_ADJ`, `CAL_CHK`, `CAL_STORE` |
| `*WAI` | Blocks command parser until complete | Append `; *WAI` to `OUT`, `OPER`, `CAL_RNG`, `CAL_REF` |
| `*TST?` | Runs internal self-test (`0` = pass) | Leaves output in `STBY` |
| `*STB?` | 8-bit Status Byte (`0..255`) | Bit 3 (`0x08`) = fault(s) queued (non-destructive check before `FAULT?`) |
| `*ESR?` / `*ESE?` | Standard Event Status Register / Mask | IEEE-488.2 standard event register |
| `*CLS` | Clears status registers & fault queue | Does not change output state |
| `ISR?` | 16-bit Instrument Status Register | See bitmask table below |
| `FAULT?` | Pops oldest fault from 16-slot FIFO (`0` = empty, `700` = overflow) | Drain in a loop until `0` using `>= 15 s` timeout |
| `EXPLAIN? <code>` | Quoted human-readable fault message | Covers 729 V1.4 error codes; `0` = `"None"` |

### `ISR?` 16-Bit Status Bitmask

| Bit | Mask | Name | Meaning |
| :--- | :--- | :--- | :--- |
| `0` | `0x0001` | `OPER` | `1` = Output energized (`OPER`), `0` = Standby (`STBY`) |
| `1` | `0x0002` | `EXTGUARD` | `1` = External Guard active (`EXTGUARD ON`) |
| `2` | `0x0004` | `EXTSENSE` | `1` = External 4-wire Sense active (`EXTSENSE ON`) |
| `12` | `0x1000` | `SETTLED` | `1` = Output settled (set in `OPER` once settled, e.g. `6149` with `EXTSENSE`) |

> [!NOTE]
> Protection faults with V1.4 flag `0x0080` (as well as fault `210` *"Output Tripped To Standby"* and `4600` *"Watchdog Timed Out"*) automatically trip the calibrator to `STBY`. Faults `845` (*"Can't Store, Rear Switch In NORMAL"*), `839` (*"Can't Fmt EEPROM, Rear Switch In NORMAL"*), `838` (*"Can't Set Clock, Rear Switch In NORMAL"*), and `855` (*"Can't Set String, Rear Switch in NORMAL"*) indicate the rear `CALIBRATION` switch is in `NORMAL` rather than `ENABLE`.

---

## 2. Output Programming & Terminal Control

| Command / Query | Syntax / Response | Notes |
| :--- | :--- | :--- |
| `OUT` | `OUT <val> <unit>[, <freq> HZ]` | Always send `, 0 HZ` for DCV/DCI so prior AC frequency does not carry over |
| `OUT?` | `<val>,<unit>,<freq>` | On `OHM`, returns characterized standard value; on `V`/`A`, returns setpoint |
| `OPER` | Energizes output relays | Always verify `OUT?` within safe limits *before* sending `OPER; *WAI` |
| `STBY` | Opens output relays (Standby) | Verify `ISR?` bit `0 == 0` after sending |
| `RANGELCK` | `RANGELCK ON \| OFF` | Locks active range; over/under excursions raise faults `803` / `804` |
| `RANGE?` | Active range token | Match it to the range table for the model and installed options. |
| `EXTSENSE` | `EXTSENSE ON \| OFF` | Must be `OFF` before `>= 50 MΩ` (`OHM100M`) to prevent fault `835` |
| `EXTGUARD` | `EXTGUARD ON \| OFF` | Routes guard to external `V-GUARD` binding post |
| `CUR_POST` | `CUR_POST NORMAL \| AUX \| IB5725` | Selects current binding posts. The Series II guide and 5730A Table 6-5 document `IB5725` for 5725A posts. Check amplifier configuration independently. |
| `CUR_POST?` | `NORMAL`, `AUX`, or `IB5725` | Confirms current routing. The driver's `BOOST` token needs a separate compatibility check. |
| `LIMIT` | `LIMIT <pos> V, <neg> V` or `LIMIT <pos> A, <neg> A` | Takes 2 parameters per call (positive and negative limit of the same unit; sending 4 parameters raises fault `2201` "Invalid Number Of Parameters") |
| `LIMIT?` | `<vmax>,<vmin>,<amax>,<amin>` | Returns 4 comma-separated floats, e.g. `+1.1000000E+03,-1.1000000E+03,+2.2000000E+00,-2.2000000E+00` |
| `UNCERT?` | `<val>,<unit>,<days>` | Unit is `PPM`, `PCT`, or SI (`V`, `MV`, `UV`, `A`, `MA`, `UA`, `OHM`, `KOHM`, `MOHM`) |

### `RANGE?` Token Groups

| Group | `RANGE?` Token | Front-Panel Label |
| :--- | :--- | :--- |
| **Idle** | `DORMANT` | `DORMANT` |
| **DCV** | `DC220MV`, `DC2_2V`, `DC11V`, `DC22V`, `DC220V`, `DC1100V`, `DC5205V` | `220 mV`, `2.2V`, `11V`, `22V`, `220V`, `1100V`, `5205` |
| **ACV** | `AC2_2MV`, `AC22MV`, `AC220MV`, `AC2_2V`, `AC22V`, `AC220V`, `AC1100V`, `AC5725V`, `AC5215V`, `AC5205V` | `2.2 mV`, `22 mV`, `220 mV`, `2.2V`, `22V`, `220V`, `1100V`, `5725`, `5215`, `5205` |
| **DCI** | `DC220UA`, `DC2_2MA`, `DC22MA`, `DC220MA`, `DC2_2A`, `DC5725A`, `DC5220A` | `220 uA`, `2.2 mA`, `22 mA`, `220 mA`, `2.2A`, `5725`, `5220` |
| **ACI** | `AC220UA`, `AC2_2MA`, `AC22MA`, `AC220MA`, `AC2_2A`, `AC5725A`, `AC5220A` | `220 uA`, `2.2 mA`, `22 mA`, `220 mA`, `2.2A`, `5725`, `5220` |
| **Wideband** | `WB1_1MV`, `WB3_3MV`, `WB11MV`, `WB33MV`, `WB110MV`, `WB330MV`, `WB1_1V`, `WB3_5V` | `1.1 mV`, `3.3 mV`, `11 mV`, `33 mV`, `110 mV`, `330 mV`, `1.1V`, `3.5V` |
| **Ohms** | `OHM0`, `OHM1`, `OHM1_9`, `OHM10`, `OHM19`, `OHM100`, `OHM190`, `OHM1K`, `OHM1_9K`, `OHM10K`, `OHM19K`, `OHM100K`, `OHM190K`, `OHM1M`, `OHM1_9M`, `OHM10M`, `OHM19M`, `OHM100M` | `0 Ohm` .. `100 MOhm` |

---

## 3. Calibration, `CalCheck` & Constant Vault

Series II persistent changes depend on the rear calibration switch and the command. The 5730A manual documents `CAL_SECURE?`, `CAL_SECURE OFF, <passcode>` and `CAL_SECURE ON`. Use the configured instrument passcode for operations that require an unlock. Verify security state before and after an authorized adjustment.

| Command / Query | Purpose & Parameters | Timing / Invariants |
| :--- | :--- | :--- |
| `CAL_ZERO` | Internal zero calibration (open binding posts) | Poll `*OPC?` (`<= 300 s` timeout) |
| `CAL_REF <val> <unit>; *WAI` | Captures external artifact (`10 V`, `10 kOhm`, `1 Ohm`) | Poll `*OPC?` (`<= 120 s` timeout); maps to `A6FJ`, `A6FK`, `A6FL` |
| `CAL_ADJ; *WAI` | Runs 62-step internal transfer adjustment | Poll `*OPC?` (`<= 600 s` timeout); keep posts open |
| `CAL_CHK; *WAI` | Runs `CalCheck` without committing EEPROM | Poll `*OPC?` (`<= 600 s` timeout) |
| `CAL_STORE; *WAI` | Commits `CAL_ADJ` constants to EEPROM | Resets `TW1..TW60` to `1.0`; run before range trimming |
| `CAL_RNG <tok>, <val><unit>; *WAI` | Enters per-range adjustment for `<tok>` | Program in `STBY`, verify `OUT?`, then `OPER; *WAI` |
| `INCR <delta>` | Trims active `CAL_RNG` output by `<delta>` | Follow with `CAL_RNG NULL; *WAI` to preview, then `CAL_RNG STORE; *WAI` |
| `CAL_TEMP <temp_c>` | Sets ambient calibration temperature (°C) | Send before `CAL_ZERO` / `CAL_ADJ` |
| `CAL_TEMP? B5725 \| CAL \| WBFLAT \| WBGAIN \| CHECK` | Queries stored calibration temperature | These are the Series II guide targets. Select the target applicable to the installed option and firmware. |
| `CAL_DATE? CAL \| ZERO` | Queries calibration / zero date | **Never** send bare `CAL_DATE?` (hangs on V1.4) |
| `CAL_DAYS? <target>` | Days elapsed since calibration event | e.g. `CAL_DAYS? CAL` |
| `CAL_INTV?` / `CAL_CONF?` | Calibration interval (days) / confidence (`95%`, `99%`) | Used for spec tier selection |
| `CAL_CLST? CAL \| CHECK \| PREV` | Reads the active, check, or previous constant list | The response carries a count followed by names and values. Read to end-of-message and validate the count. |
| `CAL_RPT? CHECK \| CAL \| RAW` | Formatted report for the specified set or mode | Inspect shifts and source state before storage. |
| `CAL_SHIFT? <set>, <range>` | Reads shift information scoped to `CAL` or `CHECK` and a range identifier | Use the parameter definitions and result fields in the relevant operator manual. |
| `FORMAT RNG; *WAI` | Resets range tweak constants (`TW1..TW60`) to `1.0` | Allow `60 s`; `FORMAT ALL` is unconditionally prohibited |

> [!IMPORTANT]
> The Series II guide documents `CAL_SLST? CAL` and `CAL_SLST? CHECK`. The application treats the query as optional on older firmware. Verify availability and response length before relying on a captured constant list as a backup. A readable list alone does not establish a restore procedure.

---

## 4. Relay Switching, Timeouts & Shielded Wiring

- `OUT`, `OPER`, `STBY`, `EXTSENSE`, `EXTGUARD` and `RANGELCK` are overlapped. Synchronize them with `*WAI` or `*OPC?` as appropriate before depending on the resulting state. `CUR_POST` is sequential in both operator manuals. Check terminal readback and the range restrictions on external sense independently.
- Relay and guard-crossing delays: Physical range, function, `EXTSENSE`, and `OPER` transitions on the 5700A/5720A/5730A take 3 to 6 seconds. Always append `; *WAI` to `OUT`, `OPER`, and `CAL_RNG` and configure transport read timeouts to `>= 15 s` so VXI-11 RPCs and Prologix reads do not trip premature timeouts.
- Single-end shield termination (`V-GUARD`): Terminate outer cable shields to `V-GUARD` at the calibrator end only (do not bond both ends to chassis ground) to prevent ground loops. When driving `3458A GUARD` from `V-GUARD`, open the 3458A front-panel `LO`-to-`GUARD` jumper.
- High-resistance (`>= 50 MΩ`) rule: Unplug `SENSE HI/LO` and set `EXTSENSE OFF` before programming `100 MΩ` (`OHM100M`) to eliminate 4-wire cable leakage and avoid fault `835`.
