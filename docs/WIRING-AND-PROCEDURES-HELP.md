# Bench Wiring and Calibration Procedure Help (`57xxCal`)

Step-by-step wiring and operational reference for calibrating and verifying a
Fluke 5700A, 5720A, or 5730A multifunction calibrator (`MFC`) against an HP,
Agilent, or Keysight 3458A multimeter. Inside `57xxCal`, click `Help & Wiring`
in the top bar or `Open Illustrated Wiring & Procedure Help` inside any active
safety gate to open the self-contained vector HTML version of this guide in your
browser (also served at `/help` when `--web` is enabled).

![57xxCal 5-Wire Pentahose and 6-Wire Hexahose Bench Cabling Guide](screenshots/pentahose_hexahose_wiring.png)

## 1. Choosing your cable configuration when starting a run

When a Range Adjustment or Performance Verification run reaches its first HP
3458A measurement step, `57xxCal` pauses in verified `STANDBY` and lets you
confirm or switch which cable configuration is connected (`FRONT / REAR` switch
on the 3458A set to `FRONT`):

| Option | Conductors connected | Hands-free coverage | Manual lead steps |
| :--- | :--- | :--- | :--- |
| `5-Wire Pentahose (AUX -> 3458A I)` | `OUTPUT HI/LO`, `SENSE HI/LO`, plus `MFC AUX -> 3458A AMPS (I)` | `DCV <= 200 V`, `ACV <= 140 V RMS`, all 17 `OHM` ranges (`1 Ω .. 100 MΩ`), `DCI/ACI <= 1.05 A` | Unplug `3458A HI/LO SENSE` before `> 200 V` peak HV; external shunt above `1.05 A` |
| `6-Wire Hexahose (+ Guard / Shield)` | Pentahose 5 wires + `MFC V-GUARD / Shield -> 3458A GUARD` | Same as Pentahose, with guarded shielding for `10 MΩ` / `100 MΩ` and sub-mV ranges | Unplug `3458A HI/LO SENSE` before `> 200 V` peak HV; external shunt above `1.05 A` |
| `Individual Leads (2W / 4W / AUX)` | Separate 2W pair, 4W Kelvin set, or `MFC AUX + LO` pair per function | One function family at a time | `57xxCal` pauses in `STBY` between Voltage, 4W Ohms, Direct Current, HV, and Shunt |

## 2. HP 3458A terminal limits enforced by `57xxCal`

- `INPUT HI` to `INPUT LO`: `±1,000 V` DC max, `700 V` RMS and `1,000 V` peak AC
  max, `1e8 V*Hz` max, and `100 kHz` max above `120 V`. Setpoints above those
  limits (`AC1100V` at `750 V` RMS = `1,061 V` peak and `1,000 V` AC verification
  rows = `1,414 V` peak) are refused across `WriteGate`, both instrument
  drivers, and the campaign engine.
- `HI SENSE` and `LO SENSE` to `INPUT LO`: rated to `±200 V` peak (`±350 V` peak
  non-destructive). On a Fluke 5700A or 5720A, when `EXTSENSE` is `OFF`, `SENSE
  HI` is internally connected to `OUTPUT HI` and carries the full output
  voltage. Always unplug `HI SENSE` and `LO SENSE` at the 3458A before any step
  above `200 V` peak (`220 V` / `1,000 V` DC or `200 V .. 600 V` RMS AC).
- `INPUT LO` to `GUARD`: rated to `±200 V` peak (`±350 V` peak non-destructive).
  Remove any front-panel `LO`-to-`GUARD` jumper on the 3458A when driving
  `GUARD` from `MFC V-GUARD`, and terminate an outer cable shield at the `MFC`
  end only to avoid ground loops.
- `AMPS (I)` to `INPUT LO`: `1.05 A` max (`1.25 A` RMS / `1.5 A` peak fuse).

## 3. Step-by-step wiring by calibration phase

### Phase 0: Warm-up, `TEMP?`, and `ACAL ALL`

