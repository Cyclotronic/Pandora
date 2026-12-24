# Pandora Protocol Spell (`.pps`) Language & Formatting Guide

**Applies to:** `Pandora-57xx` (Fluke 5700A / 5700A/EP / 5720A / 5730A) and `Pandora-Datron` (Datron / Wavetek 4708 & 4808)

Pandora Protocol Spell (`.pps`) is a human-editable, line-oriented metrology scripting language used in **Test Points Editor** to define repeatable calibration and verification sequences, operator safety gates, parametric sweeps, macros, and per-point instrument overrides.

---

## 1. File Structure & Comments

A `.pps` file consists of an optional `@spell` metadata header followed by one or more directives (`STEP`, `POINT`, `@for`, `@macro`, `@call`).

* **Comments:** `#` begins a comment anywhere outside single- or double-quoted strings.
* **Quotes:** Strings containing spaces, commas, `#`, or `=` must be enclosed in double quotes (`"..."`) or single quotes (`'...'`). Standard escapes (`\n`, `\r`, `\t`, `\"`, `\\`) are supported inside double quotes.
* **JSON Compatibility:** The parser also accepts JSON-encoded `ParsedPpsSpell` objects for programmatic toolchains.

### `@spell` Header Directives

```pps
# Pandora Protocol Spell (.pps) v1.0
@spell
version = 1.0
name = "10 V DCV + ACV Flatness Verification"
description = "Fluke 5720A verification against HP 3458A & Fluke 5790A"
family = fluke_5720a
calibrator_pre = ""
meter_3458a_pre = ""
meter_5790a_pre = ""
global_soak_s = 3.0
```

| Header Key | Accepted Values | Description |
| :--- | :--- | :--- |
| `version` | `1.0` | Spell format version |
| `name` | Quoted string | Display name logged on import |
| `description` | Quoted string | Human-readable purpose |
| `family` | `fluke_5700a`, `fluke_5700aep`, `fluke_5720a`, `fluke_5730a`, `datron_4708`, `datron_4808`, `any` | Target calibrator family |
| `calibrator_pre` | Quoted string | Optional semicolon-separated pre-run commands sent to calibrator |
| `meter_3458a_pre` | Quoted string | Optional pre-run commands sent to HP 3458A |
| `meter_5790a_pre` | Quoted string | Optional pre-run commands sent to Fluke 5790A / 5790B |
| `global_soak_s` | Floating-point seconds | Global default soak delay before sampling |

---

## 2. `STEP` / `POINT` Syntax & Attributes

Each measurement point (or standalone operator gate) is declared with `STEP` (alias `POINT`) using `key=value` attributes separated by whitespace or commas:

```pps
STEP enabled=true func=DCV cal_range=DC11V value=10.0 unit=V freq_hz=0 detector=3458A nplc=100 samples=10 reject=2 soak_s=4.0
```

### Supported `STEP` Attributes

| Attribute | Aliases | Type / Range | Description |
| :--- | :--- | :--- | :--- |
| `enabled` | — | `true` / `false` | Enables or skips the row (default: `true`) |
| `func` | `function` | `DCV`, `ACV`, `DCI`, `ACI`, `OHM`, `OHM2W`, `WBV`, `GATE` | Metrology function or standalone operator gate |
| `cal_range` | `range`, `range_token`, `label` | Calibrator range token or `AUTO` | Fluke (`DC11V`, `AC22V`, `WB1.1V`, ...) or Datron (`R3`..`R8`, `AUTO`) |
| `value` | `nominal` | Floating-point | Programmed nominal setpoint (use `0` for `GATE` rows) |
| `unit` | — | `V`, `A`, `OHM` | Optional; automatically inferred from `func` if omitted |
| `freq_hz` | `freq` | `0` .. `30000000` Hz | Output frequency (`0` for DC/Ohms) |
| `detector` | `detector_override` | `AUTO`, `3458A`, `5790A` | Reference detector selection |
| `nplc` | `nplc_override` | `0.001` .. `1000` | HP 3458A integration time in power-line cycles (**DCV, DCI, OHM, OHM2W**) |
| `aper` | `aper_s`, `aperture`, `aper_override` | `5e-7` .. `1.0` s | HP 3458A `APER` integration time in seconds (**ACV, ACI, WBV**) |
| `soak_s` | `soak`, `soak_secs`, `soak_delay_secs` | `0` .. `600` s | Per-point settling delay before sampling |
| `meter_range` | `dmm_range`, `dmm_range_override` | Floating-point | Optional fixed reference meter range override |
| `samples` | `samples_override` | Integer (`>= 1`) | Kept samples per point |
| `reject` | `reject_first`, `reject_override` | Integer (`>= 0`) | Initial settling readings discarded before statistics |
| `ref_uncert_ppm` | `ref_uncert`, `custom_ref_uncert_ppm` | Floating-point ppm | Custom reference standard uncertainty override for TUR |
| `lock_from` | `range_lock_from` | Floating-point | Range-lock anchor amplitude (e.g., for locked zero checks) |
| `retries` | `max_retries` | `0` .. `10` | Extra retry attempts after a measurement fault (default `2`) |
| `gate` | `gate_before` | Quoted string | Operator safety/wiring confirmation prompt (calibrator drops to `STBY`) |
| `parallel` | `parallel_triggers` | Quoted comma-separated list | Optional auxiliary parallel trigger tags |

