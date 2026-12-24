# Fluke 5790A AC Measurement Standard IEEE-488 Command Reference

IEEE-488.2 command and protocol reference for the Fluke 5790A AC Measurement Standard, including Option 5790A-03 (Wideband) and Fluke A40 / A40A / A40B current shunt workflows. Default factory GPIB address: `6` (`GPIB0::6::INSTR`).

The 5790A Remote Programming Reference Guide (PN 893375) and Operators Manual (PN 893284, Chapter 5) are the remote sources. Service Manual PN 893292, Chapter 3, documents periodic and service calibration, verification and wideband tests. Use the calibration record and exact input type to interpret a reported result. For the 5790B, use its model-specific manuals. [5790A operator manual](https://media.fluke.com/8fcb7316-6e2e-4ef6-a1bf-b308016205d2_original%20file.pdf) · [5790A service manual](https://media.fluke.com/60b57407-0b29-4486-a733-b10800c20480_original%20file.pdf) · [5790B sources](https://www.fluke.com/en-us/product/calibration-tools/electrical-calibration/electrical-standards/5790b)

---

## 1. Bus Syntax, Terminators & Response Types

- Interface: IEEE-488.2 Talker/Listener (`SH1, AH1, T6, TE0, L4, LE0, SR1, RL1, PP0, DC1, DT1, C0`).
- Command separator: Semicolon `;` chains multiple commands in one message (for example, `INPUT INPUT2; MEAS?`).
- Spacing and parameters: At least one space is required between a command and its first parameter. Multiple parameters are comma-separated with no null parameters or expressions.
- Terminators: The 5790A sends `LF` with `EOI` asserted, and accepts `LF` or any ASCII character with `EOI` asserted.
- Buffers: 128-byte input buffer, 128-byte output buffer, and 16-entry error queue.
- Accepted units: `HZ`, `KHZ`, `MHZ`, `UV`, `MV`, `V`, `KV`, `A`, `PCT`, `PPM`, `RATIO`.
- Response data types:
  - `Integer`: Decimal integer (`-32768` to `32767`).
  - `Float`: Up to 15 significant digits, exponent `+-E20`.
  - `String`: ASCII characters in double quotes.
  - `CRD` (Character Response Data): Unquoted keyword (`PPM`, `INPUT1`, `WBND`).
  - `IAD` (Indefinite ASCII): ASCII characters terminated by EOM/EOI. Any `IAD` query must be the last query in a compound message; placing another query after an `IAD` query raises error `1310` ("488.2 Query After Indefinite Response").

---

## 2. IEEE-488.2 Common Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `*IDN?` | None | `FLUKE,5790A,<serial>,<main_fw>,<inguard_fw>` (`IAD`) | 5 comma-separated fields (e.g. `FLUKE,5790A,7649820,1.7,1.2`). Sequential. Must be last query in message (`IAD`). |
| `*OPT?` | None | `WBND` or `0` (`IAD`) | `WBND` if Option 5790A-03 Wideband Module is installed, otherwise `0`. Must be last query in message (`IAD`). |
| `*RST` | None | None | Resets to power-up defaults (`1 kV` autorange, `EXTGUARD OFF`, `DFILT OFF,MEDIUM`, `HIRES OFF`, `REFCLR`, `DUNIT PPM`, `INPUT` set to `FIRSTIN`), except autotriggering is stopped. Send `TRIG` to resume continuous triggering. Sequential. |
| `*CLS` | None | None | Clears `ESR`, `ISCR0`, `ISCR1`, the error queue, and `RQS`; cancels pending `*OPC`. |
| `*OPC` | None | None | Sets `ESR` bit 0 (`OPC`) when all pending operations complete. |
| `*OPC?` | None | `1` (`Integer`) | Blocks until all pending operations complete, then returns `1`. |
| `*WAI` | None | None | Holds off subsequent commands until all prior commands complete (use after overlapped `TRIG`). |
| `*TRG` | None | None | Equivalent to `TRIG`. |
| `*STB?` | None | `0..255` (`Integer`) | Returns Serial Poll Status Byte (bit 6 is `MSS`). |
| `*SRE` / `*SRE?` | `<0..255>` | `0..255` (`Integer`) | Sets or queries Service Request Enable register. |
| `*ESR?` | None | `0..255` (`Integer`) | Returns and clears Standard Event Status Register (`ESR`). |
| `*ESE` / `*ESE?` | `<0..255>` | `0..255` (`Integer`) | Sets or queries Event Status Enable register. |
| `*TST?` | None | `0` or `1` (`Integer`) | Runs ROM checksum and NV memory self-tests (`0` = pass, `1` = fail). |
| `*SAV` / `*RCL` | `<0..15>` | None | Saves or recalls operating state in 16 nonvolatile memory slots. |
| `*LRN?` | None | State string (`IAD`) | Returns a command string that restores instrument state when sent back. Must be last query in message (`IAD`). |

> [!NOTE]
> When `EXTRIG OFF` (continuous triggering) is active, `*OPC`, `*OPC?`, and `*WAI` wait for a measurement to complete. Set `EXTRIG ON` first when synchronizing non-measurement commands. These commands do not wait for `CAL_PR`.

---

## 3. Status Registers & Error Queue

### Serial Poll Status Byte (`*STB?`)

| Bit | Mask | Name | Meaning |
| :--- | :--- | :--- | :--- |
| `7` | `0x80` | `RID` | Remote idle (interface waiting for input) |
| `6` | `0x40` | `RQS` / `MSS` | Requesting Service (Serial Poll) / Master Summary Status (`*STB?`) |
| `5` | `0x20` | `ESB` | Event Summary Bit (one or more enabled `ESR` bits set) |
| `4` | `0x10` | `MAV` | Message Available (data in IEEE-488 output buffer) |
| `3` | `0x08` | `EAV` | Error Available (error in queue; read with `ERR?` or `FAULT?`) |
| `2` | `0x04` | `ISCB` | Instrument Status Change Bit (one or more enabled `ISCR0`/`ISCR1` bits set) |
| `1..0` | `0x03` | `0` | Always `0` |

### Instrument Status Register (`ISR?`, `ISCR0?`, `ISCR1?`)

`ISR?` returns a 16-bit integer representing live instrument state and is not cleared on read. `ISCR0?` (1-to-0 transitions) and `ISCR1?` (0-to-1 transitions) clear on read and on `*CLS`.

| Bit | Mask | Name | Meaning |
| :--- | :--- | :--- | :--- |
| `15` | `0x8000` | `0` | Always `0` |
| `14` | `0x4000` | `REMOTE` | `1` when under remote control |
| `13` | `0x2000` | `RPTBUSY` | `1` when a calibration report is printing to the serial port |
| `12..6` | `0x1FC0` | `0` | Always `0` |
| `5` | `0x0020` | `MCCHG` | `1` when measurement controls changed (`EXTGUARD`, `EXTRIG`, `DFILT`, `AUTORANGE`, `HIRES`) |
| `4` | `0x0010` | `MDCHG` | Operating mode changed (`MEASUREMENT`, `CALIBRATION`, `DIAGNOSTIC`, `CALWAITING`). Always `0` in `ISR?`; `1` only in `ISCR0?`/`ISCR1?`. |
| `3` | `0x0008` | `INPCHG` | Input source changed. Always `0` in `ISR?`; `1` only in `ISCR0?`/`ISCR1?`. |
| `2` | `0x0004` | `RNGCHG` | Range changed. Always `0` in `ISR?`; `1` only in `ISCR0?`/`ISCR1?`. |
| `1` | `0x0002` | `VALID` | `1` when the present measurement is valid |
| `0` | `0x0001` | `BUSY` | `1` when making a measurement, running cal/diagnostics, or writing NV memory |

There is no `SETTLED`, `HV`, or `OVERLOAD` bit in `ISR?`. Measurement completion is indicated by `ISR?` bit 0 (`BUSY = 0`) and bit 1 (`VALID = 1`), or via `*WAI` / `MEAS?`. Settled, unsettled, underrange, overrange, and invalid states are reported in the third field (status code `0..7`) of `MEAS?` and `VAL?`.

### Error Queue Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `ERR?` | None | `<code>, "<message>"` | Pops oldest entry from the 16-entry error queue. Returns `0,"No Error"` when empty. |
| `FAULT?` | None | `<code>` (`Integer`) | Pops oldest error code only (5700A compatibility). Returns `0` when empty. |
| `EXPLAIN?` | `<code>` (`Integer`) | `"<description>"` (`String`) | Returns error description (may include `%d`, `%f`, `%s` placeholders). |
| `CMDSTR?` | None | `"<command>"` (`String`) | Returns the command string that caused the last error. |

Common runtime error codes:
- `0`: No error; `1`: Error queue full.
- `201`: Wideband AC option required (`Option 5790A-03` not installed).
- `500`..`504`: Delta unit or reference state error (`500` bad delta unit, `501` invalid range, `503` cannot set ref while active, `504` cannot average ref).
- `900`..`902`: Measurement fault (`900` A/D measurement failed, `901` protection activated, `902` overvoltage for input).
- `1300`..`1315`: Remote interface syntax/parameter errors (`1300` bad syntax, `1301` unknown command, `1302` bad parameter count, `1303` bad keyword, `1304` bad parameter type, `1305` bad parameter unit, `1306` bad parameter value, `1310` query after indefinite response).
- `1339`: `MEAS?` timed out before settling.

---

## 4. Input Terminal Selection & Range Control

### Input Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `INPUT` | `INPUT1 \| INPUT2 \| SHUNT \| WBND` | None | Selects active input connector. |
| `INPUT?` | None | `INPUT1`, `INPUT2`, `SHUNT`, or `WBND` (`CRD`) | Queries active input connector. |
| `FIRSTIN` | `INPUT1 \| INPUT2` | None | Sets nonvolatile power-up/reset input (factory default `INPUT2`). |
| `FIRSTIN?` | None | `INPUT1` or `INPUT2` (`CRD`) | Queries power-up/reset input. |

Input characteristics:
- `INPUT1`: 50 ohm Type-N coaxial connector. DC and AC 10 Hz to 1 MHz; top nominal range `1000 V` (`1050 V rms` upper range limit), **Maximum Non-destructive Input** `1200 V rms` (`1 × 10⁸ V·Hz` volt-hertz product). Pandora sets the `INPUT1`/`INPUT2` software input ceiling to `1200 V rms` to align with `WriteGateMode::ExtendedStandardOutput`. Recommended above 300 kHz.
- `INPUT2`: Five-way binding posts. DC and AC 10 Hz to 1 MHz; top nominal range `1000 V` (`1050 V rms` upper range limit), **Maximum Non-destructive Input** `1200 V rms` (`1 × 10⁸ V·Hz` volt-hertz product).
- `SHUNT`: `SHUNT` to `INPUT 2 LO` binding posts (internal 90 ohm +-1% termination) for Fluke A40 / A40A / A40B current shunts via the `5790A-7001` adapter/cable (250 mV to 500 mV operating, up to 700 mV displayed, 50 V rms max non-destructive).
- `WBND`: `WIDEBAND` 50 ohm Type-N connector (10 Hz to 30 MHz, 700 uV to 7 V rms; 200 V rms / 140 mW max; requires Option 5790A-03).
- No `HV` keyword exists for `INPUT`: both `INPUT1` and `INPUT2` cover up to the `1000 V` nominal range (`1050 V rms` upper range limit, `1200 V rms` max non-destructive) directly.

### Range Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `RANGE` | `<value>[<unit>]` or `LOCK \| AUTO \| UP \| DOWN` | None | Numeric value (e.g. `RANGE 2V`, `RANGE 200 MV`, `RANGE 1000 V`) selects the covering range and locks it (disables autorange). |
| `RANGE?` | None | 4 or 5 comma-separated fields | See format note below. |

`RANGE?` returns 4 fields on some firmware/manual revisions (`nominal_max, min_measurable, resolution, is_autorange`) and 5 fields on others (`nominal_max, max_measurable, min_measurable_in_lock, resolution, is_autorange`). Drivers should parse the first field (`nominal_max`) and the last field (`is_autorange`, where `1` = `AUTO` and `0` = `LOCKED`) so both formats work cleanly.

### All 13 Voltage Ranges

| Range | Autorange Limits (approx. +-1% in lock) | Fast Filter Res | Med / Slow / HiRes Res | `INPUT1`/`INPUT2` Impedance | `WBND` Support |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `2.2 mV` | `600 uV` to `2.2 mV` | `0.1 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `7 mV` | `1.9 mV` to `7 mV` | `0.1 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `22 mV` | `6 mV` to `22 mV` | `0.1 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `70 mV` | `19 mV` to `70 mV` | `0.1 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `220 mV` | `60 mV` to `220 mV` | `0.1 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `700 mV` | `190 mV` to `700 mV` | `1.0 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `2.2 V` | `600 mV` to `2.2 V` | `1.0 uV` | `0.1 uV` | `> 10 Mohm` | `50 ohm` |
| `7 V` | `1.9 V` to `7 V` | `10 uV` | `1.0 uV` | `50 kohm` | `50 ohm` (max `WBND`) |
| `22 V` | `6 V` to `22 V` | `10 uV` | `1.0 uV` | `50 kohm` | N/A |
| `70 V` | `19 V` to `70 V` | `100 uV` | `10 uV` | `50 kohm` | N/A |
| `220 V` | `60 V` to `220 V` | `100 uV` | `10 uV` | `50 kohm` | N/A |
| `700 V` | `190 V` to `700 V` | `1.0 mV` | `100 uV` | `500 kohm` | N/A |
| `1000 V` | `600 V` to `1050 V` | `1.0 mV` | `100 uV` | `500 kohm` | N/A |

---

## 5. Guard, Digital Filter, Resolution & Trigger Control

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `EXTGUARD` / `EXTGUARD?` | `ON` (non-zero) \| `OFF` (`0`) | `1` or `0` (`Integer`) | `1` connects external `GUARD` binding post to internal guard and disconnects `LO`; `0` selects internal guard (power-up default). |
| `DFILT` / `DFILT?` | `<mode>[,<restart>]` | `<mode>, <restart>` (`CRD, CRD`) | Mode: `OFF` (1 sample), `FAST` (4), `MEDIUM` (16), `SLOW` (32). Restart threshold: `FINE` (10 counts), `MEDIUM` (100), `COARSE` (1000). Default: `OFF, MEDIUM`. |
| `HIRES` / `HIRES?` | `ON` (non-zero) \| `OFF` (`0`) | `1` or `0` (`Integer`) | Adds one digit of amplitude resolution without digital filtering. Default: `OFF`. |
| `EXTRIG` / `EXTRIG?` | `ON` (non-zero) \| `OFF` (`0`) | `1` or `0` (`Integer`) | `1` = single/external trigger (`TRIG`, `*TRG`, or `MEAS?` required); `0` = continuous autotrigger. |

> [!IMPORTANT]
> When `EXTGUARD ON` is active and the 5790A steps from `<= 220 V` (`220 V` range or lower) to `700 V` or `1000 V`, refresh the guard relay state by sending `EXTGUARD OFF; EXTGUARD ON`.

When driving the 5790A from a `5205A` or `5215A` boost amplifier, lock the 5790A range (`RANGE <val>`) before applying voltage to avoid cyclic autorange oscillation caused by the 50 kohm input load step.

---

## 6. Direct Measurement, AC/DC Transfer & Uncertainty Queries

The 5790A has no `FETCH?` or `READ?` commands. Use `MEAS?` or `TRIG; *WAI; VAL?`.

### Measurement & Uncertainty Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `TRIG` | None | None | Triggers a measurement (in `EXTRIG ON`) or restarts measurement and flushes filter (in `EXTRIG OFF`). Overlapped command. |
| `MEAS?` | `[<timeout_sec>]` (optional) | `<volts>,<freq_hz>,<status>` | Equivalent to `TRIG; *WAI; VAL?`. If the optional timeout expires before settling, logs error `1339` and returns the closest approximation. |
| `VAL?` | None | `<volts>,<freq_hz>,<status>` | Returns the most recently completed measurement immediately without triggering or waiting. |
| `UNCERT?` | None | `<uncert_ppm>,PPM,<cal_intv_days>` | Returns instrument uncertainty in ppm for the current measurement and `CAL_INTV` (`90`, `365`, or `730`/`720`). Returns `0` when no spec applies (e.g. `SHUNT` or DC). |
| `CAL_SPEC?` | `<input>,<val>,<freq>` | `<ppm>` (`Float`) | Returns absolute uncertainty spec in ppm for `<input>` (`WBND`, `INPUT1`, `INPUT2`, `SHUNT`), `<val>` (selects range), and `<freq>` (`0.0` for DC). |

### `MEAS?` / `VAL?` Response & Status Codes (`0..7`)

Both `MEAS?` and `VAL?` return three comma-separated fields: `<volts>,<freq_hz>,<status_0_to_7>`. When multiple status conditions apply simultaneously, the highest status number is returned.

| Status | Meaning | Display / Condition |
| :--- | :--- | :--- |
| `0` | Measurement valid | Settled, in-range, digital filter full |
| `1` | Frequency underrange | Input frequency below specified minimum |
| `2` | Frequency overrange | Input frequency above specified maximum |
| `3` | Filter not full | Measurement settled, digital filter still filling |
| `4` | Unsettled | Measurement unsettled (`U` annunciator lit) |
| `5` | Value underrange | Below range floor (`LLLLLLLL` on display) |
| `6` | Value overrange | Above range ceiling (`HHHHHHHH` on display) |
| `7` | Value invalid | Invalid measurement (`--------` on display) |

Recommended measurement patterns:
- Single reading: `EXTRIG ON` -> `INPUT ...` -> `RANGE <val>` -> `TRIG; *WAI; VAL?` (or `MEAS? <timeout>`). Accept `status == 0` (or `status == 3` when `DFILT OFF` or filter is still filling).
- Successive readings (`N` samples): `EXTRIG OFF` -> `TRIG` -> loop `N` times sending `*WAI; VAL?` to avoid restarting the measurement cycle on every sample.

### AC/DC Transfer Commands

| Command | Parameters | Response | Notes |
| :--- | :--- | :--- | :--- |
| `REFSET` | None | None | Stores present measurement as transfer reference. Raises error `503` if a reference is already active; call `REFCLR` first. |
| `REFAVG` | None | None | Averages stored reference with present measurement (for DC polarity reversal). Raises error `504` if no reference is set or already averaged. |
| `REFCLR` | None | None | Clears stored reference and exits transfer mode. |
| `REF?` | None | `<val>,<freq>,<count>,<input>` | `count`: `0` = off, `1` = set, `2` = averaged. `input`: `INPUT1`, `INPUT2`, `SHUNT`, `WBND`, or `NONE`. |
| `DUNIT` / `DUNIT?` | `PPM \| PCT \| V \| RATIO` | `PPM`, `PCT`, `V`, or `RATIO` (`CRD`) | Sets or queries delta display unit (default `PPM`, nonvolatile). |
| `DELTA?` | None | `<val>,<unit>` (`Float, CRD`) | Returns transfer delta relative to stored reference (`0` if no reference is set). |

### Current Measurements with Fluke A40 / A40A / A40B Shunts

- The 5790A has no command to enter a shunt resistance or return amperes directly.
- With `INPUT SHUNT` (using the `5790A-7001` adapter, internal 90 ohm +-1% termination) or `INPUT INPUT1` (using the `792A-7004` adapter, internal 90 ohm resistor), `VAL?` and `MEAS?` return voltage in Volts across the shunt (250 mV to 500 mV operating, up to 700 mV range).
- Current measurements on the 5790A are specified for transfer mode only: apply DC reference current, send `REFSET` (optionally reverse polarity and send `REFAVG`), apply AC current, and read `DELTA?` (or compute current in the driver from `V / R_shunt` using characterized shunt resistance).
