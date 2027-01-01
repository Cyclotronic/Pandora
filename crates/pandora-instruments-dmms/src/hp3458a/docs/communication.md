# HP / Agilent / Keysight 3458A (HPL) Command Reference

HP-IB (HPL) command reference for the HP / Agilent / Keysight 3458A (Standard, Option 002, and Fluke HP 3458A/HFL PN `1281487`). Default factory GPIB address: `22` (`GPIB0::22::INSTR`).

> [!IMPORTANT]
> The 3458A uses Hewlett-Packard Language (HPL), not SCPI. Sending `*IDN?` raises an HPL syntax error. Always use `ID?` and `REV?` for identification.

---

## 1. Bus Framing Initialization & Release

Power-on and `PRESET NORM` default to `END OFF` (no hardware `EOI` on `\r\n` replies) and `TARM AUTO` (free-running conversions that fill the output buffer). Initialize every GPIB session in this order:

1. Issue IEEE-488 Selected Device Clear (`SDC`) and wait `50 ms`.
2. Send:
   ```text
   END ALWAYS
   TARM HOLD
   OFORMAT ASCII
   QFORMAT NORM
   MEM OFF
   ```
3. Wait `250 ms` once for any mid-integration conversion to finish before querying `ID?` / `REV?`.
4. When releasing the meter back to front-panel use, send `TARM AUTO` followed by IEEE-488 Go-To-Local (`GTL`).

| Query | Response | Notes |
| :--- | :--- | :--- |
| `ID?` | `HP3458A` (or `AGILENT3458A` / `KEYSIGHT3458A`) | Skip up to 3–4 stale numeric readings if `TARM AUTO` was active |
| `REV?` | Firmware & outguard revision (e.g. `9,2`) | Strip optional `REV ` prefix |
| `OPT?` | Installed options (e.g. `0,0` or `1,0` for Opt 001) | None |
| `ERRSTR?` | `<code>,"<message>"` | Drain in a loop until `code == 0` |
| `TERM?` | `1` = Front, `2` = Rear, `0` = Open | Verify active terminal block before `OPER` |

---

## 2. Measurement Functions, Ranges, Integration & Settling

| Command | Parameters / Behavior | Notes |
| :--- | :--- | :--- |
| `DCV <range>` | `0.1`, `1`, `10`, `100`, `1000` (V) | Max rated input: `±1,000 V` DC |
| `ACV <range>` | `0.01`, `0.1`, `1`, `10`, `100`, `1000` (V) | Max rated input: `700 V` RMS, `1,000 V` peak, `10^8 V·Hz`, `100 kHz` above `120 V` |
| `SETACV SYNC` | Synchronous sub-sampled ACV mode | Highest accuracy ACV mode; pair with `LFILTER` and `ACBAND` |
| `LFILTER ON \| OFF` | Input low-pass filter | `ON` for `<= 50 kHz`; `OFF` for `> 50 kHz` |
| `ACBAND <lo>,<hi>` | Expected signal frequency band (Hz) | e.g. `ACBAND 900,1100` for `1 kHz` |
| `OHM <range>` | 2-wire resistance (`10`..`1E9` Ω) | Used for `>= 100 MΩ` (`OCOMP OFF`) |
| `OHMF <range>` | 4-wire Kelvin resistance (`10`..`1E8` Ω) | Max `HI/LO SENSE` to `LO`: `±200 V` peak (`±350 V` non-destructive) |
| `OCOMP ON \| OFF` | Offset-compensated ohms (`OHMF <= 100 kΩ`) | Pair `OCOMP ON` with `DELAY 0.2`; restore `DELAY -1` when disabling `OCOMP` |
| `DCI <range>` / `ACI <range>` | `100E-6`..`1` (A) | `1.05 A` direct ceiling (`1 A` fused `AMPS` terminal) |
| `NPLC <val>` | `0.001`..`1000` power-line cycles | `100` for reference metrology; `1` vs `100` checks `U180` aperture linearity |
| `NDIG 8` | `8.5`-digit display/output resolution (max `8` per Command Reference p. 204) | Full ASCII precision |
| `AZERO ON \| OFF` | Auto-zero per measurement | Keep `ON` (`FIXEDZ OFF`) for drift/linearity work |
| `TRIG AUTO` / `NRDGS 1,AUTO` | Single reading per `TARM SGL` | — |
| `TARM SGL` | Triggers and outputs one reading | Read to `EOI` with timeout `>= NPLC * 50 ms + 25 s` |
| `FUNC?` | `<mode>,<range>` | Read back after configuration to verify range capacity before energizing calibrator |

---

## 3. Autocalibration (`ACAL`) & Parallel Fleet Pattern