1. Allow both the calibrator and HP 3458A to warm up for at least 2 hours (4
   hours for sub-ppm DCV transfer) in a stable lab environment.
2. Confirm no external active voltage source (such as a Fluke 732B) is connected
   to the 3458A terminals before running `ACAL ALL`.
3. Capture a `.cal5700.json` EEPROM backup in the Cal Data Vault before enabling
   calibration writes.

### Phase 1: Internal zero calibration (`CAL_ZERO`)

1. Place the rear `CALIBRATION` switch in `ENABLE` (`5730A` unlocks via
   `CAL_SECURE`).
2. Disconnect all leads from `OUTPUT HI/LO`, `SENSE HI/LO`, and `AUX`.
3. Wait 1 to 2 minutes for binding-post thermal EMFs to settle, then confirm the
   open-terminals gate.

### Phase 2: External artifact calibration (`10 V`, `10 kΩ`, `1 Ω`)

1. `+10 V` DC (`Fluke 732B` normal polarity): connect low-thermal PTFE and
   tellurium-copper spade lugs from `732B +10 V` to `MFC OUTPUT HI` and `SENSE
   HI`, and from `732B LO` to `MFC OUTPUT LO` and `SENSE LO`. Connect guard per
   the 732B isolation setup and wait at least 2 minutes for thermal EMF decay.
2. `-10 V` DC (`Fluke 732B` reversed polarity): reverse polarity at the `732B`
   binding posts and wait at least 2 minutes for thermal EMFs to stabilize.
3. `10 kΩ` and `1 Ω` 4-wire standards (`Fluke 742A-10k` and `742A-1`): connect
   `MFC OUTPUT HI/LO` to the standard's outer current posts (`I+` / `I-`), `MFC
   SENSE HI/LO` to the inner potential posts (`V+` / `V-`), and `MFC V-GUARD` to
   the standard's guard/case post.
4. Internal transfer (`CAL_ADJ`) and commit (`CAL_STORE`): disconnect all
   artifact leads so the binding posts are open during the 62 internal transfer
   steps, then inspect `CAL_RPT? CHECK` shifts before committing `CAL_STORE`.
   Because `CAL_STORE` resets `TW1..TW60` to `1.0`, always run Phase 2 before
   Phase 4 Range Adjustment.

### Phase 3: Wideband (`-03`) and 5725A amplifier

- Wideband gain and flatness (`CAL_WBGAIN`, `CAL_WBFLAT`) use the wideband RF
  output cable terminated through a precision `50 Ω` feedthrough at the thermal
  transfer sensor or `SENSE` input.

### Phase 4 and Phase 5: 3458A range adjustment and verification

- Individual leads:
  - `DCV` and low-frequency `ACV` (`<= 10 kHz`, `<= 200 V` peak): twisted
    shielded low-thermal copper pair from `MFC OUTPUT HI/LO` to `3458A INPUT
    HI/LO` (`V-GUARD -> GUARD`); above `10 kHz` ACV, low-capacitance coax or
    twinax reduces capacitive loading.
  - `4W OHM` (`1 Ω .. 100 MΩ`): 4-wire Kelvin shielded PTFE leads (`OUTPUT
    HI/LO -> INPUT HI/LO`, `SENSE HI/LO -> HI/LO SENSE`, `V-GUARD -> GUARD`). At
    `100 MΩ`, `57xxCal` switches `EXTSENSE OFF` and 2-wire `OHM` automatically.
  - `DCI / ACI <= 1.05 A`: twisted pair from `MFC AUX` to `3458A AMPS (I)` and
    `MFC OUTPUT LO` to `3458A INPUT LO`.
- Pentahose (`5-wire`) or Hexahose (`6-wire + Guard`): connect all 5 (or 6)
  posts once at the start of the run; `57xxCal` executes all `<= 200 V` peak,
  `OHM`, and `<= 1.05 A` points continuously and pauses in `STBY` before any
  `> 200 V` peak HV step or `> 1.05 A` external shunt step.
