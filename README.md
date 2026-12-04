# cal5700

`cal5700` is an MIT-licensed Rust desktop application for calibrating,
range-trimming, verifying, reporting, and backing up or restoring Fluke 5700A,
5720A, and 5730A multifunction calibrators (including an attached 5725A
amplifier) using an HP, Agilent, or Keysight 3458A multimeter.

![Cal5700 Graph and Results Workspace](docs/screenshots/graph_results_light.png)

## Project layout

- [`crates/cal5700-transport/`](crates/cal5700-transport/) provides the Host
  VISA dynamic loader (`visa64.dll` / `libvisa`), shared-socket Prologix
  Ethernet and USB sessions (`++auto 0`, `++eot_enable 1`), a pure-Rust VXI-11
  LAN client (`gpib0,<pad>`), an in-memory simulated bench (`SimBench`), the
  command write gate (`WriteGateMode`), and `.jsonl` bus journaling.
- [`crates/cal5700-instruments/`](crates/cal5700-instruments/) implements typed
  drivers for the Fluke 5700/5720/5730A (`Fluke5700Driver` and RAII
  `WizardSession`) and HP 3458A (`Hp3458ADriver` in native HPL syntax), along
  with Series II fault-code, calibration-constant, and range-token tables.
- [`crates/cal5700-core/`](crates/cal5700-core/) runs the background calibration
  and verification worker thread, Service Manual Chapter 3 range and
  verification tables, 3458A Test Uncertainty Ratio (TUR) calculations, SHA-256
  calibration backup/diff/restore (`vault`), and vector PDF/CSV/JSON exporters.
- [`crates/cal5700-gui/`](crates/cal5700-gui/) provides the native `eframe` /
  `egui` desktop interface (`cal5700` binary).

See [DESIGN.md](DESIGN.md) for the thread, safety-gate, and storage design,
[CALIBRATION-PROCEDURES.md](CALIBRATION-PROCEDURES.md) for the ordered Chapter 3
calibration sequence and protocol safeguards, and
[docs/HP3458A-U180-CAL72-MONITORING.md](docs/HP3458A-U180-CAL72-MONITORING.md)
for the 3458A `U180` drift, temperature-coefficient, noise, and aperture
linearity methodology.

## Capabilities

- Dual live instrument bezels in a persistent top deck showing grouped
  engineering readouts (`+10.000 001 4 V`, `19.000 12 kΩ`, `+100.000 4 µA`), a
  scientific-notation toggle, Light and Dark themes, `90%` to `125%` UI zoom,
  one-click IEEE-488 return-to-local (`GTL` / `++loc` / `DEVICE_LOCAL`)
  disconnect, and an `Esc` / Emergency Standby (`STBY`) button.
- Two top-level functional areas (`5700 / 5720 / 5730A Calibration` and
  `3458A CAL72 Drift & U180 Lab`) that swap the entire workspace and left-rail
  navigation menu, with user-saved named bench and workflow presets persisted
  locally in a gitignored `cal5700.local.json` profile.
- Continuous background multi-3458A `CAL? 72` and `U180` drift monitor
  supporting four primary slots (expandable to any number of units), stacked
  synchronized drift/temperature/noise/tempco graphs, per-unit Deep Stability
  Analyzer (`Analyze` link and left-rail unit menu with custom time windows,
  iso-thermal same-`TEMP?` record matching, multi-band fixed-effects and
  step-immune drift estimators, forward `+1d` to `+365d` spec-budget
  projections, multi-stride Allan deviation, and discrete step-jump detection),
  `NPLC 1` vs `NPLC 100` aperture-linearity probes, dedicated `Import 3458A Log`
  menu items for Ian Johnston WinGPIB CSVs, `tin-/3458a_diag` logs and cal
  dumps, xDevs `X18` pipe/DSV logs, and TestController exports, and crash- or
  reboot-resilient CSV auto-resume.
- Vector binding-post wiring diagrams (`egui::Painter`) that pause execution in
  verified `STBY` whenever physical 2-wire, 4-wire Kelvin, reversed-polarity
  10 V, or external current-shunt connections change.
- Interactive `egui_plot` burst strip-charts (`±1σ`, linear drift regression,
  `> 2.5σ` outliers, `±Spec` limits, 3458A temperature delta), Pre vs Post
  `% of Spec` bar charts, and multi-page landscape A4 vector PDF certificates.
- Guarded Calibration Data Vault capturing SHA-256 signed `.cal5700.json`
  backups (`CAL_CLST? CAL` and `PREV`, `CAL_SLST? CAL`), HP 3458A `CAL?` and
  optional 2 KB `U132` `MREAD` NVRAM dumps, bank diffs, and serial-checked
  `SETCCO` constant restores.
- Built-in pure-Rust virtual bench (`Sim5720A` + `Sim3458A`) with configurable
  settling, noise, thermal drift, and outlier injection so every workflow and
  chart can be exercised without hardware attached.

## Host requirements

The compiled Windows release (`cal5700.exe`) is a standalone single-file
64-bit executable with the C runtime statically linked (`+crt-static`). No
installer, Python environment, or Visual C++ Redistributable is needed:

- **Operating system and graphics**: Windows 10 or 11 (x86-64) or Linux x86-64
  with OpenGL 2.0+ support (`opengl32.dll` / Mesa, including standard Windows
  WARP software fallback on headless or RDP machines).
- **Virtual Bench, VXI-11 LAN, and Prologix Ethernet**: no third-party drivers
  or runtimes required.
- **Prologix USB / AR488**: standard USB-serial COM port driver (FTDI or CH340,
  usually installed automatically by Windows Update).
- **Host VISA (`GPIB0::<addr>::INSTR`, default)**: requires a 64-bit VISA
  runtime (`visa64.dll` on Windows or `libvisa.so` on Linux, provided by NI-VISA
  or Keysight IO Libraries Suite) plus the vendor driver for your GPIB card or
  USB-GPIB adapter (such as NI-488.2 or Keysight 82357B). `visa64.dll` is loaded
  dynamically at runtime only when a Host VISA endpoint is opened, so the
  application launches normally on machines without VISA installed.

## Build and run

Rust 1.80 or newer is required.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p cal5700-gui --locked -- --smoke
cargo build --release --locked -p cal5700-gui
```

Launch the desktop application (defaults to Host VISA; pass `--sim` to open
directly on the built-in virtual bench):

```sh
cargo run --release --locked -p cal5700-gui
cargo run --release --locked -p cal5700-gui -- --sim
```

## Verification status

Version 0.1.0 passes 61 automated unit and integration tests covering the
transport framing and write gates, HPL and Series II command parsers, 40-range
closed-loop adjustment and 104-point verification tables, SHA-256 backup tamper
detection and guarded `SETCCO` restore, vector PDF generation, and headless UI
rendering across Light and Dark themes. Live bench runs require a compatible
VISA runtime or Prologix/VXI-11 gateway; always verify a fresh backup in the
Cal Data Vault before unlocking EEPROM adjustment on physical hardware.

## Project policies

- [Contributing](CONTRIBUTING.md)
- [Privacy](PRIVACY.md)
- [Security](SECURITY.md)
- [Code Signing Policy](CODE_SIGNING_POLICY.md)

## License and independence

This project is licensed under the [MIT License](LICENSE). It is an independent
project and is not affiliated with or endorsed by Fluke, Hewlett-Packard,
Agilent, Keysight, National Instruments, or Prologix. Product names are used
only to identify compatible hardware.
