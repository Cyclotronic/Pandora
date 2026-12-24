# Architecture and Design (`Pandora`)

## 1. Design goals and architectural principles

Pandora is a suite of **independent, bench-focused metrology applications** built from a shared Rust workspace:

- **`Pandora-57xx`** (`Pandora - 5700A / 5720A / 5730A Metrology`) and **`Pandora-Datron`** (`Pandora - Datron 4708 / 4808 Metrology`) are independently packaged members of the **Calibration** family.
- **`Pandora-3458A`** (`Pandora - 3458A Stability Lab`) is a standalone **Stability** application that shares the platform, instrument drivers, and selected procedures without taking on a calibrator workflow.

Core architectural invariants:

1. **Independent ownership per application**: Each executable owns its runner, connections, settings, records, and bundled offline help. No central engine, daemon discovery, or mandatory background service is required.
2. **Zero UI stalls**: `eframe` / `egui` never blocks on instrument I/O while GPIB instruments perform multi-second settling, 100-NPLC integrations, `ACAL ALL` (~11–14 min hardware execution; `1500 s` driver timeout), or 62-step internal `CAL_ADJ` sweeps.
3. **Complete, uncapped bus visibility**: Microsecond-timed bus traces and session activity logs retain full session history without arbitrary row cutoffs across all applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, `Pandora-PPA`), web, and MCP layers. All continuous on-disk logs (flight logs, optional bus session journals, activity & fault logs, and per-run record journals) roll over cleanly on line boundaries at `100 MiB` (`100 * 1024 * 1024` bytes) into sequential `.part0002`, `.part0003`, ... segments with **no retention cap and no deletion**, paired with explicit storage-error reporting.
4. **Hardware safety at the transport and engine boundary**: Read-only allowlists by default, `OUT?` / `RANGE?` / `ISR?` readback before `OPER`, `> 100 V` high-voltage confirmation, mandatory pre-write backups, explicit operator reauthorization for persistent writes, and automatic `STBY` / `1000 V` reference parking on abort, error, or scope drop.
5. **Strict separation of saved connections, requested tests, and active reservations**: A saved endpoint is only an address-book entry; an unused instrument receives zero traffic.
6. **Common measurement record**: Display readouts, interactive plots, uncertainty calculations, tables, CSV/JSON exports, and PDF certificates all consume the same structured measurement record so planned nominals, observed readbacks, units, and verdicts never diverge.
7. **Hardware-free offline verification**: Deterministic in-memory `SimBench` models (`Fluke 5700A/5720A/5730A`, `Datron 4708/4808`, `HP 3458A`, `Fluke 5790A`) plus transcript-driven regression tests.

## 2. Concurrency and data flow

```mermaid
flowchart LR
    subgraph UI["UI Thread (eframe / egui) + Optional Opt-In Web View"]
        Header["Command Bar & Matched Readout Deck\n(Source Confirmed State + Reference Digits)"]
        NavRail["Single-Toggle Left Workspace Rail"]
        PlotPane["Interactive Graph & Table Split\n(pandora-datavisualization)"]
        GpibPane["Uncapped I/O Stream & Activity Drawer"]
        VaultPane["Cal Data Vault & Service\n(Backup | Diff | Protected Restore)"]
    end

    subgraph Engine["Per-App Worker Thread (core / calibration / stability)"]
        SM["Phase, Plan & Gate State Machine"]
        Rec["Common Measurement Record\n(Burst Stats, GUM/SunCAL, Verdicts)"]
        Vault["Backup / Diff / Restore\n& SHA-256 Verifier"]
    end

    subgraph Transport["Transport & Safety Gate"]
        Gate["WriteGate + HV Lock\n+ Drop->STBY Guard"]
        Backends["Host VISA | VXI-11 LAN\nLXI Raw TCP / Direct VXI-11\nPrologix TCP/USB | SimBench"]
        Journal["Per-Session Pipe-Delimited Bus Journal"]
    end

    NavRail --> SM
    SM --> Gate --> Backends
    Gate -.-> GpibPane
    Gate -.-> Journal
    SM -.-> Header
    SM --> Rec -.-> PlotPane
    Vault -.-> VaultPane
```

`eframe` / `egui` owns the main thread and never blocks on I/O. Each application's worker thread owns its GPIB sessions and checks an `AtomicBool` (`emergency_stop`) and command channel between every sub-step and before/between every `TARM SGL` sample via a `std::ops::ControlFlow<()>` callback that breaks out of `read_burst_streaming` immediately on `Break`. An out-of-band safety path monitors `emergency_stby` and asserts `STBY` (and `5790A` `RANGE 1000` park) directly without waiting for a stalled read to unwind. `Context::request_repaint()` wakes the UI only when events arrive or a phase is running.

