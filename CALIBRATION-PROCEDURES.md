# Fluke 5700A / 5720A / 5730A and HP 3458A Calibration Procedures

For model-specific manual sections and the documented difference between verification, adjustment and a persistent write, see the [calibrator calibration reference](docs/commands/calibrator-calibration-reference.md). This document describes application workflows. Bench validation is recorded separately by model, firmware and installed options.

Summary of the calibration sequence and GPIB command rules implemented in
`Pandora - 5700A / 5720A / 5730A Metrology` (`Pandora-57xx`), following Chapter 3 of the Fluke 5700A/5720A Series II
Service Manual (June 1996) and HP / Keysight 3458A transfer practices. For
step-by-step binding-post wiring diagrams across every phase and harness option,
see [docs/WIRING-AND-PROCEDURES-HELP.md](docs/WIRING-AND-PROCEDURES-HELP.md) (or
click `Help & Wiring` inside `Pandora-57xx`).

## 1. Calibration order

Executing calibration phases out of order invalidates downstream constants or
resets prior range trims:

```mermaid
flowchart TD
    P0["0. Warm-Up & Preflight\n(>= 2h warm-up, drain faults,\n3458A TEMP? & ACAL ALL,\nCapture Cal Backup)"]
    P1["1. Zero Calibration\n(CAL_ZERO with open terminals)\nUpdates ZERO_DATE & internal offsets"]
    P2["2. External Artifact Calibration\n(+10 V, -10 V, 10 kOhm, 1 Ohm -> CAL_ADJ -> CAL_STORE)\nResets TW1..TW60 range multipliers to 1.0"]
    P3["3. Wideband & 5725A Boost Cal\n(CAL_WBGAIN, CAL_WBFLAT, BOOST)\nIf Option -03 or 5725A installed"]
    P4["4. Range Adjustment\n(CAL_RNG ... STORE against 3458A)\nUpdates TW1..TW60 multipliers in place"]
    P5["5. Performance Verification & Certificate\n(DCV, ACV, OHM, DCI, ACI tables)\nGraded vs live UNCERT? and 3458A TUR"]

    P0 --> P1 --> P2 --> P3 --> P4 --> P5
```

> [!IMPORTANT]
> Artifact `CAL_STORE` resets `TW1`..`TW60` to `1.0` and swaps the A/B EEPROM bank. Always run External Artifact Calibration before Range Adjustment, and capture an external `.cal5700.json` backup before executing two consecutive `CAL_STORE` commits.

## 2. Phase details

### Unlocking adjustments and explicit backups (`5. Service & Backups`)

1. Allow both the calibrator and HP 3458A to warm up for at least 2 hours (4
   hours for sub-ppm DCV transfer).
2. Measurement and verification runs (`Basic Calibration` and `Extended
   Calibration`) never execute hidden `CAL_CLST?` or `X0..X8` backup dumps and
   never switch the reference DMM to another electrical function (`OHMF`)
   mid-protocol.
3. Capture a `.cal5700.json` EEPROM backup (or Datron `X0..X8` store backup)
   explicitly from `5. Service & Backups` before performing adjustments.
4. Adjustment modes in `2. Calibrate & Verify` remain locked in read-only mode
   until either a verification run completes in the active session or you enter
   the case-sensitive password `I_am_expert_PPM` in `Adjustment Unlock` (the UI
   masks this field and does not hint the password on screen).

### Operation modes in `Pandora-57xx`

`Pandora-57xx` groups these procedures under five selectable `Operation mode` options:

| Operation mode | Scope | NVM writes |
| :--- | :--- | :--- |
| `Basic Calibration` | Verifies 5700A/5720A/5730A ranges directly against a golden HP 3458A as standard | None (`ReadOnly`) |
| `Extended Calibration` | Verifies 5700A/5720A/5730A using external standards (`Fluke 752A` divider + 3458A or null-meter for DCV, `Fluke 5790A` for ACV up to 1000 V, fixed standard resistors and shunts for DCI/ACI and 5725A) | None (`ExtendedStandardOutput`) |
| `Artifact Adjustment for 57xx` | Runs `CAL_ZERO` plus `+10 V`, `-10 V`, `10 kΩ`, and `1 Ω` artifact transfer (`CAL_REF` -> `CAL_ADJ` -> `CAL_RPT? CHECK` -> `CAL_STORE`) | Guarded `CAL_STORE` |
| `Full range-adjustment for 57xx` | Runs `CAL_ZERO` and per-range adjustment (`CAL_RNG` / `INCR` / `CAL_RNG STORE`) with As-Found and As-Left readings | Guarded `CAL_RNG STORE` |
| `Artifact adjustment for 3458A` | Backs up 3458A `CAL?` constants, guides 4-wire zero short (`CAL 0`), `10 V` DC standard (`CAL 10`), and `10 kΩ` standard (`CAL 10E3`), optionally runs `ACAL ALL` and `CALSTR`, and logs constant shifts | Guarded 3458A `CAL` |

### Phase 1: Zero calibration (`CAL_ZERO`)

