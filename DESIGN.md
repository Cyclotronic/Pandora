# Architecture and Design (`cal5700`)

## 1. Design goals

1. Zero UI stalls while GPIB instruments perform multi-second settling, 100-NPLC
   integrations, `ACAL ALL` (~12 minutes), or 62-step internal `CAL_ADJ` sweeps.
2. Complete bus visibility with microsecond timing in the live monitor and
   optional append-only `.jsonl` disk logs.
3. Hardware safety enforced at the transport gate: read-only allowlists by
   default, `OUT?` / `RANGE?` / `ISR?` readback before `OPER`, `> 100 V`
   high-voltage confirmation, mandatory pre-write backups, and automatic `STBY`
   on abort, error, or scope drop.
4. Hardware-free offline testing via an in-memory `SimBench` modeling the
   5700/5720/5730A (A/B EEPROM banks, `TW1`..`TW60` multipliers, settling, and
   ppm errors) and the HP 3458A (`TARM SGL`, `NPLC` noise scaling, `TEMP?`, and
   `ACAL`).

## 2. Concurrency and data flow

```mermaid
flowchart LR
    subgraph UI["UI Thread (eframe / egui)"]
        Header["Top Readout Deck\n(5720A State + 3458A Live Digits)"]
        NavRail["Left Workspace Rail\n(Connect | Workflow | Graph | Vault | GPIB)"]
        PlotPane["Interactive Graph (egui_plot)\nBurst | % Spec | Constant Shift"]
        GpibPane["GPIB Bus Monitor\n& Read-Only Console"]
        VaultPane["Cal Data Vault\nBackup | Diff | Restore"]
    end

    subgraph Engine["Worker Thread (cal5700-core)"]
        SM["Phase & Step State Machine"]
        Stats["Live Burst Stats\n(Mean, Sigma, Drift, Outliers, TUR)"]
        Vault["Backup / Diff / Restore\n& SHA-256 Verifier"]
    end

    subgraph Transport["Transport & Safety Gate (cal5700-transport)"]
        Gate["WriteGate + HV Lock\n+ Drop->STBY Guard"]
        Backends["Host VISA | VXI-11 LAN\nPrologix TCP/USB | SimBench"]
        Journal[".jsonl Bus Journal"]
    end

    NavRail --> SM
    SM --> Gate --> Backends
    Gate -.-> GpibPane
    Gate -.-> Journal
    SM -.-> Header
    SM --> Stats -.-> PlotPane
    Vault -.-> VaultPane
```

`eframe` / `egui` owns the main thread and never blocks on I/O. The calibration
worker owns the GPIB sessions on a dedicated background thread and checks an
`AtomicBool` (`emergency_stby`) and command channel between every sub-step and
individual `TARM SGL` sample. `Context::request_repaint()` wakes the UI only
when events arrive or a phase is running.

## 3. Workspace layout

- Persistent Top Deck: displays grouped engineering readouts for both
  instruments, status badges (`STANDBY`, `OPERATE`, `HV >100 V`, `ACAL OK`),
  `ENG` / `SCI` digit formatting, Light/Dark theme selection, `90%` to `125%`
  zoom, and Emergency Standby (`Esc`).
- Left Navigation Rail: switches between five full-screen workspaces (Bench
  Connection, Calibrate & Verify, Graph & Results, Cal Data Vault, and GPIB Bus
  Monitor) while keeping campaign progress visible at the bottom of the rail.
- Operator Safety Modals: custom `egui::Painter` binding-post diagrams confirm
  physical lead changes while the calibrator is verified in `STBY`.

## 4. Transport backends and shared-gateway multiplexing

| **Backend** | **Default / Option** | **Implementation notes** |
| :--- | :--- | :--- |
| Host VISA (`Visa`) | Default (`GPIB0::4::INSTR`, `GPIB0::22::INSTR`) | Loads system `visa64.dll` (Windows, with worker-thread COM initialization) or `libvisa` (Linux/macOS) at runtime. Uses strict `EOI`-only reads on the 5700A/5720A/5730A for multi-line blocks (`CAL_CLST?`, `FATALITY?`), and enables `LF` (`0x0A`) plus `EOI` termination on the HP 3458A so cold power-on replies (`END OFF`) never stall waiting for `EOI`. |
| Prologix Ethernet (`PrologixEthernet`) | TCP option (`host:1234`, `pad`, optional `sad`) | Direct TCP client for Prologix GPIB-ETHERNET controllers. Enforces `++mode 1`, `++auto 0`, `++eoi 1`, `++eos 3`, `++eot_enable 1`, `++eot_char 4`, and `++spoll`. |
| Prologix USB (`PrologixUsb`) | Serial option (`COMx`, baud, `pad`, optional `sad`) | Direct serial client (`serialport`) using the same `++auto 0` and EOI framing for Prologix GPIB-USB and AR488 adapters. |
| VXI-11 LAN (`Vxi11Lan`) | LAN option (`host`, `gpib0`, `pad`) | Pure-Rust ONC-RPC / VXI-11 client for Keysight E5810A/B and HP E2050A gateways without local VISA registration; checks `reason & 0x04` (EOI). |
| Virtual Bench (`Simulated`) | Offline option | Built-in Rust behavioral model (`Sim5720A` + `Sim3458A`) with pre-trim range offsets, `1/sqrt(NPLC)` 3458A noise, configurable drift/outliers, A/B constant banks, and `TW1`..`TW60` multipliers. |

