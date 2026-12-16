# Environment Sensors & Transfer Standards Reference

Protocol and integration notes for environmental telemetry sensors (`Fluke 1620A DewK` / LAN `BME280` THP server) and external AC/DC transfer standards (`Fluke 5790A`, `Fluke 752A`) used in `57xxCal` and `3458aStudy`.

---

## 1. Fluke 1620A DewK / LAN BME280 THP Server

Environmental temperature, relative humidity, and barometric pressure are polled over a raw TCP socket (default port `10001`, e.g., `127.0.0.1:10001` or `192.0.2.10:10001`) using line-oriented ASCII queries compatible with the Fluke 1620A DewK Ethernet interface:

| Query (with `\r\n`) | Response Format | Fields |
| :--- | :--- | :--- |
| `READ?3\r\n` | `<temp_c>,<rh_pct>,<hpa>\r\n` | Ambient temperature (`°C`), relative humidity (`% RH`), barometric pressure (`hPa`) |
| `READ?1\r\n` | `<temp_c>,<rh_pct>\r\n` | Ambient temperature (`°C`), relative humidity (`% RH`), 1620A DewK channel 1 compatible |

- Integration notes:
  - Poll ambient THP alongside `3458aStudy` `CAL? 72` / `TEMP?` cycles and `57xxCal` verification runs so room HVAC excursions (`±1..3 °C`) can be separated from internal instrument drift.
  - If `READ?3\r\n` is unsupported on a 2-channel DewK without barometric option, fall back to `READ?1\r\n`.

---

## 2. Fluke 5790A Automated AC Measurement Standard

The Fluke 5790A extends `57xxCal` ACV verification to full `1,000 V` RMS (`10 Hz–1 MHz`, or `30 MHz` with Wideband option) where the HP 3458A is limited to `700 V` RMS / `1,000 V` peak. See [fluke-5790a.md](../../crates/pandora-instruments/src/fluke5790a/docs/communication.md) for the complete IEEE-488 command reference.

### Coaxial & Guard Setup (with Fluke 5700A / 5720A / 5730A)

Use the model-specific AC voltage setup in the calibrator service manual and select the corresponding 5790A connector in software. The 5790A has `INPUT1` (Type N) and `INPUT2` (binding posts) for its main input ranges. Range, frequency and guard arrangement determine the applicable limits. The optional `WBND` connector and the `SHUNT` input have separate ratings. The service-test interconnect governs whether and where to link the instrument guards. [5790A Operators Manual, Chapters 2–4](https://media.fluke.com/8fcb7316-6e2e-4ef6-a1bf-b308016205d2_original%20file.pdf)

### Representative Accuracy Tiers (`±5 °C` of Cal Temp)

| Range | `40 Hz–20 kHz` (1 yr Meas, ppm) | `40 Hz–20 kHz` (2 yr AC/DC Transfer, ppm) | `20–40 Hz` (1 yr Meas, ppm) | `50–100 kHz` (1 yr Meas, ppm) | `500 kHz–1 MHz` (1 yr Meas, ppm) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `2.2 mV` | `420 + 1.3 µV` | `420 + 1.3 µV` | `740 + 1.3 µV` | `1200 + 2.5 µV` | `3500 + 8.0 µV` |
| `22 mV` | `110 + 1.3 µV` | `110 + 1.3 µV` | `190 + 1.3 µV` | `310 + 2.5 µV` | `1700 + 8.0 µV` |
| `220 mV` | `38 + 1.5 µV` | `34` | `85 + 1.5 µV` | `160 + 2.5 µV` | `1000 + 8.0 µV` |
| `700 mV` | `33 + 1.5 µV` | `27` | `76 + 1.5 µV` | `79 + 2.5 µV` | `960 + 8.0 µV` |
| `2.2 V` | `24` | `18` | `66` | `71` | `900` |
| `7 V` | `24` | `18` | `67` | `81` | `1200` |
| `22 V` | `27` | `21` | `67` | `81` | `1200` |
| `70 V` | `32` | `25` | `68` | `94` | `1200` |
| `220 V` | `31` | `23` | `68` | `98` | `500` (`300–500 kHz`) |
| `700 V` | `41` | `36` | `99` | `500` | N/A |
| `1000 V` | `41` (`40 Hz–20 kHz`) | `36` | `99` (`20–40 Hz`) | `500` | N/A |

> [!NOTE]
> `57xxCal` enables `1,000 V` ACV verification only in `ExtendedStandardOutput` mode (`use_5790a_acv = true`, default midband transfer uncertainty `24.0 ppm`).

---

## 3. Fluke 752A Reference Divider

The Fluke 752A is a passive, self-calibrating resistive ratio divider used with a certified `10 V` DC standard (e.g., Fluke 732B/C) and null detector / HP 3458A to verify high-voltage DCV (`100 V` and `1,000 V`) with sub-ppm ratio uncertainty:

| Ratio | Input Range | Output Nominal | Typical Combined `752A + 10 V` Uncertainty |
| :--- | :--- | :--- | :--- |
| `10:1` | `100 V` DC | `10 V` DC | `~0.8 ppm` |
| `100:1` | `1,000 V` DC | `10 V` DC | `~0.8 ppm` |

- Integration notes:
  - Enable `use_752a_hv_dcv` in `ExtendedStandardsConfig` (`OperationMode::ExtendedCalibration`) when scaling `100 V` and `1,000 V` DCV against a `10 V` null balance rather than direct 3458A `1000 V` range attenuation.
  - Use the 752A instruction manual's bridge balance and ratio check before verification. Retain the actual ratio or correction and the uncertainty of the full measurement chain. [752A Instruction Manual, Section 2](https://media.fluke.com/9a9c92e8-1a61-4d6e-b3ff-b10800c274d5_original%20file.pdf)