- Interval: every 30 days and prior to verification or range adjustment.
- Connections: disconnect all test leads from the front binding posts.
- Sequence: set the rear `CALIBRATION` switch to `ENABLE` (or `CAL_SECURE OFF, <passcode>`
  verified via `CAL_SECURE?` on 5730A), send `STBY`, send `CAL_TEMP <ambient_C>`, then execute `CAL_ZERO`
  and poll `CALDONE?` / `*OPC?` to completion.

### Phase 2: External artifact calibration

Requires traceable `10 V` (`Fluke 732B`), `10 kΩ` (`Fluke 742A-10k`), and `1 Ω`
(`Fluke 742A-1`) standards connected with low-thermal copper spade lugs:

| Sub-step | Connections | Command | Notes |
| :--- | :--- | :--- | :--- |
| 2.1 Ambient temp | Rear `CALIBRATION` switch set to `ENABLE` | `CAL_TEMP <ambient_C>` | Recorded into calibration metadata |
| 2.2 +10 V standard | `732B` `+10 V HI/LO` to `OUTPUT` and `SENSE` | `CAL_REF <true_10V> V` | Characterizes internal voltage references (`A6FJ`) |
| 2.3 -10 V reversal | Reverse polarity at the `732B` terminals and allow thermal EMFs to settle | `CAL_REF -<true_10V> V` | Polarity transfer sub-steps |
| 2.4 10 kΩ standard | `742A-10k` 4-wire Kelvin (`OUTPUT` current, `SENSE` potential) | `CAL_REF <true_10k> OHM` | Characterizes internal 10 kΩ reference (`A6FK`) |
| 2.5 1 Ω standard | `742A-1` 4-wire Kelvin | `CAL_REF <true_1R> OHM` | Characterizes internal 1 Ω reference (`A6FL`) |
| 2.6 Internal transfer | Disconnect standards and leave binding posts open | `CAL_ADJ` | Runs 62 internal transfer sub-steps across DCV, ACV, Ohms, DCI, and ACI |
| 2.7 Shift check | Inspect proposed constant shifts before committing | `CAL_RPT? CHECK` / `CAL_SHIFT?` | Reviews ppm and `% of spec` shifts |
| 2.8 Bank commit | Operator confirms commit, then returns rear switch to `NORMAL` | `CAL_STORE` | Commits alternate EEPROM bank and resets `TW1`..`TW60` to `1.0` |

### Phase 3: Wideband (`-03`) and 5725A amplifier

- Wideband gain (`CAL_WBGAIN`): connect the wideband RF cable through a 50 Ω
  feedthrough into `SENSE HI/LO`.
- Wideband flatness (`CAL_WBFLAT`): 2-year interval using an AC thermal
  transfer standard across frequency points.
- 5725A amplifier: use the amplifier-specific calibration and verification method in Section 5 of the 5725A Instruction Manual. `Pandora-57xx` selects `CUR_POST IB5725` for amplifier current ranges (`> 2.2 A`) and verifies `CUR_POST?` readback before energizing.

### Phase 4: Closed-loop range adjustment (`CAL_RNG`) with HP 3458A

1. Place the calibrator in `STBY`, then configure the 3458A for fixed range and
   function (`DCV`, `ACV` with `LFILTER ON; ACBAND <lo>,<hi>; SETACV SYNC`,
   `DCI`, `ACI`, `OHMF` below `100 MΩ`, or `OHM` at `100 MΩ`), `NPLC <n>`,
   `NDIG 9`, and `TARM HOLD`, and verify the active mode and range via `FUNC?`
   and `ERRSTR?` before energizing the calibrator.
2. Send `CAL_RNG <range_token>, <cal_point>; *WAI` in `STBY` (with `EXTSENSE ON`
   for 4-wire Ohms below `100 MΩ`, and `CUR_POST AUX` configured and verified in
   both the adjustment and verification paths for DCI/ACI up to `2.2 A`),
   verify `FAULT?` returns `0` and `OUT?` matches the HP 3458A input envelope,
   and only then assert `OPER; *WAI`.
3. Wait the full range settling delay.
4. Trigger `NReads` individual `TARM SGL` samples on the 3458A, streaming each
   reading to the live plot and computing mean, standard deviation, JCGM 100 /
   GUM expanded uncertainty `U(95%, k=t_{0.975, n-1})`, Student-t linear drift
   significance, and Hampel/MAD (`3.5 * 1.4826 * MAD`) plus leave-one-out
   outliers. On resistance ranges, read `OUT?` first to obtain the calibrator's
   characterized resistance value (`stored_value`).
5. When adjustment is enabled, verify the measured discrepancy is within the
   `0.5%` (`5,000 ppm`) closed-loop open-lead safety window, compute `delta`
   (`cal_point - measured_mean` for voltage/current, or `measured_mean -
   stored_value` for resistance), and send `INCR <delta>`, `CAL_RNG NULL; *WAI`,
   and `CAL_RNG STORE; *WAI`.
