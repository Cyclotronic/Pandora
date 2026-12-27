<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/color/horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/branding/color/horizontal-light.svg">
    <img alt="Pandora" src="assets/branding/color/horizontal-light.svg" height="72">
  </picture>
</p>

# Pandora (`0.7.x` — Calibration Suite)

MIT-licensed Rust desktop and headless web electrical metrology suite. The
`0.7.x` (`release/0.7.x`) release line ships the unified calibrator application
(`Pandora-Calibration`, superseding the legacy separate `Pandora-57xx` and
`Pandora-Datron` apps from `0.6.x`), while `Pandora-3458A` and `Pandora-PPA`
continue on the `0.6.x` (`main`) release line:

- `Pandora - Calibration Suite` (`Pandora-Calibration`): unified closed-loop
  range trimming, artifact transfer, multi-point verification (`Service Manual`
  or `3458A 10%/50%/100%` aligned), `CAL_CHK` & Datron `X0..X8` Deep Cal
  Analyzer, DAC linearity and AC flatness sweeps, `SHA-256` calibration EEPROM
  vault, vector PDF certificates, and GPIB bus monitoring for Fluke 5700A,
  5700A/EP, 5720A, and 5730A (plus 5725A, 5790A, 752A) and Datron / Wavetek
  4708, 4808, and 4600 calibrators against multi-vendor reference DMMs (HP
  3458A, Datron 1271/1281/4950, Fluke 8508A, Keithley 2001/2002/2182, HP
  34420A, and Siglent SDM3065X).
- `Pandora - 3458A Stability Lab` (`Pandora-3458A`, shipped on `0.6.x` `main`):
  continuous multi-unit HP, Agilent, and Keysight 3458A `CAL? 72` and `U180`
  stability, full `CAL? 1,1..253,1` constant snapshots, temperature coefficient,
  short-term noise, `NPLC` aperture linearity, external log ingestion, and `2x2`
  per-unit stability lab.
- `Pandora Parametric Analyzer` (`Pandora-PPA`, shipped on `0.6.x` `main`):
  source-measure unit I-V sweeps and device characterization with Keithley 2400
  Series, 2600 Series, and 236/237/238 SMUs, virtual channel mapping, and PDF
  and Excel export.

See [PANDORA.md](PANDORA.md) for the story behind the name (and the Greek and
Ukrainian folklore of lifting the lid on the seventh and eighth digits).

