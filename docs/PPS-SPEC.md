# Pandora Protocol Script (`*.pps` Spells) v1.0 Specification

A Pandora Protocol Script (`*.pps`), also called a spell in the UI, is a plain-text, version-controllable file describing a calibration or verification test sequence across a multifunction calibrator (`Fluke 5700A/5720A/5730A` or `Datron 4708/4808`) and one or more reference standards (`HP 3458A` and `Fluke 5790A`).

Implemented in `crates/cal5700-core/src/pps.rs` (`export_pps_spell` and `parse_pps_spell`), `.pps` files load and save directly from `3. Test Point Protocol` (`Import .pps Spell` / `Export .pps Spell`). Every step imported from a `.pps` spell still passes through Pandora's hardware write gate (`WriteGateMode`), high-voltage interlocks (`> 100 V`), wiring confirmation prompts, HP 3458A input-protection envelopes, and Fluke 5790A non-overload range locking before any output is energized.

## File formats accepted

`parse_pps_spell` accepts two encodings transparently:

1. Line-oriented `.pps` text scripts with `#` comments, `@spell` header keys, and `STEP` or `POINT` lines (default export format).
2. UTF-8 JSON objects matching `ParsedPpsSpell` (`{ "name": "...", "points": [ ... ] }`), convenient for external generators and automation pipelines.

Lines beginning with `#` or `//` are comments, and inline `#` comments outside single or double quotes are stripped before parsing.

## Header directives (`@spell`)

Header keys appear as `key = value` lines at the top of the file (optionally preceded by `@spell`):

| Key | Accepted aliases | Type | Purpose |
| :--- | :--- | :--- | :--- |
| `version` | `pps_version`, `schema_version` | string | Format version (`1.0`). |
| `name` | `title` | string | Display name of the protocol spell. |
| `description` | `desc`, `summary` | string | Free-text summary of standards, cabling, or scope. |
| `family` | `calibrator_family` | enum | Target source family: `fluke_5700a`, `fluke_5700aep`, `fluke_5720a`, `fluke_5730a`, `datron_4808`, `datron_4708`, or `auto`. |
| `calibrator_pre` | `calibrator_pre_commands`, `pre_run_calibrator_cmds` | string | Read-only / safe setup commands sent to the calibrator before step 1 (`\n` separates multiple lines). |
| `meter_3458a_pre` | `meter_3458a_pre_commands`, `pre_run_meter_cmds` | string | Setup commands sent to the HP 3458A before step 1. |
| `meter_5790a_pre` | `meter_5790a_pre_commands`, `pre_run_5790a_cmds` | string | Setup commands sent to the Fluke 5790A before step 1 (for example `DFILT MEDIUM\nHIRES ON`). |
| `global_soak_s` | `global_soak_delay_secs` | float (`s`) | Default soak delay in seconds before sampling each point unless overridden per step (`default` or `none` clears). |

## Step directives (`STEP` and `POINT`)

Each measurement point is declared with `STEP` (or `POINT`) in either named `key=value` form or positional tabular form.

### 1. Named `key=value` form (canonical export)

```text
STEP enabled=true func=DCV cal_range=DC11V value=10 unit=V freq_hz=0 detector=3458a_dcv meter_range=10 soak_s=8 nplc=100 samples=16 reject=2 ref_uncert_ppm=0.5
```