6. Program normal output (`OUT <cal_point>, <0HZ | 1000HZ>; OPER; *WAI`), wait
   the settling delay, capture post-trim samples, return to `STBY`, and grade
   both bursts against specification and TUR.

| Wiring group | Function | Range tokens | Setpoints | Settling (s) |
| :--- | :--- | :--- | :--- | :--- |
| Pentahose / Hexahose (`<= 200 V` pk) or 2W Voltage [1] | DCV | `DC220MV` .. `DC1100V` [1] | `0.1, 1, 10, 10, 100, 1000` V | `10, 5, 5, 5, 20, 20` |
| Pentahose / Hexahose (`<= 200 V` pk) or 2W Voltage [1] | ACV (1 kHz) | `AC2_2MV` .. `AC220V` (`AC1100V` skipped [3]) | `0.002, 0.02, 0.2, 2, 20, 200` V | `10, 10, 5, 5, 5, 20` |
| Pentahose / Hexahose or 4W Kelvin (`OUTPUT`+`SENSE` to `OHMF`/`OHM`) | OHM | `OHM1` .. `OHM100M` | `1` Ω .. `100` MΩ (17 ranges; read actual via `OUT?`) | `20, 20, 20, 5..5, 10, 10, 15, 15, 20` |
| Pentahose / Hexahose (`MFC AUX` to `3458A I`) or Shunt [2] | DCI | `DC220UA` .. `DC2_2A` [2] | `100 µA, 1 mA, 10 mA, 100 mA, 1 A` | `20, 10, 5, 1, 1` |
| Pentahose / Hexahose (`MFC AUX` to `3458A I`) or Shunt [2] | ACI (1 kHz) | `AC220UA` .. `AC2_2A` [2] | `100 µA, 1 mA, 10 mA, 100 mA, 1 A` | `20, 10, 5, 1, 1` |

![57xxCal 5-Wire Pentahose and 6-Wire Hexahose Bench Cabling Guide](docs/screenshots/pentahose_hexahose_wiring.png)

[1] With `5-Wire Pentahose` (`OUTPUT HI/LO`, `SENSE HI/LO`, and `MFC AUX ->
3458A AMPS I`) or `6-Wire Hexahose` (adding `MFC V-GUARD` / shield ground to
`3458A GUARD`) selected, `DCV` points up to `1,000 V` (where `EXTSENSE OFF`
disconnects sense internally on the calibrator), `ACV <= 140 V` RMS, all 17
`OHM` ranges, and all `DCI`/`ACI` points up to `1.05 A` run without changing
leads and without switching the DMM away from the active test function.
Setpoints above `100 V` require high-voltage unlock and must remain attended by
the operator.
[2] Direct 3458A current input (`AMPS I` connected to `MFC AUX`) is limited to
`1.05 A`; `2 A` verification points require an external precision shunt (`<=
100 V` burden) read on `DCV` or `ACV`, with an automatic `STBY` lead-transfer
gate between `<= 1.05 A` and shunt points.
[3] The HP 3458A `ACV` input is rated to `700 V RMS` and `1000 V peak` (`1e8
V*Hz` max, `100 kHz` max above `120 V`). `WriteGate`, `Fluke5700Driver`,
`Hp3458ADriver`, and the campaign engine refuse any output above `1000 V DC` or
`700 V RMS` / `1000 V pk` AC even with high-voltage unlock enabled, so
`AC1100V` (`750 V` @ `1 kHz` = `1061 V pk`) and the `1000 V` AC verification
rows (`1414 V pk`) are skipped unless calibrated with a dedicated HV AC
standard such as a Fluke 5790A or 792A.

## 3. Protocol safeguards enforced in code

1. Explicit `0 HZ` on DC outputs: omitting frequency after an AC setpoint
   leaves the prior AC frequency active, so every DC output sends `, 0 HZ`.
2. Pre-`OPER` readback: a rejected `OUT` command (such as `OUT 100 MOHM` while
   `EXTSENSE ON`, fault `835`) leaves the previous output armed. The driver
   commands `STBY` first, disables `EXTSENSE` before `100 MOHM`, and verifies
   `OUT?`, `RANGE?`, and `ISR?` before `OPER`.
3. Mandatory query parameters: bare `CAL_DATE?` and `CAL_SLST?` time out
   without replying, and `CAL_TEMP? ZERO` raises fault `2203`. `WriteGate`
   blocks those bare forms and requires `CAL_DATE? CAL/ZERO`, `CAL_SLST? CAL`,
   and `CAL_TEMP? CAL`.
4. HPL syntax on the HP 3458A: the 3458A speaks HPL (`ID?`, `ERRSTR?`,
   `TARM SGL`) rather than SCPI (`*IDN?`), and `WriteGate` blocks `*IDN?` on
   3458A sessions.
5. Comma-separated `SETCCO <name>, <val>`: space-separated `SETCCO` raises
   fault `2214`.
6. Multi-line EOI reads: `CAL_CLST?` returns 435 lines and `FATALITY?` embeds
   newlines inside quoted strings, so all transports read until IEEE-488 EOI
   rather than stopping at the first linefeed.
