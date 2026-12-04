# Monitoring HP, Agilent, and Keysight 3458A U180 Drift and Linearity via CAL? 72

Technical notes for the continuous multi-meter `CAL? 72` monitor in `cal5700`: what the A3 `U180` failure mode is, what `CAL? 72` physically measures, how temperature coefficient is separated from time drift, and how the program evaluates unit stability and linearity.

## What fails on the A3 converter assembly

The HP, Agilent, and Keysight 3458A digitizes DC and low-frequency signals on the A3 analog-to-digital converter assembly (`03458-66503` on older units, `03458-66513` on later production). At the center of that multislope converter sits `U180`, a proprietary Hewlett-Packard ceramic pin-grid-array hybrid containing thin-film scaling resistors and high-speed current-steering switches. During run-up and multislope rundown, `U180` steers positive and negative reference currents derived from the A9 `LTZ1000` buried-zener reference into the `330 pF` integrating capacitor `C119`.

Two distinct hardware failures trace to `U180` as units age:

1. Continuous gain drift in the internal thin-film resistor network of `U180`. The converter continues to pass power-on self-test, yet DCV readings drift monotonically upward or downward hour after hour, even at constant internal temperature. Agilent Service Note `3458A-18A` documents this defect and specifies an A3 board replacement when the drift rate exceeds `0.43 ppm/day` (`0.018 ppm/hour`).
2. Switch leakage, charge-injection imbalance, or slope ratio degradation inside `U180`. Mild degradation appears first as elevated short-term RMS noise or integration-time-dependent offset shifts between `NPLC 1` and `NPLC 100`. Severe degradation prevents the rundown staircase from converging, raising `114, "SYSTEM ERROR -- multislope rundown convergence"` or `205, "HARDWARE FAILURE -- CAL VALUE OUT OF RANGE: 72"` during `ACAL`.