| Attribute | Accepted aliases | Required | Values and behavior |
| :--- | :--- | :--- | :--- |
| `func` | `function` | Yes | `DCV`, `ACV`, `OHM` (4-wire), `OHM2W` (2-wire), `DCI`, `ACI`. |
| `value` | `nominal` | Yes | Signed floating-point source value in base SI units (`V`, `OHM`, `A`), e.g. `0.0022`, `-10.0`, `190.0`. |
| `cal_range` | `range`, `range_token`, `label` | Optional | Calibrator range token (`DC220MV..DC1100V`, `AC2.2MV..AC1100V`, `R1..R9`, or `AUTO`). Defaults to `AUTO`. |
| `unit` | - | Optional | `V`, `OHM`, or `A` (inferred from `func` when omitted). |
| `freq_hz` | `freq` | Optional | Frequency in Hz (`0` for DC / resistance). |
| `enabled` | - | Optional | `true`/`false` (`1`/`0`, `yes`/`no`, `on`/`off`). Defaults to `true`. |
| `detector` | `detector_override` | Optional | `auto`, `3458a_dcv`, `3458a_acv`, `3458a_ohmf`, `3458a_ohm2w`, `3458a_dci`, `3458a_aci`, or `5790a`. |
| `meter_range` | `dmm_range`, `dmm_range_override` | Optional | Explicit reference meter full-scale range (for example `2.2` or `0.0022` on a 5790A, `10` on a 3458A). Clamped upward automatically if below `0.99 * |value|` on the 5790A to prevent thermal sensor overload. |
| `soak_s` | `soak`, `soak_secs`, `soak_delay_secs` | Optional | Per-step settling soak delay in seconds before sampling begins. |
| `nplc` | `nplc_override` | Optional | HP 3458A integration aperture in power-line cycles (`0.01 .. 1000`). |
| `samples` | `samples_override` | Optional | Retained readings per burst. |
| `reject` | `reject_first`, `reject_override` | Optional | Initial readings discarded before retaining `samples`. |
| `ref_uncert_ppm` | `ref_uncert`, `custom_ref_uncert_ppm` | Optional | Custom reference standard `k=2` uncertainty override in ppm. |
| `lock_from` | `range_lock_from` | Optional | Pre-lock calibrator range at this nominal amplitude before stepping to `value` (used for `RANGELCK` zero checks such as `value=0 lock_from=10`). |

### 2. Positional tabular form

For hand-written tables, `POINT` (or `STEP`) also accepts whitespace- or comma-separated columns without `key=`:

```text
# POINT enabled func cal_range value unit [freq_hz detector meter_range soak_s nplc samples reject ref_uncert_ppm lock_from]
POINT true  DCV DC11V   0.0    V 0     3458a_dcv 0.1  5.0  100     10 2 0.35 10.0
POINT true  DCV DC11V  10.0    V 0     3458a_dcv 10.0 8.0  100     16 2 0.50 -
POINT true  ACV AC2.2V  2.0    V 1000  5790a     2.2  10.0 default 10 2 24.0 -
```

Use `-`, `default`, `auto`, or `none` for any optional positional column that should inherit run-level settings.

## Worked example: 5720A + 3458A + 5790A hybrid transfer spell

```text
# Pandora Protocol Spell (.pps) v1.0
@spell
version = 1.0
name = "5720A 10V DC + Thermal AC Spot Check"
description = "10 V DC triad on 3458A followed by 2 V / 20 V AC transfer on 5790A"
family = fluke_5720a
meter_3458a_pre = "LFILTER ON"
meter_5790a_pre = "DFILT MEDIUM,MEDIUM\nHIRES ON"
global_soak_s = 6.0

STEP enabled=true func=DCV cal_range=DC11V value=0 unit=V freq_hz=0 detector=3458a_dcv lock_from=10 meter_range=0.1 nplc=100 samples=10 reject=2
STEP enabled=true func=DCV cal_range=DC11V value=10 unit=V freq_hz=0 detector=3458a_dcv meter_range=10 nplc=100 samples=16 reject=2
STEP enabled=true func=DCV cal_range=DC11V value=-10 unit=V freq_hz=0 detector=3458a_dcv meter_range=10 nplc=100 samples=16 reject=2
STEP enabled=true func=ACV cal_range=AC2.2V value=2 unit=V freq_hz=1000 detector=5790a meter_range=2.2 soak_s=10 samples=10 reject=2
STEP enabled=true func=ACV cal_range=AC22V value=20 unit=V freq_hz=50000 detector=5790a meter_range=22 soak_s=15 samples=10 reject=2
```

## Safety invariants enforced on all `.pps` spells

1. Non-volatile calibration constants (`CAL_STORE`, `SETCCO`, Datron `W1`/`C0`) cannot be unlocked or written from a `.pps` spell; all `calibrator_pre`, `meter_3458a_pre`, and `meter_5790a_pre` strings pass through `WriteGateMode::SafeOperate`.
2. Any step above `100 V` triggers the interactive High-Voltage Safety Interlock unless explicitly authorized by the operator.
3. Physical lead transitions (`4W` Kelvin, `2W` HV, external shunt, `5790A INPUT1/INPUT2/SHUNT`) pause in verified `STBY` / `O0=` for operator confirmation.
4. Whenever execution stops, aborts, or encounters a GPIB timeout, Pandora clears the affected bus interfaces (`DEVICE_CLEAR` / `++clr` + `++ifc` / `viClear`), drops the calibrator to `STBY` / `O0=`, and parks the Fluke 5790A on `RANGE 1000`.
