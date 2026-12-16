# Pandora Architecture and Signal Pathways

The [design principles](design-principles.md) describe how the applications should
evolve. The diagram below describes the implementation.

The editable Draw.io (`diagrams.net`) architecture diagram lives at [pandora-architecture.drawio](pandora-architecture.drawio). Open it in the desktop Draw.io application, the VS Code Draw.io Integration extension, or `app.diagrams.net` (`File -> Open from -> Device`).

## Pathway conventions in the Draw.io diagram

| Arrow style | Meaning | Examples |
| :--- | :--- | :--- |
| Solid cyan (`#38BDF8`, `2 px`) | Measured data, readbacks, and output artifacts | `EngineEvent` stream (`LiveSample`, `BurstComplete`, `CalibratorState`, `MeterState`, `Meter5790AState`, `BusLogEntry`), `read_to_eoi()`, `read_stb()`, vector PDF certificates, `.cal5700.json` vaults, `.yaml` SunCAL models |
| Dashed amber (`#FBBF24`, `2 px`) | Operator parameters, `.pps` spells, and bus commands | `UiCommand` (`Connect`, `RunVerification`, `ScanGpib`), `BenchConfig`, `u32::MAX` timeout, 5790A `HIRES` / `DFILT` / Pre-Run commands, `PpsSpell` AST, `WriteGateMode`, `write_str()` |
| Solid crimson (`#EF4444`, `3 px`) | Out-of-band hardware safety and bus recovery | `EmergencyStandby` (`AtomicBool`), `STBY` / `O0=`, `device_clear()` (`DEVICE_CLEAR` / `++clr` + `++ifc` / `viClear`), and `Fluke5790ADriver::park_safe_1000v()` (`INPUT1` / `INPUT2` `RANGE 1000`) |

## High-level crate and pathway map

```mermaid
flowchart TB
    subgraph GUI["crates/pandora-gui (Pandora-57xx, Pandora-Datron, Pandora-3458A)"]
        App["app.rs + presets.rs<br/>State & mpsc Channels"]
        Hdr["header.rs<br/>Equal-Height VFD Bezels & Safety Rail"]
        Conn["connection.rs + gpib_monitor.rs<br/>2s GPIB Scanner & Clear Interface"]
        Seq["sequencer.rs<br/>Settings, 5790A HIRES/DFILT, PPS Spells"]
        Plots["results.rs + plots.rs + service.rs<br/>GUM+MC, Flatness, CalCheck Bars, Vault"]
        Web["web_server.rs + service_manager.rs<br/>HTTP :6380, /mcp, SCM/systemd/launchd"]
    end

    subgraph CORE["crates/pandora-core"]
        Eng["engine.rs<br/>Worker, Wiring/HV Gates, 5790A 1000V Park"]
        Specs["protocol.rs + manual_specs.rs + datron_specs.rs<br/>57xx, Datron 1.9x, & 5790A ACV Matrices"]
        Pps["pps.rs<br/>Pandora Protocol Script (*.pps)"]
        Math["gum_mc.rs + suncal.rs + linearity.rs + stability_deep.rs"]
        Vault["vault.rs + report.rs + dry_run.rs + mcp.rs"]
    end

    subgraph INST["crates/pandora-instruments"]
        D5700["fluke5700/mod.rs<br/>FUNC?/OUT? Check & SPOLL DIAG"]
        DDat["datron4708/mod.rs<br/>Native R2D2, LSB M, S0=/S1="]
        D3458["hp3458a/mod.rs<br/>Native HPL, OCOMP<=100k, 253 CAL?"]
        D5790["fluke5790a/mod.rs<br/>Non-Overload Lock & RANGE 1000 Park"]
        DThp["thp_sensor.rs<br/>TCP :10001 Ambient THP"]
    end

    subgraph TRANS["crates/pandora-transport"]
        Gate["MessageSession + WriteGateMode + BusJournal"]
        Vxi["vxi11.rs (DEVICE_CLEAR + Auto-Clear)"]
        Pro["prologix*.rs (++auto 0, ++clr, ++ifc)"]
        Visa["visa.rs (dlopen viClear)"]
        Sim["sim/ (Sim5720A, Sim4808, Sim3458A, Sim5790A)"]
    end

    Seq -. "BenchConfig, 5790A Opts, .pps" .-> Eng
    Seq -. "Import / Export .pps" .-> Pps
    Pps -. "Vec<TestPoint>" .-> Specs
    Specs -. "Validated Protocol" .-> Eng
    Conn -. "Connect (clear first) / ClearInterfaces" .-> Eng
    Hdr == "EmergencyStandby / Stop / Release" ==> Eng

    Eng == "EngineEvent Telemetry & Toasts" ==> App
    App --> Hdr
    App --> Plots
    Eng --> Math
    Math --> Plots
    Eng --> Vault
    Web <--> App

    Eng -. "Source / Measure / Park 1000V" .-> D5700 & DDat & D3458 & D5790 & DThp
    D5700 & DDat & D3458 & D5790 --> Gate
    Gate --> Vxi & Pro & Visa & Sim
```