> **Credits:** Special thanks to the awesome team at
> [instock901.com](http://instock901.com/) and a huge shoutout to **BCC** —
> Pandora would not exist without them.

Prebuilt Windows (`x86-64`), macOS (`ARM64` Apple Silicon), and Linux (`x86-64`)
standalone binaries with `.sha256` checksums are published on the
[GitHub Releases](https://github.com/Cyclotronic/Pandora/releases) page.

> [!CAUTION]
> Hardware safety notice for legacy `cal5700` versions `0.2.0` and earlier: if
> you downloaded `57xxCal` (`cal5700`) binaries or source prior to `v0.2.1`,
> replace them with the current
> [`Pandora` release](https://github.com/Cyclotronic/Pandora/releases) before
> running high-voltage ACV or closed-loop range adjustment against a physical HP
> 3458A. Earlier builds included Fluke Service Manual ACV points at `750 V` RMS
> (`1,061 V` peak on `AC1100V`) and `1,000 V` RMS (`1,414 V` peak in `ACV`
> verification), which exceed the HP 3458A `700 V` RMS / `1,000 V` peak input
> rating (`1,200 V` peak non-destructive), and could refuse VXI-11 `STBY` after
> a read timeout. Versions `0.2.1` and newer enforce HP 3458A input envelopes
> across all four crates, verify `FUNC?` and `OUT?` before `OPER`, bound
> closed-loop `INCR` trims to `0.5%`, and guarantee `STBY` transmission after
> timeouts.

## The tools and where they live

`crates/pandora-gui` builds four self-contained single-file executables (with
all help guides, vector diagrams, web UI assets, and service installers compiled
in) so Fluke 57xx calibration, Datron 4708/4808 calibration, and long-running
3458A stability studies stay separated in their own windows and configuration
files:

| Tool | Windows binary | macOS / Linux binary | Release asset names | State file | Default `--web` bind | Scope |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `Pandora - 5700A / 5720A / 5730A Metrology` | `target\release\Pandora-57xx.exe` | `target/release/Pandora-57xx` | `Pandora-57xx-windows-amd64.exe`, `Pandora-57xx-macos-arm64`, `Pandora-57xx-linux-amd64` | `Pandora-57xx.local.json` | `127.0.0.1:6380` (PIN `901`) | Fluke 5700A, 5700A/EP, 5720A, and 5730A calibration, range adjustment, verification, `CAL_CHK` drift history, linearity sweeps, Cal Data Vault, PDF reports, and OS service |
| `Pandora - Datron 4708 / 4808 Metrology` | `target\release\Pandora-Datron.exe` | `target/release/Pandora-Datron` | `Pandora-Datron-windows-amd64.exe`, `Pandora-Datron-macos-arm64`, `Pandora-Datron-linux-amd64` | `Pandora-Datron.local.json` | `127.0.0.1:6380` (PIN `901`) | Datron / Wavetek 4708 and 4808 IEEE-488 verification (`RS1`/`RS2`/`RS3`), Section 8 autocalibration, `X0..X8` store vault, linearity sweeps, PDF reports, and OS service |
| `Pandora - 3458A Stability Lab` | `target\release\Pandora-3458A.exe` | `target/release/Pandora-3458A` | `Pandora-3458A-windows-amd64.exe`, `Pandora-3458A-macos-arm64`, `Pandora-3458A-linux-amd64` | `Pandora-3458A.local.json` | `127.0.0.1:6380` (PIN `901`) | Multi-unit HP, Agilent, and Keysight 3458A parallel `ACAL`, `CAL? 1..253` `.dsv` dumps, `2x2` stability charts, LTZ1000 step rescaling, log import, and OS service |

Compiled executables live strictly under `target/release/` (never in the
repository root). Existing `57xxCal.local.json`, `DatronCal.local.json`, and
`3458aStudy.local.json` configuration files are migrated automatically on first
launch. Because the Windows `.exe` binaries and Linux ELF binaries do
not share extensions, prebuilt Windows x86-64 and Linux x86-64 binaries can sit
side by side in `target/release/` on a shared workspace drive. When multiple tools
run simultaneously on the same machine, the first binds port `6380` and the
others automatically step across `6381..=6389` (showing their live clickable URL
in the top bar).

### 1. `Pandora - 5700A / 5720A / 5730A Metrology` (`Pandora-57xx`)

![Pandora 57xx Tolerance Gauge and Verification Table](docs/screenshots/57xx_cal_dark.png)

![Pandora 57xx Guided Chapter 3 Calibration Workflow](docs/screenshots/57xx_workflow_dark.png)

#### Bench cabling: 5-wire Pentahose and 6-wire Hexahose (`MFC AUX` to `3458A I`)

Instead of moving two banana leads back and forth between voltage, 4-wire
resistance, and current posts, you can connect a 5-conductor low-thermal PTFE
harness (`Pentahose`) or 6-conductor shielded harness (`Hexahose`) between the
Fluke 5700A, 5720A, or 5730A (`MFC`) and the HP 3458A front terminals (`FRONT /
REAR` switch set to `FRONT`):

![57xxCal 5-Wire Pentahose and 6-Wire Hexahose Bench Cabling Guide](docs/screenshots/pentahose_hexahose_wiring.png)

| Conductor | Fluke 5700A / 5720A / 5730A (`MFC`) | HP / Agilent / Keysight 3458A | Harness | Purpose and limit |
| :--- | :--- | :--- | :--- | :--- |
| Wire 1 | `OUTPUT HI` | `INPUT HI` (`V / Ω`) | Pentahose & Hexahose | Voltage and 2W/4W resistance source HI (`±1,000 V` DC, `700 V` RMS AC max) |
| Wire 2 | `OUTPUT LO` | `INPUT LO` | Pentahose & Hexahose | Common return LO for voltage, resistance, and current |
| Wire 3 | `SENSE HI` | `HI SENSE` (`Ω 4W`) | Pentahose & Hexahose | 4-wire Kelvin sense HI (`±200 V` peak rated / `±350 V` peak non-destructive to LO) |
| Wire 4 | `SENSE LO` | `LO SENSE` (`Ω 4W`) | Pentahose & Hexahose | 4-wire Kelvin sense LO (`±200 V` peak rated to LO) |
| Wire 5 | `AUX` (`AUX CURRENT`) | `AMPS` (`I`) | Pentahose & Hexahose | Direct current output up to `1.05 A` (`1 A` fused input; `Pandora-57xx` sets `CUR_POST AUX` and verifies `CUR_POST?`) |
| Wire 6 | `V-GUARD` / `GND` (shield drain at MFC end) | `GUARD` | Hexahose only | Active guard and outer cable shield to cut `10 MΩ` / `100 MΩ` leakage and mains pickup |

Select `5-Wire Pentahose (AUX -> 3458A I)` or `6-Wire Hexahose (+ Guard /
Shield)` under `Test Lead Harness` in `Pandora-57xx` before starting, or pick/switch
your cable setup directly inside the live `Operator Safety Gate` prompt when a
run starts (on both the desktop UI and the `:6380` web UI). Click `Help &
Wiring` in the top bar or inside any safety gate to open the built-in vector
manual right inside the application (no external files required; also served in
printable form at `/help` and documented in
[docs/WIRING-AND-PROCEDURES-HELP.md](docs/WIRING-AND-PROCEDURES-HELP.md)):

- Hands-free `DCV` coverage through `1,000 V`: when `EXTSENSE` is `OFF` on a
  Fluke 57xx (or `S0=` local sense on a Datron 4708/4808), the calibrator
  disconnects its sense terminals internally, so `DCV` sequences run
  continuously through `1,000 V` without unplugging 4-wire sense leads and
  without switching the 3458A away from `DCV`.
- `ACV` steps above `200 V` peak (`200 V` to `600 V` RMS AC): `Pandora-57xx` pauses
  in verified `STBY` before `> 200 V` peak AC steps so you can confirm 2-wire
  high-voltage routing, without ever switching the DMM to another electrical
  function mid-protocol.
- Current above `1.05 A` (`2 A` range): exceeds the 3458A `1 A` fused `AMPS (I)`
  input. Route `MFC AUX` and `OUTPUT LO` through an external 4-terminal current
  shunt (`<= 10 V` burden drop) and connect the shunt potential sense leads to
  `3458A INPUT HI/LO`.

### 2. `Pandora - Datron 4708 / 4808 Metrology` (`Pandora-Datron`)

![Pandora Datron IEEE-488 Workflow and Calibration Store Vault](docs/screenshots/datron_cal_dark.png)

`Pandora-Datron` drives Datron / Wavetek 4708 and 4808 Autocal Multifunction Standards
using their native non-SCPI IEEE-488 ("R2D2") command language (`K0L0Q2=`,
`V3=`/`V2=`/`X8=` identification with `V3=` model verification and never sending
`*IDN?`, `STB` bit 7 illegal-program checks, two-step `O1=` high-voltage
sequencing above `110 V` DC / `75 V` AC, `SHA-256` `X0..X8` calibration store
backups, Section 7 `RS1`/`RS2`/`RS3` verification with ascending current order
and `V0=` cardinal resistance query, Section 8 range-by-range autocalibration
(`W1`, `C0..C5`, `I`), and DAC linearity sweeps).

### 3. `Pandora - 3458A Stability Lab` (`Pandora-3458A`)

![Pandora 3458A Multi-Unit Stacked Drift Monitor](docs/screenshots/cal72_monitor_dark.png)

![Pandora 3458A Per-Unit Deep Stability Analyzer](docs/screenshots/cal72_deep_analyzer_dark.png)

The [desktop design language](DESIGN.md#desktop-design-language) describes the
layout, plotting conventions, and visual review criteria shared across all three
tools.

## Selecting measurements and copying tables

Click a value to activate its plot point and select one cell. Drag for a rectangular block,
or drag in the first column for whole rows. Ctrl-click (Cmd-click on macOS) toggles
individual rows. Shift extends the current selection. Right-click for cell and row
actions, or use F2 to select part of a value.

| Action | Windows / Linux | macOS |
|---|---|---|
| Copy displayed selection without headers | Ctrl+C | Cmd+C |
| Copy with headers | Ctrl+Shift+H | Cmd+Shift+H |
| Copy Data with numeric values and units | Ctrl+Shift+D | Cmd+Shift+D |
| Select the visible dataset | Ctrl+A | Cmd+A |
| Select the current row | Shift+Space | Shift+Space |

Use **Copy Data** for calculations. It uses stored values, so it can include more decimal
places than the display. Mixed units appear in a companion column. Spreadsheets
can still round long numbers or apply regional number formats. In pandas, use
`read_clipboard(sep="\t")` with headers or add `header=None` without headers.

The I/O stream and activity log retain session history in memory until cleared.
Memory use grows with the session. Use session recording for an on-disk trace.
Review diagnostics for identifying information before sharing them.

## Running on Windows, macOS, and Linux

### Windows (PowerShell)

Compiled Windows binaries (`target\release\Pandora-57xx.exe`,
`target\release\Pandora-Datron.exe`, and `target\release\Pandora-3458A.exe`) statically
link the C runtime (`+crt-static`) and require no installer or Visual C++
Redistributable:

```powershell
# Launch desktop GUIs (Obsidian Dark default, local Web UI live on http://127.0.0.1:6380)
.\target\release\Pandora-57xx.exe
.\target\release\Pandora-Datron.exe
.\target\release\Pandora-3458A.exe

# Launch with the built-in Virtual Bench
.\target\release\Pandora-57xx.exe --sim
.\target\release\Pandora-Datron.exe --sim
.\target\release\Pandora-3458A.exe --sim

# Archive prior logs to archive_<UTC>\ and start a clean Day-0 session
.\target\release\Pandora-3458A.exe --fresh-session

# Configure a non-default PIN before binding to 0.0.0.0, then install & start as a Windows Service
.\target\release\Pandora-3458A.exe --set-pin 7391
.\target\release\Pandora-3458A.exe --install-service --web 0.0.0.0:6380
.\target\release\Pandora-3458A.exe --start-service
.\target\release\Pandora-3458A.exe --service-status
```

### macOS Apple Silicon ARM64 (`zsh` / `bash`)

Compiled macOS ARM64 binaries (`Pandora-57xx-macos-arm64`,
`Pandora-Datron-macos-arm64`, and `Pandora-3458A-macos-arm64`, built with
`MACOSX_DEPLOYMENT_TARGET=11.0`) statically link all Rust, TLS (`rustls`), PDF,
GUM Monte Carlo, and UI assets into a single executable referencing only built-in
Apple macOS frameworks (`AppKit`, `CoreFoundation`, `CoreGraphics`, `IOKit`,
`OpenGL`, `libSystem.B.dylib`). No Homebrew packages, Xcode tools, Python
packages, or VISA libraries are required to launch:

```sh
# Make executable and clear browser Gatekeeper quarantine on unsigned download
chmod +x ./Pandora-57xx-macos-arm64 ./Pandora-Datron-macos-arm64 ./Pandora-3458A-macos-arm64
xattr -cr ./Pandora-57xx-macos-arm64 ./Pandora-Datron-macos-arm64 ./Pandora-3458A-macos-arm64

# Launch desktop GUIs (or add --sim for Virtual Bench)
./Pandora-57xx-macos-arm64
./Pandora-Datron-macos-arm64
./Pandora-3458A-macos-arm64

# Run as a headless Web UI daemon or install as a macOS launchd LaunchAgent
./Pandora-3458A-macos-arm64 --set-pin 7391
./Pandora-3458A-macos-arm64 --install-service --web 0.0.0.0:6380
./Pandora-3458A-macos-arm64 --service-status
```

### Linux and Raspberry Pi (`sh` / `bash`)

Prebuilt Linux release binaries (`*-linux-amd64`, `*-linux-arm64`, `*-linux-i386`,
and `*-linux-armhf`) are built with `cargo-zigbuild` pinned to **`glibc 2.28+`**
and link only base runtime libraries (`libc.so.6`, `libm.so.6`, `libgcc_s.so.1`,
and `ld-linux*`). X11, Wayland, OpenGL, and Host VISA (`libvisa.so`) are loaded
dynamically at runtime via `dlopen()`, so `--headless`, `--smoke`, and
`Pandora-PPA` CLI/TUI modes run on minimal Linux servers and Raspberry Pi SBCs
with zero GUI packages installed.

| Linux Distribution Family | Verified Minimum Baseline (`glibc 2.28+`) |
| :--- | :--- |
| Ubuntu LTS | `20.04` (`2.31`), `22.04` (`2.35`), `24.04` (`2.39`), `26.04` (`2.43`) |
| Debian | `10` Buster (`2.28`), `11` Bullseye (`2.31`), `12` Bookworm (`2.36`), `13` Trixie (`2.41`) |
| Raspberry Pi OS (64-bit `arm64` & 32-bit `armhf`) | Bullseye (`2.31`), Bookworm (`2.36`), Trixie (`2.41`) |
| RHEL / Rocky / AlmaLinux | `8` (`2.28`), `9` (`2.34`), `10` (`2.39`) |

```sh
chmod +x ./target/release/Pandora-57xx ./target/release/Pandora-Datron ./target/release/Pandora-3458A ./target/release/Pandora-PPA

# Launch desktop GUIs (X11 or Wayland)
./target/release/Pandora-57xx
./target/release/Pandora-Datron
./target/release/Pandora-3458A
./target/release/Pandora-PPA

# Configure a non-default PIN, then run as a lightweight headless daemon (< 15 MB RSS, default port 6380)
./target/release/Pandora-57xx --set-pin 7391
./target/release/Pandora-57xx --headless --web 0.0.0.0:6380
./target/release/Pandora-Datron --set-pin 7391
./target/release/Pandora-Datron --headless --web 0.0.0.0:6380
./target/release/Pandora-3458A --set-pin 7391
./target/release/Pandora-3458A --headless --web 0.0.0.0:6380

# Generate Linux systemd unit files or install & enable directly
./target/release/Pandora-57xx --write-systemd ./pandora-57xx.service --web 0.0.0.0:6380
./target/release/Pandora-Datron --write-systemd ./pandora-datron.service --web 0.0.0.0:6380
./target/release/Pandora-3458A --write-systemd ./pandora-3458a.service --web 0.0.0.0:6380
./target/release/Pandora-3458A --install-service --web 0.0.0.0:6380
```

For Prologix GPIB-USB or AR488 serial adapters on Linux (`/dev/ttyUSB0` or
`/dev/ttyACM0`), ensure the user belongs to the `dialout` (Debian/Ubuntu/Pi OS)
or `uucp` (Arch) group (`sudo usermod -aG dialout "$USER"`).

### Command-line options

The three calibration binaries (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`) accept the same flags:

| Option | Behavior |
| :--- | :--- |
| `--sim` | Start connected to the built-in `Sim5720A` + `Sim3458A` virtual bench |
| `--fullscreen` | Launch desktop GUI in Full Screen mode for x86 Windows tablets / bench monitors (tap `Exit Full Screen (Esc)` in the top bar or press `Esc` / `F11` to drop out of Full Screen) |
| `--fresh-session` | Move prior session logs into `archive_<UTC>/` and start a clean Day-0 session |
| `--web [ADDR:PORT]` | Bind address and port for the embedded HTTP/1.1 + JSON web console (default `127.0.0.1:6380`) |
| `--headless` | Run without a desktop window or OpenGL context and serve the web interface until stopped |
| `--run-service` | Windows Service Control Manager (`SCM`) worker entrypoint |
| `--install-service` | Install background OS service (`Windows Service` or Linux `systemd` unit) |
| `--uninstall-service` | Stop and remove background OS service |
| `--start-service` | Start installed background OS service |
| `--stop-service` | Stop installed background OS service |
| `--service-status` | Query live status of the background OS service |
| `--write-systemd <PATH>` | Write a Linux `systemd` `.service` unit file to `<PATH>` and exit |
| `--config <PATH>` | Read and persist configuration/session state using `<PATH>` instead of `Pandora-57xx.local.json`, `Pandora-Datron.local.json`, or `Pandora-3458A.local.json` |
| `--set-pin <PIN>` | Save a salted `SHA-256` Web Control PIN into the active config store (factory default PIN is `901`) |
| `--clear-pin` | Clear any saved Web Control PIN from the active config store |
| `--mcp` | Run the built-in Model Context Protocol (`MCP`) JSON-RPC 2.0 server over `stdin`/`stdout` (standalone engine by default) |
| `--attach [URL]` | With `--mcp`: bridge `stdio` MCP requests to a live desktop GUI or headless daemon (`POST /mcp`, default `http://127.0.0.1:6380`) |
| `--pin <PIN>` | With `--mcp --attach`: supply the configured Web Control PIN (`X-Pandora-Pin`) for mutating MCP tool calls |
| `--smoke` | Run the headless Dark/Light UI, modal, and metrology verification self-test and exit |
| `--capture-screenshots <DIR>` | Render the automated Dark/Light UI screenshot tour to `<DIR>` and exit |
| `-h`, `--help` | Print command-line usage |

## Embedded web interface, clickable URLs, and OS services

Each binary embeds a zero-dependency pure-Rust HTTP/1.1 + JSON web server,
printable help manual (`/help`), and background OS service controller
(`crates/pandora-gui/src/web_server.rs` and `service_manager.rs`). No external
files, Node.js runtime, or reverse proxy are required when distributing the
single binary.

### Configuring localhost vs all interfaces, port 6380, and PIN 901

1. By default, the embedded web server starts automatically on
   `http://127.0.0.1:6380` with factory-default Control PIN `901` (`0901` is
   also accepted while at default), and displays a clickable live URL pill in
   the top bar.
2. Open the `Web & OS Service` tab in the left rail (step `7` in `Pandora-57xx`
   and `Pandora-Datron`, step `5` in `Pandora-3458A`) to switch between
   `Localhost Only (127.0.0.1)`, `All IPs / Interfaces (0.0.0.0)` (which requires
   setting a custom non-default Control PIN first and displays your detected LAN
   IPv4 URL as a clickable link), or a specific interface IP, change the TCP
   port, and update or disable the Control PIN.
3. From the same `Web & OS Service` tab (or via `--install-service`,
   `--start-service`, `--stop-service`, `--uninstall-service`, and
   `--write-systemd`), all three tools can be installed and controlled as a native
   Windows Service (`Pandora57xxService`, `PandoraDatronService`, or
   `Pandora3458aService`) or a Linux `systemd` service (`pandora-57xx.service`,
   `pandora-datron.service`, or `pandora-3458a.service`).

### Browser capabilities and HTTP endpoints

- Live instrument readouts, phase progress, settling countdowns, recent GPIB
  activity log, and operator wiring or `ACAL` gate prompts (`GET /api/state`,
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

- Configure a Control PIN via `--set-pin <PIN>` or inside `Web & OS Service`.
  The factory-default PIN is `901` (`0901` also accepted), stored only as a
  salted `SHA-256` digest.
- When the PIN is disabled (`Disable PIN` or `--clear-pin`), browser controls
  are unlocked immediately.
- When a PIN is configured (recommended whenever binding to `0.0.0.0` on a LAN),
  browsers open in Read-Only Viewer mode: live telemetry, charts, Deep Analyzer
  windowing, and CSV downloads work without logging in, while mutating actions
  require unlocking with the PIN (`POST /api/auth`, returning an
  `X-Pandora-Token` session header; the legacy name `X-Cal5700-Token` is still accepted).
- Every control request (start, poll-now, bench connect/disconnect, session reset, gate
  resolution) must also carry the command sequence last seen in `/api/state`
  (`control_seq`) in an `X-Pandora-Seq` header. A stale or replayed request is refused with
  409 "This tab is out of date — reload". Stop, Emergency Standby and gate abort are always
  accepted. MCP `pandora_resolve_operator_gate` requires `gate_id`.
- Physical Emergency Standby (`POST /api/emergency-standby`) is never gated by
  the PIN so any viewer can immediately drop an energized calibrator to `STBY`.

## Built-in Model Context Protocol (MCP) server

Every Pandora binary (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`) is a
skin over the shared `pandora-core` engine and includes a built-in Model Context
Protocol (`MCP`) JSON-RPC 2.0 server (`pandora_core::mcp`) with no external
wrapper scripts or Python dependencies:

1. **Standalone `stdio` mode (`--mcp`)** — spawns the metrology engine directly
   in-process (supporting both newline-delimited JSON and `Content-Length:`
   framing) and drops all instruments to safe standby on EOF:
   ```json
   {
     "mcpServers": {
       "pandora-57xx": {
         "command": "Pandora-57xx",
         "args": ["--mcp"]
       }
     }
   }
   ```
   Add `"--sim"` to `"args"` to exercise workflows against the built-in Virtual
   Bench (`Sim5720A` / `Sim4808` + `Sim3458A`).
2. **Live-GUI / daemon attach mode (`--mcp --attach`)** — bridges `stdio` MCP
   clients directly to an already-open Pandora desktop window or headless daemon
   over `POST /mcp` (`http://127.0.0.1:6380/mcp` by default, using `--pin 901`
   or your custom Control PIN for mutating tools):
   ```json
   {
     "mcpServers": {
       "pandora-live": {
         "command": "Pandora-57xx",
         "args": ["--mcp", "--attach", "http://127.0.0.1:6380", "--pin", "901"]
       }
     }
   }
   ```

All MCP tools report explicit hardware state certainty (`verified`, `unknown`,
`local_control_unknown`), enforce `WriteGateMode::ReadOnly` on manual queries
(`pandora_manual_readonly_query`), keep non-volatile calibration memory locked,
and expose `pandora_emergency_standby` and `pandora_release_to_local` without PIN
gating.

## Sessions, persistence, and portable config bundles

On startup, each tool checks its configured storage directory for prior logs and
saved state (`Pandora-57xx.local.json`, `Pandora-Datron.local.json`, or
`Pandora-3458A.local.json`, all gitignored; legacy `57xxCal.local.json`,
`DatronCal.local.json`, and `3458aStudy.local.json` files migrate automatically):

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
  (`Pandora-57xx-bench.config.json`, `Pandora-Datron-bench.config.json`, or
  `Pandora-3458A-bench.config.json`) containing gateway addresses, 3458A slot
  definitions, polling intervals, named presets, theme defaults, and storage
  paths (with Web PIN hashes and 3458A security codes redacted for safe sharing)
  so a setup configured on a desktop PC can be copied directly to a headless
  Linux host (`--config`).

## Project layout

- [`crates/pandora-transport/`](crates/pandora-transport/) provides the Host
  VISA dynamic loader (`visa64.dll` / `libvisa`), shared-socket Prologix
  Ethernet and USB sessions (`++auto 0`, `++eot_enable 1`), a pure-Rust VXI-11
  LAN client (`gpib0,<pad>`), an in-memory simulated bench (`SimBench`), the
  command write gate (`WriteGateMode`), and `.jsonl` bus journaling.
- [`crates/pandora-instruments/`](crates/pandora-instruments/) implements typed
  drivers for the Fluke 5700/5720/5730A (`Fluke5700Driver`), Datron / Wavetek
  4708 and 4808 (`Datron4708Driver` in native
  R2D2 syntax), HP 3458A (`Hp3458ADriver` in native HPL syntax), and TCP port
  `10001` lab THP environmental sensors (`ThpSensorClient`, `READ?3` / `READ?1`).
- [`crates/pandora-core/`](crates/pandora-core/) runs the background calibration
  and 3458A `CAL? 72` worker thread, Fluke Chapter 3 and Datron Section 7/8 range
  and verification tables, HP 3458A (`Std`, `Opt 002`, `HFL PN 1281487`, and
  custom) and Fluke 5790A Test Uncertainty Ratio (TUR) calculations, `CAL_CHK`
  drift tracking, DAC INL & AC flatness sweeps, deep windowed/iso-thermal
  stability analysis, salted `SHA-256` Web PIN verification, `SHA-256`
  calibration backup/diff (`vault`), and ISO/IEC 17025 vector PDF/CSV/DSV/JSON
  exporters.
- [`crates/pandora-gui/`](crates/pandora-gui/) provides the `eframe` / `egui`
  desktop console and the embedded zero-dependency HTTP/1.1 + JSON web server
  for the `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A` binaries
  (`target/release/{Pandora-57xx,Pandora-Datron,Pandora-3458A}`, or `.exe` on Windows).

See the [Pandora design principles](docs/architecture/design-principles.md) for
the direction of the suite and [DESIGN.md](DESIGN.md) for the thread, safety-gate, and storage design,
[docs/architecture/README.md](docs/architecture/README.md) (and the editable
Draw.io diagram [pandora-architecture.drawio](docs/architecture/pandora-architecture.drawio))
for the workspace module map and data vs parameter pathways,
[docs/PPS-SPEC.md](docs/PPS-SPEC.md) for the `Pandora Protocol Script` (`*.pps`
spells) specification,
[the command index](docs/commands/README.md) for IEEE-488, HPL, R2D2 and THP,
[the calibrator model matrix](docs/commands/calibrator-models.md) for the selectors
and manual coverage, [the calibration reference](docs/commands/calibrator-calibration-reference.md)
for source sections and method differences,
[CALIBRATION-PROCEDURES.md](CALIBRATION-PROCEDURES.md) for the ordered Chapter 3
calibration sequence and protocol safeguards, and
[docs/HP3458A-U180-CAL72-MONITORING.md](docs/HP3458A-U180-CAL72-MONITORING.md)
for the 3458A `U180` drift, temperature-coefficient, noise, and aperture
linearity methodology.

## Capabilities

- Obsidian Dark default theme and a complete High-Contrast Light theme
  (matching top bar, instrument bezels, and charts), `75%` to `225%` global UI
  scaling via `Ctrl + Mouse Wheel` (or top-bar `%` preset button), equal-height
  live instrument bezels showing live programmed calibrator modes (`OPERATE` /
  `STANDBY`, `2W` / `4W` sense, `INT` / `EXT` guard) and single-line DMM
  readouts with live `Mean`, `Median`, `Minimum`, `Maximum` statistics and
  measured per-sample bus timing (`ms/sa`), `PAUSE` / `RESUME` execution
  control, one-click IEEE-488 return-to-local (`GTL` / `++loc` / `DEVICE_LOCAL`)
  disconnect, and an `Esc` / Emergency Standby (`STBY`) control.
- Dedicated standalone workspaces in `Pandora-57xx` and `Pandora-Datron` (`1. Bench
  Connection`, `2. Calibrate & Verify`, `3. Results & Plots`, `4. DUT
  Linearity`, `5. Service & Backups`, `6. I/O Stream Log`, and `7. Web & OS
  Service`) and `Pandora-3458A` (`1. Stacked Monitor`, `2. Meters & Schedule`,
  `3. Tempco & CSV Logs`, `4. I/O Stream Log`, and `5. Web & OS Service`).
  Adjustment modes that write NVM/EEPROM constants stay locked until a
  measure-only calibration run completes in the session or the operator enters
  the case-sensitive unlock password `I_am_expert_PPM` in `Adjustment Unlock`.
  Constant backups and internal `CAL_CHK` / `*TST?` service runs execute only
  when explicitly launched from `5. Service & Backups` (never automatically
  during measurement protocols), with non-invasive IEEE-488 `SPOLL` countdown
  monitoring (`3600 s` standalone / `5400 s` with `5725A`).
- JCGM 100:2008 (GUM) and JCGM 101:2008 (Monte Carlo) uncertainty histogram
  and probability density curves (`68%`, `95%`, and `99%` coverage intervals)
  in `3. Results & Plots -> Error vs Spec`, with `.yaml` model export
  for Sandia SunCAL (GNU GPLv3). The [SunCAL integration reference](docs/SUNCAL-INTEGRATION.md)
  records the supported file interface, the current host report path, and the
  validation required for a separately installed SunCAL.
- Top-bar `Configuration` menu supporting live System, Web, and PIN settings,
  one-click `Save Configuration Now`, and portable JSON `Export Config Bundle`
  / `Import Config Bundle` files covering bench gateways, 3458A monitor slots
  and schedules, named presets, theme, storage paths, and hashed Web PINs. Local
  state is persisted automatically to gitignored `Pandora-57xx.local.json`,
  `Pandora-Datron.local.json`, and `Pandora-3458A.local.json` files. All three
  tools display their compiled version and git revision in the top bar (and via
  `-V` / `--version`), and include an on-demand `About & Check for Updates`
  dialog on both the desktop UI and the embedded web UI (`POST /api/check-updates`).
- Embedded HTTP/1.1 + JSON Web Interface (`127.0.0.1:6380` default, clickable
  URL in the top bar, default PIN `901`), pure `--headless` daemon mode (`< 15 MB`
  RAM, no X11, Wayland, or OpenGL required), and built-in Windows Service (`SCM`
  `--run-service`) and Linux `systemd` (`.service`) installation and control in
  both tools.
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
- Vector binding-post wiring diagrams (`egui::Painter`) that pause execution in
  verified `STBY` whenever physical 2-wire, 4-wire Kelvin, reversed-polarity
  10 V, or external current-shunt connections change.
- Interactive `egui_plot` burst strip-charts (`±1σ` and `U(95%)` bands, Student-t
  linear drift regression, Hampel/MAD and leave-one-out outliers, `±Spec` limits,
  3458A temperature delta), Pre vs Post `% of Spec` bar charts, and multi-page
  landscape A4 vector PDF certificates.
- Calibration Data Vault capturing `SHA-256` signed `.cal5700.json`
  backups (`CAL_CLST? CAL` and `PREV`, `CAL_SLST? CAL`), HP 3458A `CAL?` and
  optional 2 KB `U132` `MREAD` NVRAM dumps, and bank diffs.
- Built-in pure-Rust virtual bench (`Sim5720A` + `Sim3458A`) so every calibration
  workflow, 3458A drift analyzer, and web view can be exercised without hardware
  attached.

## Host requirements

All four tools are built as self-contained single-file executables with
embedded fonts, vector wiring guides, web console assets, pure-Rust TLS
(`rustls`), vector PDF certificate rendering (`printpdf`), and analytical +
JCGM 101:2008 Monte Carlo uncertainty engines statically compiled in. Release
builds are verified in CI (`otool -L`, `ldd`, and PE import checks) to ensure
zero external runtime packages are required to launch or run over LAN, USB-serial,
or Virtual Bench:

| Platform | Binary / Architecture | OS Baseline | Required Installed Packages |
| :--- | :--- | :--- | :--- |
| **Windows** | `*-windows-amd64.exe` (`x86_64-pc-windows-msvc`) | Windows 10 or Windows 11 (64-bit) | **None.** MSVC C runtime is statically linked (`+crt-static`); no Visual C++ Redistributable, `.NET`, or Python installation required. Uses built-in Win32 / OpenGL (or WARP over RDP). |
| **macOS (Apple Silicon)** | `*-macos-arm64` (`aarch64-apple-darwin`) | macOS 11.0 Big Sur or newer (M1 / M2 / M3 / M4) | **None.** Links only built-in Apple OS frameworks (`AppKit`, `CoreFoundation`, `IOKit`, `libSystem`); no Homebrew, Xcode Command Line Tools, XQuartz, or Python required. Clear Gatekeeper quarantine once after browser download (`chmod +x` and `xattr -cr`). |
| **Linux / Raspberry Pi** | `*-linux-amd64` (`x86_64-unknown-linux-gnu`) or `*-linux-arm64` (`aarch64-unknown-linux-gnu`, Raspberry Pi 4 / 5 with a 64-bit OS) | `linux-amd64`: glibc 2.31+ (Ubuntu 20.04+, Debian 11+, Fedora). `linux-arm64`: glibc 2.35+ (Raspberry Pi OS Bookworm or newer, Debian 12+, Ubuntu 22.04+) | **None for `--headless` web daemon** (links only `libc`, `libm`, `libgcc_s`). Desktop GUI mode loads standard X11/Wayland + Mesa OpenGL (`libGL`) dynamically at runtime. |
| **32-bit systems** | `*-windows-i386.exe` (`i686-pc-windows-msvc`), `*-linux-i386` (`i686-unknown-linux-gnu`), `*-linux-armhf` (`armv7-unknown-linux-gnueabihf`, Raspberry Pi 2 / 3 / 4 with a 32-bit OS) | Windows: 32-bit Windows 10 or newer. Linux: glibc 2.35+ (Raspberry Pi OS Bookworm 32-bit or newer, Debian 12+). ARMv6 boards (Raspberry Pi 1 / Zero) are not supported. | Same as the 64-bit build for that system. A vendor VISA, if used, must be the 32-bit one. These builds are new and have not yet been tried on real 32-bit hardware. |

### Optional hardware & cross-check add-ons (loaded on demand only)

- **Virtual Bench, VXI-11 LAN (`HP E2050A` / `Agilent E5810A`), Prologix GPIB-Ethernet, and TCP THP sensors**: Work out of the box with **zero** drivers or libraries on Windows, macOS, and Linux.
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
cargo run -p pandora-gui --bin Pandora-57xx --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-Datron --locked -- --smoke
cargo run -p pandora-gui --bin Pandora-3458A --locked -- --smoke
cargo build --release --locked -p pandora-gui --bins
```

Cargo writes the compiled release executables to `target/release/Pandora-57xx`,
`target/release/Pandora-Datron`, and `target/release/Pandora-3458A` (`.exe` on Windows).

## Verification status

Version 0.6.7 passes automated unit and integration tests covering positive
allowlist write gates across both SCPI/HPL and unchained Datron R2D2 token
parsers, `CUR_POST IB5725` / `AUX` / `NORMAL` terminal selection with `CUR_POST?`
readback verification, configurable `5730A` `CAL_SECURE` unlock and relock,
Datron `V3=` firmware model verification and installed-option gating, standalone
`suncalf` YAML CLI export with explicit signed scientific exponents and strict
`u_ref` vs UUT limit separation, out-of-band mid-burst Emergency `STBY` / `O0=`
cancellation, VXI-11 15-second post-relay timeout recovery, HP 3458A
input-protection envelopes (`<= 1000 V DC`, `<= 700 V RMS` and `1000 V peak` AC,
`<= 1e8 V*Hz`, `<= 100 kHz` HV AC, `<= 1.05 A` direct current, `<= 10 V` external
shunt burden), official `HP 3458A/HFL` (`2 ppm/year`) and automated `Fluke 5790A`
ACV/ACI measurement drivers and uncertainty tables, Datron 4708 and 4808
single-token R2D2 framing, two-step HV `O1=` sequencing and `X0..X8` store
verification, TCP port `10001` `READ?3` / `READ?1` THP environmental logging,
`CAL_CHK` drift history, multi-meter DUT linearity sweeps (up to 8 HP 3458As,
`±1σ` error bars, and full-page light-theme vector chart PDF reports),
`1,000,000`-sample $O(N)$ burst rejection, parallel multi-3458A `ACAL` broadcast
with all 253 `CAL? 1,1..253,1` constants selectable and browsable, salted
`SHA-256` Web PIN authentication, Windows Service and Linux `systemd` unit
generation, ISO/IEC 17025 As-Found / As-Returned vector PDF generation, and
headless UI rendering across Dark and Light themes. Live bench runs require a
compatible VISA runtime or Prologix/VXI-11 gateway; always verify a fresh backup
in the Cal Data Vault before unlocking EEPROM/NVM adjustment on physical
hardware.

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
