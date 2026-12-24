# Bench Wiring, Selected Models, and Calibration Procedure Help (`Pandora`)

Step-by-step wiring, model-selection, and operational reference for calibrating
and verifying Fluke 5700A, 5700A/EP, 5720A, and 5730A or Datron / Wavetek 4708
and 4808 multifunction calibrators (`MFC`) against an HP, Agilent, or Keysight
3458A multimeter and Fluke 5790A / 752A / 732B / 742A / A40B standards. Inside
`Pandora`, click `Help & Wiring` in the top bar (or `Model Reference & Manuals ->`
in `2. Calibrate & Verify`) to view the integrated model and wiring guide, or
open `/help` in your browser when `--web` is enabled.

![57xxCal 5-Wire Pentahose and 6-Wire Hexahose Bench Cabling Guide](screenshots/pentahose_hexahose_wiring.png)

## 1. Choosing your cable configuration when starting a run

When a Range Adjustment or Performance Verification run reaches its first HP
3458A measurement step, `57xxCal` pauses in verified `STANDBY` and lets you
confirm or switch which cable configuration is connected (`FRONT / REAR` switch
on the 3458A set to `FRONT`):

| Option | Conductors connected | Hands-free coverage | Manual lead steps |
| :--- | :--- | :--- | :--- |
| `5-Wire Pentahose (AUX -> 3458A I)` | `OUTPUT HI/LO`, `SENSE HI/LO`, plus `MFC AUX -> 3458A AMPS (I)` | `DCV <= 1,000 V` (`EXTSENSE OFF` above `200 V`), `ACV <= 140 V RMS`, all 17 `OHM` ranges (`1 Ω .. 100 MΩ`), `DCI/ACI <= 1.05 A` | Unplug `3458A HI/LO SENSE` before `> 140 V RMS` (`> 200 V` peak) AC; external shunt above `1.05 A` |
| `6-Wire Hexahose (+ Guard / Shield)` | Pentahose 5 wires + `MFC V-GUARD / Shield -> 3458A GUARD` | Same as Pentahose, with guarded shielding for `10 MΩ` / `100 MΩ` and sub-mV ranges | Unplug `3458A HI/LO SENSE` before `> 140 V RMS` (`> 200 V` peak) AC; external shunt above `1.05 A` |
| `Individual Leads (2W / 4W / AUX)` | Separate 2W pair, 4W Kelvin set, or `MFC AUX + LO` pair per function | One function family at a time | `57xxCal` pauses in `STBY` between Voltage, 4W Ohms, Direct Current, HV, and Shunt |

## 2. HP 3458A terminal limits enforced by `57xxCal`

- `INPUT HI` to `INPUT LO`: `±1,000 V` DC max, `700 V` RMS and `1,000 V` peak AC
  max, `1e8 V*Hz` max, and `100 kHz` max above `120 V`. Setpoints above those
  limits (`AC1100V` at `750 V` RMS = `1,061 V` peak and `1,000 V` AC verification
  rows = `1,414 V` peak) are refused across `WriteGate`, both instrument
  drivers, and the campaign engine.
- `DCV` high-voltage steps (`220 V` / `1,000 V` DC): with `EXTSENSE OFF` on a
  Fluke 57xx (or `S0=` on a Datron 4708/4808), the calibrator disconnects its
  sense terminals internally, so `DCV` sequences run continuously without
  requiring 4-wire sense leads to be unplugged and without ever switching the
  3458A to `OHMF` mid-protocol. Always verify lead voltage ratings before
  enabling `Unlock High-Voltage Output (> 100 V)`.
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

1. `+10 V` DC (`Fluke 732B` normal polarity): leave `MFC SENSE HI` and `SENSE
   LO` **OPEN** (disconnected) per Series II Operators Manual Ch. 7 Fig. 7-3.
   Connect low-thermal tellurium-copper spade leads from `732B +10V HI` to
   `MFC OUTPUT HI`, `732B 10V COM (LO)` to `MFC OUTPUT LO`, and `732B GUARD` to
   `MFC V-GUARD`, then wait at least 2 minutes for thermal EMF decay.
2. `-10 V` DC (`Fluke 732B` reversed polarity): keep `MFC SENSE HI` and `SENSE
   LO` open, swap the `+10V` and `COM` wires at the calibrator `OUTPUT HI /
   OUTPUT LO` binding posts (`732B +10V HI` to `MFC OUTPUT LO`, `732B 10V COM
   (LO)` to `MFC OUTPUT HI`, `732B GUARD` to `MFC V-GUARD`), and wait at least
   2 minutes for thermal EMFs to stabilize.