Component-level swap experiments published by Illya Tsemenko on [xDevs.com](https://xdevs.com/fix/hp3458a/) confirmed that `U180` itself carries both defects. Desoldering and moving a `1.5 ppm/hour` drifting `U180` hybrid onto a second A3 board transferred the drift rate to the second board, while moving an `ERROR 114` `U180` onto a working A3 board immediately transferred the rundown convergence fault. Replacing the external `EL2018` comparators (`U142`, `U181`, `U405`), op-amp `U170`, and integrating capacitor `C119` did not alter either symptom.

## What CAL? 72 measures and when it updates

The 3458A stores its active calibration constants in outguard non-volatile RAM `U132` (`DS1220Y`, 2 KB). Individual constants can be read over GPIB without opening the case or breaking calibration security:

| HPL Query | Nominal Value | Stored Quantity | When Updated |
| :--- | :--- | :--- | :--- |
| `CAL? 1,1` | `40.000E+03` Ohm | Characterized `40 kOhm` internal reference resistor | External `CAL 10E3` only |
| `CAL? 2,1` | `7.05` to `7.20` V | Characterized A9 `LTZ1000` reference voltage | External `CAL 10` only |
| `CAL? 72` | `~0.997` to `1.003` | DCV `10 V` A3 converter gain ratio relative to A9 | Every `ACAL DCV` or `ACAL ALL` |
| `CAL? 73` | `~0.997` to `1.003` | Companion DCV range transfer constant | Every `ACAL DCV` or `ACAL ALL` |
| `CALNUM?` | Integer count | Cumulative calibration and autocalibration write count | Increments on `CAL` |

`CAL? 72` does not change while the multimeter sits idle or takes ordinary `DCV` measurements. The firmware recalculates and writes `CAL? 72` into `U132` only when `ACAL DCV` (about 150 seconds) or `ACAL ALL` (about 832 seconds) runs.

Because `ACAL DCV` measures the A3 `U180` converter gain directly against the internal A9 `LTZ1000` reference, `CAL? 72` forms a self-contained internal bridge. A healthy `LTZ1000` A9 reference typically drifts less than `1` to `2 ppm/year` (`< 0.005 ppm/day`). Any sustained shift in `CAL? 72` of `0.20` to `0.50 ppm/day` or more therefore comes almost entirely from `U180` and its A3 signal path rather than from A9. That property lets an operator evaluate up to four or more 3458A units in parallel with no Josephson array or external `10 V` standard tied up on the bench.

For baseline value $c_0$ recorded at $t_0$ after full thermal warm-up, relative shift in parts per million at sample $i$ is:

$$\Delta_i = \frac{c_i - c_0}{c_0} \times 10^6 \text{ ppm}$$

Agilent Service Note `3458A-18A` evaluates the net daily drift rate between two autocalibrations separated by $\Delta t$ days at comparable internal temperature (`TEMP?`):

$$C_{\text{SN18A}} = \frac{\Delta_{\text{last}}}{\Delta t_{\text{days}}} \text{ ppm/day}$$

If $|C_{\text{SN18A}}| > 0.43\text{ ppm/day}$ after warm-up over a multi-day run (typically 7 to 10 days), the A3 assembly fails the service note criterion.

## Separating temperature coefficient from U180 aging

Internal temperature read by `TEMP?` sits roughly `10` to `15 °C` above room ambient (typically `33` to `41 °C` with a clean fan filter). Even on a healthy 3458A, the combined A9 and A3 ratio recorded in `CAL? 72` has an internal temperature coefficient between `-0.10` and `-0.45 ppm/°C`. If room HVAC shifts by `3 °C` between the first and last day of a short test, `CAL? 72` moves by `0.3` to `1.3 ppm` from temperature alone. Dividing that raw endpoint difference by two days can make a healthy meter exceed `0.43 ppm/day` on paper, or conversely mask real `U180` drift if temperature moved in the opposite direction.

To prevent false verdicts, `cal5700` fits a centered bivariate linear model across elapsed time $t_i$ (in days) and internal temperature $T_i$ (in `°C`, referenced to the unit's modal operating temperature $T_{\text{modal}}$):

$$\Delta_i = \Delta_0 + \alpha \cdot t_i + \beta \cdot (T_i - T_{\text{modal}}) + \varepsilon_i$$

Solving the normal equations when `TEMP?` spans at least `0.4 °C` across four or more `ACAL DCV` cycles yields two independent numbers:

1. $\alpha$ (`temp_decoupled_ppm_per_day`), the irreversible time-drift rate of `U180` at fixed internal temperature.
2. $\beta$ (`tempco_ppm_per_c`), the reversible internal temperature coefficient of `CAL? 72` in `ppm/°C`, paired with $R^2$ and residual RMS scatter so the operator can see whether linear thermal correlation explains the variance.

Using $\beta$, the monitor plots a dashed temperature-compensated curve $\Delta_{\text{comp},i} = \Delta_i - \beta (T_i - T_{\text{modal}})$ directly over the raw `CAL? 72` curve. Diurnal room-temperature waves flatten out on the dashed curve, leaving the underlying `U180` slope exposed.

For practical lab use, `cal5700` also builds a `0.5 °C` histogram of every `TEMP?` reading from the unit, identifies the four most common internal operating temperatures in the dataset, and projects expected `CAL? 72`, thermal offset relative to $T_{\text{modal}}$, `+30 day` drift, and `±1.0 °C` `ACAL` step offsets. A companion rolling-window table computes $\alpha$, $\beta$, and $R^2$ across the last 24 hours, 7 days, 10 days, 30 days, and the full dataset so changes in tempco or drift slope over time remain visible.

## Per-unit deep analyzer and iso-thermal record matching

Every 3458A slot in the stacked monitor includes an `Analyze` link that opens a dedicated per-unit analyzer for deeper inspection without interrupting background polling:

1. Custom analysis windows: operators can drop initial warm-up soak periods (`6 h`, `12 h`, or `24 h`), select trailing windows (`24 h`, `7 d`, or `10 d`), or dial arbitrary `[start, end]` day bounds with optional baseline re-zeroing at the start of the window. That lets you isolate pre-jump and post-jump segments or exclude HVAC outages cleanly.
2. Iso-thermal record matching: because `TEMP?` reports in `0.1 °C` increments and room temperature cycles daily, multi-day runs revisit the exact same internal temperatures repeatedly. Selecting any recurring `TEMP?` band (`±0.05 °C`, `±0.10 °C`, or `±0.25 °C`) filters records acquired at identical internal temperature, highlights those points on the drift and temperature plots, and computes pure constant-temperature drift with zero linear-tempco assumptions. A companion fixed-effects estimator pools slopes across every recurring `0.1 °C` stratum in the window, removing arbitrary nonlinear thermal dependence $g(T)$.
3. Step-jump versus smooth aging separation: a `MAD`-based step detector flags discrete `ACAL` jumps (`>= 0.65 ppm` and `>= 4.5` robust standard deviations, characteristic of thin-film or switch popcorn steps in `U180`) and computes a step-removed Theil-Sen median slope alongside bivariate OLS so smooth resistor aging and discrete jumps are quantified separately.
4. Thermal lag, forward horizons, and multi-stride Allan deviation: the analyzer cross-correlates time-detrended `CAL? 72` against `TEMP?` across `0` to `3` sample lags, measures warming-versus-cooling hysteresis, computes overlapping Allan deviation $\sigma_y(m \tau_0)$ across octave strides, checks `CAL? 1,1` (`40 kOhm`) and `CAL? 2,1` (`7 V` reference) continuity, and projects cumulative drift from `+1 day` to `+1 year` against `0.5 ppm`, `1.0 ppm`, `2.6 ppm`, `4.0 ppm`, and `8.0 ppm` DCV `10 V` budgets.

## Short-term noise and NPLC aperture linearity probes

`CAL? 72` measures `10 V` converter gain stability at the autocalibration aperture, which catches resistor-network drift in `U180` but does not by itself test short-term noise or aperture switching linearity. Between or immediately after each `ACAL DCV` cycle, `cal5700` can run two automated probes on the `10 V` DCV range with a low-thermal copper short (or a stable DC source) connected to the front terminals:

1. Short-term noise and Allan deviation: captures `N` single-trigger `TARM SGL` readings at `NPLC 100` (or `NPLC 10`) with `AZERO ON`, `FIXEDZ OFF`, and `NDIG 9`. From that burst the tool logs RMS noise in `ppm` of `10 V` (`0.01 ppm` corresponds to `100 nV` RMS, matching the 3458A factory specification at `NPLC 100`) and 1-step overlapping Allan deviation $\sigma_y(\tau)$. Values above `0.025 ppm` (`250 nV` RMS at `NPLC 100`) raise a watch flag.
2. `NPLC 1` versus `NPLC 100` aperture offset check: compares mean readings at `NPLC 1` and `NPLC 100` on the same input. Because `NPLC 1` integrates in a single power-line cycle while `NPLC 100` averages multi-cycle integrations, switch charge-injection mismatch or rundown threshold shift around `U180` produces an offset between the two apertures. Healthy units with `AZERO ON` stay well within `±0.10 ppm` on the `10 V` range; offsets exceeding `±0.25 ppm` trigger a linearity watch before hard `ERROR 114` rundown faults appear.

Full multi-point DCV transfer linearity across `-10 V` to `+10 V` still requires an external linear source or characterization against a Fluke 5700A, 5720A, or 5730A in Workspace 2 (`Calibrate & Verify`). Combining Workspace 6 (`3458A CAL72 Monitor`) for `U180` drift, tempco, noise, and aperture consistency with Workspace 2 for multi-point DCV verification covers both internal A3 health and terminal-to-terminal linearity.

## Verdict thresholds used by cal5700

| Verdict Badge | Condition | Practical Meaning |
| :--- | :--- | :--- |
| `BASELINE` | Fewer than 2 samples | Initial `CAL? 72` captured; waiting for next `ACAL DCV` cycle |
| `WARMING UP` | Span `< 24 h`, zero A3 errors, slope `<= 0.43 ppm/day` | Normal initial thermal soak; run 7 to 10 days for SN18A |
| `REF GRADE` | Span `>= 24 h`, $|\alpha| \le 0.05\text{ ppm/day}$, noise `<= 0.015 ppm`, 0 errors | Reference-class A3 stability |
| `SN18A PASS` | Span `>= 24 h`, $|\alpha| \le 0.20\text{ ppm/day}$, 0 errors | Passes Service Note `3458A-18A` with comfortable margin |
| `WATCH` | $0.20 < |\alpha| \le 0.43\text{ ppm/day}$, $|\beta| > 0.50\text{ ppm/°C}$, noise `> 0.025 ppm`, or aperture offset `> 0.25 ppm` | Within SN18A ceiling or short span, but warrants extended logging |
| `SN18A FAIL (U180)` | Span `>= 24 h` and $|\alpha| > 0.43\text{ ppm/day}$ | Exceeds Service Note `3458A-18A` limit; A3 `U180` time drift present |
| `A3 FAULT (114/205)` | `ERRSTR?` reports `114`, `204`, `205`, or `209` | Hardware rundown convergence or calibration range fault |

## Continuous background operation, CSV logs, and external log import

The monitor runs on its own background worker thread (`cal5700-cal72-mon`), separate from the foreground calibration sequencer (`cal5700-engine`):

- Monitoring continues in the background while you inspect vaults, view bus traces, or run Fluke 5700/5720/5730A calibration and verification campaigns.
- If one of the monitored 3458A units is also the active reference meter in a foreground calibration campaign, the background monitor automatically defers `ACAL DCV` on that single unit until the calibration phase finishes while continuing to poll all other monitored 3458As on schedule. Shared GPIB gateways serialize automatically per interface.
- Every sample is flushed and synced (`sync_data`) immediately to `<log_dir>/<slot_id>_cal72.csv`, paired with `<log_dir>/cal72_monitor_checkpoint.json`. If the host PC closes `cal5700` or reboots for operating-system patching while monitoring is active, relaunching `cal5700` reloads all historical CSV rows, preserves $t_0$ and $c_0$, and resumes scheduled polling automatically.
- Dedicated `Import 3458A Log` menu items import data generated by Ian Johnston's WinGPIB 3458A `CAL? 72` utility, `tin-/3458a_diag` communication logs and calibration dumps, xDevs `X18` pipe- or semicolon-delimited DSV logs, Python `CAL? 72` scripts, and TestController exports into any slot to analyze legacy captures or immediately start a continuous live monitoring session (`Import & Start Live Session`) seeded from Day 1's original baseline.

## Public references

- Hewlett-Packard / Agilent Technologies, Service Note `3458A-18A` ("Some recently produced 3458As may be out of DCV specifications due to time drift issues").
- Keysight Technologies, *3458A Multimeter User's Guide*, part number `03458-90014` (`ACAL`, `CAL?`, `CALNUM?`, `TEMP?`, `ERRSTR?`, `NPLC`, and `TARM` command descriptions).
- Keysight Technologies, *3458A Multimeter Assembly-Level Repair Manual*, part number `03458-90016` (error codes `114`, `204`, `205`, and `209`, and A3 converter overview).
- Illya Tsemenko, [HP 3458A 8.5-digit DMM restoration and U180 drift experiments](https://xdevs.com/fix/hp3458a/), [Life with 3458A maintenance and X18 guide](https://xdevs.com/guide/life_with_3458/), and [3458a_diag diagnostic utility](https://github.com/tin-/3458a_diag).
- Ian Johnston, [WinGPIB Windows GPIB control and 3458A logging utility](https://www.ianjohnston.com/).