### HP 3458A `NPLC` vs `APER` Rule

* **DCV, DCI, OHM, OHM2W:** Use `nplc=<cycles>` (e.g., `nplc=10` or `nplc=100`).
* **ACV, ACI, WBV:** Use `aper=<seconds>` (`5e-7` to `1.0` s, default `0.01` s), which configures the HP 3458A `APER` command directly for synchronous/random AC integration rather than `NPLC`.

---

## 3. Operator Safety Gates (`GATE`)

A gate safely places the calibrator into verified **STANDBY** (`STBY; *WAI` on Fluke; `O0` on Datron) and pauses execution until the operator confirms physical wiring or HV safety.

### Standalone `GATE` Row

```pps
STEP func=GATE cal_range=GATE value=0 gate="Disconnect 4-wire OHM leads, connect HI/LO to 3458A DCV terminals, and verify GUARD strap before proceeding."
```

### Inline Gate on a Measurement Step

```pps
STEP func=DCV cal_range=DC1100V value=1000 unit=V detector=3458A nplc=100 soak_s=10 gate="HIGH VOLTAGE (>100 V): Verify HV-rated leads, clear bench, and confirm 1000 V range."
```

---

## 4. Loops (`@for` / `@endfor`)

Protocol Spell supports three loop forms, nestable up to **16 levels deep**, with `${var}` or `$var` variable substitution.

### 4.1 Explicit List Loop (`@for var in ...`)

```pps
@for v in -10, -5, -1, 0, 1, 5, 10
STEP func=DCV cal_range=DC11V value=${v} unit=V detector=3458A nplc=10 samples=10 reject=2
@endfor
```

### 4.2 Linear Range Loop (`@for var = start..stop step N`)

```pps
@for v = 1.0..10.0 step 1.0
STEP func=DCV cal_range=DC11V value=${v} unit=V detector=3458A nplc=10 samples=8
@endfor
```

### 4.3 Logarithmic Sweep Loop (`@for var = start..stop log COUNT`)

Ideal for ACV/ACI frequency flatness sweeps across decades:

```pps
@for f = 40..100000 log 15
STEP func=ACV cal_range=AC2.2V value=1.0 unit=V freq_hz=${f} detector=3458A aper=0.05 soak_s=2.0 samples=10 reject=2
@endfor
```

### 4.4 Nested 2D Loops (Amplitude x Frequency)

```pps
@for amp in 0.1, 1.0, 10.0
  @for f in 55, 1000, 10000, 50000, 100000
    STEP func=ACV cal_range=AUTO value=${amp} unit=V freq_hz=${f} detector=5790A soak_s=3.0 samples=6 reject=1
  @endfor
@endfor
```

---

## 5. Macros & Repeat Operations (`@macro` / `@endmacro` / `@call`)

Use `@macro` to package reusable sub-sequences (such as polarity reversals, range zero+full-scale checks, or repeated verification passes) and invoke them with `@call`.

### 5.1 Polarity-Reversal Macro

```pps
@macro dcv_pair(rng, val, nplc_val)
STEP func=DCV cal_range=${rng} value=${val}  unit=V detector=3458A nplc=${nplc_val} samples=10 reject=2
STEP func=DCV cal_range=${rng} value=-${val} unit=V detector=3458A nplc=${nplc_val} samples=10 reject=2
@endmacro

@call dcv_pair(DC220MV, 0.19, 100)
@call dcv_pair(DC2.2V,  1.9,  100)
@call dcv_pair(DC11V,   10.0, 100)
```

### 5.2 Repeating an Operation N Times (Combining `@for` and `@call`)

```pps
@macro stability_pass(pass_num)
STEP func=DCV cal_range=DC11V value=10.0 unit=V detector=3458A nplc=100 samples=10 reject=2 soak_s=2.0
STEP func=DCV cal_range=DC11V value=0.0  unit=V detector=3458A nplc=100 samples=10 reject=2 lock_from=10.0
@endmacro

@for run = 1..5 step 1
@call stability_pass(${run})
@endfor
```

---

## 6. Complete End-to-End Example (Fluke 57xx & Datron 4708/4808)

```pps
# Pandora Protocol Spell (.pps) v1.0
@spell
version = 1.0
name = "Multi-Function Bench Verification"
description = "DCV polarity check, ACV aperture sweep, and operator wiring gates"
family = any
global_soak_s = 3.0

@macro bipolar_dcv(rng, v)
STEP func=DCV cal_range=${rng} value=${v}  unit=V detector=3458A nplc=100 samples=10 reject=2
STEP func=DCV cal_range=${rng} value=-${v} unit=V detector=3458A nplc=100 samples=10 reject=2
@endmacro

STEP func=GATE cal_range=GATE value=0 gate="Connect calibrator OUTPUT HI/LO to HP 3458A front V/OHM terminals."
@call bipolar_dcv(AUTO, 1.0)
@call bipolar_dcv(AUTO, 10.0)

STEP func=GATE cal_range=GATE value=0 gate="Verify low-thermal AC coax leads before ACV aperture sweep."
@for f in 55, 1000, 10000, 50000
STEP func=ACV cal_range=AUTO value=1.0 unit=V freq_hz=${f} detector=3458A aper=0.02 samples=10 reject=2 soak_s=2.5
@endfor
```