3. `10 kΩ` and `1 Ω` 4-wire standards (`Fluke 742A-10k` and `742A-1`): connect
   `MFC OUTPUT HI/LO` to the standard's outer current posts (`I+` / `I-`), `MFC
   SENSE HI/LO` to the inner potential posts (`V+` / `V-`), and `MFC V-GUARD` to
   the standard's guard/case post (leaving the separate chassis `GND` post open).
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
    HI/LO`, with `MFC V-GUARD` connected to `3458A GUARD` (`3458A GUARD` switch
    set to `OPEN`); above `10 kHz` ACV, low-capacitance coax or twinax reduces
    capacitive loading.
  - `4W OHM` (`1 Ω .. 1.9 MΩ`): 4-wire Kelvin guarded PTFE leads (`OUTPUT
    HI/LO -> INPUT HI/LO`, `SENSE HI/LO -> HI/LO SENSE`, `V-GUARD -> GUARD` with
    `3458A GUARD` switch `OPEN`). `57xxCal` enables `3458A OCOMP ON` + `DELAY
    0.20` up through the `100 kΩ` range (`1 Ω .. 100 kΩ`).
  - `2W Guarded High-Resistance` (`10 MΩ`, `19 MΩ`, `100 MΩ`): unplug `SENSE
    HI/LO` and `AMPS` at both instruments to eliminate 4-wire cable capacitance,
    dielectric absorption, and mains hum pickup. Connect coaxial/PTFE leads from
    `MFC OUTPUT HI/LO` to `3458A INPUT HI/LO` and tie the outer shield from `MFC
    V-GUARD` to `3458A GUARD` (`GUARD` switch `OPEN`; `EXTSENSE OFF`, 2-wire
    `OHM`).
  - `DCI / ACI <= 1.05 A`: twisted pair from `MFC AUX` to `3458A AMPS (I)` and
    `MFC OUTPUT LO` to `3458A INPUT LO`.
  - `> 200 V` peak, direct current, external shunt and 5-wire setups: leave
    `3458A GUARD` unconnected with the `GUARD` switch `TO LO`.
- Pentahose (`5-wire`) or Hexahose (`6-wire + Guard`): connect all 5 (or 6)
  posts once at the start of the run; `Pandora` executes `DCV <= 1,000 V`
  (`EXTSENSE OFF` above `200 V`), `ACV <= 140 V` RMS, `OHM`, and `<= 1.05 A`
  points continuously and pauses in `STBY` before any `> 140 V` RMS (`> 200 V`
  peak) AC step or `> 1.05 A` external shunt step.

## 4. Selected calibrator models, options, and transfer standards

Select the exact physical instrument in `2. Calibrate & Verify` (`Calibrator
Family` or `Datron Model`) and confirm installed options and firmware before
starting verification or adjustment:

| Profile | Primary manuals | Key protocol, option, and security requirements |
| :--- | :--- | :--- |
| `Fluke 5700A` | Series I SM PN 791996 Rev. 9 Ch. 3; Series II OM PN 601622, Remote Guide PN 601655, SM PN 601630 Rev. 2 Ch. 3 | Distinguish original Series I vs Series II hardware. Artifact Table 3-1 uncertainty limits: `10 V <= 1.5 ppm`, `1 Ω <= 10 ppm`, `10 kΩ <= 4 ppm`. Rear `CALIBRATION` switch in `NORMAL` raises fault `845` on store. |
| `Fluke 5700A/EP` | 5700A/EP Upgrade Data Sheet; Extended Specs PN 1268275; Series II manual set | Uses `5720A` performance tiers and the same `10 V`, `1 Ω`, `10 kΩ` artifact chain. Confirm physical EP upgrade documentation and calibration records. |
| `Fluke 5720A` | Series II OM PN 601622 Ch. 5, Remote Guide PN 601655, SM PN 601630 Rev. 2 Ch. 3, Extended Specs PN 1268275 | `ISR?` bit 12 (`0x1000`) = settled; 16-slot FIFO `FAULT?` (`700` overflow); `RANGELCK ON` zero verification across all DCV/DCI ranges; `EXTSENSE OFF` mandatory before `100 MΩ` (fault `835`). |
| `Fluke 5730A` | 5730A Operators Manual Ch. 5–7 (Table 6-5), Service Manual & Wideband Supplement | Queries `CAL_SECURE?`, unlocks with the unit's configured passcode (`CAL_SECURE OFF, <passcode>`), verifies `CAL_SECURE? = 0`, and relocks with `CAL_SECURE ON`. Check legacy `*IDN?` emulation mode. |
| `Datron / Wavetek 4708` | 4708 User's Handbook Sec. 5–8; Calibration & Servicing Handbook Parts 1–2 | Native R2D2 IEEE-488 (`V3=` part `890077`; never send `*IDN?`). Opt 10 DCV to `1000 V`, Opt 20 ACV to `1000 V`, physical Opt 30 = DCI/ACI + Cardinal Ohms. |
| `Datron / Wavetek 4808` | Wavetek User's Handbook PN 850267 (Issue 4.3, Sec. 5, 6.3, 7, 8); 4808 Maintenance Handbook Sec. 1.2–1.5 | `V3=` parts `890088` / `890198`. Low DCV `R1=100 µV` (4.5d), `R2=1 mV` (5.5d), `R3=10 mV` (6.5d) use `S0=` local sense. Confirm installed Opt 20/30/40/50/60 (Model 4600 `10 A`)/70 (`30 MHz` Wideband) checkboxes. |

- `Fluke 5725A Amplifier`: Selects `CUR_POST IB5725` and verifies `CUR_POST?`
  readback before energizing current steps.
- `Fluke 5790A AC Standard`: Locks `RANGE 1000; EXTGUARD OFF` on connect, run
  completion, fault recovery, and `GTL` local release; sends `*IDN?` and `*OPT?`
  as sole `IAD` queries; refreshes `EXTGUARD OFF; EXTGUARD ON` above `220 V`;
  reads `UNCERT?` and AC frequency.
- `Sandia SunCAL (suncalf)`: Exports YAML projects with explicit signed
  scientific exponents and separated Type A + `u_ref` Type B components, and
  invokes the unmodified external `suncalf` CLI (`PYTHONUTF8=1`) for PDF
  (with Pandoc + LaTeX) or portable HTML reports.