## Workspace module inventory

| Crate | Module | Primary responsibilities |
| :--- | :--- | :--- |
| `pandora-gui` | `bin/{main,datron,study}.rs` | Standalone entrypoints for `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`, CLI parsing (`--sim`, `--fullscreen`, `--headless`, `--mcp`, `--smoke`). |
| `pandora-gui` | `app.rs`, `presets.rs` | `Cal5700App` event loop, `UiCommand` / `EngineEvent` bridges, `.local.json` persistence, portable config bundles, Full Screen (`F11` / `Esc`), and display themes. |
| `pandora-gui` | `panels/header.rs` | Pixel-locked equal-height VFD/OLED bezels for Calibrator, HP 3458A, and Fluke 5790A, dedicated 5790A status routing, zero-shift center toast, `EMERGENCY STANDBY`, and `Release Instruments to Local Control`. |
| `pandora-gui` | `panels/connection.rs` | Bench endpoint configuration, `u32::MAX` ms I/O timeout control, inline Virtual Bench profiles, collapsible optional instruments, and `GPIB Bus Scanner` (`2 s` timeout + `Clear Interface`). |
| `pandora-gui` | `panels/sequencer.rs` | `As-Found` / `As-Returned` stage switch, global/per-point soak, 5790A `HIRES`, `DFILT`, and Pre-Run commands, `5790A ACV` profile selector, `.pps` spell import/export, and custom protocol editor. |
| `pandora-datavisualization` | `lib.rs` | Renderer-independent table model: typed `Cell`s, `GridState` selection rules (`press`, id-based `remap_selection`), `summarize`, and display / machine TSV serializers with formula-injection defense; `serde` only, no GUI toolkit. `pandora-gui` `grid.rs` renders it and re-exports it. |
| `pandora-gui` | `panels/results.rs`, `plots.rs` | Full-row multi-select results matrix with TSV copy, hysteresis-locked live sample chart, `GUM + Monte Carlo` distribution plot, DAC linearity, and linear/log10 AC flatness sweeps. |
| `pandora-gui` | `panels/service.rs`, `calcheck_service.rs`, `gpib_monitor.rs`, `cal72_monitor.rs` | Simulate Adjustment dry-run, `*TST? + DIAG` live `SPOLL` monitor, vertical-bar CalCheck shift chart (`+/-100%`), SHA-256 Cal Data Vault, I/O Stream Log with `Clear Interface`, and 3458A `2x2` stability analyzer. |
| `pandora-gui` | `web_server.rs`, `service_manager.rs` | Embedded HTTP/1.1 + JSON web server (`127.0.0.1:6380`, salted SHA-256 PIN), live `/mcp` bridge, and Windows SCM / Linux `systemd` / macOS `launchd` installation. |
| `pandora-core` | `engine.rs` | Background hardware worker, `device_clear()` on initial connect, interactive wiring and `> 100 V` HV gates in verified standby, and mandatory stop/abort/timeout bus clear + 5790A `RANGE 1000` parking. |
| `pandora-core` | `protocol.rs`, `manual_specs.rs`, `datron_specs.rs` | Built-in Fluke Chapter 3, HP 3458A aligned, Datron Section 7 / `1.9x` overrange, and Fluke `5790A ACV` (`27` frequencies by `46` amplitude/range pairs filtered by 5720A and 5790A V-Hz envelopes) matrices. |
| `pandora-core` | `pps.rs` | `Pandora Protocol Script` (`*.pps` v1.0) parser, validator, and exporter (`PpsSpell`, `parse_pps_str`, `render_pps_string`). |
| `pandora-core` | `gum_mc.rs`, `suncal.rs`, `linearity.rs`, `stability_deep.rs`, `vault.rs`, `report.rs`, `mcp.rs` | JCGM 100/101 analytical + Monte Carlo uncertainty, Sandia SunCAL YAML export, Hampel/MAD outlier filtering, SHA-256 constant vaults, ISO/IEC 17025 vector PDFs, and MCP JSON-RPC 2.0 server. |
| `pandora-instruments` | `fluke5700/mod.rs`, `datron4708/mod.rs`, `hp3458a/mod.rs`, `fluke5790a/mod.rs`, `thp_sensor.rs` | Typed instrument drivers enforcing verified readbacks (`FUNC?`/`OUT?`, `V3=`/`V2=`/`V0=`), `SPOLL` diagnostics, `OCOMP <= 100 kOhm`, `RCOMP OFF`, non-overload 5790A range locking, `park_safe_1000v()`, and 16-slot error queue draining. |
| `pandora-transport` | `lib.rs`, `vxi11.rs`, `prologix*.rs`, `visa.rs`, `write_gate.rs`, `journal.rs`, `sim/` | `MessageSession` trait (`u32::MAX` ms timeout, `device_clear`, `read_stb`, `return_to_local`), automatic bus clear on I/O timeout, positive allowlist `WriteGateMode`, microsecond flight journal, and `SimBench`. |