| Command | Scope | Typical Duration |
| :--- | :--- | :--- |
| `ACAL ALL` | Full internal DCV, AC, and Ohms autocal | ~`11–14 min` (`1,500 s` timeout) |
| `ACAL DCV` | DCV + A3 `U180` gain ratio (`CAL? 72`) | ~`1–2.5 min` (`360 s` timeout) |
| `ACAL OHMS` | Resistance autocal | ~`10 min` (`900 s` timeout) |
| `ACAL AC` | ACV/ACI autocal | ~`1–2.5 min` (`360 s` timeout) |

### Parallel Multi-Meter `ACAL` Pattern

To run `ACAL` across multiple 3458A units on the same GPIB gateway without holding a VXI-11 RPC open for 14 minutes:

1. Send `INBUF ON` then `ACAL DCV` (or `ACAL ALL`) to each meter sequentially. `INBUF ON` releases the GPIB handshake immediately.
2. Poll IEEE-488 Serial Poll (`STB`) on each unit: bit 4 (`0x10`) indicates Ready for Instructions (`ACAL` complete).
3. Send `INBUF OFF`, drain `ERRSTR?`, and read `TEMP?` + `CAL?` constants.

---

## 4. Temperature, Constant Vault & External Artifact Calibration

| Query / Command | Stored Quantity / Purpose | Notes |
| :--- | :--- | :--- |
| `TEMP?` | Internal temperature (°C, `0.1 °C` res) | `ACAL` recommended if `|T - T_last_acal| >= 1.0 °C` |
| `CAL? 1,1` | Characterized `40 kΩ` internal reference | Updated only on external `CAL 10E3` |
| `CAL? 2,1` | Characterized A9 `LTZ1000` (~`7.05–7.20 V`) | Updated only on external `CAL 10` |
| `CAL? 72` | `10 V` DCV A3 `U180` gain ratio (`0.96–1.04` ROM range) | Updated on every `ACAL DCV` / `ACAL ALL`; SN18A limit `0.43 ppm/day` |
| `CAL? 73` | Companion DCV range transfer constant | Updated on `ACAL DCV` / `ACAL ALL` |
| `CAL? 70` / `71` | DCV `100 mV` / `1 V` gain constants | Multi-domain health check |
| `CAL? 78` / `79` / `87` | `OHM 10 kΩ`, `OHM 100 kΩ`, `10 kΩ OCOMP` gains | Resistance health tracking |
| `CAL? 97` / `175` / `176` / `59` | `DCI 1 mA` gain, `ACAL DCV` temp, `ACAL OHMS` temp, `10 V` cal temp | Full `U132` CalRAM spans `CAL? 1,1`..`CAL? 253,1` |
| `CALNUM?` | Cumulative cal/autocal write counter | Increments on `CAL` |
| `CALSTR?` | Calibration string stored in `U132` | Up to 75 ASCII characters |
| `MREAD <addr>` | Read-only 16-bit word at `0x60000..0x60FFF` | Step by `2`, extract high byte (`D8..D15`) to dump 2 KB `U132` (`DS1220Y`) NVRAM |
| `CAL 0[,<code>]` | External zero offset adjustment | 4-wire low-thermal short on active terminals (`<= 600 s`) |
| `CAL <10V>[,<code>]` | External `10 V` DC artifact gain (`9.5–10.5 V`) | Certified `10 V` standard (e.g., Fluke 732B/C) |
| `CAL <10k>[,<code>]` | External `10 kΩ` 4W artifact (`9500–10500 Ω`) | Certified `10 kΩ` standard (e.g., Fluke 742A-10k / SR104) |
| `CALSTR '<msg>'[,<code>]` | Writes calibration stamp to `U132` | Max 75 chars, no quotes or control chars |

---

## 5. `HP 3458A/HFL` Keypad Macro Definitions (`DEFKEY 0..9`)

The Fluke `HP 3458A/HFL` (PN `1281487`) defines 10 numeric keypad macros (invoked by pressing `<digit>` then `Enter`, or restored via `DEFKEY DEFAULT` followed by `DEFKEY <n>,'<cmds>'`):

| Key | Label | `DEFKEY` HPL Command String |
| :--- | :--- | :--- |
| `0` | `SYNC ACV` | `SETACV SYNC;RES .002;LFILTER ON;FUNC ACV` |
| `1` | `LF OFF` | `LFILTER OFF` |
| `2` | `SCALE` | `SMATH 11,1E6;MATH 13;T 3;SMATH 11;T 1` |
| `3` | `LOWER` | `RMATH LOWER` |
| `4` | `MEAN` | `RMATH MEAN` |
| `5` | `SDEV` | `RMATH SDEV` |
| `6` | `UPPER` | `RMATH UPPER` |
| `7` | `NULL` | `MATH NULL` |
| `8` | `STAT` | `MATH STAT` |
| `9` | `MATH OFF` | `SMATH 7,0;MATH OFF` |
