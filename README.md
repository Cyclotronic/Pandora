<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/branding/color/horizontal-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/branding/color/horizontal-light.svg" />
  <img alt="Pandora" src="assets/branding/color/horizontal-light.svg" height="64" />
</picture>

# Pandora (`0.6.x`)

MIT-licensed Rust desktop, terminal (`--tui`), and headless web electrical
metrology suite. The `0.6.x` (`main`) release line publishes two standalone
applications (with `Pandora-Gateway` also available as a workspace source target):

- `Pandora - 3458A Stability Lab` (`Pandora-3458A`): continuous multi-unit HP,
  Agilent, and Keysight 3458A `CAL? 72` and `U180` stability, full
  `CAL? 1,1..253,1` constant snapshots, temperature coefficient, short-term
  noise, `NPLC` aperture linearity, external log ingestion, and `2x2` per-unit
  stability lab.
- `Pandora Parametric Analyzer` (`Pandora-PPA`): source-measure unit I-V sweeps,
  temperature-controlled TEC/airbath sweeps with `teckit`/`tckit`-compatible TC
  analysis, device characterization with Keithley 2400 Series, 2600 Series, and
  237 SMUs (up to four stacked units), virtual channel mapping, and PDF/DSV/CSV
  export.

> **Calibrator applications (`0.7.x`):** Fluke `5700A` / `5720A` / `5730A` and
> Datron / Wavetek `4708` / `4808` calibration workflows are unified in
> **`Pandora-Calibration`** on the `0.7.x` (`release/0.7.x`) release line.

See [PANDORA.md](PANDORA.md) for the story behind the name (and the Greek and
Ukrainian folklore of lifting the lid on the seventh and eighth digits).