## 3. Target crate structure and shared libraries

All four applications compile from one Rust workspace and statically link only the libraries they need into each standalone executable.

### 3.1 Crate naming migration (`cal5700-*` → `pandora-*`)

The migration was completed in release 0.6.28. First-party Cargo packages and directories standardize on the `pandora-` prefix (underscores in Rust imports), while preserving executable names (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`) and backward compatibility with existing local settings, CSV/DSV logs, `.cal5700.json` backups, and `.pps` procedure files:

| Former package | Package | Rust import | Responsibility |
| :--- | :--- | :--- | :--- |
| `cal5700-transport` | `pandora-transport` | `pandora_transport` | Transports (VISA, VXI-11, Native LXI Raw TCP / Direct VXI-11, Prologix TCP/USB, SimBench), write/HV safety gate, per-session `.jsonl` journal. |
| `cal5700-instruments` | `pandora-instruments` | `pandora_instruments` | Per-family instrument drivers, capabilities, specs, readback/recovery, service routines, and co-located offline reference docs. |
| `cal5700-core` | `pandora-core` | `pandora_core` | Measurement records, metrology/uncertainty math, calibration & stability engines, PPS, vault, diagnostics, and PDF/CSV/JSON reports. |
| `cal5700-gui` | `pandora-gui` | `pandora_gui` | Desktop shell, panels, theme, opt-in web server, and the four standalone binaries. |
| *(new crate)* | `pandora-datavisualization` | `pandora_datavisualization` | Renderer-independent table model (typed cells, selection rules, summaries, clipboard text builders; `serde` only). Virtualized rendering and scientific plots stay in `pandora-gui` for now. |
| *(new crate)* | `pandora-tui` | `pandora_tui` | Shared `ratatui` + `crossterm` terminal UI foundation (semantic palette, RAII terminal guard, readouts, tables, logs, and sparklines) for headless/SSH interactive operation across all four executables. |

Future domain crates follow the same `pandora-` convention (`pandora-metrology`, `pandora-calibration`, `pandora-stability`, `pandora-web`) only where dependency or test isolation genuinely benefits — starting as clean modules before extracting crates.

### 3.2 Instrument family library layout (`pandora-instruments`)

Each instrument family owns a dedicated folder keeping driver code, capability metadata, tests, and operator documentation together so offline help embeds directly into every binary with **zero HTTP listener** and **zero instrument traffic** on help browsing:

```text
crates/pandora-instruments/src/<family>/   # e.g. hp3458a/, fluke5700/, datron4708/, fluke5790a/, smu/keithley237/
    mod.rs                  Public typed operations and model identity
    capabilities.rs         Ranges, options, limits, and firmware differences
    protocol.rs             Commands, replies, framing, and completion rules
    operations.rs           Normal measurement / sourcing operations
    service.rs              Diagnostics, read-only backup, and protected writes
    docs/
        operation.md        Normal use, state changes, and return to local control
        communication.md    Interfaces, SCPI/native dialect, timing, error handling -> typed Rust calls
        service.md          Preconditions, connections, fault codes, persistent-write flags, recovery
    tests.rs                Simulated responses, transcripts, and failure fixtures
```

Responsibility boundaries stay strictly layered:

| Layer | Owns |
| :--- | :--- |
| **Transport** | Delivering a complete request/reply frame on the selected bus, timeouts, desync flags, and serialized access to a shared bus within the application. |
| **Instrument** | Validating modes/ranges against model capabilities, command sequencing, reply parsing, and recovery. |
| **Calibration / Stability family** | Common point plans, capture stages, reference routing, operator prompts, PPS, and measurement records. |
| **Functional binary** | Default procedures, tuning profiles, settings schema, migration, and visible workspaces. |
| **Operator** | Allowed run overrides, wiring confirmations, and explicit authorization for protected writes. |

Capabilities distinguish **diagnostic reads**, **disruptive self-tests**, **read-only backups**, and **persistent writes**. An application may show a service reference page without enabling disruptive or write operations; missing or unverified capabilities stay unavailable.

### 3.3 Data visualization (`pandora-datavisualization`)

Tables and scientific plots share a single visualization boundary (originating from `grid.rs` and shared plot helpers):

- **Tables**: Virtualized row rendering (memory and frame time independent of total rows), typed cells preserving raw numeric values and units, column resizing, sorting without altering approved procedure execution order, explicit distinction between missing values and zero, and **bidirectional (vertical + horizontal) scrolling** on every table across all four applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, `Pandora-PPA`) via the shared `show_bidirectional_table` / `show_bidirectional_grid` helpers in [`theme.rs`](crates/pandora-gui/src/theme.rs) so headers stay sticky vertically while scrolling horizontally in lockstep with their columns, scrollbars appear only when needed and remain strictly within their active table bounds, and wide tables never clip off-screen on narrow viewports.
- **Selection & clipboard**: Clean, unobtrusive single-cell, row, rectangular-range, and disjoint-row mouse/keyboard selection without unsolicited toolbar chrome or outer viewport outlines. Supports `Ctrl+C` (displayed text), `Ctrl+Shift+H` (with headers), `Ctrl+Shift+D` (full-precision IEEE-754 numeric data with unit headers or companion unit columns and formula-injection defense), `Ctrl+A`, `Escape`, and `F2` / double-click substring inspection.
- **Linked views**: Selections route by stable record identity (run, stage, point, attempt, sample) so clicking a result row selects its point for analysis, dragging selects cells for copying, and clicking a graph point reveals its corresponding record. Incoming live samples update the live readout deck without hijacking a pinned historical selection; returning to live is explicit.
- **Renderer independence**: Selection, unit formatting, precision, and export rules stay decoupled from `egui` so desktop views, web views, and PDF reports obey identical semantics.
- **Time-series X-axis policy**: Every time-based graph across the desktop GUI, embedded web dashboard, and vector PDF exports plots elapsed time relative to the active epoch origin (`GraphTimeAxisMode::ElapsedSinceEpoch`, default, using adaptive engineering units `s`, `min`, `h`, `d`, `mo`) so existing bench workflows remain unchanged by default, with a persisted option to switch to each record's actual UTC timestamp (`GraphTimeAxisMode::Timestamp`) with adaptive, non-overlapping UTC tick formatting (`HH:MM:SS`, `MM-DD HH:MM`, `YYYY-MM-DD`) and an explicit UTC axis label. Operators can switch modes via the persisted `Options` setting or the compact `[ Elapsed | Timestamp ]` toggle on time-series panels. Non-time physical plots (Tempco °C scatter, TEMP? histogram, Allan deviation τ, Test Point #, Frequency Hz, Linearity %FS, I-V sweeps) remain on their natural physical X-axes, and drift/regression/forecast math remains invariant to the selected display mode.

## 4. Operator workspace and electrical metrology UX

`crates/pandora-gui` builds four standalone executables with independent state files (`Pandora-57xx.local.json`, `Pandora-Datron.local.json`, `Pandora-3458A.local.json`, and `Pandora-PPA.local.json` for the `Pandora-PPA` characterization tool) and opt-in web interfaces (off by default; stepping ports `6380..=6389` when enabled so all three tools can run concurrently).

On startup, each tool provides explicit **Resume** and **New Fresh Session** controls. Resume reloads saved state and appends to active CSV logs. New Fresh Session moves prior CSV logs into a timestamped `archive_<UTC>/` directory before resetting the study to Day 0.

### 4.1 Operator shell layout

```text
 Panels   57xx   Local / Controlling   Running  8 of 24   Pause   Stop
 Source   Programmed / Confirmed       Reference   Reading / Last stats
 ----------------------------------------------------------------------
 Bench           | Calibration   Graph   Table   Split       As found
 Procedure       |
 Protocol        |     Plot with selected point and limits
 Results         | ---------------------------------------------------
 Adjustment      |     Selection follows the same point in the table
 More tools      |
 ----------------------------------------------------------------------
 Activity        | Last event                       I/O stream   Expand
```

- **Command bar**: Reserve room for `Start`, `Pause / Resume`, `Stop`, and Emergency Standby in stable positions with plain labels before laying out secondary controls. Move optional commands to overflow or a second row at narrow widths; alerts and status pills must never overlap buttons.
- **Matched readout deck**: Source and reference cards match heights, keep digits and units together, and distinguish `Requested`, `Confirmed`, `Measured`, `Stale`, and `STATE UNKNOWN`. Support compact, expanded, and collapsed views while keeping live output/interlock state visible.
- **One visible home per action**: Provide a single `Panels` toggle in the header (no duplicate hide buttons or duplicate header/Options controls). Place ambient conditions and environmental sensors with **Bench Connection**, consolidate **Web & OS Service** and global preferences into **Options**, and show only controls applicable to the selected tests and active references.
- **Guided / Novice mode**: Both calibrator tools offer a **Novice mode** that hides advanced workspaces (Protocol Editor, Adjustments, AC Flatness, Service & Backups, I/O Stream Log, Web & OS Service) while preserving the underlying plan and displaying active effects before `Start`. Visibility changes never grant write permissions or hide faults.
- **Activity & I/O drawer**: Keep summary progress in the header and detailed messages, diagnostics, and full uncapped I/O history in an expandable area. Faults remain visible until acknowledged and name the failed step and log file location.

### 4.2 Electrical metrology UX directives

All Pandora applications follow an Instrument-Centric State and Telemetry UX model for electrical engineers and metrology scientists:

1. **Explicit hardware state-machine truthfulness (`HardwareStateCertainty`)**:
   - Every instrument bezel reflects its verified hardware state (`STANDBY`, `ARMED`, `MEASURING`, `OPERATE`, `HV >100 V`, `COMPLIANCE / LIMIT`, `ABORTED`).
   - Whenever hardware state is unverified (after a transport timeout, failed `ISR?` / `STBY` readback, bus desync, release to front-panel `LOCAL` via `GTL`, or editing an endpoint address before polling), the UI displays `STATE UNKNOWN` or `LOCAL CONTROL (STATE UNKNOWN)` instead of the last cached reading. Unread optional parameters render as `UNKNOWN`, never synthetic `0.0` defaults.
2. **Deterministic readout hierarchy and standardized IEEE/SCPI terminology**:
   - Instantaneous raw readings are visually separated from processed statistics (`Rolling Mean`, `REL` offset, `±σ ppm`, temperature-normalized drift).
   - Controls use exact metrology terms (`Integration Time (NPLC)` paired with effective aperture in `ms`, sample rate in `Sa/s`, and `NMRR`; `Compliance Limit (V-Limit / I-Limit)`; `Input Impedance (>10 GΩ High-Z vs 10 MΩ)`; `4-Wire Remote Sense`; `External Guard`).
3. **Dark-mode precision, typography, and unified pane/chart ergonomics**:
   - Deep non-halation charcoal surfaces (`#121417` base canvas, `#1A1D23` elevated panels, `#242932` active controls, `#2E3440` 1px borders) paired with semantic instrumentation colors (`#38BDF8` cyan primary/voltage, `#FBBF24` amber source/compliance, `#34D399` emerald locked/in-spec, `#F87171` crimson fault/HV/aborted).
   - Minimum `12.0 pt` font size at `100%` zoom, tabular monospace numerals on all readouts and tables, user-resizable rails/decks, and solid `14 px` non-autohiding scrollbars.
   - Unified chart interaction: plain mouse-wheel rescales the vertical (Y) axis only, elapsed-time X axes hard-clamp at `>= 0.0`, cursor hover snaps to actual datapoints, and interactive `A/B` delta cursors report `ΔY`, `Δt`, `dY/dt`, `σ`, and peak-to-peak span.
4. **Built-in bench diagnostics, session recording, and automation export**:
   - Always-on per-session pipe-delimited (`|`) flight recording (`<app>_flight_*.log`, schema v2), activity & fault recording (`<app>_activity_*.log`, schema v2), per-run record journals (`pandora_records_<run_id>.log`, schema v4), 3458A stability-monitor slot/constants/datalogger logs, and optional bus session journals — each with explicit `# pandora_schema_version=<N>` headers, lossless escaping (`\\`, `\|`, `\r`, `\n`), `100 MiB` line-boundary rotation with no deletion of rotated segments, and safe atomic idempotent automatic startup migration of legacy pre-pipe logs (preserving `.pre-migration` backups). Also includes automatic `.diag.json` + pipe-delimited `.bundle.log` capture into `<exe_dir>/diagnostics/` on any campaign fault or abort, non-invasive GPIB bus scanning (`ID?` + optional `*IDN?`), signal-path routing diagram, and a collapsible SCPI / Python (`PyVISA`) snippet drawer.

Design each screen around the decision the operator came to make:

| Screen | What the operator should see first | How to inspect further |
| :--- | :--- | :--- |
| Calibration overview | Before- and after-trim means on one ppm scale, with zero and the specification band visible | Select a verification row to inspect individual readings in the unified Sample Chart |
| Sample detail | The selected point, acquisition phase, and sample spread on a labeled sample scale | Choose another point, pin a historical point during live runs, or return to live |
| Meter stability | The meter with the largest absolute endpoint drift, its signed rate in ppm/day, and its verdict | Click a graph point to inspect its table row or align drift, temperature, THP, and noise with the shared cursor |
| Empty monitor | Meter setup, log import, and explicit blank-plot guidance | Show the measured trend from the first captured sample onward |

### 4.3 Measurement graphics and `Pandora-3458A` workspaces

- Use a common scale for magnitude comparisons; give sample detail its own scale so residual scatter stays legible without jumping/rescaling on every sample.
- Label each axis with quantity and unit, keep meter colors consistent across synchronized plots, and list every plotted symbol in the chart legend so no marker is unexplained.
- Use **one unified Sample Chart** for both live acquisition and historical point inspection, with explicit pinning and return-to-live.
- In `Pandora-3458A`:
  - Keep **Stacked Monitor**, **Meters & Schedule**, **Tempco & Tables**, and per-unit **Deep Analyzers** (overlapping Allan deviation with 95% chi-squared bars and `-1/2` / `+1/2` guides, 95% confidence/prediction ribbons, OLS residuals, and time-colored thermal hysteresis loops).
  - Add dedicated **Adjustment** and **Service** workspaces (read-only self-test, condition history, and NVRAM backup separated from explicitly password-authorized calibration writes).
  - Plot synchronized ambient temperature, humidity, and pressure (THP) alongside readings, distinguish scheduled **`Idle, pending`** from thermal/health states, support live schedule interval updates, allow hovered mouse-wheel stepping on analysis selectors (never on active run safety controls), and support optional HP 3458A front-panel VFD blanking (`DISP OFF,' '` with guaranteed `DISP ON` on stop/local release).

### 4.4 Type, surfaces, and color

Use proportional type for navigation and labels, and monospace for readings where signs and decimal places matter. Make the primary measurement larger than its supporting statistics. Group related controls with alignment, spacing, and flat surfaces with crisp card borders. Use one highlight across selected rows/cells without painting an outer viewport outline around the entire table. Preserve amber source and cyan reference readouts in both themes, pair verdict colors with text, keep `Good` emerald distinct from `Pass` sapphire blue, and keep Emergency Standby visually distinct from routine actions. Exact tokens live in [`theme.rs`](crates/pandora-gui/src/theme.rs).

## 5. Connections, measurement records, remote operation, and fault policy

### 5.1 Connections, reference routing, and ownership

- **Address book vs active roles**: Saved endpoints never trigger automatic connections. Selecting tests creates required instrument roles, and the pre-run preview lists exact instruments, routes, wiring, and options before `Start`. A saved but unselected reference (e.g., a configured `5790A` during a `4808 + 3458A` DCV run) receives zero traffic.
- **Per-test reference routing**: Each test point carries its own reference route so normal (`HP 3458A`) and alternate (`Fluke 5790A`) ACV/ACI suites can coexist in the same campaign with distinct ranges, timing, and wiring.
- **Shared GPIB controllers and per-app ownership**: Running independent tools on a common GPIB controller is commonplace on metrology benches. Access to a shared bus is serialized within each application, and there is no cross-process lock between separate applications; if a controller or interface is temporarily busy, an application simply waits and respects its configured I/O timeouts.

### 5.2 Protocol and common measurement record

- **PPS and protocol editor**: Preserve PPS v1 import/export and extend versioned protocol steps for explicit operator gates, bounded loop/macro expansion, and coordinated triggering. The editor supports drag-reordering and inserting below the selected row; the engine revalidates every edited or imported plan and stores the immutable resolved plan with the run.
- **Common measurement record**: Every point record stores: run ID, point ID, attempt number, capture stage (`AsFound` / `AsReturned`), instrument roles, planned nominal, programmed value, observed readback (with source and timestamp), raw samples, rejection flags, explicit dimensional or relative units (`µV`/`mΩ`/`nA` at zero, `ppm` or `%` labeled per value), environmental readings with age, uncertainty inputs, and verdict.
- **Actual resistance readback**: Fixed-artifact calibrators (`Fluke 57xx`, `Datron 4708/4808`) use the actual measured/characterized resistance readback in tables, GUM charts, and certificates while retaining nominal values for labeling. Reruns append new records rather than overwriting prior data.
- **Settings and limits inventory**: Document every configurable parameter's unit, default, valid bounds, rationale, and applicable models — distinguishing hardware limits from implementation safeguards.

### 5.3 Opt-in remote operation and fault / retry policy

- **Opt-in web server**: Disabled by default on desktop GUI launch (`web_security.enabled = false`), and enabled by default in headless, service, and TUI modes (see [Section 5.4](#54-launch-modes-unified-cli-and-phase-2-tui-architecture)). The browser acts as a remote view/controller for the running host application; desktop and web actions enter the same local command handler, and a server-issued monotonic control sequence (`control_seq` in the state snapshot, echoed back in `X-Pandora-Seq`; Stop, Emergency Standby and gate abort are always accepted) and unique gate IDs (mandatory on MCP gate resolution) reject stale tabs, out-of-order responses, and replayed `Start` or gate confirmations. If the browser disconnects, it retains the last known state and shows `Offline, missing connection to the host app` in the header, then resyncs to the current host state on reconnect. The host application continues its protocol and acquisition regardless of whether a browser is connected.
- **Fault and disconnect response**:
  - Stop normal campaign execution immediately on fault or out-of-band transport error.
  - Execute approved shutdown (`STBY`, `5790A` `RANGE 1000` park, optional interface clear) only while control of that device is trustworthy; if communication is lost, mark hardware `STATE UNKNOWN`, isolate the resource, and require operator reconciliation without issuing blindly queued commands or clearing a shared bus held by another job.
  - Engine restarts never automatically replay outputs or persistent writes.
- **Bounded read retries (`Retries`)**: Support a configurable per-point **Retries** limit (default `2` retries, so up to `3` attempts) strictly for eligible transient measurement reads, recording every attempt. Never automatically retry persistent writes, output changes, protection faults, or commands of unknown outcome.

### 5.4 Launch Modes, Unified CLI, and Phase 2 TUI Architecture

All four Pandora executables (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`) share one zero-dependency typed CLI parser and launch-policy resolver in [`crates/pandora-gui/src/cli.rs`](crates/pandora-gui/src/cli.rs) (`CommonCliArgs`, `LaunchMode`, `MetrologyCliArgs`, `PpaCliArgs`, and `resolve_web_launch_policy`).

#### Web UI default matrix

| Launch mode | CLI trigger | Web UI default | `--no-web` behavior | Bind precedence |
| :--- | :--- | :--- | :--- | :--- |
| `Desktop` | *(default)* | **OFF** (`--web [ADDR:PORT]` enables) | Suppresses Web UI | CLI `--web` → non-empty saved bind → default (`127.0.0.1:6380`, `Pandora-PPA` `127.0.0.1:6381`) |
| `Headless` | `--headless` | **ON** | **Rejected** (CLI error) | CLI `--web` → non-empty saved bind → default |
| `Service` | `--run-service` | **ON** | **Rejected** (CLI error) | CLI `--web` → non-empty saved bind → default |
| `Tui` | `--tui` / `tui` | **ON** | Opts out (`enabled = false`) | CLI `--web` → non-empty saved bind → default |

#### Phase 2 `pandora-tui` architecture

Phase 1 unified CLI parsing and Web UI launch defaults across all four binaries. Phase 2 implements the shared [`crates/pandora-tui`](crates/pandora-tui/src/lib.rs) (`ratatui` + `crossterm`) library and wires `--tui` across every Pandora binary (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A` via [`tui_runner.rs`](crates/pandora-gui/src/tui_runner.rs), and `Pandora-PPA` via [`ppa_cli_tui.rs`](crates/pandora-gui/src/characterization/ppa_cli_tui.rs)) so all four applications run interactively over SSH or a local terminal with zero X11/Wayland/OpenGL dependency:

- **Shared widgets & multi-tab shell (`crates/pandora-tui/src/`)**: Matched readout decks (`readouts.rs`), O(viewport) virtualized tables consuming `pandora_datavisualization::Cell` (`table.rs`), uncapped tail-follow scrollable log panes (`logs.rs`), deterministic live sparklines (`sparkline.rs`), and a unified multi-tab shell (`shell.rs`) with `[Esc]` / `Ctrl+E` Emergency Standby bindings.
- **Shared engine & state boundary**: `pandora-tui` consumes the same `EngineChannels` / `SharedWebSnapshot` (metrology apps) and `PpaRuntime` / `SharedPpaState` (PPA) state mirrors and command dispatchers as the Desktop GUI and embedded Web UI, preserving `HardwareStateCertainty`, `control_seq` safety, and immediate Emergency Standby (`STBY` / `OFF`) hotkeys.
- **Concurrent Web UI by default**: Entering `LaunchMode::Tui` starts both the terminal UI and the embedded HTTP/JSON Web UI (`resolve_web_launch_policy(LaunchMode::Tui, ...)`), with `--no-web` providing a clean opt-out for air-gapped or local-only SSH sessions.

## 6. Transport backends and shared-gateway multiplexing

| Backend | Default / Option | Implementation notes |
| :--- | :--- | :--- |
| Host VISA (`Visa`) | Default (`GPIB0::4::INSTR`, `GPIB0::22::INSTR`) | Loads system `visa64.dll` (Windows, with worker-thread COM initialization) or `libvisa` (Linux/macOS) at runtime using portable `std::ffi::c_char` FFI boundaries. Uses strict `EOI`-only reads on the 5700A/5720A/5730A for multi-line blocks (`CAL_CLST?`, `FATALITY?`), and enables `LF` (`0x0A`) plus `EOI` termination on the HP 3458A so cold power-on replies (`END OFF`) never stall waiting for `EOI`. |
| Prologix Ethernet (`PrologixEthernet`) | TCP option (`host:1234`, `pad`, optional `sad`) | Direct TCP client for Prologix GPIB-ETHERNET controllers. Enforces `++mode 1`, `++auto 0`, `++eoi 1`, `++eos 3`, `++eot_enable 1`, `++eot_char 4`, and `++spoll`. |
| Prologix USB (`PrologixUsb`) | Serial option (`COMx`, baud, `pad`, optional `sad`) | Direct serial client (`serialport`) using the same `++auto 0` and EOI framing for Prologix GPIB-USB and AR488 adapters. |
| VXI-11 LAN (`Vxi11Lan`) | LAN option (`host`, `gpib0`, `pad`) | Pure-Rust ONC-RPC / VXI-11 client for Keysight E5810A/B and HP E2050A gateways without local VISA registration; checks `reason & 0x04` (EOI). |
| LXI Raw TCP (`LxiRaw`) | LAN option (`192.0.2.10:5025`, `lf` / `crlf`) | Pure-Rust raw TCP SCPI socket client (`std::net::TcpStream`, default port `5025`, CLI `lxi-raw:<HOST>[:PORT]`) for LAN-attached LXI instruments without Host VISA; enforces `check_gate`, bounded reads, and `desync_suspected` on timeout or peer drop. |
| LXI VXI-11 Direct (`LxiVxi11`) | LAN option (`192.0.2.10`, `inst0`) | Pure-Rust ONC-RPC / VXI-11 direct instrument client (`CREATE_LINK` with raw device name `"inst0"` instead of `gpib0,<pad>`, CLI `lxi-vxi11:<HOST>[:DEVICE]`) without Host VISA. |
| Virtual Bench (`Simulated`) | Offline option | Built-in Rust behavioral model (`Sim5720A`, `SimDatron`, `Sim3458A`, `Sim5790A`) with pre-trim range offsets, `1/sqrt(NPLC)` 3458A noise, configurable drift/outliers, A/B constant banks, and `TW1`..`TW60` multipliers. |

Physical Prologix Ethernet controllers accept one TCP client at a time, and USB serial ports allow one open handle. `SharedPrologixPool` multiplexes instruments over a single connection behind a mutex when they share `(host, port)` or serial port, logging `BusDirection::AddrSwitch` (`++addr`) on target transitions. If any query times out, the session sets `desync_suspected = true` and refuses subsequent reads until `device_clear()` resynchronizes the bus.

### 6.1 HP 3458A startup and HPL bus quirks

Unlike IEEE-488.2 SCPI instruments, the HP 3458A speaks HPL (`ID?` rather than `*IDN?`), powers on with `END OFF` (`CR LF` without `EOI`), and immediately free-runs continuous `DCV` conversions (`TARM AUTO`, `TRIG AUTO`, `NPLC 10`). Before issuing any query, `Hp3458ADriver` sends a Selected Device Clear (`viClear` / `++clr`), enables `END ALWAYS`, holds the trigger arm (`TARM HOLD`), and sets `OFORMAT ASCII` and `QFORMAT NORM`. During `ID?`, the driver skips up to three completed numeric readings that finished integrating just before `TARM HOLD` took effect, and restores `TARM AUTO` (and `DISP ON` if display blanking was enabled) when closing healthy sessions. `PRESET NORM` resets `END` and arms `TRIG SYN`, so metrology initialization re-applies `END ALWAYS` and `TARM HOLD` immediately after `PRESET NORM`.

## 7. Calibration backup and diff model

### 7.1 Fluke 5700A / 5720A / 5730A constant organization

- Setup parameters and calibration dates: `ZERO_DATE`, `ALL_DATE`, `WB_FLAT_DATE`, `5725_DATE`, `CAL_INTV`, and configuration flags.
- Mainframe, Wideband, and 5725A constants: stored in atomic A/B EEPROM bank pairs (`CAL` active bank and `PREVIOUS` prior bank, swapped by `CAL_STORE`). External artifact references are stored in `A6FJ` (`10 V`), `A6FK` (`10 kΩ`), and `A6FL` (`1 Ω`).
- Per-range multipliers (`TW1`..`TW60`): 60 range-adjustment multipliers (nominal `1.0`) updated in place by `CAL_RNG ... STORE`. Because both `CAL_STORE` and `FORMAT RNG` reset `TW1`..`TW60` to `1.0`, Pandora captures a verified backup before any adjustment or bank commit.

### 7.2 Backup and restore tiers

1. **Standard GPIB backup (`.cal5700.json`)**: Reads `CAL_CLST? CAL`, `CAL_CLST? PREV`, `CAL_SLST? CAL`, `CAL_DATE? CAL`, `CAL_DATE? ZERO`, `CAL_TEMP? CAL`, `CAL_INTV?`, `CAL_CONF?`, `*OPT?`, and `*IDN?`, and records a canonical SHA-256 digest.
2. **HP 3458A backup (`.3458a.json` and optional `.u132.bin`)**: Reads all 253 `CAL?` constants, `CALNUM?`, `TEMP?`, and `OPT?`, plus an optional read-only 2 KB `MREAD` dump of `U132` calibration NVRAM (extracting the 68000 upper data byte `(word >> 8) & 0xFF`). CalRAM write is available only behind the CalRAM write unlock gate (explicit operator authorization): before writing, the current `U132` image is read and saved automatically as a timestamped `.bin` backup (a failed backup prevents the write), and after writing, the whole image is read back and compared, with any mismatch reported as an error naming the first differing offset and the backup path.

## 8. Metrology safeguards and platform qualification

| Safeguard | Implementation |
| :--- | :--- |
| Full `1.0x` settling | Enforces full published settling times (up to 20 s on high-voltage and high-resistance ranges) with live UI countdowns. |
| Lead-wiring and `ACAL` gates | Verifies `STBY` and waits for unique-ID operator confirmation at every `WiringGroup` change; flags 3458A `ACAL` when `\|ΔT\| >= 1.0 °C`. |
| Surgical range trimming | Never sends `FORMAT RNG` implicitly; per-function or per-range runs update only the selected `TW` constants after saving a backup. |
| 3458A `1.05 A` terminal protection | Enforces the HP 3458A `1.05 A` direct-input ceiling and scales external current-shunt voltage readings (`V / R_shunt`) above `1 A`. |

### 8.1 Portability and release targets

Release qualification records build, simulator, desktop UI, headless web, and physical transport status separately per platform:

| Platform | Rust target | Release status / plan |
| :--- | :--- | :--- |
| Windows x64 | `x86_64-pc-windows-msvc` | **Shipped** — static MSVC CRT, optional VISA runtime. |
| Linux x64 | `x86_64-unknown-linux-gnu` | **Shipped** — base glibc linkage verified; document minimum distribution baseline. |
| macOS Apple Silicon | `aarch64-apple-darwin` | **Shipped** — system frameworks only, ad-hoc signed (`CODE_SIGNING_POLICY.md`). |
| Linux ARM64 (incl. Raspberry Pi OS 64-bit Desktop & Lite) | `aarch64-unknown-linux-gnu` | **Built** — release assets `*-linux-arm64` are built and tested on a native ARM64 runner (glibc 2.35 baseline); the VISA FFI uses portable `c_char` and the updater maps the assets. Pi 4/5 Ethernet + headless web validation on real hardware is still to be done. |
| Intel macOS | `x86_64-apple-darwin` | **Optional** — add native asset & updater mapping when requested and verified. |
| Windows ARM64 | `aarch64-pc-windows-msvc` | **Optional** — add native build & static CRT target config; qualify vendor VISA separately. |
| 32-bit systems (Raspberry Pi OS 32-bit & legacy 32-bit PCs) | `armv7-unknown-linux-gnueabihf`, `i686-pc-windows-msvc`, `i686-unknown-linux-gnu` | **Built** — required for legacy 32-bit-only Raspberry Pi and older PC hosts. Release assets `*-linux-armhf`, `*-windows-i386.exe` and `*-linux-i386` are cross-built on 64-bit runners; the two x86 builds run the test suite as 32-bit code and the ARMv7 build is smoke-checked under emulation (Linux builds: glibc 2.35 baseline). ARMv6 boards (Raspberry Pi 1 / Zero) are not covered. Validation on real 32-bit hardware, and with a 32-bit vendor VISA, is still to be done. |

### 8.2 Engineering alignment sequence

Architectural alignment proceeds in verifiable stages:

| Stage | Goal & acceptance evidence |
| :--- | :--- |
| **A. Preserve current behavior** | Document parameter limits; add regression reproductions for narrow-header overlap, inactive reference connection, and interrupted runs. |
| **B. Endpoint isolation** | Unused endpoints receive zero traffic (covered by the stage A regression tests). The cross-process device lock and alias conflict detection first planned here were dropped: an instrument is set up for one application at a time. |
| **C. Data integrity & records** | Unify the common measurement record (planned vs observed resistance, per-row units, uncapped per-session journal, clean reconnect/gap handling). |
| **D. Operator shell, instrument reuse & visualization** | Single `Panels` toggle, reserved command bar, Novice mode, clean buttonless table selection, linked graph ↔ table selection, embedded offline per-family instrument docs, and `3458A` `Adjustment` / `Service` workspaces. |
| **E. Deployment & portability** | Opt-in web server off by default, offline help without HTTP listener, `cal5700-*` → `pandora-*` crate rename, Linux ARM64 `c_char` fix, and full platform/updater qualification. |
| **F. Model-specific hardware qualification** | Reproduce and qualify model-specific protocol items (`Datron` `FxRx=` + `RS1`/`RS3` wiring, `57xx` `1100 V` zero, `10 MΩ`/`19 MΩ` 4W, `DIAGFLT CONT` + `5725A`, `5790A` `1 mV @ 700 kHz` & keep-alive policy) against references and bench evidence. |