Physical Prologix Ethernet controllers accept one TCP client at a time, and USB
serial ports allow one open handle. `SharedPrologixPool` multiplexes both
instruments over a single connection behind a mutex when they share the same
`(host, port)` or serial port, logging `BusDirection::AddrSwitch` (`++addr`) on
target transitions.

If any query times out, the session sets `desync_suspected = true` and refuses
subsequent reads until `device_clear()` resynchronizes the bus.

### 4.1 HP 3458A startup and HPL bus quirks

Unlike IEEE-488.2 SCPI instruments, the HP 3458A speaks HPL (`ID?` rather than
`*IDN?`), powers on with `END OFF` (`CR LF` without `EOI`), and immediately
free-runs continuous `DCV` conversions (`TARM AUTO`, `TRIG AUTO`, `NPLC 10`).
Before issuing any query, `Hp3458ADriver` sends a Selected Device Clear
(`viClear` / `++clr`), enables `END ALWAYS`, holds the trigger arm (`TARM HOLD`),
and sets `OFORMAT ASCII` and `QFORMAT NORM`. During `ID?`, the driver skips up
to three completed numeric readings that finished integrating just before
`TARM HOLD` took effect, and restores `TARM AUTO` when closing healthy sessions
so the front-panel display stays live. `PRESET NORM` resets `END` and arms
`TRIG SYN`, so metrology initialization re-applies `END ALWAYS` and `TARM HOLD`
immediately after `PRESET NORM`.

## 5. Calibration backup, diff, and restore model

### 5.1 Fluke 5700A / 5720A / 5730A constant organization

- Setup parameters and calibration dates: `ZERO_DATE`, `ALL_DATE`,
  `WB_FLAT_DATE`, `5725_DATE`, `CAL_INTV`, and configuration flags.
- Mainframe, Wideband, and 5725A constants: stored in atomic A/B EEPROM bank
  pairs (`CAL` active bank and `PREVIOUS` prior bank, swapped by `CAL_STORE`).
  External artifact references are stored in `A6FJ` (`10 V`), `A6FK` (`10 kΩ`),
  and `A6FL` (`1 Ω`).
- Per-range multipliers (`TW1`..`TW60`): 60 range-adjustment multipliers
  (nominal `1.0`) updated in place by `CAL_RNG ... STORE`. Because both
  `CAL_STORE` and `FORMAT RNG` reset `TW1`..`TW60` to `1.0`, `cal5700` captures
  a verified backup before any adjustment or bank commit.

### 5.2 Backup and restore tiers

1. Standard GPIB backup (`.cal5700.json`): reads `CAL_CLST? CAL`,
   `CAL_CLST? PREV`, `CAL_SLST? CAL`, `CAL_DATE? CAL`, `CAL_DATE? ZERO`,
   `CAL_TEMP? CAL`, `CAL_INTV?`, `CAL_CONF?`, `*OPT?`, and `*IDN?`, and records
   a canonical SHA-256 digest.
2. Guarded `SETCCO` restore: verifies the manifest SHA-256 digest, refuses
   simulator manifests (`serial == "0"`) on physical hardware, checks model and
   serial match unless cross-serial override is explicitly armed, verifies rear
   `CALIBRATION` switch `ENABLE`, captures a pre-restore backup, writes
   `SETCCO <name>, <val>`, reads back `EEPROM` via `GETCCO`, and relocks with
   `WIZARD X` on scope exit.
3. HP 3458A backup (`.3458a.json` and optional `.u132.bin`): reads all `CAL?`
   constants, `CALNUM?`, `TEMP?`, and `OPT?`, plus an optional read-only 2 KB
   `MREAD` dump of `U132` calibration NVRAM.

## 6. Metrology safeguards

| **Safeguard** | **Implementation** |
| :--- | :--- |
| Full `1.0x` settling | Enforces full published settling times (up to 20 s on high-voltage and high-resistance ranges) with live UI countdowns. |
| Lead-wiring and `ACAL` gates | Verifies `STBY` and waits for operator confirmation at every `WiringGroup` change; flags 3458A `ACAL` when `\|ΔT\| >= 1.0 °C`. |
| Surgical range trimming | Never sends `FORMAT RNG` implicitly; per-function or per-range runs update only the selected `TW` constants after saving a backup. |
| 3458A `1.05 A` terminal protection | Enforces the HP 3458A `1.05 A` direct-input ceiling and scales external current-shunt voltage readings (`V / R_shunt`) above `1 A`. |