> **Credits:** Special thanks to the awesome team at
> [instock901.com](http://instock901.com/) and a huge shoutout to **BCC** —
> Pandora would not exist without them.

Prebuilt Windows (`x86-64`, `i386`) and Linux (`x86-64`, `arm64`, `i386`,
`armhf`) standalone binaries with `.sha256` checksums are published on the
[GitHub Releases](https://github.com/Cyclotronic/Pandora/releases) page.

## The tools and where they live

On `0.6.x` (`main`), `crates/pandora-gui` publishes two self-contained
single-file executables (with all help guides, vector diagrams, web UI assets,
and service installers compiled in) so long-running 3458A stability studies and
SMU parametric characterization stay cleanly separated in their own windows and
configuration files (`Pandora-Gateway` is also built in the workspace for
GPIB/LXI gateway diagnostics):

| Tool | Windows binary | Linux / macOS binary | Published release asset names | State file | Default headless `--web` bind | Scope |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `Pandora - 3458A Stability Lab` | `target\release\Pandora-3458A.exe` | `target/release/Pandora-3458A` | `Pandora-3458A-windows-amd64.exe`, `Pandora-3458A-linux-amd64`, `Pandora-3458A-linux-arm64` (plus 32-bit `i386`, `armhf`) | `Pandora-3458A.local.json` | `0.0.0.0:6380` (no PIN by default) | Multi-unit HP, Agilent, and Keysight 3458A parallel `ACAL`, `CAL? 1..253` `.dsv` dumps, `2x2` stability charts, LTZ1000 step rescaling, log import, `--tui`, and OS service |
| `Pandora Parametric Analyzer` | `target\release\Pandora-PPA.exe` | `target/release/Pandora-PPA` | `Pandora-PPA-windows-amd64.exe`, `Pandora-PPA-linux-amd64`, `Pandora-PPA-linux-arm64` (plus 32-bit `i386`, `armhf`) | `Pandora-PPA.local.json` | `0.0.0.0:6381` (no PIN by default) | Keithley 2400/2600/237 SMU I-V sweeps, stacked multi-SMU channel mapping, thermal TEC/airbath sweeps & TC analysis, `--tui`, CLI scripting, PDF/DSV/CSV export, and OS service |

Compiled executables live strictly under `target/release/` (never in the
repository root). Existing `3458aStudy.local.json` configuration files are
migrated automatically on first launch. Because Windows `.exe` binaries and
Linux ELF binaries do not share extensions, prebuilt Windows x86-64 and Linux
x86-64 binaries can sit side by side in `target/release/` on a shared workspace
drive. When multiple tools run simultaneously on the same machine, each binds
its default port or automatically steps across `6380..=6389` (showing its live
clickable URL in the top bar).

### 1. `Pandora - 3458A Stability Lab` (`Pandora-3458A`)

![Pandora 3458A Multi-Unit Stacked Drift Monitor](docs/screenshots/cal72_monitor_dark.png)

![Pandora 3458A Per-Unit Deep Stability Analyzer](docs/screenshots/cal72_deep_analyzer_dark.png)

### 2. `Pandora Parametric Analyzer` (`Pandora-PPA`)

`Pandora-PPA` drives Keithley 2400 Series, 2600 Series, and 237 SMUs (up to
four stacked units), Keithley 2510 and Arroyo 5300 TEC controllers, and Fluke
1529 reference thermometers for I-V device characterization, host-calculated
software-slope thermal sweeps, and `teckit`/`tckit`-compatible TC analysis in
desktop GUI, interactive `--tui`, headless `--web`, and CLI modes.

The [desktop design language](DESIGN.md#desktop-design-language) describes the
layout, plotting conventions, and visual review criteria shared across the
suite.

## Selecting measurements and copying tables

Click a value to activate its plot point and select one cell. Drag for a
rectangular block, or drag in the first column for whole rows. Ctrl-click
(Cmd-click on macOS) toggles individual rows. Shift extends the current
selection. Right-click for cell and row actions, or use F2 to select part of a
value.

| Action | Windows / Linux | macOS |
|---|---|---|
| Copy displayed selection without headers | Ctrl+C | Cmd+C |
| Copy with headers | Ctrl+Shift+H | Cmd+Shift+H |
| Copy Data with numeric values and units | Ctrl+Shift+D | Cmd+Shift+D |
| Select the visible dataset | Ctrl+A | Cmd+A |
| Select the current row | Shift+Space | Shift+Space |

Use **Copy Data** for calculations. It uses stored values, so it can include
more decimal places than the display. Mixed units appear in a companion column.
Spreadsheets can still round long numbers or apply regional number formats. In
pandas, use `read_clipboard(sep="\t")` with headers or add `header=None` without
headers.

The I/O stream and activity log retain session history in memory until cleared.
Memory use grows with the session. Use session recording for an on-disk trace.
Review diagnostics for identifying information before sharing them.

## Running on Windows, macOS, and Linux

### Windows (PowerShell)

Compiled Windows binaries (`target\release\Pandora-3458A.exe` and
`target\release\Pandora-PPA.exe`) statically link the C runtime (`+crt-static`)
and require no installer or Visual C++ Redistributable:

```powershell
# Launch desktop GUIs (Obsidian Dark default)
.\target\release\Pandora-3458A.exe
.\target\release\Pandora-PPA.exe

# Launch with the built-in Virtual Bench
.\target\release\Pandora-3458A.exe --sim
.\target\release\Pandora-PPA.exe --sim

# Launch the interactive terminal interface (--tui) with LAN Web UI live
.\target\release\Pandora-3458A.exe --tui --sim
.\target\release\Pandora-PPA.exe --tui --sim

# Archive prior logs to archive_<UTC>\ and start a clean Day-0 session
.\target\release\Pandora-3458A.exe --fresh-session

# Install & start as a Windows Service (optional: run --set-pin <PIN> to require a Control PIN)
.\target\release\Pandora-3458A.exe --install-service --web 0.0.0.0:6380
.\target\release\Pandora-3458A.exe --start-service
.\target\release\Pandora-3458A.exe --service-status
```

### macOS Apple Silicon ARM64 (`zsh` / `bash`)

Source builds on macOS ARM64 (`MACOSX_DEPLOYMENT_TARGET=11.0`) statically link
all Rust, TLS (`rustls`), PDF, GUM Monte Carlo, and UI assets into a single
executable referencing only built-in Apple macOS frameworks (`AppKit`,
`CoreFoundation`, `CoreGraphics`, `IOKit`, `OpenGL`, `libSystem.B.dylib`). No
Homebrew packages, Python packages, or VISA libraries are required to launch:

```sh
# Launch desktop GUIs (or add --sim for Virtual Bench)
./target/release/Pandora-3458A
./target/release/Pandora-PPA

# Run as a headless Web UI daemon or install as a macOS launchd LaunchAgent (optional: --set-pin <PIN>)
./target/release/Pandora-3458A --install-service --web 0.0.0.0:6380
./target/release/Pandora-3458A --service-status
```

### Linux and Raspberry Pi (`sh` / `bash`)

Prebuilt Linux release binaries (`*-linux-amd64`, `*-linux-arm64`, `*-linux-i386`,
and `*-linux-armhf`) are built with `cargo-zigbuild` pinned to **`glibc 2.28+`**
and link only base runtime libraries (`libc.so.6`, `libm.so.6`, `libgcc_s.so.1`,
and `ld-linux*`). X11, Wayland, OpenGL, and Host VISA (`libvisa.so`) are loaded
dynamically at runtime via `dlopen()`, so `--headless`, `--tui`, `--smoke`, and
`Pandora-PPA` CLI modes run on minimal Linux servers and Raspberry Pi SBCs with
zero GUI packages installed.

| Linux Distribution Family | Verified Minimum Baseline (`glibc 2.28+`) |
| :--- | :--- |
| Ubuntu LTS | `20.04` (`2.31`), `22.04` (`2.35`), `24.04` (`2.39`), `26.04` (`2.43`) |
| Debian | `10` Buster (`2.28`), `11` Bullseye (`2.31`), `12` Bookworm (`2.36`), `13` Trixie (`2.41`) |
| Raspberry Pi OS (64-bit `arm64` & 32-bit `armhf`) | Bullseye (`2.31`), Bookworm (`2.36`), Trixie (`2.41`) |
| RHEL / Rocky / AlmaLinux | `8` (`2.28`), `9` (`2.34`), `10` (`2.39`) |

```sh
chmod +x ./target/release/Pandora-3458A ./target/release/Pandora-PPA

# Launch desktop GUIs (X11 or Wayland)
./target/release/Pandora-3458A
./target/release/Pandora-PPA

# Run as a lightweight headless daemon (< 15 MB RSS, listens on 0.0.0.0:6380 / 6381 by default)
./target/release/Pandora-3458A --headless
./target/release/Pandora-PPA --headless

# Generate Linux systemd unit files or install & enable directly
./target/release/Pandora-3458A --write-systemd ./pandora-3458a.service --web 0.0.0.0:6380
./target/release/Pandora-3458A --install-service --web 0.0.0.0:6380
```

For Prologix GPIB-USB or AR488 serial adapters on Linux (`/dev/ttyUSB0` or
`/dev/ttyACM0`), ensure the user belongs to the `dialout` (Debian/Ubuntu/Pi OS)
or `uucp` (Arch) group (`sudo usermod -aG dialout "$USER"`).

### Command-line options

`Pandora-3458A` and `Pandora-PPA` share the core runtime flags:

| Option | Behavior |
| :--- | :--- |
| `--sim` | Start connected to the built-in Virtual Bench simulator |
| `--fullscreen` | Launch desktop GUI in Full Screen mode (tap `Exit Full Screen (Esc)` in the top bar or press `Esc` / `F11` to exit) |
| `--fresh-session` | Move prior session logs into `archive_<UTC>/` and start a clean Day-0 session |
| `--tui` | Launch the interactive terminal user interface (with embedded Web UI on `0.0.0.0:6380` / `6381` unless `--no-web` is passed) |
| `--no-web` | Disable the embedded HTTP Web UI when running `--tui` |
| `--web [ADDR:PORT]` | Bind address and port for the embedded HTTP/1.1 + JSON web console (defaults to `0.0.0.0:6380` for `Pandora-3458A` and `0.0.0.0:6381` for `Pandora-PPA` in `--headless` / `--tui`) |
| `--headless` | Run without a desktop window or OpenGL context and serve the web interface until stopped |
| `--run-service` | Windows Service Control Manager (`SCM`) worker entrypoint |
| `--install-service` | Install background OS service (`Windows Service` or Linux `systemd` unit) |
| `--uninstall-service` | Stop and remove background OS service |
| `--start-service` | Start installed background OS service |
| `--stop-service` | Stop installed background OS service |
| `--service-status` | Query live status of the background OS service |
| `--write-systemd <PATH>` | Write a Linux `systemd` `.service` unit file to `<PATH>` and exit |
| `--config <PATH>` | Read and persist configuration/session state using `<PATH>` instead of `Pandora-3458A.local.json` or `Pandora-PPA.local.json` |
| `--set-pin <PIN>` | Save an optional salted `SHA-256` Web Control PIN into the active config store (off by default) |
| `--clear-pin` | Clear any saved Web Control PIN from the active config store |
| `--mcp` | Run the built-in Model Context Protocol (`MCP`) JSON-RPC 2.0 server over `stdin`/`stdout` (standalone engine by default) |
| `--attach [URL]` | With `--mcp`: bridge `stdio` MCP requests to a live desktop GUI or headless daemon (`POST /mcp`, default `http://127.0.0.1:6380`) |
| `--pin <PIN>` | With `--mcp --attach`: supply the configured Web Control PIN (`X-Pandora-Pin`) for authenticated MCP tool calls |
| `--smoke` | Run the headless Dark/Light UI, modal, and metrology verification self-test and exit |
| `--capture-screenshots <DIR>` | Render the automated Dark/Light UI screenshot tour to `<DIR>` and exit |
| `-h`, `--help` | Print command-line usage |

## Embedded web interface, clickable URLs, and OS services

Each binary embeds a zero-dependency pure-Rust HTTP/1.1 + JSON web server,
printable help manual (`/help`), and background OS service controller
(`crates/pandora-gui/src/web_server.rs` and `service_manager.rs`). No external
files, Node.js runtime, or reverse proxy are required when distributing the
single binary.

### Configuring localhost vs all interfaces, port, and optional Control PIN

1. In `--headless` and `--tui` modes, the embedded web server listens on all
   interfaces by default (`0.0.0.0:6380` for `Pandora-3458A`, `0.0.0.0:6381` for
   `Pandora-PPA`) with no Control PIN set, and prints the reachable LAN URL
   (`http://<lan-ip>:<port>`). In desktop GUI mode, the web server can be
   toggled or configured from the `Web & OS Service` tab.
2. Open the `Web & OS Service` tab in the left rail (step `5` in
   `Pandora-3458A`) to switch between `All IPs / Interfaces (0.0.0.0)`,
   `Localhost Only (127.0.0.1)`, or a specific interface IP, change the TCP
   port, and optionally enable or disable a Control PIN.
3. From the same `Web & OS Service` tab (or via `--install-service`,
   `--start-service`, `--stop-service`, `--uninstall-service`, and
   `--write-systemd`), `Pandora-3458A` can be installed and controlled as a
   native Windows Service (`Pandora3458aService`) or a Linux `systemd` service
   (`pandora-3458a.service`).

### Browser capabilities and HTTP endpoints

- Live instrument readouts, phase progress, settling countdowns, recent GPIB
  activity log, and operator gate prompts (`GET /api/state`,
  `POST /api/gate/resolve`).
- Interactive multi-slot `Pandora-3458A` `CAL? 72` drift, temperature, and noise
  charts, remote `Start` / `Stop` / `Poll Now` controls (`POST /api/cal72/start`,
  `POST /api/cal72/stop`, `POST /api/cal72/poll-now`), external log upload for
  WinGPIB, `3458a_diag`, xDevs `X18`, and TestController files
  (`POST /api/cal72/import`), and one-click per-slot CSV download
  (`GET /api/csv/<slot_index>`).
- Per-unit Deep Stability Analyzer slicing (`POST /api/deep`) supporting
  warm-up skip windows (`6 h`, `12 h`, `24 h`), trailing windows (`24 h`, `7 d`,
  `10 d`), custom `[start, end]` day ranges, baseline re-zeroing, and
  iso-thermal same-`TEMP?` record matching.
- Non-destructive `New Fresh Session` reset (`POST /api/session/reset`) and
  portable JSON configuration download (`GET /api/config/export`).

### Control PIN and Emergency Standby safety model

- As installed, no Control PIN is set: browser state and control routes work
  without sign-in, and the server may listen on loopback (`127.0.0.1`) or
  beyond the local machine (`0.0.0.0`) without a PIN. Note that when listening
  on a LAN address with no PIN, any host that can reach the port can start a
  run or change instrument outputs.
- An optional Control PIN can be enabled via `--set-pin <PIN>` or inside
  `Web & OS Service` (stored only as a salted `SHA-256` digest), and removed
  again with `Disable PIN` or `--clear-pin`.
- Once a Control PIN is configured, every state and control route refuses
  requests without a valid session token (`401`) obtained via `POST /api/auth`
  (returning an `X-Pandora-Token` session header; the legacy name
  `X-Cal5700-Token` is still accepted).
- Every control request (start, poll-now, bench connect/disconnect, session
  reset, gate resolution) must also carry the command sequence last seen in
  `/api/state` (`control_seq`) in an `X-Pandora-Seq` header. A stale or replayed
  request is refused with `409` "This tab is out of date — reload". Stop,
  Emergency Standby, and gate abort are always accepted. MCP
  `pandora_resolve_operator_gate` requires `gate_id`.
- Physical Emergency Standby (`POST /api/emergency-standby`) is never gated by
  the PIN so any viewer can immediately drop energized instruments to standby.

## Built-in Model Context Protocol (MCP) server

`Pandora-3458A` includes a built-in Model Context Protocol (`MCP`) JSON-RPC 2.0
server (`pandora_core::mcp`) with no external wrapper scripts or Python
dependencies:

1. **Standalone `stdio` mode (`--mcp`)** — spawns the metrology engine directly
   in-process (supporting both newline-delimited JSON and `Content-Length:`
   framing) and drops all instruments to safe standby on EOF:
   ```json
   {
     "mcpServers": {
       "pandora-3458a": {
         "command": "Pandora-3458A",
         "args": ["--mcp"]
       }
     }
   }
   ```
   Add `"--sim"` to `"args"` to exercise workflows against the built-in Virtual
   Bench.
2. **Live-GUI / daemon attach mode (`--mcp --attach`)** — bridges `stdio` MCP
   clients directly to an already-open desktop window or headless daemon over
   `POST /mcp` (`http://127.0.0.1:6380/mcp` by default; pass `--pin <PIN>` if a
   Control PIN is configured):
   ```json
   {
     "mcpServers": {
       "pandora-live": {
         "command": "Pandora-3458A",
         "args": ["--mcp", "--attach", "http://127.0.0.1:6380"]
       }
     }
   }
   ```

All MCP tools report explicit hardware state certainty (`verified`, `unknown`,
`local_control_unknown`), enforce `WriteGateMode::ReadOnly` on manual queries
(`pandora_manual_readonly_query`), keep non-volatile calibration memory locked,
and expose `pandora_emergency_standby` and `pandora_release_to_local` without
PIN gating.

## Sessions, persistence, and portable config bundles

On startup, each tool checks its configured storage directory for prior logs and
saved state (`Pandora-3458A.local.json` or `Pandora-PPA.local.json`, all
gitignored; legacy `3458aStudy.local.json` files migrate automatically):

- `Resume Session` restores saved bench endpoints, schedules, and historical
  readings, appending new `CAL? 72` cycles to the active CSV logs so multi-day
  runs survive application restarts and OS reboots.
- `New Fresh Session` (`Session` menu, top-bar `New Fresh Session...` button, or
  `--fresh-session`) verifies that every prior CSV log or completed result table
  moves cleanly into a timestamped `archive_<UTC>/` subdirectory before
  resetting active plots and statistics to Day `0.00`. If a CSV file is held
  open by another program, the reset aborts without clearing memory so old and
  new runs never merge silently.
- `Configuration -> Export Config Bundle` writes a portable JSON file
  (`Pandora-3458A-bench.config.json`) containing gateway addresses, 3458A slot
  definitions, polling intervals, named presets, theme defaults, and storage
  paths (with Web PIN hashes and 3458A security codes redacted for safe sharing)
  so a setup configured on a desktop PC can be copied directly to a headless
  Linux host (`--config`).

## Project layout

- [`crates/pandora-transport/`](crates/pandora-transport/) provides the Host
  VISA dynamic loader (`visa64.dll` / `libvisa`), shared-socket Prologix
  Ethernet and USB sessions (`++auto 0`, `++eot_enable 1`), a pure-Rust VXI-11
  LAN client (`gpib0,<pad>`), LXI raw TCP SCPI sockets, an in-memory simulated
  bench (`SimBench`), the command write gate (`WriteGateMode`), and `.jsonl` bus
  journaling.
- [`crates/pandora-instruments/`](crates/pandora-instruments/) implements typed
  drivers for the HP 3458A (`Hp3458ADriver` in native HPL syntax), Keithley
  2400/2600/237 SMUs, Keithley 2510 and Arroyo 5300 TEC controllers, Fluke 1529
  reference thermometers, calibrator instrument libraries, and TCP port `10001`
  lab THP environmental sensors (`ThpSensorClient`, `READ?3` / `READ?1`).
- [`crates/pandora-core/`](crates/pandora-core/) runs the background 3458A
  `CAL? 72` monitor worker, thermal sweep and TC analysis engine, deep
  windowed/iso-thermal stability analysis, salted `SHA-256` Web PIN
  verification, `SHA-256` calibration backup/diff (`vault`), and ISO/IEC 17025
  vector PDF/CSV/DSV/JSON exporters.
- [`crates/pandora-gui/`](crates/pandora-gui/) provides the `eframe` / `egui`
  desktop console, `--tui` runner, and the embedded zero-dependency HTTP/1.1 +
  JSON web server for `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway`
  (`target/release/{Pandora-3458A,Pandora-PPA,Pandora-Gateway}`, or `.exe` on
  Windows).

See the [Pandora design principles](docs/architecture/design-principles.md) for
the direction of the suite and [DESIGN.md](DESIGN.md) for the thread,
safety-gate, and storage design,
[docs/architecture/README.md](docs/architecture/README.md) (and the editable
Draw.io diagram [pandora-architecture.drawio](docs/architecture/pandora-architecture.drawio))
for the workspace module map and data vs parameter pathways,
[docs/PPS-SPEC.md](docs/PPS-SPEC.md) for the `Pandora Protocol Script` (`*.pps`
spells) specification,
[the command index](docs/commands/README.md) for IEEE-488, HPL, R2D2, and THP,
and
[docs/HP3458A-U180-CAL72-MONITORING.md](docs/HP3458A-U180-CAL72-MONITORING.md)
for the 3458A `U180` drift, temperature-coefficient, noise, and aperture
linearity methodology.

## Capabilities

- Obsidian Dark default theme and a complete High-Contrast Light theme
  (matching top bar, instrument bezels, and charts), `75%` to `225%` global UI
  scaling via `Ctrl + Mouse Wheel` (or top-bar `%` preset button), one-click
  IEEE-488 return-to-local (`GTL` / `++loc` / `DEVICE_LOCAL`) disconnect, and
  an `Esc` / Emergency Standby control.
- Dedicated standalone workspaces in `Pandora-3458A` (`1. Stacked Monitor`,
  `2. Meters & Schedule`, `3. Tempco & CSV Logs`, `4. I/O Stream Log`, and
  `5. Web & OS Service`) and `Pandora-PPA` (SMU sweep, stacked multi-unit
  channel mapping, thermal sweep & TC analysis, live plots, and export).
- Top-bar `Configuration` menu supporting live System, Web, and PIN settings,
  one-click `Save Configuration Now`, and portable JSON `Export Config Bundle`
  / `Import Config Bundle` files. Local state is persisted automatically to
  gitignored `Pandora-3458A.local.json` and `Pandora-PPA.local.json` files.
  Compiled version and git revision are displayed in the top bar (and via
  `-V` / `--version`), with an on-demand `About & Check for Updates` dialog on
  both the desktop UI and the embedded web UI (`POST /api/check-updates`).
- Embedded HTTP/1.1 + JSON Web Interface (`0.0.0.0:6380` / `0.0.0.0:6381`
  default in `--headless` and `--tui`, no PIN required by default), pure
  `--headless` daemon mode (`< 15 MB` RAM, no X11, Wayland, or OpenGL required),
  interactive `--tui` terminal interface with live `5:Config` editing, and
  built-in Windows Service (`SCM` `--run-service`) and Linux `systemd`
  (`.service`) installation and control.
- Parallel multi-3458A `ACAL` and full 253-constant stability lab: broadcasts
  `INBUF ON; ACAL ...` across all enabled meters first, waits in parallel with
  `< 250 ms` `STOP ALL` interruptibility, verifies IEEE-488 `STB` bit 4, and
  logs all 253 `U132` calibration constants (`CAL? 1,1` through `CAL? 253,1`),
  with configurable VXI-11 / Prologix / VISA I/O timeouts (`10 s` default) and
  explicit device/gateway/GPIB/PAD error aborts and GPIB monitor columns.
- Per-unit `2x2` Performance Metrics & Tempco Analyzer with searchable selection
  across all 253 calibration constants (`CAL? 1,1..253,1`) plus a dedicated
  `All 253 Constants` directory view, automatic `LTZ1000` (`CAL? 2,1`) and
  `40 kΩ` (`CAL? 1,1`) external-cal step rescaling, external vector legends,
  meter-named chart titles, Y-only mouse-wheel zoom (`Shift+Wheel` for X, hard
  `X >= 0` time-axis clamp), iso-thermal same-`TEMP?` matching, Theil-Sen and
  AR(1)/HAC drift estimators, log-log Allan deviation, and external log
  importers (WinGPIB, `tin-/3458a_diag`, xDevs `X18`, and TestController).
- Built-in pure-Rust virtual bench so every 3458A stability workflow, SMU
  parametric sweep, thermal TC sweep, `--tui` view, and web console feature can
  be exercised without hardware attached.

## Host requirements

All published binaries are built as self-contained single-file executables with
embedded fonts, vector wiring guides, web console assets, pure-Rust TLS
(`rustls`), vector PDF rendering (`printpdf`), and analytical + JCGM 101:2008
Monte Carlo uncertainty engines statically compiled in. Release builds are
verified in CI (`ldd` and PE import checks) to ensure zero external runtime
packages are required to launch or run over LAN, USB-serial, or Virtual Bench:

| Platform | Binary / Architecture | OS Baseline | Required Installed Packages |
| :--- | :--- | :--- | :--- |
| **Windows** | `*-windows-amd64.exe` (`x86_64-pc-windows-msvc`) | Windows 10 or Windows 11 (64-bit) | **None.** MSVC C runtime is statically linked (`+crt-static`); no Visual C++ Redistributable, `.NET`, or Python installation required. Uses built-in Win32 / OpenGL (or WARP over RDP). |
| **Linux / Raspberry Pi** | `*-linux-amd64` (`x86_64-unknown-linux-gnu`) or `*-linux-arm64` (`aarch64-unknown-linux-gnu`, Raspberry Pi 4 / 5 with a 64-bit OS) | `glibc 2.28+` (Ubuntu 20.04+, Debian 10+, Raspberry Pi OS Bullseye+, RHEL/Rocky/Alma 8+) | **None for `--headless` or `--tui`** (links only `libc`, `libm`, `libgcc_s`). Desktop GUI mode loads standard X11/Wayland + Mesa OpenGL (`libGL`) dynamically at runtime. |
| **32-bit systems** | `*-windows-i386.exe` (`i686-pc-windows-msvc`), `*-linux-i386` (`i686-unknown-linux-gnu`), `*-linux-armhf` (`armv7-unknown-linux-gnueabihf`, Raspberry Pi 2 / 3 / 4 with a 32-bit OS) | Windows: 32-bit Windows 10 or newer. Linux: `glibc 2.28+` (Raspberry Pi OS Bullseye 32-bit or newer, Debian 10+). ARMv6 boards (Raspberry Pi 1 / Zero) are not supported. | Same as the 64-bit build for that system. A vendor VISA, if used, must be the 32-bit one. |

### Optional hardware & cross-check add-ons (loaded on demand only)

- **Virtual Bench, VXI-11 LAN (`HP E2050A` / `Agilent E5810A`), Prologix GPIB-Ethernet, and TCP THP sensors**: Work out of the box with **zero** drivers or libraries on Windows, macOS, and Linux.
- **Choosing a LAN transport (VXI-11 / GPIB vs raw TCP SCPI socket)**: A raw TCP SCPI socket (`port 5025`) has no out-of-band IEEE-488.2 Device Clear or Status Byte (`MAV`), so a late reply after a timeout cannot be drained at the transport layer; choose VXI-11 or GPIB when deterministic post-timeout recovery is required.
- **Prologix GPIB-USB / AR488 Serial**: Uses standard OS USB-serial ports (`COMx` on Windows, `/dev/cu.usbserial-*` or `/dev/cu.usbmodem*` on macOS, `/dev/ttyUSBx` or `/dev/ttyACMx` on Linux; no `libudev` dependency).
- **Local PCIe / USB GPIB Cards via Host VISA (`GPIB0::<addr>::INSTR`)**: Dynamically loads (`dlopen`) NI-VISA / Keysight / R&S VISA (`visa64.dll` on Windows, `/Library/Frameworks/VISA.framework/VISA` on macOS, `libvisa.so` on Linux) **only** when a `Host VISA` endpoint is opened. Machines without VISA installed start and run normally.
- **External Sandia SunCAL Cross-Check (`suncalf`)**: Pandora computes GUM analytical + Monte Carlo distributions natively in Rust and exports standalone `.yaml` models with zero Python dependency. Only clicking the optional external Sandia SunCAL report button invokes `suncalf` from `PATH` (`pip install suncal`) if installed.

## Building from source

Rust 1.80 or newer is required on Windows, macOS (`aarch64` or `x86_64`), Linux
`x86-64`, or Linux `ARM64` (Raspberry Pi). On Windows and macOS no third-party C
libraries are needed; on Linux desktop builds, standard X11/Wayland/OpenGL headers
are used:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p pandora-gui --bin Pandora-3458A --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-PPA --locked -- --smoke
cargo build --release --locked -p pandora-gui --bins
```

Cargo writes the compiled release executables to `target/release/Pandora-3458A`,
`target/release/Pandora-PPA`, and `target/release/Pandora-Gateway` (`.exe` on
Windows).

## Credits and acknowledgements

- **[instock901.com](http://instock901.com/)**: Special thanks to the awesome
  team at [instock901.com](http://instock901.com/) with a huge shoutout to
  **BCC** — this project would not exist without them.
- **Technical References ([xDevs.com](https://xdevs.com/))**: Published
  metrology articles, teardowns, `3458A` drift studies, and calibration
  documentation referenced during development (see [PANDORA.md](PANDORA.md)
  for the list of cited articles).

## Project policies

- [Contributing](CONTRIBUTING.md)
- [Privacy](PRIVACY.md)
- [Security](SECURITY.md)
- [Code Signing Policy](CODE_SIGNING_POLICY.md)

## License and independence

This project is licensed under the [MIT License](LICENSE). It is an independent
project and is not affiliated with or endorsed by Fluke, Datron, Wavetek,
Hewlett-Packard, Agilent, Keysight, National Instruments, or Prologix. Product
names are used only to identify compatible hardware.
