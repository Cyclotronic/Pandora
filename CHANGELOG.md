# Changelog

All notable changes to the **Pandora** metrology suite (`Pandora-Calibration`, `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway`) are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and release tags follow [Semantic Versioning](https://semver.org/).

## [0.8.61] - 2027-01-02

### Added
- **OEM-Verified Datron 1271/1281 Special Internal Calibration (`pandora-transport`, `pandora-instruments-dmms`, `pandora-core`, `pandora-gui`)**:
  - Extended `WriteGateMode::MeterDatron1281CalUnlocked` and `SimDatron1271State` / `SimDatron1281State` to validate and simulate `CHSE? ADC`, `CHSE? DAC`, `CHSE? FREQ`, `LINEF 50`, `LINEF 60`, and `LINEF?` strictly under `ENBCAL SPECIAL`.
  - Added `Datron1271SpecialTarget` / `Datron1281SpecialTarget`, `Datron1271SpecialInternalOptions` / `Datron1281SpecialInternalOptions`, `run_special_chse()`, `query_line_frequency()`, `set_line_frequency()`, and `run_special_internal_cal_with_options()` with strict OEM calibration scope transitions (`ENBCAL SPECIAL` -> `LINEF` / `CLRMEM SELF` / `CHSE?` -> `EXITCAL`; `ENBCAL EXTNL` -> `SRCE_CAL?` -> `EXITCAL`; `ENBCAL SELF` -> `*CAL?` -> `EXITCAL ["<date>"]`; `SELFCORR ON`).
  - Wired `CHSE? ADC`, `CHSE? DAC`, `CHSE? FREQ`, and `LINEF` (`Unchanged` / `50 Hz` / `60 Hz`) controls into the **Adjustments** UI (`sequencer.rs`), `ArtifactDatron1281Config`, `simulate_adjustment_plan()`, and engine execution paths.
- **OEM-Verified Wavetek / Datron 4950 Certified Calibration, 2-Wire Lead Characterization & History Storage (`pandora-transport`, `pandora-instruments-dmms`, `pandora-core`, `pandora-gui`)**:
  - Added dedicated `WriteGateMode::MeterDatron4950CalUnlocked` permitting only OEM Certified Calibration commands (`ENBCAL CERTIFIED`, `CERT_AMB DEG20C|DEG23C`, `DATE`, `LEAD_NO`, `SHUNT_NO`, `CHSE? LEAD`, `CAL_FREQ?` within `270..=330 Hz`, `NOMINAL`, `NOM_FREQ`, `CAL?`, `EXIT` / `EXIT DATE`, `CORRECTN CERTIFIED|BASE`) while strictly blocking factory Baseline calibration (`ENBCAL BASE`, `CHSE? ACLIN`, `CHSE? TMPR`, `CLR?`) and unsupported commands.
  - Updated `Datron4950Driver` (`datron4950/service.rs`, `operations.rs`), `SimDatron4950State`, `ArtifactDatron4950Config`, `simulate_adjustment_plan()`, and `run_datron4950_characterization_adjustment()` to use the verified Wavetek 4950 Section 5 command set (replacing legacy 1281-derived `*CAL?`, `SELFCORR`, and `EXITCAL` calls with `ENBCAL CERTIFIED`, `CERT_AMB`, `DATE`/`DATE?`, `TEMP?`, `LEAD_NO` + `CHSE? LEAD`, `CAL_FREQ?`, OEM `PCENT_100`/`PCENT_0`/`FREQ_1K` range setup + `CAL?`, `EXIT DATE`, and `CORRECTN CERTIFIED|BASE`).
  - Enriched `Datron4950HistoryArchive` with `cert_ambient_c`, `cert_date_before`, `cert_date_after`, `base_date`, `internal_temp_c`, `temp_delta_cert_c`, `temp_delta_base_c`, `lead_serial`, `lead_characterized`, `freq_calibrated_hz`, and `export_csv()`, and wired `CORRECTN CERTIFIED` / `CORRECTN BASE` quick buttons plus **Export History CSV** into the **Adjustments** UI.

## [0.8.60] - 2027-01-02

### Added
- **Deep Cal Analyzer Constant-Row Click-to-Select (`pandora-gui`)**:
  - Added `CalDeepAnalyzerPanel::focus_constant()` (`cal_deep_analyzer_ui.rs`) and full-row click-to-select across both the **Stability Audit Trends** table (`deep_cal_trends_table`) and the **Timeline Audit A/B Delta Ledger** (`deep_cal_ab_table`): plain click immediately focuses that constant on the chart while keeping all filtered rows visible in the table, and `Ctrl+Click` / `Cmd+Click` toggles multi-constant comparison.

### Fixed
- **Standardized Lab Sensors Parity Across `CAL_TEMP`, Bench Connection, Plots, Results & PDF Reports (`pandora-core`, `pandora-gui`, `pandora-reporting`)**:
  - Updated `EngineWorker::resolve_cal_temp_c()` (`pandora-core/src/engine.rs`) and adjustment dry-run previews (`pandora-core/src/protocol.rs`) to poll **Standardized Lab Sensors** (`LabConfiguration.sensors`, including multi-channel TCP RTD servers such as NI cDAQ-9174 / NI 9216, HTTP JSON, SCPI TCP, Separate Channels, and Manual Ambient) before falling back to legacy THP settings or `ambient_temp_c`.
  - Updated the **Bench Connection** *Laboratory Environment & Sensors* card (`connection.rs`) and `LabConfigUiState::latest_fresh_sensor_reading()` (`lab_config.rs`) so temperature-only and partial-channel lab sensors display live readings immediately without requiring all three T/RH/P channels to be populated.
  - Removed synthetic `0.0%` RH and `0.0 hPa` pressure readouts from **Calibration PDF Reports** (`pandora-reporting/src/report.rs`), **Results & Plots** summary badges (`results.rs`), and **Environmental Correlation** pills (`plots.rs`) when temperature-only RTD sensors are used.

## [0.8.59] - 2027-01-02

### Added
- **Universal Adjustments Dry-Run Mode Across All Instruments (`pandora-core`, `pandora-gui`, `pandora-web`)**:
  - Added `RunConfiguration::adjustment_dry_run` (and `ResolvedRunLimits::adjustment_dry_run`) so operators can opt into a zero-bus-I/O, zero-NVM-write **Universal Dry-Run Mode** for *any* instrument's adjustment workflow — including OEM-validated calibrators/DMMs (Fluke 5700A/5720A/5730A, Fluke 5450A, Datron 4708/4808, HP 3458A) as well as Dry-Run-Only instruments (Fluke 5440A/B, Datron 4200A, Datron 1271/1281/4950, Fluke 8508A, Keithley 2001/2002/182/2182, HP 34420A, Siglent SDM3065X) — without unlocking live NVM writes or switching endpoints to Simulator.
  - Added zero-hardware-I/O Dry-Run execution paths in `pandora-core/src/engine.rs` for `StartCampaign` (`run_adjustment_dry_run`), `ResetRangeConstants` (`FORMAT RNG`), and Fluke 5450A standalone adjustments (2-Wire Enhancement, SPCAL EAROM, and `PERSONALITY`), logging every planned step, GPIB/R2D2/HPL command, and NVM write effect cleanly to the Activity Log without opening any physical transport session.
  - Added the **Universal Dry-Run Mode** banner and toggle in **Adjustments** (`sequencer.rs`) and **HP 3458A External Artifact Adjustment** (`service_3458a.rs`), inline one-click **Enable Dry-Run Mode** action on Dry-Run-Only hardware banners, unlocked parameter editing while Dry-Run Mode is active, auto-populated Dry-Run Protocol preview table, and a `DRY` status badge in the left navigation rail (`app.rs`).
  - Exposed `adjustment_dry_run` in Web Console `/api/state`, added `POST /api/adjustments/dry-run`, and allowed `POST /api/campaign/start` for adjustment modes while Dry-Run Mode is active (`pandora-web/src/web_server.rs`).

## [0.8.58] - 2027-01-02

### Added
- **Universal `Ctrl+A` & Right-Click "Select All" Across All Data Tables (`pandora-datavisualization`, `pandora-ui-common`, `pandora-gui`)**:
  - Added `GridState::is_all_selected()` (`pandora-datavisualization`) and `Grid::is_all_selected()` (`pandora-ui-common`) so every `Grid`-backed table consistently highlights all rows when `Ctrl+A` or right-click **Select All  (Ctrl+A)** is invoked.
  - Attached the default **Select All  (Ctrl+A)** / **Copy as text** / **Copy as CSV** context menu to column headers (`Grid::header` and `Grid::sort_header`) in addition to data cells across **Results & Plots**, **Linearity**, **AC Flatness / WBV**, **CalCheck**, **I/O Stream Log**, **Activity Log**, and **Vault**.
  - Added **Select All  (Ctrl+A)** to the **Test Points Editor** right-click row context menu (`sequencer.rs`) and wired full-row highlighting so multi-row actions (**Disable**, **Enable**, **Cut**, **Copy**, **Delete**) immediately target all visible rows after `Ctrl+A` or **Select All**.
  - Synced `Select All` in **Results & Plots** (`results.rs`) directly into `selected_result_indices` so selecting all rows never clears the active multi-row result selection.
  - Upgraded the **CalCheck Fault Queue** table (`calcheck_service.rs`) to `Grid` and wired `Ctrl+A`, `Ctrl+C`, `Escape`, and right-click **Select All  (Ctrl+A)** / **Copy as text** / **Copy as CSV** into the **PPA I/O Stream Log** (`characterization/mod.rs`).

### Fixed
- **Multi-Grid `Ctrl+A` Focus Routing (`pandora-ui-common/src/grid.rs`)**:
  - Fixed an issue where an unfocused `Grid` rendered earlier in a panel could intercept `Ctrl+A` before a focused `Grid` rendered later in the same frame; `Ctrl+A` now respects active widget focus and pointer hover while never interfering with focused text inputs.

## [0.8.57] - 2027-01-02

### Changed
- **Consistent Square-Bracket `[unit]` Notation Across All Desktop GUI, Web Console, TUI, and PDF Reports (`pandora-gui`, `pandora-web`, `pandora-reporting`)**:
  - Standardized all unit annotations across table column headers, chart axes, series legends, and inspector/parameter fields to use square brackets (`[ppm]`, `[°C]`, `[%RH]`, `[hPa]`, `[Hz]`, `[s]`, `[ms]`, `[V]`, `[A]`, `[mA]`, `[Ω]`, `[µV]`, `[W]`, `[mW]`, `[mdB]`, `[% of Spec]`, `[ppm/°C]`, `[ppm/d]`, `[NPLC]`, etc.) instead of round parentheses so physical units are visually distinct from parenthetical qualifiers and mathematical expressions.
  - Updated **Desktop GUI** panels: **Test Points Editor & Protocol Preview** (`sequencer.rs`), **Results & Plots / GUM / THP / Vault** (`plots.rs`, `vault.rs`), **AC Flatness / WBV** (`ac_flatness.rs`), **CalCheck & Service** (`calcheck_service.rs`), **Deep Cal Analyzer** (`cal_deep_analyzer_ui.rs`), **CAL? 72 Monitor & Analyzer** (`cal72_monitor.rs`, `cal72_analyzer_ui.rs`), **3458A Datalogger** (`datalogger_3458a.rs`), **Block Diagram Inspector** (`block_diagram.rs`), **Lab Environmentals** (`lab_config.rs`), **MIL 6010B DCC Bridge** (`dcc_bridge.rs`), **Characterization / PPA / Thermal Sweep** (`characterization/`), **Gateway** (`gateway/mod.rs`), and **CLI/TUI** (`tui_runner.rs`).
  - Updated **Web Console** (`pandora-web/src/web_ui.html`, `ppa_web_ui.html`, and parity tests in `web_server.rs`) and **PDF Reports** (`pandora-reporting/src/report.rs`, `deep_cal_pdf.rs`, `datalog_pdf.rs`, `vi_export.rs`).

## [0.8.56] - 2027-01-02

### Added
- **Combined Measurement Uncertainty ($U$, $k=2$) Error Bars Across Calibration & AC Flatness PDF Reports (`pandora-core`, `pandora-reporting`)**:
  - Added `AcFlatnessPointRecord::combined_uncert_k2_ppm()` (`pandora-core/src/protocol.rs`) combining reference/detector uncertainty (`ref_uncert_ppm`, $k=2$) in quadrature with Type A repeatability of the mean (`2 * stdev_ppm / sqrt(kept_samples)`).
  - Rendered per-point `±U(k=2)` vertical error bars with horizontal end-caps on the **AC Flatness / WBV** PDF scatter plot (`pandora-reporting/src/report.rs`), and added horizontal end-caps plus Type A fallback to the **Performance Overview (`% of UUT Specification`)** PDF bar chart whiskers so every measured point displays its combined uncertainty.
  - Added `RangePointResult::nice_standard_symmetric_bound_with_floor()` (`pandora-core/src/protocol.rs`) for standard metrology symmetric bounds (`±1, ±2, ±2.5, ±5 × 10^k`) with caller-defined minimum floors (such as `%` and low-level SI zero-offset axes).

### Changed
- **Universal Symmetric Metrology Y-Axis Snapping Across All GUI & PDF Charts (`pandora-reporting`, `pandora-gui`)**:
  - Applied `nice_standard_symmetric_bound()` / `nice_standard_symmetric_bound_with_floor()` across all remaining PDF and GUI charts so auto-scaled Y-axes always snap to clean symmetric metrology bounds (`±0.05`, `±0.1`, `±0.2`, `±0.25`, `±0.5`, `±1.0`, `±2.0`, `±2.5`, `±5.0`, ...) instead of irregular asymmetric limits:
    - PDF reports: **Calibration Performance Overview**, **Per-Point Sample Scatter** (with adaptive decimal tick precision for `±0.05` / `±0.25` bounds), **CalCheck Historical Drift Trends**, **AC Flatness / WBV Deviation**, and **Deep Cal Shift Trends** (`deep_cal_pdf.rs`).
    - Desktop GUI plots: **Point Samples Detail** (`plots.rs`), **% Total Uncertainty Overview Bars** (`plots.rs`), **Vault Shift Bar Chart** (`plots.rs`), **AC Flatness / WBV** (`ac_flatness.rs`), and **CalCheck Shift & Historical Trend Charts** (`calcheck_service.rs`).

## [0.8.55] - 2027-01-02

### Added
- **Block Diagram Custom Per-Wire Color Picker (`pandora-core/src/netlist.rs`, `pandora-gui/src/panels/block_diagram.rs`)**:
  - Added `NetlistEdge::custom_color` (`#rrggbb`), `parse_hex_rgb()`, `format_hex_rgb()`, and `NetlistEdge::effective_stroke_color()` so individual wires can override their default `SignalRole` color.
  - Added a right-click **Wire Color** picker (10 quick metrology swatches, full sRGB color selector, and **Reset** to role default) in the Block Diagram wire context menu and in the right-hand Inspector's **Selected Wire** panel.
- **Draggable / Movable Wire Text Labels (`netlist.rs`, `block_diagram.rs`)**:
  - Added `NetlistEdge::label_offset` (`[dx, dy]` in unscaled canvas coordinates relative to each wire's automatic midpoint anchor) so users can click and drag any wire label to reposition it cleanly without overlapping adjacent leads or blocks.
  - Rendered a crisp semi-transparent pill behind wire labels with grab/grabbing cursor feedback, right-click wire context menu hit-testing on labels, and a **Reset Label Position** action in both the right-click menu and Inspector.

### Changed
- **Block Diagram `.drawio` XML Visual Layout Parity (`netlist.rs`, `block_diagram.rs`)**:
  - Unified `PinSide`, `classify_pin_side()`, `compute_block_geometry()`, and `compute_orthogonal_wire_waypoints()` in `pandora-core` so both the interactive Block Diagram canvas and exported `.drawio` XML (`export_drawio_xml_with_registry`) share identical block dimensions, `port_rotation_deg` terminal anchor coordinates (`exitX`/`exitY`/`entryX`/`entryY`), 20 px grid snapping (`gridSize="20"`), dashed guard shield styling, and obstacle-avoiding orthogonal wire routing.
  - Upgraded `import_drawio_xml()` to round-trip custom wire colors (`pandora_custom_color` / `strokeColor`), dragged wire label offsets (`pandora_label_offset` / `<mxPoint ... as="offset" />`), and custom wire waypoints (`<Array as="points">`).

## [0.8.54] - 2027-01-02

### Added
- **Per-Driver Integration Capability API (`pandora-core/src/primary_dmm.rs`)**:
  - Added `DmmIntegrationKind` (`Nplc { min, max, default, presets, supports_ac_aper }` vs. `Resolution { choices, default_label }`), `dmm_integration_kind()`, `active_dmm_nplc()`, `active_dmm_resolution_short_label()`, `apply_resolution_label_to_config()`, `dmm_integration_column_header()`, and `MIL6010B_REVERSAL_{MIN,MAX}_SECS` / `MIL6010B_REVERSAL_PRESETS` so every UI panel queries exact per-driver integration capabilities instead of hardcoding NPLC/APER assumptions.
  - Added `LinearityAuxMeter::resolution_override` (`protocol.rs`, `engine.rs`) so auxiliary resolution-based DMMs in multi-meter Linearity sweeps accept per-meter resolution overrides (`4.5d`–`8.5d`) alongside per-driver NPLC clamping for NPLC-based auxiliary meters.
  - Added a dedicated **MIL 6010B Sampling Period (`T = 2..=999 s` + `4 s / 8 s / 16 s / 32 s` presets)** row in **Calibration Parameters** whenever a MIL 6010B DCC bridge is configured, cleanly replacing the DMM NPLC row on bridge-only benches.

### Changed
- **Test Points Editor, Linearity, and AC Flatness Integration Controls (`sequencer.rs`, `calcheck_service.rs`, `ac_flatness.rs`)**:
  - Updated **Test Points Editor** (both Custom Editable Table and Factory Profile Preview) column headers, cell editors, and CSV/clipboard cells to dynamically display `Resolution` for resolution-based DMMs (`Datron 1281`, `Datron 1271`, `Datron 4950`, `Fluke 8508A`, `Keithley 182`), `Rev T [s]` (`T=<secs> s`, `2..=999 s`) for MIL 6010B bridge rows, `APER [s]` strictly for HP 3458A ACV/ACI, and per-driver clamped `NPLC` bounds for all NPLC-based DMMs.
  - Updated the **Calibration Parameters** integration summary caption to show MIL 6010B reversal/cycle timing on bridge-only benches and resolution-driver status on resolution-based DMMs instead of NPLC aperture/rate/NMRR calculations.
  - Replaced read-only resolution labels in **Linearity** (primary & auxiliary meters) and hardcoded HP 3458A `APER` controls in **AC Flatness / WBV** with interactive per-driver `Resolution`, `NPLC` (clamped to driver bounds), or `APER` controls matching the active Reference DMM.

## [0.8.53] - 2027-01-02

### Added
- **OEM-Verified Hardware Zero NULL Across All Volatile-NULL Reference DMMs**:
  - Added `enable_zero_null()` and `disable_zero_null()` in `pandora-instruments-dmms` for:
    - **Keithley 2001** (`:SENS:<func>:REF:STAT OFF`, `:SENS:<func>:REF:ACQ`, `:SENS:<func>:REF:STAT ON`, readback `:SENS:<func>:REF?`)
    - **Fluke 8508A** (`SUB_C OFF`, `RDG?`, `C LAST_RDG`, `SUB_C ON`, readback `C?`)
    - **Datron 1271** (`SUB_C OFF`, `X?`, `C LAST_RDG`, `SUB_C ON`, readback `C?`)
    - **Siglent SDM3065X** (`<func>:NULL:STAT OFF`, `READ?`, `<func>:NULL:VAL <offset>`, `<func>:NULL:STAT ON`, readback `<func>:NULL:VAL?`, gated by `SiglentSdm3065xFunction::supports_null()`)
  - Wired all 10 volatile-NULL-capable reference DMMs (`HP 3458A`, `Keithley 2002`, `Keithley 2001`, `Fluke 8508A`, `Datron 1281`, `Datron 1271`, `HP 34420A`, `Keithley 182`, `Keithley 2182/A`, and `Siglent SDM3065X`) into `PrimaryDmmSession::{supports_zero_null, enable_zero_null, disable_zero_null}` (`pandora-core`).
  - Documented and guarded the **Datron / Wavetek 4950** hardware limitation: the 4950 has no volatile math/null subtraction mode (its `ZERO?` command writes to non-volatile RAM in the 0% band only and can only be cleared in Calibration Mode), so volatile Zero NULL explicitly reports this hardware limitation instead of mutating NVRAM.
  - Permitted Siglent SDM3065X per-function `:NULL:STAT`, `:NULL:VAL`, and `:NULL:VAL:AUTO` commands in `WriteGateMode::VerificationOutput` (`pandora-transport/src/gate.rs`) and added simulated Zero NULL state handling in `SimKeithley2001State`, `SimFluke8508aState`, `SimDatron1271State`, and `SimSiglentSdm3065xState` (`pandora-transport/src/sim.rs`).

## [0.8.52] - 2027-01-02

### Added
- **Live ACAL & Selfcal Estimated Time Remaining Countdown Timer**:
  - Added `ServiceOpProgressState` in `pandora-gui` (`app.rs`) tracking local wall-clock `started_at` alongside engine-reported progress so both the top-bar status pill and the hardware wait modal tick live every second even while an instrument driver is executing a blocking `ACAL` or `*CAL?` routine.
  - Added `LinearityPreAcal::estimated_duration_secs(is_sim)` (`protocol.rs`) and unified `EngineWorker::run_pre_acal_with_progress` / `acal_estimated_secs` (`engine.rs`) to broadcast `EngineEvent::ServiceOperationProgress` across **every** DMM auto-calibration path: Pre-Run ACAL, Test Points Editor ACAL Gates, Phase 0 Temp-Drift `ACAL ALL`, Post-Adjustment `ACAL ALL`, Linearity Primary & Auxiliary DMM Pre-ACAL (`ACAL DCV`, `ACAL ALL`, and `*CAL?` Selfcal), and AC Flatness Pre-ACAL.

### Changed
- **Always-Visible Header Countdown Pill & Context-Aware ACAL Wait Modal (`header.rs`, `modals.rs`)**:
  - Updated the top-bar status pill (`ServiceOpProgressState::header_pill_text`) to keep the live `MM:SS left` (or `+MM:SS over`) countdown suffix pinned and never truncated away on narrow windows, styled with high-contrast amber for active `ACAL` / `Selfcal` runs and a detailed `MM:SS` hover tooltip.
  - Updated the wait modal (`modals.rs`) to tick live every second in `MM:SS` format, transition cleanly to overtime indication (`+MM:SS`) if hardware runs past the estimate, and display context-aware DMM Auto-Calibration (`ACAL` / `Selfcal`) title and guidance instead of calibrator-only `STBY` text.

## [0.8.51] - 2027-01-02

### Added
- **Auto-Scheduled `CAL_CHK` & Self-Diagnostics for Fluke 57xx Calibrators and Fluke 5790A/5790B Voltmeters**:
  - Added `ServiceScheduleConfig`, `ServiceScheduleCycleRecord`, `ServiceScheduleStatus`, and crash-safe CSV logging (`service_schedule_history.csv`) in `pandora-core` (`service_scheduler.rs`).
  - Added `EngineCommand::{StartServiceSchedule, StopServiceSchedule, UpdateServiceSchedule, TriggerServiceScheduleNow}` and `EngineEvent::ServiceScheduleStatus` with background timer execution in `EngineWorker` (`engine.rs`), reusing verified non-invasive `STBY` `CAL_CHK`, `*TST? + DIAG` (`DIAGFLT CONT`), and Fluke 5790A/5790B `*TST?` / `DIAG ALL` routines while stopping cleanly on `Reset All (Esc)` / `EmergencyStandby`.
  - Added the **Auto-Scheduled CAL_CHK & Self-Diagnostics** card in the **Service & CalCheck** panel (`calcheck_service.rs`) with IAL-gated task checkboxes (`57xx CAL_CHK`, `57xx Full Diagnostics`, `5790A/B Self-Test`, `5790A/B Full Diagnostics`), interval presets (`1h`, `4h`, `6h`, `12h`, `24h`, `7d`) plus custom minutes (`1..=43200 min`), simulated accelerated tick support, live next-run countdown, `Start Schedule` / `Stop Schedule` / `Run Cycle Now` controls, collapsible recent run history, and session persistence in `LastSessionSnapshot` (`presets.rs`).

## [0.8.50] - 2027-01-02

### Added
- **Multi-Calibrator Ratiometric Support & Redesigned `OHM-DCC` Test Points Table**:
  - Added `DccTerminalSourceType` (`DUT calibrator`, `Reference calibrator`, `Fixed standard`), per-terminal IAL source/footprint/uncertainty fields (`rx_source_type`, `rx_source_token`, `rx_footprint_id`, `rx_uncert_ppm`, `rs_source_type`, `rs_source_token`, `rs_footprint_id`), and `Mil6010bConfig::expected_is_ma()` (`Test Is (mA) = Ix * (Rx / Rs)`) in `pandora-instruments-bridges` / `pandora-instruments`.
  - Added pure-IAL driver cardinal and resistance uncertainty lookup helpers (`dcc_cardinal_choices_for_driver`, `dcc_nearest_cardinal_for_driver`, `calibrator_family_for_driver_id`, `driver_id_for_calibrator_family`, and `lookup_ial_resistance_uncertainty_ppm`) in `pandora-core`.
  - Extended `.pps` protocol spell serialization and parsing to round-trip all multi-calibrator `OHM-DCC` fields (`dcc_rx_type`, `dcc_rx_source`, `dcc_rx_footprint`, `dcc_rx_unc`, `dcc_rs_type`, `dcc_rs_source`, `dcc_rs_footprint`).

### Changed
- **Redesigned `OHM-DCC` Table in Test Points Editor (`sequencer.rs`)**:
  - Replaced legacy `Range` / `Value` / `Unit` / `Ref Rs (Ω)` columns with exact ratiometric `OHM-DCC` columns: `RX Type`, `RX Source`, `RX Value`, `RS Type`, `RS Source`, `RS Value`, `Test Ix (mA)`, readonly `Test Is (mA)`, `Rx Unc (ppm)`, and `Rs Unc (ppm)` (dropping the redundant `Unit` column).
  - Selecting `Fixed standard` for `RX Type` or `RS Type` provides a dropdown of resistance Fixed Point Standards defined in Bench Connection / Block Diagram, greys/disables the corresponding `Source` selector, locks `Value` to the standard's resistance, and loads its uncertainty from IAL metadata.
  - Selecting `DUT calibrator` or `Reference calibrator` populates `RX Source` / `RS Source` with that active IAL driver's resistance cardinals and auto-loads `Rx Unc (ppm)` / `Rs Unc (ppm)` from the IAL instrument library.
- **Dual-Calibrator Ratiometric Engine Execution (`engine.rs` & `app.rs`)**:
  - Updated `propagate_diagram_to_bench_and_params` to prefer active `MeasurementReference` / `Standard` calibrators for `mil6010b_rs_source` and resolve per-instance `endpoint_override` addresses cleanly.
  - Updated `OHM-DCC` execution across Fluke 57xx, Fluke 5450A, and Datron 4708/4808 campaigns to program and read back `Rx` and `Rs` terminals according to each point's `rx_source_type` and `rs_source_type` (`DUT calibrator`, `Reference calibrator`, or `Fixed standard`).

## [0.8.49] - 2027-01-02

### Added
- **Pure-IAL Capability Routing & Multi-Instance Instrument Support (`BenchSetup` & `RunConfiguration`)**:
  - Added capability- and role-based query methods on `BenchSetup` (`active_instances_with_footprint`, `active_instances_by_role`, `active_instances_with_capability`, `active_instances_for_driver`, `has_active_capability`, `has_active_reference_dmm`, `has_active_ac_transfer_standard`, `has_active_dcc_bridge`, and `duplicate_endpoint_overrides`) in `pandora-instruments`.
  - Added pure-IAL routing and mutation helpers on `RunConfiguration` (`has_reference_dmm`, `has_ac_transfer_standard`, `has_dcc_bridge`, `ensure_ial_bench`, `set_reference_dmm_enabled`, `set_ac_transfer_standard_enabled`, `set_dcc_bridge_enabled`).
  - Enabled multiple active instances of the same instrument model on distinct addresses in `BenchSetup` / `BenchCoordinator` validation (e.g., dual calibrators or dual DMMs with distinct footprints and addresses) while rejecting accidental duplicate active endpoint addresses.

### Changed
- **Eliminated Legacy Model-Named Config Booleans Across Engine, GUI, Web, TUI, MCP & Reports**:
  - Removed `meter_3458a_enabled` and `mil6010b_enabled` from `RunConfiguration`, removed `meter_5790a_enabled` from `Cal5700App`, and migrated `ResolvedPlan`, `SavedBenchPreset`, `LastSessionSnapshot`, `pandora-web` (`web_server.rs` / `web_ui.html`), `pandora-reporting`, `pandora-gui` panels, `tui_runner.rs`, and `mcp.rs` to capability-named routing (`reference_dmm_enabled`, `ac_transfer_standard_enabled`, `dcc_bridge_enabled`), preserving backwards-compatible JSON deserialization aliases for existing saved bench files.
  - Simplified `propagate_diagram_to_bench_and_params` so the active IAL `BenchSetup` and `FootprintInventory` serve directly as the single source of truth without hardcoded model-name synchronization loops, including dual-source DCC bridge binding across multiple calibrator instances.

## [0.8.48] - 2027-01-02

### Added
- **Calibrator History Analytics Redesign (`Timeline Audit` & `Stability Audit` + Fleet Health)**:
  - Redesigned the **Calibrator History Analytics** workspace (`cal_deep_analyzer_ui.rs`) into two primary tabs:
    - **1. Timeline Audit** (Primary): Interactive multi-year chronological event pin strip with `A ↔ B` cursors (click to set Target `B`, Shift+Click to set Baseline `A`), Same-Instrument Time and Cross-Instrument S/N A/B delta charts & ledgers, plus a **Fleet Health** cross-S/N comparison chart and ranked table identifying the best-performing serial number unit (`Rank 1 BEST`) across all or selected constants.
    - **2. Stability Audit** (Secondary): Master-detail constant workbench featuring a searchable/filterable **Sparkline Constant Sidebar** with **multi-constant checkbox selection** (`Top 5 Drifters`, `All Filtered`, `Clear`) so multiple constants can be overlaid and compared simultaneously across **Drift Timeline**, **Thermal Correlation**, **Forecast (30/90/180/365d)**, and **Step-Jump Alerts**.

### Removed
- **Removed Software ±42 V High-Voltage Interlock (`allow_hv_above_42v`) from `WriteGateMode` & GUI**:
  - Removed the `allow_hv_above_42v` interlock field from `WriteGateMode` (`VerificationOutput`, `ExtendedStandardOutput`, `CalibrationUnlocked`, `InteractiveConsole`), removed the **Unlock High-Voltage Output** checkbox card from **Calibration Parameters**, and removed blocking `ConfirmHighVoltage` popups during Verification, Adjustments, and AC Flatness sweeps.
  - Preserved all hardware protection envelopes (`ProtectionEnvelope`, HP 3458A input limits, Datron per-range & V*Hz limits, Fluke 5440B range ceilings), NVM/calibration write guards, `FORMAT ALL` ban, mandatory pre-calibration backups, and emergency `STBY` / `O0=` pass-through.

## [0.8.47] - 2027-01-02

### Added
- **Driver-Agnostic Diagnostic & Live Telemetry Layer (`DiagnosticNotice` & `InstrumentLiveTelemetry`)**:
  - Added unified `DiagnosticSeverity` (`INFO` / `WARN` / `FAULT`), `DiagnosticNotice`, `TelemetryAuxField`, and `InstrumentLiveTelemetry` abstractions in `pandora-instruments-common`, backed by centralized driver classification and telemetry projection helpers (`classify_instrument_diagnostic`, `classify_bus_payload_severity`, `calibrator_live_telemetry`, and `meter_3458a_live_telemetry`) in `pandora-instruments` with full unit test coverage.

### Changed
- **Decoupled GUI & Engine Diagnostic/Telemetry Consumers from Model-Specific Fault Checks**:
  - Migrated the VFD calibration header deck (`header.rs`), live **I/O Stream Log** (`gpib_monitor.rs`), **Instrument Fault Queue Viewer** (`calcheck_service.rs`), and engine `CAL_CHK` / `Self-Diagnostics` fault loops (`engine.rs`) to consume the unified `DiagnosticNotice` and `InstrumentLiveTelemetry` abstractions instead of calling model-specific fault helpers directly.

### Removed
- **Removed Legacy `Quick Function Test` & `Optimal Metrology` Instrument Settings Presets**:
  - Removed `InstrumentSettingsPreset`, `apply_instrument_settings_preset`, `is_quick_function_preset`, `is_optimal_metrology_preset`, and automatic mode-switch preset overrides so explicit user settings and saved mode profiles remain authoritative without hidden parameter mutations.

## [0.8.46] - 2027-01-02

### Changed
- **Fluke 5700A / 5720A / 5730A Missing Optional Wideband Assemblies (`3904`) Classified as `INFO`**:
  - Added OEM-verified classification (`is_fluke_57xx_info_fault` / `is_fluke_57xx_info_bus_payload`) for Fluke 5700A/5720A/5730A diagnostic code `3904` (`Optional Assemblies A5/A6 Are Missing`) so units without the optional Wideband AC module no longer surface red error faults.
  - Updated **Instrument Fault Queue Viewer** with an explicit **Severity** column (`INFO` in accent blue vs. `FAULT` in red) and separated real fault counts from `INFO` notices in `*TST? / DIAG` status pills and banners.
  - Updated `CAL_CHK` and `Self-Diagnostics` activity logs (`LogLevel::Info`), the live **I/O Stream Log** (`[INFO]` accent highlight instead of red error styling), and the calibrator VFD header readout to treat code `3904` as informational rather than a hardware fault.

## [0.8.45] - 2027-01-02

### Changed
- **Context-Aware Left-Rail Start / Pause / Stop Across Linearity, AC Flatness & WBV Sweeps**:
  - Removed the remaining duplicate inline **Start Linearity Sweep**, **Start AC Flatness Sweep**, **Start WBV Flatness Sweep**, **Pause**, and **Stop & Standby** buttons from the **Linearity** and **AC Flatness / WBV** panels so all automated sweeps and main calibration sequences are controlled exclusively by the single persistent context-aware **▶ Start / ⏸ Pause / ⏹ Stop** bar in the left navigation rail above **Reset All (Esc)** (while preserving local buttons on **Adjustments** and **Service & Backups**).
  - Updated the left-rail **⏹ Stop** button to immediately clear active Linearity, AC Flatness, and WBV sweep running/paused flags alongside triggering emergency standby so all sweep toolbars reflect idle state right away.

## [0.8.44] - 2027-01-02

### Added
- **HP 3458A Pre-Run ACAL & Shared ACAL History**:
  - Added a **Pre-Run ACAL (HP 3458A)** selector (`None`, `DCV`, `AC`, `ALL`) under **Reference Measurement & Bus Timing** when an HP 3458A is active in the bench configuration.
  - Executing ACAL displays a long-operation wait modal (matching Self-Test and CalCheck), verifies the error queue, and appends captured `CAL?` constants (`CAL? 72`, `CAL? 73`, `CAL? 1,1`, `CAL? 2,1`, `TEMP?`) to the shared `cal72_logs/` history store when both applications share the same directory and matching GPIB endpoint.
- **Test Points Editor Mid-Sequence ACAL Gates**:
  - Added **Add ACAL Gate above** / **Add ACAL Gate below** context-menu actions in the **Test Points Editor** to schedule mid-sequence Auto-Calibration gates (`ACAL DCV`, `ACAL AC`, `ACAL OHMS`, `ACAL ALL`) with live wait-modal feedback.
- **Universal Serial Poll (`SPOLL`) & Live-Run I/O Stream Console**:
  - Added a **Serial Poll** button next to **Query** across all applications with an **I/O Stream Log** (`Pandora-Calibration`, `Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`, and `Pandora-PPA`), reporting the IEEE-488 status byte (`STB`) with decoded `MAV`/`ESB`/`RQS` bits.
  - Unlocked the **I/O Stream Log** console (`Write`, `Read`, `Send Query`, `Serial Poll`) during active calibration runs by queuing manual bus commands for execution on the next safe bus timeslot between transactions.
- **Dual-Source MIL 6010B DCC Bridge Orchestration**:
  - Added automatic IAL synchronization when adding or enabling a MIL 6010B DCC Bridge in either **Bench Connection** or **Block Diagram**, enabling DCC bridge options and backfilling `OHM-DCC` points automatically.
  - Added dual-source DCC orchestration so a second programmable resistance-sourcing instrument (e.g., Fluke 5720A as `Rs` reference standard alongside Fluke 5450A as `Rx` DUT) is connected, programmed per test point, settled, and returned to standby cleanly alongside the 6010B.
- **Resizable Results & Plots Chart Pane**:
  - Added a persistent draggable horizontal resize handle below the chart container in **Results & Plots** (`220–900 px`, double-click to reset) so all charts remain manually resizable.
- **Pandora Protocol Spell (`.pps`) Format Upgrade**:
  - Updated `.pps` export/import to include all current Test Points Editor columns (`source`, `zero_null`, and MIL 6010B DCC parameters), a `[settings]` block storing Calibration Parameters, and an `[uncertainty]` dataset block below the main datapoints.
  - Filtered `.pps` exports strictly to enabled points supported by the active IAL bench configuration, implemented targeted subset merging on `.pps` import into more capable setups, added a per-instrument `default_spells/` hook for **Reset Defaults**, and removed the legacy **Saved Procedures** block from **Calibration Parameters**.

### Changed
- **JetBrains Mono PDF Typography & Matching Table Units**:
  - Bundled SIL OFL **JetBrains Mono** (`JetBrainsMono-Regular.ttf`) across all PDF reports for improved numerical legibility and distinct zeros.
  - Wired the Results table's SI vs. relative ppm unit toggle (`report_show_abs_units`) into PDF certificate generation so exported PDFs match the user's selected table units.
- **Universal Network-Loss Resume**:
  - Extended `resume_completed_points` cursor tracking across all verification campaign runners (Fluke 57xx, Datron 4708/4808/4200A, Fluke 5440A/B, Fluke 5450A, Disciplined, DCC Bridge, and Fixed Standards) so `Reconnect & Resume` always continues from the exact interrupted test point.
- **UI Deduplication & Strict IAL Button Gating**:
  - Consolidated **Capture Stage** (`As-Found` / `As-Returned`) to a single selector at the top of **Calibration Parameters**, kept **Disciplined Role Assignment** exclusively in **Calibration Parameters**, kept the **42 V High-Voltage Gate** exclusively in **Calibration Parameters** (removing it from **Adjustments** and **Protocol Profile**), removed legacy **Wiring & Procedure Help** buttons obsoleted by **Block Diagram**, and strictly gated **Protocol Profile** action buttons by active IAL instrument capabilities.
- **Header Status Monitor Formatting & Anti-Jitter Columns**:
  - Hid relative `(±... ppm)` suffixes in header status readouts for near-zero points and deviations exceeding `10,000 ppm`.
  - Replaced dynamic-width inline header separators with fixed, evenly split clipped columns and fixed vertical separators to eliminate text-width UI jitter.

### Fixed
- **Results & Plots Vertical Scroll Single-Row Selection**:
  - Fixed clicking rows below the first visible page in **Results & Plots** unintentionally triggering range multiselect by requiring pointer movement past a drag threshold before engaging drag-selection and clipping the table viewport to the outer scroll clip rectangle.
- **MIL 6010B `Meas M` Priority & 1000 ms SPOLL / `Q` Error Check**:
  - Fixed `OHM-DCC` execution paths so the Test Points Editor's `Meas M` (`mil6010b_override.meas_count`) takes priority over global Calibration Parameters sample counts.
  - Slowed physical MIL 6010B serial-poll pacing (`MIL6010B_MIN_SPOLL_PERIOD`) from `100 ms` to `1000 ms` and added immediate `Q` status/error querying on unexpected non-zero `STB` bytes.

## [0.8.43] - 2027-01-01

### Added
- **Interactive Extreme Tick-Mark Axis Limit Locking Across All Charts**:
  - Added right-click (mouse) and double-tap (touch) extreme tick-mark editing on every X and Y axis boundary (`X Min`, `X Max`, `Y Min`, `Y Max`) across all charts in `Pandora-Calibration`, `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway`.
  - Entering a finite floating-point value locks that chart boundary to the chosen limit; clearing the input to blank (or clicking **Unlock**) removes the lock and immediately restores automatic rescaling.
- **Configurable Clickable Button Visual Affordance**:
  - Added a **Button Style** option (`Subtle Border`, `Tinted Text`, `Border + Tint`) in **Options** (and the Gateway top bar) so clickable buttons are always clearly distinguishable from static labels, defaulting to `Subtle Border` and persisted across sessions.

### Changed
- **Explicit Axis Titles & Units Across All Charts**:
  - Audited all charts across all applications and ensured every horizontal and vertical axis displays a clear title with explicit units (including frequency/test-point labels on shift bar charts, measured-value and count units on datalogger/histogram plots, and temperature/elapsed-time units on gateway and deep-analyzer plots).

### Fixed
- **I/O Stream Log Manual Scroll-Lock & Clear Log Auto-Scroll Reset**:
  - Fixed **I/O Stream Log** (`Clear Trace` / `Clear Log`) across `Pandora-Calibration`, `Pandora-3458A`, and `Pandora-PPA` so manually scrolling away from the latest row by even 1 line locks the viewport at the current position, while clicking **Clear Trace** / **Clear Log** (or **Jump to Latest**) always clears the sequence lock and resets scrolling back to automatic so newly captured lines appear immediately instead of remaining hidden.

## [0.8.42] - 2027-01-01

### Added
- **Post-Gate Thermal Settling Timer**:
  - Added a configurable **Post-Gate Thermal Settling** delay (`0–600 s`, with quick `0 s / 30 s / 60 s / 120 s` presets) in **Calibration Parameters**. After confirming any wiring-change gate, the engine runs an abortable countdown before starting measurements so cable-handling thermal EMF decays cleanly.
- **Fluke 5440A/B Gate Order Selector**:
  - Added a **5440A/B Gate Order** selector (`Divided Output (≤ 2.2 V) first` vs. `Normal Output (> 2.2 V) first`) when Fluke 5440A/B Divider mode (`DIVY`) is enabled. Points are grouped into two contiguous blocks in the chosen order so operators do not have to swap cables unnecessarily at run start.
- **Fluke 5440A/B Dedicated Divider Wiring Group (`DIV_HI` / `DIV_LO`)**:
  - Added `WiringGroup::Fluke5440DividerLeads` so the **Block Diagram** explicitly wires `DIV_HI -> HI` and `DIV_LO -> LO` during Fluke 5440A/B Divided Output gates in both Calibration and Linearity workflows.

### Changed
- **Fluke 5440A/B Full 6-Range Default Test Points**:
  - Expanded the default Fluke 5440A/B DCV verification table to cover all six published ranges (`0–220 mV`, `0.22–2.2 V`, `0–11 V`, `11–22 V`, `22–275 V`, and `275–1100 V`) at `0 V`, `±0.1 V`, `±0.2 V`, `±1 V`, `±2 V`, `±5 V`, `±10 V`, `±15 V`, `±20 V`, `±100 V`, `±200 V`, `±500 V`, and `±1000 V`.
- **Safe Instrument Mode Pre-Selection During 5440A/B Wiring Gates**:
  - Before pausing at a Fluke 5440A/B wiring gate, Pandora now pre-configures the reference DMM to DCV (idle, awaiting trigger) and sets the 5440A/B to `DIVY`/`DIVN` at `0 V` in `STBY` (inactive) so both instruments clearly indicate the upcoming mode while remaining safe during cable changes.
- **Active-Status Gating for Stop Button**:
  - Enabled the `⏹ Stop` button in the left-rail control bar and Adjustments run bar only when a procedure is actively running or paused (dimmed when idle or after completion), while keeping **Reset All (Esc)** always available for hardware emergency standby.

### Fixed
- **Windows `os error 3` on Auto-Fault Diagnostics Bundle & Dismissible Storage Error Banner**:
  - Fixed diagnostic bundle filenames for calibrator labels containing `/` (such as `5440A/B` and `5700A/EP`) by switching the engine call to `filename_slug()` and sanitizing non-filename characters inside `write_debug_capture_bundle_with_tags`, eliminating `STORAGE ERROR: Diagnostics bundle not written: The system cannot find the path specified. (os error 3)`.
  - Wired the header toast `×` button to dismiss standing `STORAGE ERROR` notifications instead of leaving them stuck on screen (while still alerting if a new distinct storage fault occurs later).
- **Consistent Live Capture Plot Across All Measurements**:
  - Fixed the **Results & Plots** Overview tab flashing the live streaming strip chart only during the first measurement (while `completed_results` was empty) and abruptly swapping it out on the second measurement. While a run is active and following live (no completed row pinned), the live capture view now stays consistently visible across every measurement.

## [0.8.41] - 2027-01-01

### Added
- **Unified Export Data Module & Editable File Name Textbox**:
  - Grouped all data and report export options (PDF certificates/reports, CSV, DSV, JSON, dataset save, RAW sample export, and Suncal PDF where applicable) into a single clearly labeled **Export Data** module card across Calibration Results, DUT Linearity, and AC Flatness / Wideband (WBV) workspaces.
  - Added an editable **File Name** textbox pre-filled with a generic default stem (`calibration_results`, `linearity_sweep`, `ac_flatness_sweep`, `wbv_flatness_sweep`) and a one-click **Reset** button so operators can customize output file names before saving; file extensions are appended cleanly and invalid filename characters are sanitized automatically.

### Changed
- **Export Data Available in Novice Mode**:
  - Removed Novice Mode hiding of CSV, DSV, and RAW data export/import controls in Linearity and AC Flatness / WBV views so the full **Export Data** module is always accessible in both Standard and Novice modes.
- **Faster Incremental Workspace & Test Builds**:
  - Pinned internal workspace library crates (15 crates that do not read `CARGO_PKG_VERSION`) to `"0.8.0"` so patch version bumps no longer force full workspace recompilation across untouched crates, while `pandora-gui`, `pandora-core`, and `pandora-web` continue tracking `[workspace.package] version`.
  - Configured `[profile.dev]` and `[profile.test]` with `debug = "line-tables-only"` and `debug = 0` for external dependencies to reduce dev/test link memory and link latency without affecting `[profile.release]` binaries.

## [0.8.40] - 2027-01-01

### Added
- **Fluke 5450A Wiring Gates & Diagnostics**:
  - Added operator wiring confirmation gates (`OperatorGate::WiringChange`) to Fluke 5450A verification campaigns at campaign start and across 4-wire, 2-wire, High-Z External Guard (`≥ 10 MΩ`), and MIL 6010B DCC Bridge transitions, automatically placing the 5450A in `OPEN;` standby before every gate.
  - Added dedicated Fluke 5450A and Fluke 5440A/B Diagnostics & Self-Test cards in **Service & Backups** (with `STAT;` status check and read-only EAROM `PERSONALITY` readout for the 5450A).
- **Per-Mode Parameter Profile Persistence**:
  - Switching between calibration modes (e.g. Basic Calibration, Quick Check, Extended Calibration, Disciplined Calibration) now preserves and restores each mode's NPLC, samples per point, discard count, soak delay, and settling settings independently.
- **3-Position Sample Chart X-Axis Selector & Block Diagram Wheel Zoom**:
  - Replaced the Sample Chart X-axis checkbox/toggle with a 3-position selector (`Samples | Elapsed | Timestamp`) that works for both live streaming bursts and selected completed points.
  - Added smooth mouse-wheel zoom when hovering over the **Block Diagram** canvas.

### Changed
- **Strict IAL Bench Personality Gating**:
  - Gated Adjustments Section 4 (*Certified External Standards & Security Passcodes*) strictly to Fluke 57xx calibrators and gated Reference DMM adjustment setup to enabled reference meters.
  - Fixed **Service & Backups** Datron diagnostics card gating (`is_datron()` instead of `!is_fluke()`) so Fluke 5450A and 5440A/B never display Datron 4708/4808 controls.
  - Scoped **Deep-Cal Analyzer** S/N datasets automatically to the active IAL bench personality (instrument model and serial number).
- **Uncertainty Editor Consistency**:
  - Removed the non-functional `Custom Fixed (ppm)` spec selection option and upgraded per-point **Reference Override** to accept relative `ppm`, `%`, and absolute SI / engineering entries (`µV`, `mΩ`, `1e-6 V`, etc.) consistently alongside **Source Override**.
- **UI Deduplication & Unified Page Scrolling**:
  - Removed duplicate Start/Pause/Stop&Standby run controls from **Calibration Parameters** and **Test Points Editor** (retaining the single left-rail controls), removed duplicate Stage selectors from **Test Points Editor** and the Plots toolbar, and removed redundant mode sub-descriptions under verification mode cards.
  - Relocated **Color-Neutral Verdicts** from the Results table toolbar into the global **Options** drawer.
  - Expanded Test Points Editor and Results tables to content height so each page scrolls cleanly with a single outer vertical scrollbar.
- **Block Diagram & draw.io Export Polish**:
  - Upgraded `export_drawio_xml` to emit orthogonal routing (`edgeStyle=orthogonalEdgeStyle`), normalized terminal anchor coordinates (`exitX`/`exitY`/`entryX`/`entryY`), clean lane-separated orthogonal waypoints, and neutral grey styling for Auxiliary/Interconnect blocks.
  - Omitted redundant interconnect footprint IDs from individual wire labels in the Block Diagram canvas.
- **Square-Bracket Unit Labels**:
  - Standardized remaining sample chart axis and legend labels (`Error [ppm]`, `Measured Value [unit]`, `Measured Zero [unit]`, `Mean [ppm]`, `±Total Uncert [unit]`) to square brackets.

### Fixed
- **Graceful Network-Loss Pause & Resume on Socket Timeouts**:
  - Fixed mid-measurement LAN/gateway disconnects that surfaced as socket read timeouts (`read_to_eoi`) or follow-up `os error 10065` cleanup errors aborting the run instead of opening the **Network Connection Lost** recovery modal.
  - Persisted the completed point cursor across `ReconnectAndResume` so resumed Fluke 5450A and 5440A/B runs continue from the interrupted point rather than restarting from point 1, and fixed reconnect identity polling for Fluke 5450A (`STAT;`) and 5440A/B (`IDENT;`).
- **Hardware Wiring Gate Auto-Confirm Bug**:
  - Fixed `is_both_sim || config.auto_confirm_gates_in_sim` boolean logic in Fluke 5440A/B Verification and Linearity sweeps (now `&&`) so wiring gates always halt properly on real hardware.
- **As-Returned Stage Isolation**:
  - Fixed standalone **As-Returned** captures duplicating readings into **As-Found** (`pre_stats`); As-Found now remains empty until explicitly captured.
- **Live Sample Chart Auto-Scale, Reset Zoom, and `±Spec` Lines**:
  - Fixed live sample bounds calculation, Reset Zoom, and horizontal dashed `±UUT Spec` tolerance lines ignoring `live_post_samples` during **As-Returned** runs (previously defaulting to `±2 ppm`).
- **Lab Sensor Auto-Connect**:
  - Configured hardware lab sensors now automatically trigger a non-blocking poll on application startup and whenever **Connect & Verify** is clicked in **Bench Connection**, without requiring a manual click on *Test Lab Sensor*.

## [0.8.39] - 2027-01-01

### Added
- **Fluke 5440A/B Precision Voltage Divider (`DIVY`/`DIVN`) with Operator Wiring Gate**:
  - Added opt-in Divided Output support (`fluke_5440_divider_mode`) for Fluke 5440A/B DCV verification and DUT Linearity sweeps on ranges up to `±2.2 V` (`0–220 mV` at `0.01 µV` resolution and `0.22–2.2 V` at `0.1 µV` resolution).
  - Automatically parks the calibrator in `STBY` and pauses at an operator wiring gate whenever switching between the front-panel `DIVIDED OUTPUT` binding posts (`DIVY`, `≤ 2.2 V`) and the normal `OUTPUT` binding posts (`DIVN`, `> 2.2 V`), and applies the published Fluke 5440B divider specification table when divider mode is active.
  - Added Fluke 5440A/B range presets (`220 mV [Divider, DIVY]`, `2.2 V [Divider, DIVY]`, `11 V`, `22 V`, `275 V`, `1100 V`) and a `5440B Divider [DIVY, ≤ 2.2 V]` toggle in the Linearity panel, enforcing the `±2.2 V` hardware divider ceiling with a clear operator message on higher ranges.
- **Pre-ACAL Estimated Completion Time Indicators**:
  - Displayed estimated hardware durations (`~2.5 min` for `ACAL DCV`, `~12–14 min` for `ACAL ALL`, `~2–3 min` for `Selfcal (*CAL?)`) in the Linearity Pre-ACAL selector, inline beside the dropdown, and inside live engine status banners while ACAL executes.

### Changed
- **Fluke 5440A/B Linearity Mode Gating**:
  - Disabled non-DCV function choices (`ACV`, `OHM`, `DCI`, `ACI`) in the Linearity panel whenever a Fluke 5440A/B calibrator is assigned, automatically keeping the sweep on `DCV`.
- **Linearity & Calibration Results Unit Brackets & Column Title**:
  - Renamed the Linearity DMM internal temperature column header from `DMM °C` to `DMM_int [°C]`.
  - Standardized unit delimiters to square brackets (`[...]`) across Linearity and Calibration Results headers and plot labels (`Raw [ppm FS]`, `INL [ppm FS]`, `1σ [ppm FS]`, `Shift [ppm]`, `Temperature [°C]`, `Humidity [%]`, `Pressure [hPa]`).

### Fixed
- **Missing Environmental Sensor Temperature Placeholder (`23 °C`)**:
  - Fixed Fluke 5440A/B and Fluke 5450A verification runs (and Fluke 5440A/B Linearity sweeps) recording a hardcoded `23.0 °C` fallback from `config.ambient_temp_c` when no environmental sensor is configured; all paths now poll the unified throttled lab/THP sensor reader and record `None` (blank) when no temperature sensor is active.

## [0.8.38] - 2027-01-01

### Fixed
- **Deterministic Web Security PIN Digest Unit Test (`pandora-web`)**:
  - Replaced the nondeterministic `!digest.contains("4829")` substring check in `web_security_salted_sha256_pin_hash_verify_and_clear` (which could fail intermittently whenever a random salted SHA-256 hex digest naturally contained the 4-hex-character substring `"4829"`) with deterministic checks verifying the 32-character hex salt, 64-character hex digest format, non-plaintext storage, and salted-vs-unsalted SHA-256 inequality.

## [0.8.37] - 2027-01-01

### Removed
- **32-Bit Linux x86 (`linux-i386` / `i686-unknown-linux-gnu`) Release Builds**:
  - Dropped the `pandora-linux-i386` build target from `.github/workflows/publish-release.yml`, completing removal of all 32-bit x86 (`windows-i386` and `linux-i386`) release builds while retaining the four active release targets (`windows-amd64`, `linux-amd64`, `linux-arm64`, and `linux-armhf`).
  - Removed the `("linux", "x86")` release-asset mapping from `pandora-web::updater` and updated updater unit tests and release documentation (`README.md`, `DESIGN.md`, `CODE_SIGNING_POLICY.md`, `CONTRIBUTING.md`) accordingly.

### Fixed
- **Standalone `pandora-web` `smu` Feature Propagation**:
  - Added `"pandora-reporting/smu"` to `[features].smu` in `crates/pandora-web/Cargo.toml` so standalone `cargo test -p pandora-web` builds compile `ppa_web` cleanly without relying on workspace feature unification.

## [0.8.36] - 2027-01-01

### Changed
- **Workspace Modularization — Phase 3 App & Instrument Family Splits (`pandora-ui-common`, `pandora-instruments-*`)**:
  - Split monolithic `pandora-instruments` (~51k lines) into five focused, parallel-compiling family crates behind the existing `pandora-instruments` facade (zero downstream API churn):
    - `crates/pandora-instruments-common`: shared live-state snapshots (`CalibratorLiveState`, `Meter3458ALiveState`, `HardwareStateCertainty`, `CalibratorModel`, `CalFunction`, `InstrumentReferenceDocs`), units/formatting helpers (`units`), THP sensor re-exports (`thp_sensor`), and display-label sanitization.
    - `crates/pandora-instruments-calibrators` (~12.0k lines): Fluke 5700A/5720A/5730A (+5725A), Fluke 5440A/B, Fluke 5450A, and Datron 4708/4808/4200A drivers.
    - `crates/pandora-instruments-dmms` (~30.0k lines): HP 3458A, Fluke 5790A, Datron 1271/1281/4950, Fluke 8508A, Keithley 182/2001/2002/2182/DMM6500, HP 34420A, and Siglent SDM3065X drivers.
    - `crates/pandora-instruments-bridges` (~1.3k lines): MIL 6010B DCC resistance bridge driver.
    - `crates/pandora-instruments-smu` (~5.6k lines): SMU, electrometer, and thermal chamber / TEC controller drivers, gated behind the `smu` Cargo feature (enabled by default).
  - Extracted shared desktop UI foundation (~6.6k lines: `theme`, `grid`, `formatting`, `file_dialog`, `linked_plot`, `branding`, `screenshot`) out of `pandora-gui` into `crates/pandora-ui-common`, re-exported from `pandora-gui` for zero API churn.
  - Added Cargo feature flags on `pandora-gui` (`app-3458a`, `app-ppa`, `app-gateway`, all enabled by default) with `required-features` on optional binaries (`Pandora-3458A`, `Pandora-PPA`, `Pandora-Gateway`) and end-to-end `smu` feature propagation across `pandora-instruments`, `pandora-core`, `pandora-reporting`, and `pandora-web` so lean `Pandora-Calibration` builds (`--no-default-features`) skip compiling SMU/electrometer drivers, PPA characterization modules, and Gateway Workbench modules completely.
  - Pure structural refactor with zero functional regressions: all instrument safety boundaries (`WriteGateMode`, >100 V HV interlock, `ProtectionEnvelope`, mandatory pre-calibration backup, `StandbyOnDrop`, OEM live-adjustment validation gates) and pinned format/migration tests remain unchanged.

## [0.8.35] - 2027-01-01

### Changed
- **Workspace Modularization — Phase 2 Crate Extractions (`pandora-analysis`, `pandora-web`)**:
  - Extracted metrology statistical analysis, Allan variance (OADEV/MDEV/TDEV), deep calibration drift & A/B comparison analytics, GUM/Monte Carlo distribution propagation, per-point uncertainty budget calculation engines, and Sandia PSL SunCAL YAML/HTML exporters (`cal72_analyzer`, `cal_deep_analyzer`, `gum_mc`, `datalog_suncal`, `uncertainty_budget`, ~7.6k lines) out of `pandora-core` into a dedicated `crates/pandora-analysis` workspace crate while keeping serializable config schemas and per-S/N history store writers in `pandora-core`.
  - Extracted the embedded HTTP/1.1 + JSON web console servers, PPA web console, embedded HTML UI assets (`web_ui.html`, `wiring_help.html`, `ppa_web_ui.html`), shared numeric control limits (`limits`), GitHub release checker core (`updater`), `AppFlavor`, and embedded branding asset bytes (~16.2k lines) out of `pandora-gui` into a dedicated `crates/pandora-web` workspace crate with zero `egui`/`eframe` dependency, re-exported in `pandora-gui` for zero API churn.
  - Pure structural refactor with zero functional regressions: all instrument safety boundaries (`WriteGateMode`, >100 V HV interlock, `ProtectionEnvelope`, mandatory pre-calibration backup, `StandbyOnDrop`, OEM live-adjustment validation gates), web PIN/origin/DNS-rebinding security gates, and pinned format/migration tests remain unchanged.

## [0.8.34] - 2027-01-01

### Fixed
- **Deterministic Post-Timeout MAV Drain & Emergency Standby Tests (`pandora-transport`, `pandora-core`)**:
  - Replaced wall-clock `thread::sleep` injection of late replies in `prologix_post_timeout_mav_drain_discards_late_reply_retained_across_clear` and `vxi11_post_timeout_mav_drain_discards_late_reply_retained_across_clear` with deterministic post-Q2 output-queue injection, eliminating intermittent CI test flakes on loaded Windows runners when timeout and quiet-drain windows exceeded the 260 ms sleep threshold.
  - Updated `emergency_standby_mid_point_keeps_completed_points_parks_source_and_records_abort` to await `EngineEvent::ResetAllCompleted` alongside `EngineEvent::CampaignFinished` before inspecting post-interrupt bus events, eliminating the race between the campaign abort path and the out-of-band emergency standby thread.

## [0.8.33] - 2027-01-01

### Changed
- **Workspace Modularization — Phase 1 Crate Extractions (`pandora-cal-specs`, `pandora-records`, `pandora-reporting`)**:
  - Extracted static published OEM manufacturer specification tables (`fluke57xx_specs`, `datron_specs`, `manual_specs`, `CalibratorFamily`, `CalibrationValidationStatus`, ~15.2k lines) into a dedicated `crates/pandora-cal-specs` workspace crate, re-exported from `pandora-core` for zero API churn.
  - Extracted digital calibration report schemas, pipe-delimited record journal wire framing, CSV/DSV schema helpers, versioned record migrations, and idempotent startup log migration (`cal_report`, `journal_wire`, `record_upgrade`, `log_migration`, ~2.5k lines) into `crates/pandora-records`, preserving all pinned JSON/CSV format and migration compatibility guarantees.
  - Extracted all `printpdf` vector PDF certificate/report generators, embedded DejaVu font assets, and PPA PDF/Excel exporters (`report`, `vi_export`, `datalog_pdf`, `deep_cal_pdf`, `thermal_sweep_pdf`, `uncertainty_budget_pdf`, ~9.5k lines) into `crates/pandora-reporting` with runtime hook registration (`install_pdf_report_hooks`), removing `printpdf`, `owned_ttf_parser`, `lopdf`, and embedded TTF font bytes from `pandora-core`.
  - Pure structural refactor with zero functional regressions: all instrument safety boundaries (`WriteGateMode`, >100 V HV interlock, `ProtectionEnvelope`, mandatory pre-calibration backup, `StandbyOnDrop`, OEM live-adjustment validation gates) and pinned format/migration tests remain unchanged.

## [0.8.32] - 2027-01-01

### Added
- **Shared IAL Parameter Editor Across Bench Connection & Block Diagram (`pandora-gui`)**:
  - Added unified `BlockDiagramPanel::show_ial_footprint_editor` reused in both **1. Bench Connection** (for additional IAL instruments such as Fluke 742A fixed point standards) and the **Block Diagram** Inspector, allowing direct editing of role, enabled state, display tag, manufacturer, model, serial number, user notes, Fixed Point Standard parameters (function, nominal/calibrated value, uncertainty, TC α/β, reference temperature, calibration date, max power), and Interconnect properties (cable driver, wire type, length, connector, thermal EMF, lead resistance) with live synchronization.
  - Displayed key IAL parameters (calibrated value, expanded uncertainty, TC/Tref/calibration date, or interconnect specs) directly on **Block Diagram** instrument boxes with automatic vertical spacing so labels never overlap terminal binding posts.
- **Disciplined Mode DUT DMM Card Parity & Topology Role Assignment (`pandora-core`, `pandora-gui`)**:
  - Added `DisciplinedRoleAssignment` (`A = Reference DMM -> B = DUT DMM` vs `A = DUT DMM -> B = Reference DMM`) configurable both on the **Calibration Parameters → Transfer Method** line and inside **1. Bench Connection** when Disciplined Calibration mode is active.
  - Replaced the standalone Disciplined DMM block in **1. Bench Connection** with the standard Instrument endpoint card (`DUT DMM (B)` / `DUT DMM (A)`) with full backend, user tag, display-identify, and Test/Validate parity.
- **Universal Adjustment Dry-Run Protocol Support (`pandora-core`, `pandora-gui`)**:
  - Extended `simulate_adjustment_plan` with dedicated zero-bus-I/O Dry-Run command previews for **Fluke 5450A** (2-Wire Enhancement, SPCAL EAROM, and `PERSONALITY`), **Fluke 5440A/B**, and **Datron 4200A** (AC-only Section 8, zero DCV/OHM steps), alongside existing Fluke 57xx, Datron 4708/4808, and Reference DMM adjustment previews, and added a one-click **Preview 5450A Dry-Run Protocol** action in the Fluke 5450A Adjustments card.

### Changed
- **Test Points Editor Bench-Support Filtering & Suite-Disabled Row Graying (`pandora-gui`)**:
  - Points and function tabs that cannot be executed by the active bench instrument configuration are now hidden in **Test Points Editor**, while supported points whose function suite is currently unchecked in **Calibration Parameters → Function Suites** remain visible and grayed out with an explanatory hover hint and suite-disabled badge.
- **Per-Instrument Adjustments Page Card Gating (`pandora-gui`)**:
  - **5. Adjustments** now dynamically displays only adjustment procedure cards matching the active enabled calibrator and/or enabled Reference DMM (hiding unrelated 57xx or DMM cards when those instruments are not active), and displays an informational banner noting that passive Fixed Point Standards support verification/calibration only (no electronic NVM adjustment).

## [0.8.31] - 2027-01-01

### Changed
- **Fluke 5450A OEM-Validated Live Adjustments (`pandora-instruments`, `pandora-transport`, `pandora-core`)**:
  - Completed line-by-line IEEE-488 command and safety audit against the Fluke 5450A Instruction Manual (P/N 713800, §§2-9, 2-20, 2-28 Tables 2-6 & 2-7, 4-27, 4-36, and 4-37) and promoted `CalibratorFamily::Fluke5450A` to `CalibrationValidationStatus::OemValidated`, unlocking live hardware execution of volatile 2-Wire Enhancement, non-volatile `SPCAL` EAROM adjustment, and `PERSONALITY` writes behind `WriteGateMode::CalibrationUnlocked` and rear-panel `STAT;` switch verification.
  - Updated `Fluke5450aDriver::run_two_wire_enhancement` and `Fluke5450aDriver::spcal_adjust_point` to use the extended `ENTRY <number>;` command directly (which enters the value and transitions to `ERROR` mode per Table 2-7) without sending a redundant `ENTRY MODE;` prefix or an out-of-mode `ENTER;` suffix, followed by a single `ENTRY MODE;` → `ENTER;` commit for volatile 2-Wire Enhancement (§2-20 step 7).
  - Hardened `Fluke5450aDriver::spcal_adjust_point` to require rear-panel `STAT;` state `SPCAL` specifically (rejecting `NORMAL` `CAL` ratio-divider mode) and to reject 4-wire `SHORT` adjustment (per §4-27, only the 2-wire short offset is calibrated).
  - Hardened `Fluke5450aDriver::set_personality` to verify that the rear-panel `CALIBRATION` switch is enabled (`CAL` or `SPCAL`) before sending `PERSONALITY <text>;` (per Table 2-7 and §4-36).
  - Updated `build_entry_cmd` to emit fixed-decimal ohms for all values below `10 MΩ` so small resistance offsets never emit negative scientific exponents (`E-`).
  - Updated `Sim5450AState` in `pandora-transport` to mirror the audited hardware state machine (`ENTRY <number>;` immediate transition to `ERROR`, `ENTER;` rejected outside `ENTRY` mode, and `PERSONALITY` rejected while calibration switch is disabled).

### Fixed
- **Fluke 5450A Default Verification 2-Wire Compensation Clarity (`pandora-core`)**:
  - Confirmed default Fluke 5450A verification campaigns keep hardware `2 WIRE COMP OFF;` and updated phase status text so 2-wire verification points no longer display `"2W Comp"` when hardware 2-wire compensation is disabled.

## [0.8.30] - 2027-01-01

### Added
- **Multi-Channel TCP RTD Datalogger Support (NI cDAQ-9174 / NI 9216) in Standardized Lab Sensors (`pandora-environmentals`, `pandora-core`, `pandora-gui`)**:
  - Added `EnvSensorProtocol::TcpRtdCdaq` (`TCP RTD Server (NI cDAQ / 9216)`) supporting connect-and-read TCP multi-channel Pt100 RTD servers returning comma-separated °C readings terminated by `,END` (with clean `No data available,END` handling and never falling back to synthetic `0.0`).
  - Added configurable `rtd_channel` selection (`Mean (all channels)` or individual `Channel 0 (ai0)` through `Channel 7 (ai7)`), automatic port default switching (`3333` for TCP RTD servers), and per-channel temperature readout display (`ch0..chN`) in **Lab Configuration → 2. Standardized Lab Sensors** for both **Combined** and **Separate Channels** topologies.
  - Added simulated 4-channel RTD synthesis and loopback TCP unit tests (`parse_cdaq_rtd_payload` and `tcp_rtd_cdaq_client_reads_connect_and_send_server_in_combined_and_separate_modes`).

### Fixed
- **Unified Lab Sensor Polling & Temperature-Only Sensor NaN Guard (`pandora-core`)**:
  - Updated `poll_env_sample_throttled` so active campaigns poll unified **Standardized Lab Sensors** (including NI cDAQ / 9216 TCP RTD, HTTP JSON/CSV, and Separate Channels) rather than only the legacy LAN THP endpoint.
  - Filtered non-finite optional humidity/pressure values via `unpack_env_tuple` so temperature-only sensors (such as RTD dataloggers without humidity/barometer channels) record `None` instead of `NaN` for missing RH/pressure fields.

## [0.8.29] - 2027-01-01

### Fixed
- **Independent DUT vs. Reference Uncertainty Intervals & Zero-Point 4W Resistance Floor (`pandora-core`)**:
  - Fixed `CalibratorFamily::Fluke5450A` in `evaluate_point_uncertainty` using the reference interval instead of the DUT interval (`cal_spec_interval`), ensuring DUT and reference specification intervals are evaluated strictly independently and combined only at the intersection.
  - Added `SampleBurstStats::compute_zero_point_with_discard` and zero-point floor handling in `live_eval::lookup_published_driver_spec_ppm` and `uncertainty_budget::evaluate_point_uncertainty` so zero/short points with small characterized residuals (e.g. `35 µΩ` `SHORT` readback on a `10 Ω` 4-wire range) normalize against the active DMM full-scale range instead of dividing by the tiny residual resistance (yielding the exact published `±50 µΩ` 1-year / `±30 µΩ` 24-hour HP 3458A 10 Ω 4W zero floor).
  - Populated `ref_uncert_ppm` and `tur` directly during Fluke 5450A verification campaigns.
- **Live Sample Bezel Units Across All Reference DMMs (`pandora-core`, `pandora-gui`)**:
  - Prioritized the active `LiveSampleEvent::function` over stale polled bezel units in `HeaderPanel::resolve_dmm_unit_hint` (both the unified DMM bezel and the standalone 3458A bezel) and emitted updated DMM live state immediately after range configuration in `run_fluke5450a_campaign`, so resistance always displays in `Ω`, voltage in `V`, and current in `A`.
- **HP 3458A `TARM SGL` Resilience to Out-of-Sync GPIB Responses (`pandora-instruments`)**:
  - Updated `read_burst_streaming_cancellable` so a stray non-numeric response on a shared GPIB/VXI-11 bus (e.g. an out-of-sync `0,"NO ERROR"` string) performs a short drain read and retries within the 3-attempt loop instead of aborting the entire campaign on attempt 0.
- **Full-Page Auto-Showing Vertical Scrollbar on Test Points & Uncertainty Editor (`pandora-gui`)**:
  - Wrapped both **Points Table** and **Test Points Uncertainty Editor** in the unified full-page vertical `ScrollArea` (visible only when content overflows the viewport) with horizontal scrolling dedicated to the wide uncertainty budget table.
- **Touchscreen Single-Tap Responsiveness (`pandora-gui`)**:
  - Increased `egui::InputOptions::max_click_dist` from `6.0` pt to `11.0` pt for pointer input and `20.0` pt whenever `Event::Touch` is active (with `max_click_duration = 0.8 s`, `interact_radius = 6.0`, and `animation_time = 0.06 s`) so finger taps on touchscreens register reliably on the first tap without interfering with mouse header drags.

## [0.8.28] - 2027-01-01

### Added
- **Global Left-Pane Run Controls & Instrument Compatibility Matrix (`pandora-gui`)**:
  - Added context-aware **Start / Pause / Stop** buttons directly above **Reset All (Esc)** in the left navigation rail (controlling the active Linearity, AC Flatness, or WBV sweep when on those pages, and the main calibration sequence on primary pages), with compressed vertical spacing for smaller screens.
  - Applied the active instrument compatibility matrix to hide unsupported test pages (**WBV Test** gated to Fluke 57xx + 5790A WBV or Datron 4808 Opt 70; **AC Flatness** hidden for DCV-only / resistance-only calibrators; **Linearity** hidden for resistance-only calibrators).
- **Universal `Ctrl+A` & Right-Click `"Select All"` Across Data Tables (`pandora-gui`)**:
  - Added `"Select All (Ctrl+A)"` to the shared `Grid` cell context menu and enabled `Ctrl+A` table selection even before clicking a cell when no text input has keyboard focus.
- **Per-Point Source Uncertainty Override in Relative (`ppm` / `%`) or Absolute SI Units (`pandora-core`, `pandora-gui`)**:
  - Added `per_point_source_abs_overrides` and `parse_uncertainty_override_input` so **Test Points Uncertainty Editor** accepts relative (`12.5 ppm`, `0.01%`) or physical SI / exponent entries (`5 uV`, `2 mOhm`, `1e-6 V`) on both zero points and non-zero points.
- **Per-Point Measurement Uncertainty Error Bars & Global Symmetric Metrology Y-Axis Snapping (`pandora-core`, `pandora-gui`)**:
  - Added vertical `±U(k=2)` measurement uncertainty error bars with end-caps to every kept sample on PDF per-point charts (`report.rs`).
  - Applied standard symmetric metrology y-axis snapping (`±0.05, ±0.1, ±0.2, ±0.25, ±0.5, ±1.0, ±2.0, ±2.5, ±5.0, ...`) to both PDF per-point plots and GUI calibration strip charts (`plots.rs`).

### Changed
- **Zero-Bleed Instrument Controls & Mode-Driven Defaults (`pandora-core`, `pandora-gui`)**:
  - Hid Fluke 5790A Alternate ACV/ACI, 1 mV keep-alive, and Extended Standards 5790A controls whenever Fluke 5790A is not enabled or the active calibrator does not support AC functions.
  - Moved **Current Output Post** to **Reference Measurement & Bus Timing** as a `ComboBox`, visible only for Fluke 5700A/5720A/5730A calibrators.
  - Removed inline Fluke 5450A `Poll STAT;`, `2 WIRE COMP`, `EXT GUARD`, and `Open Fluke 5450A Adjustments` controls from **Function Suites**, and defaulted Fluke 5450A verification to `2 WIRE COMP OFF`.
  - Replaced the standalone **1. Quick Function Test** / **2. Optimal Metrology** preset buttons with automatic defaults applied when selecting **Quick Check** vs **Basic Calibration** mode.
- **Full-Table `SI / ppm` Unit Propagation (`pandora-core`, `pandora-gui`)**:
  - Extended the **Calibration Results** `Table Units: SI` / `Table Units: ppm` toggle across **Error**, **DMM Unc**, **UUT Spec**, and **Total Unc** columns using each point's function-aware physical SI units (`V`, `A`, `Ω`, etc.).
- **High-Contrast Button Readability (`pandora-gui`)**:
  - Added WCAG luminance-based `Palette::contrast_fg` and saturated button fills (`btn_start_fill`, `btn_warn_fill`, `btn_danger_fill`) so Start, Pause, Stop, Reset All, and mode badges maintain crisp legibility in both Dark and Light themes.
- **Block Diagram Grid Snapping, Obstacle-Avoiding Routing, Port Hit-Testing & Neutral Auxiliary Styling (`pandora-gui`)**:
  - Upgraded default Slot 5 interconnect to **PTFE Combined 5W** (`HI`, `LO`, `SENSE_HI`, `SENSE_LO`, `AUX_I/GUARD`) and changed Auxiliary / Interconnect block styling from bluish to neutral grey.
  - Added 20 px grid snapping for blocks and waypoints, press-origin port hit-testing (`18 px` radius) for reliable wire creation from connection ports, default orthogonal rounded-corner routing avoiding obstructing blocks, and centered wire labels.

### Fixed
- **Deep Cal Analyzer Constant Selection (`pandora-gui`)**:
  - Clicking a constant in the **Deep Cal Analyzer** table now isolates and plots that selected constant with a quick **Show All Filtered** toggle.
- **Linearity Sweep Restored Defaults Guard (`pandora-gui`)**:
  - Guarded stale persisted linearity sessions against empty functions or zero spans, preserving `-110% FS` to `+110% FS` on `DCV` as defaults.

## [0.8.27] - 2027-01-01

### Fixed
- **Fluke 5450A Live Specification Recalculation & Systemic IAL Coverage (`pandora-instruments`, `pandora-core`)**:
  - Wired `fluke_5450a` into `lookup_published_driver_spec_ppm` using the published 24-hour, 90-day, and 1-year 4-wire and 2-wire additive specification tables (`FLUKE_5450A_SPECS`), resolving stuck `UUT Specification` values when switching between `Custom Fixed (ppm)` and published intervals (`24h` / `90d` / `1y`).
  - Updated `fluke_5450a` IAL `spec_intervals` to expose the published `24h`, `90d`, and `1y` intervals (replacing the unmapped `6m` code) and added automated regression tests verifying `fluke_5450a` interval progression and asserting that every registered electrical calibrator and DMM in the built-in IAL catalog resolves in `lookup_driver_spec_ppm`.
  - Populated exact `CaptureHardwareContext` (`source_range_si` and `reference_range_si`) on emitted Fluke 5450A verification points.
- **Fluke 5450A 2-Wire Suite Filter & High-Resistance Compensation Guard (`pandora-core`)**:
  - Enforced `enabled_functions` Test Suite filtering in `run_fluke5450a_campaign` so disabled `OHM2W` / `OHM` / `OHM-DCC` suites are skipped instead of running unconditionally.
  - Removed the forced `two_wire = true` override at `>= 100 MΩ` and guarded `2 WIRE COMP ON;` strictly to `<= 190 kΩ`.
- **Fluke 5450A & 5440A/B Live Readout & Sample Chart Streaming (`pandora-core`)**:
  - Emitted `EngineEvent::LiveSample` for every streaming DMM reading in both `run_fluke5450a_campaign` and `run_fluke5440b_campaign`, fixing the right-pane `N/A • TRIGGER WAIT` status and empty Sample Chart during active runs.
- **Windows Unicode Symbol Glyph Fallback (`pandora-gui`)**:
  - Appended platform Unicode symbol fallback fonts (`seguisym.ttf`, `segoeui.ttf`, `cambria.ttc` on Windows; `Apple Symbols.ttf` on macOS; `DejaVuSans.ttf` / `NotoSansSymbols2-Regular.ttf` on Linux) to both `Proportional` and `Monospace` font families in `apply_ui_font` so UI and metrology symbols (`✓`, `✕`, `≈`, `↳`, `⏚`, `±`, `Ω`, `µ`) render cleanly without missing-glyph boxes.

### Changed
- **Single-Source-of-Truth IAL Uncertainty Editor & Independent Table Scrolling (`pandora-core`, `pandora-gui`)**:
  - Replaced legacy hardcoded rows and the 7-model exclusion blacklist in **Test Points Uncertainty Editor** with a single IAL-driven loop over active bench footprints so non-57xx/3458A instruments (such as Fluke 5450A, Fluke 5440A/B, Datron 4200A, Datron 1281, and Keithley DMMs) never appear as duplicate rows or get overwritten on interval changes.
  - Pinned the **Per-Instrument Specification Interval & Grade Configuration** card above an independent scrollable **Per-Point Recalculated Uncertainty Budget** table, and filtered disabled Test Suite functions out of the displayed Uncertainty Budget table.
- **Live Calibration Specifications & Results Page Scrolling (`pandora-gui`)**:
  - Removed the redundant manual **Recalculate All** button and `"Updated N main..."` status banner from **Calibration Specifications** (recalculation is always automatic and live).
  - Added an overall vertical scrollbar to **Results & Plots** so the full page scrolls smoothly in addition to the results table.

## [0.8.26] - 2026-12-31

### Added
- **Datron / Wavetek 4200A Autocal AC Standard Support (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added `DatronModel::Datron4200A` (`V3=` firmware identification `890052`), `CalibratorModel::Datron4200A`, and `CalibratorFamily::Datron4200A` (`datron4200a` report filename slug) with IEEE-488 R2D2 `F1` (ACV, `R2..R8`, `1 mV..1000 V` / `1100 V` max, `10 Hz..1 MHz`) and `F3` (ACI Option 30, `R1..R5`, `100 µA..1 A` / `2 A` max, `10 Hz..5 kHz`) control, enforcing AC-only limits (blocking unsupported DCV, DCI, Resistance, and 10 A `R6` requests) and preserving the two-step High-Voltage engage interlock (`> 75 V` RMS / `R8`) and dry-run-only gate for unvalidated adjustment workflows.
  - Added published Datron 4200A 24-hour, 90-day, 180-day, and 1-year ACV & ACI specification tables (`datron_specs.rs`), AC-only verification point table generation, live post-capture specification evaluation (`live_eval.rs`), and built-in IAL driver catalog registration (`datron_4200a`).
  - Added `Datron4200A` simulator profile (`4200A`, `V3=` `890052 - 03`) rejecting `F0`/`F2`/`F4`/`F5` with `STB` bit 7 (`0x80`) while supporting full simulated ACV/ACI verification, AC Flatness, and AC Linearity sweeps.
  - Integrated Datron 4200A into **1. Bench Connection**, **2. Calibration Parameters** (exposing Option 10 `1000 V ACV` and Option 30 `AC Current` while automatically deactivating DC/Ohms controls), **3. Test Point Protocol**, **Block Diagram** (`FP_CAL_4200A_A`), **Web Console**, **PPS**, and **MCP**.

## [0.8.25] - 2026-12-31

### Fixed
- **Fluke 5440A/B Campaign Startup Error — Missing IAL Driver Registration (`pandora-instruments`, `pandora-core`)**:
  - Registered `fluke_5440b` in the built-in Instrument Abstraction Layer (`DriverRegistry`) with DCV capability, dedicated normal + divided output terminals, and 24-hour / 90-day / 180-day / 1-year specification intervals, resolving the campaign startup abort (`Footprint FP_CAL_5440B_A references unregistered IAL driver fluke_5440b`).
  - Wired `fluke_5440b` into live post-capture specification evaluation (`live_eval`) and label-based driver inference (`5440` / `5450`) so Fluke 5440A/B DCV results recalculate cleanly against published Table 1-3 tolerances.
  - Added regression tests verifying every `CalibratorFamily` variant is registered in the built-in IAL driver catalog and that a Fluke 5440A/B + HP 3458A bench setup validates and evaluates live DCV specifications end-to-end.

## [0.8.24] - 2026-12-31

### Added
- **User-Selectable UI Font Family & Base Font Size (`pandora-gui`)**:
  - Added **UI Font** (`Default (Built-in)`, `System Sans`, `Arial / Liberation Sans`, `Verdana`, `Tahoma`, `Monospace`) and **Font Size** (`10.5–20.0 pt` presets and numeric control) in **Options -> Appearance, Notation & Panels**, persisted across sessions with built-in fallback glyphs preserved for metrology symbols (`µ`, `Ω`, `±`, `✓`, `≈`, `✕`).
- **One-Click Instrument Settings Presets (`pandora-gui`)**:
  - Added **1. Quick Function Test** (1 NPLC / 6.5-digit, 3 reads, OCOMP/True-Ohms off) and **2. Optimal Metrology** (10 NPLC / 8.5-digit, 10 reads, reject first 1, 0.1 s AC aperture, OCOMP/True-Ohms on with 0.20 s delay, Sync AutoZero & Line Sync on) presets in **Calibration Parameters -> Reference Measurement & Bus Timing**.
- **Verdict Legend, Hover Tooltips & Color-Neutral Verdict Badges (`pandora-gui`)**:
  - Added non-color symbol prefixes (`✓ PASS`, `≈ PASS*`, `? INDET`, `! FAIL*`, `✕ FAIL`, `— N/T`) to all conformance verdict badges with hit-tested per-cell hover tooltips, an enriched **Verdict** column header tooltip, a collapsible **? Verdict Legend** strip, and a persisted **Color-Neutral Verdicts** high-contrast monochrome toggle in **Calibration Results**.

### Changed
- **Calibrator-Specific Report & Data Filenames (`pandora-core`, `pandora-gui`)**:
  - Replaced the hardcoded `cal5700_` filename prefix on exported PDF certificates and CSV/JSON results with the active calibrator's model slug (e.g. `datron4708_as_found_DCV_OHMS_<timestamp>.pdf`, `fluke5440b_results_DCV_<timestamp>.csv`).
- **Consistent Top-Rail Workspace Notifications (`pandora-gui`)**:
  - Unified PDF/CSV/JSON/dataset export and load confirmation/error banners (`DATA / REPORT` and `ERROR`) into the top workspace notification rail alongside abort and connection-gate banners rather than inserting them mid-page between UI blocks.

## [0.8.23] - 2026-12-31

### Changed
- **Datron 4708 / 4808 Standby Mode Pre-Selection at Wiring Gates (`pandora-instruments`, `pandora-core`)**:
  - Safely pre-selects the upcoming function and range (`F<func>R<range>=`) strictly in `O0=` Standby (verified via `V2=`) before presenting operator wiring gates so the calibrator front-panel display shows the active mode while awaiting lead confirmation.
- **Calibrator Output Column Front-Panel Digit Parity & Mode-Tagged Report Filenames (`pandora-core`, `pandora-gui`)**:
  - Formatted the **Calibrator Output** column in **Calibration Results** and PDF certificates with fixed front-panel digit precision instead of trimming trailing zeros, aligning digit-for-digit with the calibrator front panel and Reference Standard column.
  - Included the tested measurement modes (e.g. `DCV`, `ACV`, `OHMS`, `DCI`, `ACI`, or combinations such as `DCV_OHMS`) in exported PDF, CSV, and JSON report filenames.
- **Block Diagram Current Terminals, Single-Ended Floating Guard & Guard Ring (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added dedicated `I+ (CURRENT HI)` / `I- (CURRENT LO)` terminals to Datron 4708/4808 IAL definitions and labeled HP 3458A current return clearly (`AMPS (I HI)` / `INPUT LO / I-`), routing Datron current netlists through `I+`/`I-`.
  - Rendered `Guard` shield leads in the Block Diagram with a single-ended floating termination indicator (preventing implied ground loops) and a dashed guard ring encircling the guarded signal wire pair.

### Fixed
- **Datron 4708 HI-Ohm (`1 MΩ -> 10 MΩ`) Relay Transition & DCI Zero-Point Overload (`pandora-instruments`, `pandora-core`)**:
  - Fixed `F4` Resistance transitions from 4-wire (`S1=`) to 2-wire (`S0=`) on `10 MΩ` (`R8`) by waiting for `S0=` to settle (`V2=` readback) and sending bare `R8=` instead of slamming `F4R8=` 50 ms after `S0=`, preventing rapid relay chatter during the 10 MΩ transition.
  - Scaled default reference DMM range selection for Datron DCI zero points from the active calibrator range (`zero_ref_scale`) instead of hardcoding `100 nA`, preventing `1.0E+38` overloads on `10 mA`, `100 mA`, and `1 A` zero checks.
- **Repeated Gate Confirmations on Filtered 4WR / DCI Runs (`pandora-core`)**:
  - Cleared orphaned `GATE` rows belonging to unchecked functions (e.g. DCV/ACV) in both Datron and Fluke `CustomTable` schedules and deduplicated consecutive wiring gates so operators confirm each active 4WR or DCI gate once instead of stepping through stale gates from disabled modes.
- **High-Voltage Unlock Checkbox Dependency & Consistent Diagnostics Save Path (`pandora-gui`)**:
  - Automatically cleared and disabled **Unlock High-Voltage Output (> 100 V up to 1100 V)** whenever neither `DCV` nor `ACV` is selected in Calibration Parameters.
  - Unified manual Debug Capture log and bundle output into `<exe_dir>/diagnostics/` so diagnostic bundles never split between `/diagnostics/` and `/reports/diagnostics/`.

## [0.8.22] - 2026-12-31

### Added
- **Fluke 5440A/B Direct Voltage Calibrator Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added a clean-room IEEE-488.1 driver (`Fluke5440bDriver`), status/serial-poll parsers (`GSTS`, `GSPB`, `GERR`, `GOUT`, `GVRS`, `GDNG`), and published Fluke 5440B DCV accuracy, stability, and linearity specifications across all normal (`0–11 V`, `11–22 V`, `22–275 V`, `275–1100 V`) and divided (`0–220 mV`, `0.22–2.2 V`) ranges.
  - Enforced fixed-point `SOUT` formatting (up to 8 significant digits, preserving full DAC resolution), >±22 V trip-to-standby `OPER` sequencing, inter-command pacing on live hardware, unconditional `STBY` + `SOUT 0` standby on drop, transport >±42 V HV interlocks on `SOUT`, and calibration-unlocked gating for `CALI`/`CALE`/self-test commands.
  - Wired `CalibratorFamily::Fluke5440B` into **Bench Connections**, **Block Diagram**, **Uncertainty Budget**, **DCV Verification**, **Linearity Sweep** (DCV-only), and the built-in **Simulator** (`Fluke5440B` profile), automatically deactivating unsupported AC, current, and resistance functions whenever Fluke 5440A/B is selected.

### Fixed
- **Full-Height Simulate Adjustment Dry-Run Protocol Preview (`pandora-gui`)**:
  - Removed the fixed `420 px` vertical viewport cap and inner vertical scrollbar from the **Simulate Adjustment (Dry-Run Command & Protocol Preview)** table in **5. Adjustments**, expanding the table to the full height of all steps so operators can scroll naturally through the entire protocol on the page.

## [0.8.21] - 2026-12-31

### Added
- **Fluke 5450A Adjustments Page & Selectable SPCAL Reference Measurement (`pandora-core`, `pandora-gui`)**:
  - Relocated all Fluke 5450A adjustment workflows (*Volatile 2-Wire Enhancement*, *Non-Volatile SPCAL EAROM Adjustment*, and *PERSONALITY*) from **Calibration Parameters** to the **Adjustments** workspace whenever Fluke 5450A is selected as the calibrator.
  - Added selectable SPCAL reference measurement methods (**Manual Entry**, **Reference DMM (3458A)**, or **DCC Bridge (MIL 6010B)** for supported `1 Ω .. 100 kΩ` cardinals) with an automated **Measure Actual via Selected Reference** action that outputs the selected cardinal, measures true resistance, parks the 5450A back to `OPEN;`, and populates the SPCAL Actual (Ω) input for review.
- **Calibration Results Error Unit Toggle & Duplicate Report Detection (`pandora-core`, `pandora-gui`)**:
  - Added an **Error Units: ppm / µV / SI** toggle in the **Calibration Results** toolbar so users can switch the Error column between relative (`ppm` / `%`) and absolute SI units (`nV`/`µV`/`mV`, `nA`/`µA`/`mA`, `mΩ`/`Ω`).
  - Added duplicate-report detection on **Save PDF** that fingerprints the current stage and dataset and warns before exporting a duplicate certificate for unchanged data.

### Changed
- **Linearity Sweep Stratified Random Sampling, Standard Y-Axis Ticks & Strict X-Axis Bounds (`pandora-core`, `pandora-gui`)**:
  - Replaced pure i.i.d. random draws in randomized linearity sweeps with stratified random sampling across `step_count` equal range strata followed by a Fisher-Yates shuffle, ensuring uniform coverage across the entire user-defined span even with modest step counts.
  - Snapped auto-scaled linearity y-axis bounds in both the GUI plot and exported PDF report to standard symmetric metrology limits (`±0.05`, `±0.1`, `±0.2`, `±0.25`, `±0.5`, `±1.0`, `±2.0`, `±2.5`, `±5.0`, ...) instead of irregular bounds.
  - Clamped linearity x-axis bounds strictly to the user-defined sweep span without overshoot padding.
- **Human-Readable Command Guard Mode Messages (`pandora-transport`)**:
  - Implemented `Display` for `WriteGateMode` so transport guard refusal messages report clean mode names (`Verification mode`, `Read-Only mode`, `Calibration/Adjustment mode`, etc.) and no longer print internal `allow_hv_above_42v` struct fields on non-HV refusals.

### Fixed
- **Zero NULL Execution Order & Multi-DMM Command Guard Support (`pandora-core`, `pandora-transport`)**:
  - Fixed per-point **Enable Zero NULL** execution order across Fluke 57xx, Datron 4708/4808, and Disciplined Calibration loops so the calibrator is always programmed to the test point's output (`OUT ...; OPER;`) and settled/soaked *before* engaging DMM hardware Zero NULL (`MATH NULL` / `SUB_C` / `:SENS:*:REF:ACQ`), and recorded the readback `zero_null_offset` in emitted results.
  - Allowed read-only HP 3458A `RMATH` register queries (such as `RMATH OFFSET` readback after `MATH NULL`), Datron 1281 subtraction null commands (`SUB_C ON/OFF`, `C LAST_RDG`, `C?`), and Keithley 2002 SCPI relative reference commands (`:SENS:<func>:REF:ACQ`, `:SENS:<func>:REF:STAT`, `:SENS:<func>:REF?`) in Verification and Extended Verification gate modes.
- **2-Wire Voltage & HV DC Shielded Guard Wiring Diagrams (`pandora-gui`)**:
  - Added the shielded `GUARD` lead to 2-wire voltage (`Rs1TwoWire`) and 2-wire High Voltage (`DmmHighVoltage2WireLeads`, `Rs2HighVoltage`) wiring diagrams.
  - Fixed Datron HV diagram routing so DC High Voltage gates always display the reference DMM (HP 3458A) rather than Fluke 5790A.

## [0.8.20] - 2026-12-31

### Added
- **Quick Check Calibration Mode & Restyled Mode Selector (`pandora-core`, `pandora-gui`)**:
  - Added `OperationMode::QuickCheck` (**Quick check** — *"verify all steps for instruments and connections"*), running the Basic verification workflow with fast run-through settings (1 NPLC, 2 samples, 0 reject, 0.5 s soak, settling auto-stop disabled).
  - Restyled the 4 verification mode cards (**Basic**, **Disciplined**, **Advanced**, **Quick check**) with large mode titles and inline summary subtitles, removing noisy per-instrument `VERIFY • ... STD` pills.
- **Bench Connections IAL Management, Disciplined DMM Endpoint & Reversible Standard/DUT Roles (`pandora-core`, `pandora-gui`)**:
  - Added a **Disciplined Transfer DMM** configuration card in **Bench Connections** whenever Disciplined mode is active (enable/disable, model selector, and VISA / VXI-11 LAN / Prologix Ethernet / Simulated interface & PAD controls).
  - Added **+ Add Instrument** and **Remove Instrument** controls directly in **Bench Connections** (backed by the IAL driver registry and synced with Block Diagram).
  - Added a **Swap Standard / DUT** toggle between Instrument A and Instrument B, with reversible TUR evaluation (`swap_standard_dut_roles`) in the uncertainty budget engine.
- **Block Diagram Multi-Selection & Keyboard Delete (`pandora-gui`)**:
  - Added right-click drag marquee box selection and `Delete` key removal for selected wires and instrument blocks.
- **Verdict Context Tooltips & Procedure Hints (`pandora-gui`)**:
  - Added descriptive ILAC-G8 / guardband hover tooltips on every **Calibration Results** verdict badge (`PASS`, `PASS*`, `INDET`, `FAIL*`, `FAIL`, `N/T`), clarified **Soak / Settling (s)** labeling, and added save-location/format guidance on **Save Procedure**.

### Changed
- **Styled Uncertainty Calculation PDF Report & Direct Windows PDF Launch (`pandora-core`, `pandora-gui`)**:
  - Upgraded `write_uncertainty_budget_pdf_report` from plain monospace text to a styled Landscape A4 Vector PDF with navy header banner, metadata summary card, dark-slate table header bar, alternating zebra rows, row dividers, and absolute SI limits on zero points.
  - Fixed Windows file opening (`open_file_with_os_default` / `open_path_in_os_file_manager`) so **Export Uncertainty Calculation PDF** and **Open File** launch the generated PDF directly in the default OS viewer instead of opening `"This PC"`.
- **Theme Contrast, Light-Mode Live Readout Bezels & Unabbreviated Table Headers (`pandora-gui`)**:
  - Added WCAG luminance-based automatic foreground contrast (`contrast_fg_for`) in `draw_pill` so bright green, amber, and cyan badges never render unreadable white-on-light text.
  - Updated all four `DisplayTheme` live readout bezel palettes (`VFD: Teal`, `VFD: Amber`, `VFD: Cyan`, `LCD: Crisp`) to adapt cleanly to Light Mode as well as Dark Mode.
  - Spelled out abbreviated table column headers in the Uncertainty Editor (`Function`, `Applied Value`, `Frequency`, `Printed Source`, `Effective Source`, `Absolute Tolerance`, `Printed Reference`, `Combined Reference`, etc.) and Calibration Results table, and displayed absolute SI units on zero-point uncertainty rows.
- **Bench Connections, Function Filtering & Notes Cleanup (`pandora-core`, `pandora-gui`)**:
  - Stripped internal `FP_` footprint prefixes from user-facing Bench Connections titles and Block Diagram connection previews.
  - Scoped **Instrument C (Fluke 5790A)** and **Instrument D (MIL 6010B DCC Bridge)** to appear only when **Advanced** mode is active, when enabled, or when explicitly added in Block Diagram.
  - Hid unsupported functions (DCV/ACV/DCI/ACI) from Calibration Parameters when **Fluke 5450A** is selected, and scoped **Datron 4600 Solo Mode** strictly to Datron 4708/4808 setups.
  - Replaced `"default"` placeholders in the Test Points Editor (`Samples`, `Reject`) with actual resolved values, prefixed Disciplined mode test functions with `"Disciplined "`, and shortened DCC bridge note prefixes from `"Std: MIL 6010B DCC Bridge"` to `"DCC:"`.
- **IAL Driver Classification & Terminal Definitions (`pandora-instruments`, `pandora-gui`)**:
  - Reclassified **Arroyo 5300 TECSource** as an **Auxiliary** instrument (and moved it into a dedicated **Auxiliary** library category instead of **Calibrators & Sources**).
  - Updated front-panel terminal definitions for **Keithley 262** (added 4-wire `SENSE HI` / `SENSE LO`), **Fluke 732B** (added `EARTH`), and **Fluke 752A** (added `REFERENCE HI/LO`, `NULL DETECTOR HI/LO`, and `EARTH / CHASSIS` per OEM manual).
- **Block Diagram Layout & Wire Pivot Rendering (`pandora-core`, `pandora-gui`)**:
  - Reserved dedicated top clearance when ports are rotated to the top side of a block so pins never overlap the role header or instrument title.
  - Increased `default_layout_for_bench` column and row spacing so wire labels fit cleanly between blocks after **Regenerate System**.
  - Classified base pin sides by `InstrumentFamily` rather than `InstrumentType` so switching Standard/DUT roles never moves terminal positions, and removed the marker dot drawn on dragged wire pivot bends.

### Fixed
- **Linearity Sweep Default Settings Upgrade (`pandora-gui`)**:
  - Added a `linearity_defaults_v2` profile schema marker so existing saved profiles carrying stale pre-0.8.18 defaults (`7.5` source digits, `pre-cal OFF`, `±100 %FS`, `21` sequential points) cleanly upgrade to the current `LinearitySweepConfig::default()` values on load, and kept `6.5` default source digits when switching functions.

## [0.8.19] - 2026-12-31

### Changed
- **Single Windows GUI Executables with On-Demand Console Attachment (`pandora-gui`)**:
  - Restored `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (`WINDOWS_GUI` PE subsystem) across `Pandora-Calibration`, `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway` so Desktop GUI launches open cleanly without a console window while shipping a single `.exe` per application.
  - Added typed `WindowsConsolePolicy` (`windows_console_policy`) and Win32 on-demand console handling (`ensure_windows_console_for_args` / `ensure_windows_console_with_policy`): `--tui` and `--headless` allocate a dedicated console via `AllocConsole()` with `CONIN$`/`CONOUT$` handle rebinding and application-titled window (preserving redirected stdio for piped `--headless` logs), while non-interactive CLI flags (`--help`, `--version`, `--smoke`, `--validate`, `--upgrade-records`, `--service-*`, `--mcp`) preserve redirected stdio handles and otherwise attach to the parent console via `AttachConsole(ATTACH_PARENT_PROCESS)`.

### Removed
- **32-Bit Windows (`windows-i386` / `i686-pc-windows-msvc`) Release Builds**:
  - Dropped the `pandora-windows-i386` target from `.github/workflows/publish-release.yml`, `.cargo/config.toml`, release documentation (`README.md`, `DESIGN.md`, `CODE_SIGNING_POLICY.md`), and `updater.rs` asset mapping while retaining 64-bit Windows (`windows-amd64`) and all four Linux targets (`linux-amd64`, `linux-arm64`, `linux-i386`, `linux-armhf`).

## [0.8.18] - 2026-12-31

### Added
- **Novice Mode 5-Second Hover Datatip Balloons (`pandora-gui`)**:
  - Added a `novice_datatip()` helper (`NOVICE_DATATIP_DELAY_SECS = 5.0`) that displays a floating description and feature summary balloon when the user hovers over primary buttons and workspace controls for more than 5 seconds while **Novice Mode** is active (inactive when Novice Mode is off).

### Changed
- **Novice Mode Streamlining Across Workspaces (`pandora-gui`)**:
  - **Linearity & AC Flatness**: Converted the **Function** selector to a dropdown combo box; in Novice Mode, hides all secondary sweep parameter rows (`Span`, `Steps`, `Soak`, `NPLC`/samples, detector fleet controls, and RAW/CSV/DSV import/export buttons) while keeping **Start**, **Pause/Resume**, **Stop & Standby**, and **Export PDF** always available.
  - **Calibration Parameters**: Hidden the **Reference Measurement & Bus Timing** card in Novice Mode (expanding **Function Suites & Safety Interlocks** to full width) and removed the redundant inline **Live Sample Readings** strip from Calibration Parameters.
  - **Results & Plots**: Hidden the **Constant Shifts** tab and **GUM + Monte Carlo** plot mode in Novice Mode (defaulting to **Tolerance Gauge**), and hidden the `Cal Range`, `DMM Range`, `TUR`, `Flags / Notes`, and `Annotation` columns from the Calibration Results table while Novice Mode is enabled.
- **Linearity Sweep Defaults (`pandora-core`, `pandora-gui`)**:
  - Updated `LinearitySweepConfig::default()` to **Source Digits = 6.5**, **Pre-ACAL = ACAL DCV** (for HP 3458A), **Span = -110 %FS .. +110 %FS**, **Steps = 256**, **Continuous Random in Span = enabled**, **Soak = 15 s**, **NPLC = 30**, **Samples = 16**, **Reject = 8**, and **Keep data on reruns = enabled**.
- **Calibration Results `Flags / Notes` Column Resizing (`pandora-gui`)**:
  - Configured the `Flags / Notes` column with `.at_least(40.0).clip(true)` and truncated labels (with full note text on hover) so users can manually drag the column narrower than the text width.
- **Block Diagram Wiring & Gate Navigation (`pandora-gui`)**:
  - Removed ghost dashed disconnect lines from the Block Diagram so operations requiring disconnected leads render cleanly with no wires at all.
  - Clicking **Confirmed — PROCEED** on a Block Diagram stop gate now automatically switches the active workspace to **Results & Plots**.
  - Clicking **Follow Live Stream** / **Follow Live Capture** in **Results & Plots** now also scrolls the Calibration Results table down to the newest row.

### Removed
- **4-Wire `OHMF` SENSE-Lead Resistance Interlock (`pandora-core`)**:
  - Removed the `verify_hv_2w_sense_leads_open` 2W/4W `10 kOhm` resistance probe that ran after the operator confirmed the 2-wire High Voltage wiring prompt during DMM campaigns, eliminating false interlock aborts before ACV/DCV high-voltage steps.

## [0.8.17] - 2026-12-31

### Added
- **Disciplined Calibration Mode (`pandora-core`, `pandora-gui`)**:
  - Added `OperationMode::DisciplinedCalibration` as a third calibration mode alongside Basic Calibration and Extended Calibration, using a multifunction calibrator as transfer source, a Reference DMM to characterize true source output, and a DUT DMM with source error cancelled out and full REF+DUT audit trail (`DisciplinedTransferAudit`).
  - Supports user-selectable transfer methods: **A-B-A (Drift Bracketed)** (`REF_PRE -> DUT -> REF_POST` with linear midpoint interpolation and transfer-stability RSS contribution), **A-B (Single Pass)** (`REF -> DUT`), and **Synchronous / Parallel** for voltage and current points.
  - Tags captured Disciplined points with `" (Disciplined)"` (e.g., `DCV (Disciplined)`), groups passes by function/wiring group, and stores raw Reference and DUT bursts, true source value, applied source correction, and transfer stability in results and RAW exports.
- **Manual Fixed Point Resistance Standards (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added `FixedPointStandardMetadata` to `InstrumentFootprint` (Manufacturer, Model, Serial Number, Source Point nominal/calibrated value, Uncertainty, TC alpha, TC beta, Calibration Date, Maximum Power) with live temperature-corrected value `R(T)` and temperature-uncertainty propagation, plus a generic `manual_fixed_resistor` IAL driver and Block Diagram Inspector editor.
  - Added a per-point **Source** footprint selector column in **Test Points Editor** plus a one-click **Bind Matching Fixed Standards** helper that matches enabled fixed standards to resistance test points; during execution, bound points place the calibrator in standby, guide operator connection, and evaluate against `R(T)`.
- **Per-Point Hardware Zero NULL Operation (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added OEM-manual-verified `enable_zero_null()` and `disable_zero_null()` operations on **HP / Keysight 3458A** (`MATH NULL` + `TARM SGL` + `RMATH OFFSET` / `MATH OFF`), **Keithley 2002** (`:SENS:<func>:REF:ACQ` + `:SENS:<func>:REF:STAT ON` / `OFF`), and **Datron 1281** (`SUB_C OFF` + `X?` + `C LAST_RDG` + `SUB_C ON` + `C?` / `SUB_C OFF`).
  - Added a **Zero NULL** column (`Keep` / `Enable NULL` / `Disable NULL`) in **Test Points Editor**, persisting active nulling across subsequent points until explicitly disabled and recording the stored offset on `RangePointResult`.
- **Block Diagram "Rotate Ports (90°)" & Wiring Lock (`pandora-core`, `pandora-gui`)**:
  - Added `port_rotation_deg` (`0` / `90` / `180` / `270`, persisted as `pandora_port_rotation` in `.drawio` XML), `PinSide::Top`, and a **"Rotate Ports (90°)"** action in the instrument right-click menu.
  - Added a **Lock Custom Wiring** toggle so Block Diagram wiring automatically regenerates whenever Bench Connection endpoints or Test Point configurations change while preserving custom block positions and port rotations.

### Changed
- **Conformance Verdicts Evaluated Against RSS Total Uncertainty (`pandora-core`)**:
  - Updated `RangePointResult::stage_verdict()` to evaluate measured error directly against RSS-combined Total Uncertainty (`sqrt(UUT_Spec^2 + DMM_Meas_Uncert^2)`): `|err| <= total_uncertainty_ppm` -> `Pass`, `|err| > total_uncertainty_ppm` -> `Fail`. TUR remains computed and displayed as informational telemetry without forcing low-TUR points to `INDET` or turning PDF certificates into `OVERALL: INDETERMINATE`.
- **Uncertainty Editor Dropdowns & Auxiliary Exclusion (`pandora-gui`)**:
  - Replaced horizontal toggle button rows for **Calibration Interval** and **Specification Grade / Options** in the Test Points Uncertainty Editor with compact dropdown combo boxes.
  - Excluded `InstrumentType::Auxiliary` instruments (as well as Interconnects and Interfaces) from Calibration Interval and Specification Grade selectors across the Uncertainty Editor and Calibration Specifications panels.
- **Block Diagram Cleanup & Interconnect / Interface Routing (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Stripped internal `FP_` prefixes from Block Diagram block labels and right-click menu headers while keeping serialized `FootprintId` keys stable.
  - Unified canonical terminal IDs (`HI`, `LO`, `SENSE_HI`, `SENSE_LO`, `GUARD`, `AMPS_I`, `AUX_I`) across IAL drivers, netlist synthesis, and `.drawio` import alias normalization, eliminating duplicate `INPUT_HI`/`INPUT_LO` vs. `HI`/`LO` terminals on HP 3458A and other DMMs.
  - Placed the default Auxiliary Interconnect block in the middle column between Source and Multimeter and synthesized two-hop wires through its `A_*`/`B_*` terminals.
  - Placed `RS232` (alongside `IEEE-488`, `LAN`, `USB`) on the communications edge of instrument blocks rather than mixing it with analog signal ports.
  - Included all active transport endpoints and test-point wiring requirements in `BlockDiagramState::bench_signature()` so shared VXI-11 gateway / GPIB PAD changes immediately reconcile deduplicated Interface blocks and `IEEE-488` bus edges.

### Fixed
- **Live Reference Meter Interval Recalculation (`pandora-core`)**:
  - Extracted `SampleBurstStats::recompute_full_meas_uncert_ppm()` and invoked it inside `recalculate_range_point()` for both `pre_stats` and `post_stats`, fixing the bug where changing the Reference Meter calibration interval updated `ref_uncert_ppm` but left capture-time `full_meas_uncert_ppm` shadowing `DMM Uncert.`, `Total Uncertainty`, `% Total`, `TUR`, and plot error bars.
- **Fluke 57xx Resistance Fixed-Point `OUT?` Readback Verification (`pandora-instruments`)**:
  - Skipped the hardcoded `±1%` amplitude readback tolerance check in `Fluke5700Driver::program_and_verify_output_with_options()` when sourcing resistance (`is_res`), accepting finite characterized NVRAM `OHM` readbacks (such as `0.9895 OHM` on `1 OHM` and `1.8804 OHM` on `1.9 OHM`) directly as the reference value while retaining unit, finiteness, and `EXTSENSE` checks.

## [0.8.16] - 2026-12-31

### Fixed
- **Multi-Instance VXI-11 Shared-Gateway Concurrency & STB Timeout (`pandora-transport`, `pandora-instruments`)**:
  - Added `GpibSession::read_stb_with_timeout(Duration)` (implemented across `Vxi11Session`, `PrologixSession`, `VisaSession`, and forwarded by `BusSerializedSession`) and removed the hardcoded `15 s` `Vxi11Session` `device_readstb` timeout ceiling so IEEE-488.1 Serial Poll (`SPOLL`) honors the session's configured read/write timeout budget.
  - Updated `Vxi11Session::read_stb_with_timeout` so a clean RPC `Vxi11ErrorCode::IoTimeout` reply from a busy VXI-11 gateway no longer marks the TCP/RPC link `desync_suspected`, and updated Fluke 57xx SPOLL loops (`execute_cal_check_monitored`, `execute_cal_zero_monitored`, and artifact adjustment commands) to retry transient non-desync `SPOLL` timeouts within the full operation budget (`3600 s` / `4600 s` for `CAL_CHK`) without asserting a destructive shared-bus `clear()` / Bridge `IFC`.
  - Converted Fluke 57xx `run_zero_cal`, `run_artifact_ref_step` (also raised timeout from `120 s` to `300 s`), and `run_cal_adj` from blocking `query("*OPC?")` reads to non-blocking `*CLS` + `*ESE 1` + `<CMD>; *OPC` with periodic `SPOLL` (`ESB` `0x20`) polling so concurrent Pandora instances addressing different GPIB PADs on the same VXI-11 gateway never starve each other.
- **Fluke 57xx Artifact Calibration Adjustment Sequence & Live THP `CAL_TEMP` (`pandora-core`, `pandora-gui`)**:
  - Updated `CAL_TEMP` transmission in `ExternalArtifactCal`, `ZeroCalibration`, and `RunZeroAdjustment` to poll the configured lab THP environmental sensor (`config.env_sensor`) and send the actual measured ambient temperature instead of the static `23.00 °C` default (falling back to `config.ambient_temp_c` only when no THP sensor is enabled or a read fails).
  - Removed `CAL_ZERO` from the `ArtifactAdjustment57xx` workflow phases and added mandatory pre-adjustment history archival (`CAL_RPT? CHECK` and `CAL_RPT? CAL`, saved to `.txt` and history `.csv`) at the start of `ExternalArtifactCal` before any adjustment command is transmitted.
- **I/O Stream Log Dark-Mode Row Highlight Gaps (`pandora-gui`)**:
  - Added `Grid::column_with_bg` to paint each row's per-instrument background tint and column separator directly on the outer `TableRow::col` rectangle (bridging inter-column `item_spacing.x` before the inner `Margin::same(2)` cell frame), eliminating the black gaps around each cell in dark mode while preserving vertical scroll-area clipping.

## [0.8.15] - 2026-12-30

### Added
- **Fluke 5790A / 5790B Full Internal Diagnostics (`DIAGFLT CONT` + `DIAG ALL`) & Shift Charts (`pandora-instruments`, `pandora-gui`)**:
  - Added a dedicated **Full Diagnostics (DIAG)** action in **Service & Backups** for Fluke 5790A / 5790B that saves the prior `DIAGFLT?` posture, arms `DIAGFLT CONT`, runs `DIAG ALL; *OPC`, drains all `ERR?` faults without halting mid-run, and restores `DIAGFLT` on completion or `ABORT` cancellation.
  - Added a **5790A Calibration Shift Charts** section grouped by range with both **Histogram Bars** and **Tolerance Gauges (% of Spec)** views.
- **Tolerance Gauges Chart Mode for Calibration Shifts (`pandora-gui`)**:
  - Added a **Histogram Bars / Tolerance Gauges** display toggle to both Fluke 57xx and Fluke 5790A calibration shift charts, rendering horizontal ±100% specification-limit gauges with color-coded zones (`<75%`, `75%–100%`, `>100%`) and shift/limit readouts.

### Changed
- **Full-Column Fluke 57xx Calibration Shift & CalCheck Parsing and PDF Reports (`pandora-instruments`, `pandora-core`)**:
  - Extended `parse_fluke_cal_report` and `CalCheckShiftEntry` to parse and retain every column from instrument-generated `CAL_RPT? CAL` and `CAL_RPT? CHECK` reports: zero/reference value, absolute shift, relative shift (`ppm`/`%`), specification limit, and `% of Spec` (including fixed-width glued tokens such as `7.27 ppm-1058.93`).
  - Added `normalize_fluke_confidence` to handle the Fluke 5700A/5720A/5730A firmware quirk where 95% confidence is printed with a trailing backtick (`99%\``), normalizing it accurately to `95%` while keeping true `99%` intact.
  - Upgraded `write_calcheck_pdf_report` to display all parsed columns (`#`, `Constant / Range`, `Zero / Ref`, `Abs. Shift`, `Rel. Shift`, `Spec Limit`, `% of Spec`), specification interval, confidence level, max `|% of Spec|`, and over-spec row highlighting.
- **Fluke 5725A Amplifier Status Indicator & CalCheck Timeout (`pandora-instruments`, `pandora-gui`)**:
  - Updated the calibrator status tile to display `5725A READY` when a Fluke 5725A amplifier is attached on standard mainframe ranges, switching to `5725A ON` only on ranges where the 5725A is actively used (1 kV ACV and 11 A DCI/ACI current ranges).
  - Updated `execute_cal_check_monitored` to auto-detect an attached 5725A via `*IDN?` / `*OPT?` regardless of `current_post` and extend the CalCheck timeout to `4600 s` when a 5725A is present.

### Fixed
- **I/O Stream Log `validate_instrument` Addressing, Light-Theme Contrast, & Continuous Table Lines (`pandora-instruments`, `pandora-gui`)**:
  - Formatted `validate_instrument_endpoint` session target names via `EndpointConfig::format_bus_target`, populating `Gateway / Host`, `Interface / Bus`, and `PAD` columns on every validation frame in the I/O Stream log.
  - Fixed washed-out light-theme text contrast in the I/O Stream log by replacing invalid premultiplied RGBA tints with faint unmultiplied tints painted *before* cell text, and added gapless continuous row backgrounds and full-height vertical column separator lines.
- **Block Diagram Regenerate Interface Tree Wiring (`pandora-gui`)**:
  - Fixed mismatched footprint IDs (`FP_AC_5790A_A` and `FP_DCC_6010B_A`) and added support for `endpoint_override` instances and `SiclLan` gateways so every configured instrument appears and connects cleanly on Regenerate.
  - Multiple instruments sharing a single transport gateway (e.g., one VXI-11 gateway at different GPIB PADs) now fan out from one deduplicated interface node with explicit `GPIB PAD <n>` labels to each instrument's `IEEE-488` terminal.

## [0.8.14] - 2026-12-30

### Added
- **Global Network Connection Lost Recovery Modal (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - OS-level network/socket errors (`ECONNRESET`, `ETIMEDOUT`, Winsock `10050`–`10065`, broken pipe, unexpected EOF, etc.) during active hardware operations no longer silently abort the measurement sequence.
  - Opens a global **"Network connection lost"** modal with three recovery actions: **Reconnect and resume** (drops stale pooled sockets, reconnects, polls instrument bench status, and resumes to the next pending operation), **Reset everything** (reconnects and brings hardware to safe steady state: 0 V / STANDBY / safe meter range), and **Abort operations** (returns immediately to idle/ready state with zero hardware I/O).
- **Capture-State Restoration & Configuration Diff on RAW / Results Import (`pandora-core`, `pandora-gui`)**:
  - `Export RAW data` (`.raw.json`) and `Save Data` (`.json`) now persist the full capture-time `RunConfiguration` (settings, instrument configurations, endpoints, intervals, spec grades, and parameters).
  - Importing RAW data or loading a results dataset restores the capture-time configuration into temporary app memory so live recalculation and PDF report generation match the exact capture conditions, displays a structured **Imported State** diff table highlighting every setting/instrument that differs from previous controls, and provides one-click **Restore Previous App Config** or **Keep Imported State (Dismiss)**.
- **Per-Instrument Interval & Specification Grade Configuration + Zero-Point Engineering Tolerances (`pandora-core`, `pandora-gui`)**:
  - Replaced global interval / global contributor controls in **Test Points Uncertainty Editor** with a **Per-Instrument Specification Interval & Grade Configuration** table covering every enabled instrument in the bench setup (Source/Calibrator, Reference Meter, optional AC Standard, and active IAL footprints). Any interval or grade change immediately triggers live recalculation of all collected data points and pass/fail limits across Main Results, Linearity, AC Flatness, and WBV.
  - Formatted Uncertainty Editor nominals and frequencies in engineering SI units (`format_engineering_si`), auto-formatted relative uncertainty columns in `ppm` (up to `±1000 ppm`) or `%` (above `±1000 ppm`), and added an **Abs. Tol.** engineering-unit column populated for both non-zero and exact zero points (`0 V`, `0 A`, `0 Ω` short) across Fluke 57xx, Fluke 5450A, Datron 4708/4808, and all supported reference DMMs.

### Changed
- **Unified ±42 V High-Voltage Protection Threshold & Gate Simplification (`pandora-transport`, `pandora-core`, `pandora-instruments`, `pandora-tui`, `pandora-gui`)**:
  - Lowered all transport-level high-voltage interlocks (`HV_PROTECTION_THRESHOLD_VOLTS`) from `100 V` (and `75 V` Datron ACV) to a unified `±42 V` DC / RMS AC across Fluke `OUT`, Datron R2D2, and SMU commands (`WriteGateMode::allow_hv_above_42v` with serde alias for backward compatibility).
  - Removed `WriteGateMode::SmuCharacterization`; SMU and thermal sourcing/measurement commands now share `WriteGateMode::VerificationOutput { allow_hv_above_42v }`, keeping calibration/NVM service commands strictly isolated to dedicated service gate modes.
  - Made **GPIB Command & Query Console** (`WriteGateMode::InteractiveConsole`) completely ungated for manual debug I/O while keeping all automated workflows strictly gated.
- **Test Points Editor Toolbar & Action Bar Consolidation (`pandora-gui`)**:
  - Removed redundant `+ Add Point`, `+ Add Gate`, and right-click hint text from the Test Points Editor toolbar (now handled via the row right-click context menu).
  - Removed the duplicate **Unlock High Voltage** checkbox next to the Capture Stage selector and consolidated **Start Calibration**, **Pause**, **Stop**, and **Results & Plots** onto the same horizontal line as the **Capture Stage** selector buttons.

### Fixed
- **Touchscreen Multitouch Zoom Oscillation (`pandora-gui`)**:
  - Added `UiZoomController` with feedback-ratio cancellation (eliminating `egui` logical-coordinate pinch rescaling oscillation when `set_zoom_factor` runs mid-gesture), a finger-jitter deadzone (`1.5%`), per-frame step clamping, EMA smoothing, and deferred disk persistence until pinch release.
- **Uniform Control & Button Heights Across All Panels (`pandora-gui`)**:
  - Replaced all remaining `ui.small_button(...)` and `egui::Button::small()` calls (which bypassed `style.spacing.interact_size.y = UNIFORM_CONTROL_HEIGHT` by resetting `min_size` to zero — including `Open File`, `Open Folder`, and `Dismiss` buttons) and sub-height `ON`/`OFF` buttons across 18 GUI files with full-height uniform buttons.

## [0.8.13] - 2026-12-30

### Fixed
- **Fluke 5700A / 5720A / 5730A Specification Table Conformance (`pandora-core`)**:
  - Added the published DC Current Note 1 self-heating adder (`+200·I² ppm` for `|I| > 100 mA` on the `220 mA` range; `+10·I² ppm` for `|I| > 1 A` on the `2.2 A` range) to `fluke_57xx_uncertainty_ppm_with_confidence` and `fluke_57xx_uncertainty_ppm_with_range_lock` for all three models (`5700A`, `5720A`, `5730A`).
  - Updated AC voltage and AC current frequency-band boundary resolution so shared endpoints (`20 Hz`, `40 Hz`, `1 kHz`, `20 kHz`, `50 kHz`, `100 kHz`, `300 kHz`, `500 kHz`) select the tighter (minimum uncertainty) adjacent band matching the Fluke Service Manual verification tables.
  - Added `manual_specs::fluke_model_uut_spec_ppm_for_point` and wired it across default verification point builders in `engine.rs` and `resolved_plan.rs` so range-locked points (`1 V` locked on `DC11V`, `10 V` locked on `DC22V`), `5725A` amplifier routing, and `Dmm3458AAligned` non-zero points compute model- and interval-accurate documentation limits.

## [0.8.12] - 2026-12-30

### Security & Hardware Safety
- **OEM Validation Gate (`CalibrationValidationStatus::DryRunOnly`) for Unvalidated Calibration/Adjustment Procedures (`pandora-core`, `pandora-gui`)**:
  - Added an explicit `CalibrationValidationStatus` (`OemValidated` vs `DryRunOnly`) gate on `PrimaryReferenceDmm` and `CalibratorFamily` and enforced it in `RunConfiguration::live_adjustment_block_reason`, `EngineWorker::StartCampaign`, standalone DMM adjustment dispatch, Fluke 5450A 2-Wire Enhancement / SPCAL EAROM / PERSONALITY handlers, and the Adjustments GUI.
  - Keeps OEM-documented, bench-verified workflows (**Fluke 5700A/5720A/5730A**, **Datron 4708/4808**, and **HP 3458A**) enabled for live hardware while locking newer unvalidated DMM/calibrator adjustment workflows (**Datron 1281**, **Datron 1271**, **Datron 4950**, **Fluke 8508A**, **Keithley 2001/2002/2182/182**, **HP 34420A**, **Siglent SDM3065X**, **Fluke 5450A**) to **Dry-Run Preview / Simulator Only** with a clear operator banner until each procedure completes line-by-line OEM manual validation.
- **Datron 1281 Fuse & Current Input Protection Hardening (`pandora-transport`, `pandora-instruments`, `pandora-core`)**:
  - Lowered `PrimaryReferenceDmm::Datron1281::max_direct_current_amps()` and the IAL `InputProtectionEnvelope` for `datron_1281`, `datron_1271`, and `datron_4950` from `1.99 A` / `2.0 A` to `1.05 A` (protecting the Datron 1281 rear-panel `F1.6A H` fast-acting current fuse F2 against 1.9 A DC and 1.9 A RMS / 2.69 A peak AC currents), and corrected the Datron 1281 AC `V·Hz` ceiling in IAL to `3.0e7`.
  - Extended `ProtectionEnvelope`, `check_gate_with_envelope`, `check_datron_r2d2_stateful_with_envelope`, and `BusSerializedSession` (`GpibSession::set_protection_envelope`) so Datron 4708/4808 R2D2 commands (`F0`/`F1`/`F2`/`F3` with `R`/`M`/`A`/`H`, including split multi-write sequences) enforce downstream DMM voltage, `V·Hz`, and current ceilings identically to Fluke `OUT` commands.
  - Hardened function-transition and lead-change gating in both Fluke 57xx and Datron 4708/4808 verification loops so `CustomTable` runs can no longer bypass `STBY` + `OperatorGate::WiringChange` across hazardous terminal transitions (`DCV`/`ACV` <-> `DCI`/`ACI` and direct current <-> external shunt `> max_direct_current_amps()`), and propagated `external_shunt_ohms` into Datron `Rs3CurrentTerminals` wiring groups.

## [0.8.11] - 2026-12-30

### Changed
- **Test Points Editor Per-Function Tables & Instrument-Specific Columns (`pandora-gui`)**:
  - Split the Custom Editable Table into per-function tables (`All Points`, `DCV`, `ACV`, `ACV-5790`, `OHM 4W`, `OHM 2W`, `OHM-DCC`, `DCI`, `ACI`, `ACI-5790`) where Function Suite selectors enable or disable each function table for campaign runs.
  - Tailored table columns to match the active instrument's settings per function (`OHM-DCC` shows inline MIL 6010B columns `Ref Rs`, `Rs Unc`, `Test Ix`, `Rev T`, `Orientation`, `Meas M`, `Stat J`; `ACV-5790` / `ACI-5790` show Fluke 5790A-relevant columns; `OHM` / `OHM 2W` show DMM resistance columns).
  - Removed the redundant MIL 6010B configuration block from **Reference Measurement & Bus Timing** (now configured per-point in the `OHM-DCC` Test Points Editor table), removed the duplicate **Unlock High Voltage** checkbox from Test Points Editor, and removed the non-editable `Ref Unc (ppm)` column from Test Points Editor.
- **Uncertainty Editor Cleanup (`pandora-gui`, `pandora-core`)**:
  - Removed the **Global Uncertainty Contributors** section so uncertainties remain strictly per-point, and tied **Specification Basis & Reference Instrument** directly to the active Reference DMM selected in **Bench Connection**.

### Fixed
- **Test Points Editor Right-Click Context Menu & Row Selection (`pandora-gui`)**:
  - Resolved the popup conflict between the generic grid menu and the Test Points Editor row menu, and added full-row hit-testing so right-clicking anywhere on a row (including directly over ComboBox, DragValue, Checkbox, or TextEdit widgets) reliably opens and executes `Add Point above/below`, `Add Gate above/below`, `Disable points`, `Enable points`, `Cut`, `Copy`, `Paste`, and `Delete`.
  - Adjusted editable row heights (`30 pt` normal, `46 pt` gate) so row selection highlight borders cover the full row height.
- **MIL 6010B OHM-DCC Ratio Orientation Math & Protocol Gates (`pandora-instruments`, `pandora-core`)**:
  - Added `Mil6010bOrientation` (`Auto`, `RxOverRs`, `RsOverRx`) to `Mil6010bConfig` and fixed `compute_bridge_values` so `Auto` divides `Rs / ratio` when closer to nominal `Rx` (e.g. `Rx = 1 Ω`, `Rs = 10 Ω`, ratio `10.0027` -> `~0.99973 Ω` instead of `100.027 Ω`), while explicit `Rx = Rs × Ratio` / `Rx = Rs / Ratio` supports either bridge orientation at any ratio including 1:1.
  - Preserved all consecutive user-defined protocol `GATE` steps in both Fluke 57xx and Datron custom-table execution loops so multi-step gates before `OHM-DCC` or other points are always executed in order.
- **HP 3458A Self-Test & Error Drain History (`pandora-core`, `pandora-gui`)**:
  - Fixed `EngineCommand::RunDmmSelfTest` to open HP 3458A sessions in `WriteGateMode::VerificationOutput` (instead of `ReadOnly` which blocked `INBUF ON` and `TEST`), release the meter to free-run on completion, include all drained `ERRSTR?` faults in the result summary, and record results in a persistent **Self-Test & Error Drain History** view in **Service & Backups**.
- **Linearity Multi-Detector Access (`pandora-gui`)**:
  - Added a direct **+ Add Detector** button in the Linearity Sweep toolbar alongside the parallel multi-instrument selector so adding up to 7 auxiliary detectors is immediately accessible.
- **Block Diagram Draw.io-Style Pivot Insertion (`pandora-gui`)**:
  - Fixed wire segment dragging to compute the exact nearest polyline segment index (`find_nearest_segment_index`) and insert the new pivot at `waypoints.insert(seg_idx, pt)` instead of appending to the end, enabling pivot insertion to the left, right, or between existing waypoints.
- **I/O Stream Log Per-Device Colorization & Scroll-Lock (`pandora-gui`)**:
  - Added deterministic per-device hue tinting and left accent bars on I/O Stream Log rows for quick visual separation of interleaved instrument traffic.
  - Added automatic scroll-lock when scrolled away from the top (latest) row so visible frames remain stationary while background capture continues, automatically resuming live autoscroll when scrolled back to the top.

## [0.8.10] - 2026-12-29

### Fixed
- **Flexible Instrument Combinations (`pandora-core`, `pandora-gui`)**:
  - Removed hardcoded reference-meter gates requiring HP 3458A or Fluke 5790A before starting calibration/verification campaigns so any valid instrument combination (such as Fluke 5720A + MIL 6010B, Datron 4808 + MIL 6010B, Fluke 5450A + MIL 6010B, or standalone single-instrument setups) runs cleanly without false faults.
  - Fixed `PointDetectorChoice::Auto` routing in Fluke 57xx and Datron verification loops so `OHM-DCC` / MIL 6010B points never fall back to Fluke 5790A and non-DCC points gracefully skip when no primary DMM or 5790A is enabled.
- **MIL 6010B Serial-Poll Pacing (`pandora-instruments`)**:
  - Enforced a minimum 100 ms period (`MIL6010B_MIN_SPOLL_PERIOD`) between consecutive IEEE-488 serial-poll (`read_stb`) operations on physical MIL 6010B hardware across all driver methods and measurement-cycle sample reads.
- **Settings & Instrument Parameter Persistence Across Restarts (`pandora-gui`)**:
  - Persisted MIL 6010B enable state, transport endpoint configuration, `Mil6010bConfig` bridge parameters (`Rs`, `Rs` uncertainty, `Rx`, `Ix`, `T`, `M`, `J`, ratio mode), and target sample count in `LastSessionSnapshot` and `SavedBenchPreset` so all MIL 6010B settings survive application restarts.
  - Extended `LastSessionSnapshot` to persist all per-instrument DMM configuration parameters for Datron 1281, Datron 1271, Datron 4950, Fluke 8508A, Keithley 2001 (+1801 preamp filter), HP 34420A, Keithley 182, Keithley 2182/A, and Siglent SDM3065X.
- **Datron 1281 Rear Terminals & Block Diagram Port Placement (`pandora-instruments`, `pandora-gui`)**:
  - Added complete Datron 1281 Option-30 dual rear panel terminals (`REAR_A_HI`, `REAR_A_LO`, `REAR_A_SENSE_HI`, `REAR_A_SENSE_LO`, `REAR_A_GUARD`, `REAR_A_AMPS_I`, and `REAR_B_HI`, `REAR_B_LO`, `REAR_B_SENSE_HI`, `REAR_B_SENSE_LO`, `REAR_B_GUARD`) plus rear `GUARD` and `AMPS_I` ports on multi-input DMMs.
  - Updated Block Diagram pin placement so `IEEE-488`, `EARTH`, and `GUARD` signals sit on the **bottom** edge of interface and instrument blocks, while rear ports (`REAR_*`) sit on the **right** edge of instrument blocks that have them.

### Changed
- **Global Uniform GUI Control Heights (`pandora-gui`)**:
  - Introduced `theme::UNIFORM_CONTROL_HEIGHT` (`29.0` pt) in `apply_theme` and standardized all buttons and interactive user value controls (`Button`, `ComboBox`, `DragValue`, `TextEdit`) across all panels to the same uniform height.

## [0.8.9] - 2026-12-29

### Added
- **Per-Instrument Reference DMM Adjustments (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Reserved **Artifact Adjustment** strictly to the **HP 3458A** across adjustment mode cards, summaries, and setup panels.
  - Added **Datron 1271 & 1281 Special Internal Calibration** (`ENBCAL SPECIAL` -> optional `CLRMEM SELF` -> optional `SRCE_CAL?` -> `*CAL?` -> `SELFCORR ON` -> `EXITCAL`) with standalone toolbar execution and integrated adjustment workflow support for both models.
  - Added **Wavetek / Datron 4950 Multifunction Transfer Standard Characterization Adjustment & History Data Storage** (`Datron4950HistoryArchive` persisted at `<output_dir>/datron4950_history/history.json`), with per-range DCV/ACV/OHM/DCI/ACI characterization matrix, ambient temperature/RH logging, and an in-app stored history viewer.
  - Added **Manual Per-Range Adjustment Matrices** (`DmmManualRangePoint` / `default_manual_range_points_for`) for **Fluke 8508A**, **Keithley 2001** (including optional **Keithley 1801 Nanovolt Preamp** 20 µV–200 mV ranges), **Keithley 2002**, **HP 34420A** (Ch1 & Ch2), **Keithley 2182 / 2182A** (Ch1 & Ch2), **Keithley 182** (DDC per-range), and **Siglent SDM3065X**, with HV interlock enforcement above 100 V and dry-run command previews.
- **Draw.io-Style Block Diagram Overhaul (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added theme-contrasted signal wire coloring (`signal_role_theme_colors`) for Dark and Light GUI themes: **Force HI** (Red), **Force LO** (White on dark / Black on light), **Sense HI** (Yellow/Ochre), **Sense LO** (Green), **Guard** (Blue), **Earth/Ground** (alternating Orange + Green stripes), and **Interface Bus** (thin golden/blue lines).
  - Replaced default orthogonal wire routing with **direct straight-line connections** when two endpoints are wired; dragging the middle of any wire creates/moves a **rounded-corner pivot waypoint** (persisted in `.drawio` XML `<Array as="points">` and resettable via wire right-click **Reset to Straight Line**).
  - Added first-class **`Interface`** (communications transport backend) blocks (`InstrumentFamily::Interface` with VXI-11/LXI, Prologix LAN/USB, NI-VISA/GPIB, RS-232/Serial, and Simulation Bus drivers), auto-instantiated from **Bench Connection** endpoints and connected via thin golden/blue bus lines.
  - Added a collapsible **draw.io-style Left IAL Library Pane** with search filter and categorized one-click addition of Interfaces, all 12 Interconnect cable types, Calibrators, Sources, Multimeters, Voltmeters, SMUs, Electrometers, Fixed Point Standards, and Manual Devices.
  - Enforced **fixed, always-visible predefined terminal ports** on every instrument block directly from the IAL `DriverRegistry` (`predefined_terminals_for_footprint`).
  - Promoted **Interconnects** to first-class dual-end canvas blocks (End A on left, End B on right) with selectable switching among all 12 registered cable types and add/remove controls in the Library, Inspector, and context menu.

### Changed
- **Generalized Bench Connection Workspace (`pandora-gui`)**:
  - Replaced fixed instrument cards and removed the **Optional Configurations** collapsible drawer so all bench instruments (**Instrument A**, **Instrument B**, **Instrument C**, **Instrument D**, and any additional IAL instruments **Instrument E, F, ...**) sit on a single flat, footprint-indexed layer.
  - Added a collapsible **Details** section per instrument (User Tag, Model/Driver selector, Transport Backend & settings, and inline simulator controls) and placed the **Test / Validate** button directly on the right side of every instrument row.

## [0.8.8] - 2026-12-29

### Fixed
- **MIL 6010B DCC Bridge Measurement Cycle Protocol & Startup Timing (`pandora-instruments`, `pandora-transport`)**:
  - Updated `Mil6010bDriver::read_next_sample` to follow the MIL 6010B two-value IEEE-488 measurement cycle protocol: drains startup header and initial balance reports (`D<N> Measurements:` on STB 65, `R<val>` on STB 80, and `S<val>` on STB 81) without misinterpreting them as measurement samples, captures the `#<sample_num>` index message on STB 67 (polled at 50 ms), then polls STB 68 (at 100 ms) and parses the paired `&<ratio>` measured ratio value.
  - Updated `Mil6010bDriver::configure` and `start_measurement` settling delays to match verified hardware timing (2 s after `I` and `T`, 1 s after `A`, `B`, `M`, and `J`, with `read_stb` + `Q` verification after each configuration step).
  - Updated `SimMil6010bState` in `pandora-transport` to emit realistic `D`/`R`/`S` startup reports and paired `#<n>` (STB 67) / `&<ratio>` (STB 68) measurement cycle responses.

## [0.8.7] - 2026-12-29

### Fixed
- **MIL 6010B DCC Bridge Measurement Startup, Error Clearing & Status Polling (`pandora-transport`, `pandora-instruments`, `pandora-core`)**:
  - Fixed `BusSerializedSession` / `check_datron_r2d2_stateful` misclassifying MIL 6010B measurement-count commands (`M<count>`, e.g. `M10`) as Datron R2D2 calibrator commands and aborting `BridgeMeasurement` sessions.
  - Updated `Mil6010bDriver::ensure_standby` to issue GPIB Device Clear + serial-poll, drain any stale queued bridge error replies (`E<cmd><num>` such as `EA7`, `EI7`, `EN5`), send `S` only when the bridge is actively measuring (`'s'`), and verify exact case-sensitive `RSq` status before configuration begins.
  - Replaced repeated `Q` polling between `I`, `T`, `A`, `B`, `M` configuration commands with IEEE-488 serial-poll (`read_stb`) status pulls and a single post-configuration status check; added serial-poll readiness waiting before sample reads (`read_next_sample`), and ensured cleanup only sends `S` when measurement was actually started.
- **I/O Stream Log — MIL 6010B DCC Bridge Device Selection & Filter (`pandora-gui`)**:
  - Added the configured **MIL 6010B (DCC Bridge)** endpoint (with dedicated quick presets `Q`, `S`, `R`, `L`, `M10`) to the **GPIB Command & Query Console** target selector when enabled in **Bench Connection**, and added a **MIL 6010B (DCC)** instrument filter to the Live I/O Stream table.
- **Unfiltered Manual GPIB Command & Query Console (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Removed command-guard, dynamic protection envelope, and stateful Datron R2D2 blocking/filtering in `WriteGateMode::InteractiveConsole` so manual GPIB Write, Read, and Query operations (such as sending `M80` to a custom endpoint) are transmitted directly to hardware regardless of automated campaign gates.

## [0.8.6] - 2026-12-29

### Added
- **Expanded IAL Driver Registry, Families, Fixed Terminals & Library Audit (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added dedicated `Smu` and `Electrometer` families to `InstrumentFamily` alongside existing families, and registered `keithley_dmm6500`, `keithley_2450`, `keithley_237`, `keithley_2510`, `keithley_6517b`, `arroyo_5300`, `fluke_1529`, `keithley_262` (Nanovolt Divider), and all 12 selectable passive interconnect types (`DC Voltage Leads 2W`, `High-voltage Leads 2W`, `PTFE Kelvin cable 4W`, `PTFE Penta-cable 5W`, `PTFE Octo-cable 6W`, `2W high resistance cable guarded`, `High-current cable 2W`, `Coaxial 50 Ohm BNC`, `Coaxial 50 Ohm N`, `Coaxial 50 Ohm UHF`, `Triaxial guarded`, `Single wire`).
  - Updated all remote instrument driver entries with explicit remote interface and ground terminals (`IEEE-488`, `RS232`, `LAN`, `USB`, `EARTH`) plus multi-input terminal sets for Datron 1271, Datron 1281, Fluke 8508A, and Fluke 5790A.
  - Added **Regenerate System** and **IAL Library Audit** controls on the **Block Diagram** toolbar to rebuild default system wiring from **Bench Connection** / **Calibration Parameters** and inspect every registered IAL driver, family, control mode, default PAD, and fixed terminal set in-app.
- **Linearity Sweep `Pre-Selfcal (*CAL?)` for Datron 1281 / 1271 & Fluke 8508A (`pandora-core`, `pandora-gui`)**:
  - Added `LinearityPreAcal::Selfcal` (`*CAL?`) support for primary and auxiliary Datron 1281, Datron 1271, and Fluke 8508A reference multimeters in **Linearity Sweep**.

### Changed
- **Unified Dynamic Reference DMM Bezel (`pandora-gui`)**:
  - Unified HP 3458A into the dynamic Reference DMM VFD bezel in the status header alongside all other supported multimeters while preserving temperature/ACAL status and `VFD BLANKED` indicators.
- **Test Points Editor Context Menu & Layout (`pandora-gui`)**:
  - Widened the Test Points Editor right-click popup menu so action labels fit on a single line, added **Add Point above**, **Add Gate above**, **Add Point below**, and **Add Gate below** actions, and removed the redundant header `+ Add Point` / `+ Add Gate` buttons.
- **Results & Plots Live Calibration Specifications (`pandora-gui`)**:
  - Moved the dynamic **Calibration Specifications & Live Recalculation** selector into a collapsible block directly under **Calibration Results** on **Results & Plots** so specification limits can be changed and recalculated live on captured data without switching pages.
- **Linearity Sweep Fleet Controls Row (`pandora-gui`)**:
  - Moved the **Instruments (N active) v** multi-meter fleet toggle onto the **Start Linearity Sweep** action row.

### Fixed
- **MIL 6010B Bridge & Interconnect IAL Registration Blocker (`pandora-instruments`, `pandora-gui`)**:
  - Fixed custom interconnect footprints referencing unregistered `"interconnect_generic"` instead of `"generic_interconnect"` (blocking bridge and campaign starts) and added automatic legacy ID normalization in `DriverRegistry::get()` for existing saved setups.
- **GPIB Bus Scanner Legacy Listener & Datron 4708/4808 Discovery (`pandora-instruments`, `pandora-gui`)**:
  - Updated `scan_gpib_bus()` so any active GPIB listener confirmed via IEEE-488.1 Serial Poll (`read_stb()`) is queried with the non-invasive `ID?` / `*IDN?` / `V3=` sequence only (identifying Datron 4708/4808 units via `V3=`); listeners that do not reply to those three queries are reported as `Unidentified` with their Serial Poll `STB` byte without sending additional commands.
  - Removed green badges and green highlight fills from the GPIB Bus Scanner table, and updated GPIB Query Console quick presets to show generic presets plus recognized instrument presets for the active target.
- **Non-3458A Reference DMM Guards Across Linearity, AC Flatness & Bench Connection (`pandora-core`, `pandora-gui`)**:
  - Enabled NPLC controls with per-driver bounds for all NPLC-based Reference DMMs (and displayed resolution info for resolution-based DMMs), preserved the active Primary DMM when selecting `OHM`/`DCI` linearity functions, extended campaign bus lease locking to all non-5790A Reference DMMs during Linearity and AC Flatness sweeps, exported active DMM published uncertainty to Suncal YAML, matched the Bench Connection inline simulator card and Aux Meter Drawer labels/controls to the selected DMM, and replaced hardcoded HP 3458A disabled-meter error strings with the active Primary DMM name.

## [0.8.5] - 2026-12-29

### Added
- **Ported `0.7.26`–`0.7.31` Hardware-Verified Fixes & Drivers onto `release/0.8.x` (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added full **Fluke 5450A Resistance Calibrator** support (`fluke5450a` driver, published specs, `WriteGateMode` EAROM protection, simulator, 2-Wire Enhancement, SPCAL workflows, and IAL `DriverRegistry` / Block Diagram registration).
  - Ported MIL 6010B DCC Bridge execution fixes across Datron 4708/4808, Fluke 5450A, and Fluke 57xx (bridge guard, error/status parsing, unified M-count, 200 mA & 1:14 ratio guard, `OHM-DCC` suite, 3-column meter status with 6010B tab & trimmed readouts).
  - Ported Datron 1281 direct `1.9 A` DCI/ACI measurement support (199% 1 A over-range), consolidated Source/Multimeter & Saved Procedures layout, VXI-11 scanner timeout hardening, range dropdown, and meter bezel improvements.
- **Interactive Block Diagram Right-Click Menus, Manual Mouse Wiring & Automatic Live Sync (`pandora-gui`)**:
  - Added manual point-to-point mouse wiring directly between instrument terminal pins with live rubber-band wire preview, target-pin snap highlighting, automatic `SignalRole` inference, duplicate/disabled-endpoint validation, and automatic propagation to enabled test functions in **Calibration Parameters**.
  - Added right-click context menus on instrument blocks (**Rename Footprint…**, **Assign Serial Number…**, **Enable / Disable Instrument**, **Set Instrument Type / Role** across DUT / Measurement Reference / Standard / Auxiliary, and **Disconnect All Wires**), on wires (**Delete Wire**), and on the diagram canvas (**Add Interconnect / Cable Footprint…**, **Auto-Arrange Blocks**, **Reset Zoom**, **Clear All Wires**, **Toggle Inspector**, and **Export / Import `.drawio` XML**).
  - Implemented continuous bidirectional live synchronization across **Bench Connection**, **Block Diagram**, and **Calibration Parameters** (preserving user-renamed tags, serial numbers, roles, and custom wires across updates) and removed the manual **Sync from Bench** button.
- **Full External Adjustment Workflows Across All Supported Reference DMMs (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added `GenericDmmArtifactConfig`, full instrument-tailored **Adjustments** UI, dry-run command previews (`simulate_adjustment_plan`), and pre-backed-up, operator-gated execution across **Datron 1271**, **Fluke 8508A**, **Datron 4950**, **Keithley 2002 / 2001 / 2182A / 182**, **HP 34420A**, and **Siglent SDM3065X** (alongside existing HP 3458A and Datron 1281 workflows).

### Fixed
- **Datron 1281 / 1271 / 4950 & Fluke 8508A Self-Test & Diagnostics (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Fixed Datron 1281/1271/4950 and Fluke 8508A self-tests by pre-clearing `*CLS` + draining stale `EXQ?`/`DDQ?` queues, replacing short blocking `60 s` queries with non-blocking IEEE-488.2 STB MAV (`0x10`) polling supporting full self-test durations (up to 15 min on 1281/1271, 10 min on 8508A/4950) with operator cancellation, and reporting decoded error-queue entries in the summary.
  - Added **Fast Confidence Test (`CNFTST?`, ~1 min)** alongside **Full Self-Test (`*TST?`)** in **Service & Backups** for Datron 1281, Datron 1271, and Fluke 8508A (with `WriteGateMode` and simulator support).
  - Hardened **HP 34420A**, **Keithley 2182/2182A**, and **Siglent SDM3065X** `*TST?` self-tests with `*CLS` pre-clear and 60 s timeouts.
- **Linearity Multi-Instrument Fleet Controls (`pandora-core`, `pandora-gui`)**:
  - Restored the parallel multi-instrument fleet button (**Instruments (N active)** / **+ Add Auxiliary Instrument**) for all primary reference meters (previously hidden whenever a non-HP-3458A meter was selected) and added per-instrument `PrimaryReferenceDmm` model selection backed by `PrimaryDmmSession` so up to 7 auxiliary instruments of any supported DMM model can run in parallel.

## [0.8.4] - 2026-12-29

### Added
- **Pandora 0.8.x Phase 5 — Multi-Instrument (1..8+) `EngineWorker` Coordination (`pandora-core`, `pandora-gui`)**:
  - Added `BenchCoordinator` (`bench_coordinator.rs`) to validate active `BenchSetup` configurations against `FootprintInventory` and `DriverRegistry` (supporting 1-instrument standalone self-test runs through 8+ multi-standard setups, rejecting duplicate or unregistered active footprints), compute intersected downstream `InputProtectionEnvelope` safety ceilings, enforce output limits against active downstream instruments, and log zero-bleed active bench summaries at campaign start.
  - Added optional `bench_setup`, `footprint_inventory`, and `evaluation_profile` context fields on `RunConfiguration` and `CalibrationDatasetFile` (`save_calibration_results_file_full`), synchronized automatically from `Cal5700App::sync_ial_context_to_config()` before campaigns, PDF/CSV/JSON exports, and dataset saves.
  - Wired `EngineWorker::emit_point()` through `BenchCoordinator::stamp_point()` so every captured `RangePointResult` automatically records its immutable `CaptureHardwareContext` (DUT, matched primary Reference, secondary References, Standards, Auxiliaries, passive Interconnects, range tokens, and driver-specific mode flags) and applies the active `EvaluationProfile` live.
- **Generalized Dynamic PDF, CSV, and JSON Calibration Reports (`pandora-core`)**:
  - Added dynamic **Active Bench Footprints & Evaluation Profile** vector PDF certificate page(s) in `generate_stage_pdf_report_inner()` listing every active footprint (ID, Tag, Role/Type, Family, Model/Driver, Serial, active spec selection / attached `DigitalCalReport` certificate / passive interconnect wire metadata), evaluation profile metadata (override count, attached certificates, evaluation timestamp), and intersected downstream protection envelope ceilings.
  - Generalized PDF certificate banners and page-1 metadata headers from active `BenchSetup` / `FootprintInventory` / `EvaluationProfile` so Datron-only or standalone setups render zero `57XX` / `5720A` / `3458A` bleed.
  - Extended results CSV exports (`export_results_csv_with_profile`) with 5 trailing IAL provenance columns (`source_footprint_id`, `reference_footprint_id`, `interconnect_footprint_ids`, `auxiliary_footprint_ids`, `evaluation_profile`) and embedded `bench_setup`, `footprint_inventory`, and `evaluation_profile` into exported JSON bundles (`JsonBundle`).

### Fixed
- **Zero-Bleed Reference Meter Fallback Label (`pandora-gui`)**:
  - Updated `Cal5700App::formatted_meter_id()` to fall back to the active `primary_dmm` label (or `"Standalone (No Reference Meter)"` when no reference meter is enabled) instead of hardcoded `"HP 3458A Reference DMM"`.

## [0.8.3] - 2026-12-29

### Added
- **Pandora 0.8.x Phase 4 — Dynamic Per-Instrument `Calibration Specifications` Panel & Live Global Recalculation (`pandora-gui`)**:
  - Added the dedicated **Calibration Specifications** section (`cal_specs.rs`) inside **Calibration Parameters**, dynamically rendering one selector row per active non-interconnect instrument in the `BenchSetup` (`<Tag> — <Type> — <Family> — <Model>`): 1 row for single-instrument standalone self-test setups and N rows for multi-instrument setups.
  - Constrained each instrument's interval selector strictly to the specification intervals published by its IAL driver in `DriverRegistry`, with driver-scoped inline options (`hp_3458a` stability tier, `datron_4708`/`datron_4808` factory calibration uncertainty inclusion, `fluke_57xx` 95%/99% confidence level), **Custom Fixed (ppm)** overrides, and per-footprint **Attach Cert JSON…** support for `DigitalCalReport` as-calibrated evaluation.
  - Wired `Cal5700App::sync_evaluation_profile_from_bench()` and `Cal5700App::recalculate_all_results()` so any specification change immediately triggers global live post-capture recalculation across **Main Results**, **Plots**, **AC Flatness**, **WBV Test**, and **Linearity** while preserving per-point operator overrides and updating the web snapshot and Linearity live evaluation summary bar.

### Changed
- **Renamed `Setup and settings` to `Calibration Parameters` (`pandora-gui`)**:
  - Renamed the left navigation rail tab and workspace header from `Setup and settings` to **Calibration Parameters** and moved the legacy `Calibrator Spec Limits` and `Reference Spec Limits` rows out of *Reference Measurement & Bus Timing* into the new dynamic **Calibration Specifications** section.

### Fixed
- **Zero-Bleed Instrument Label Cleanup (`pandora-gui`)**:
  - Eliminated remaining hardcoded `3458A` / `5720A` strings across **Calibration Parameters** (Alternate ACV/ACI tooltips, Extended Calibration HV DCV & AC note labels, Reference Meter pre-run command header & protocol-specific hint text), **Test Points Editor** (APER/NPLC tooltips), **Plots** (burst temperature overlay legend), **Linearity** (primary meter fallback label), and **Adjustments** (Datron 1281 audit note hint), and corrected `Fluke5700Aep` footprint driver mapping to `fluke_5700aep`.

## [0.8.2] - 2026-12-29

### Added
- **Pandora 0.8.x Phase 3 — Full-Page Interactive Block Diagram Workspace (`pandora-gui`, `pandora-core`)**:
  - Added the permanent full-page **Block Diagram** workspace tab (`WorkspaceTab::BlockDiagram`) across calibration flavors, displaying active bench instruments (from 1-instrument standalone open-terminal self-tests through 8+ instrument multi-standard setups) as draggable, role-colored blocks (`DUT`, `Measurement Reference`, `Standard`, `Auxiliary`) with terminal binding posts and orthogonal point-to-point routed wires colored by `SignalRole`.
  - Added zero-bleed netlist synthesis (`synthesize_netlist_for_wiring_group`, `default_layout_for_bench`, `terminals_for_footprint` in `pandora-core::netlist`) driven strictly from active `BenchSetup` and `FootprintInventory` entries so Datron-only or standalone setups never display unrelated instrument strings.
  - Added a collapsible **Instrument, Netlist & Interconnect Inspector** on the Block Diagram page allowing operators to inspect footprints, add/remove point-to-point terminal wires, and register passive `Interconnect` footprints (wire type, length, serial number, notes).
  - Added **Export `.drawio`** and **Import `.drawio`** toolbar actions (with native Windows Explorer file dialogs and inline path fallback) wired directly to `export_drawio_xml` / `import_drawio_xml` so users can rearrange and annotate diagrams in draw.io and re-import them with all instrument, terminal, and interconnect linkages preserved.

### Changed
- **Retired Legacy Floating Wiring Modals in Favor of Pinned Block Diagram Gate Action Bar (`pandora-gui`, `pandora-core`)**:
  - Added `OperatorGate::is_connection_gate()` and `OperatorGate::wiring_group()` to separate physical lead-connection gates (`WiringChange` and wiring-bearing `ProtocolStepGate`) from critical safety interlocks.
  - Connection gates no longer open floating modal popups; instead, the application automatically switches to the full-page **Block Diagram** workspace, highlights live netlist diffs (`+ CONNECT` vs dashed `✕ DISCONNECT` leads against the last operator-confirmed bench netlist), and presents a pinned **Gate Action Bar** (`Confirmed — PROCEED`, `Skip Step`, `ABORT (STBY)`, harness selector, and Wiring Help).
  - Starting a calibration campaign automatically switches to **Block Diagram** so active connections remain visible at all times.
  - Preserved all critical non-wiring safety modals (`ConfirmHighVoltage` > 100 V interlock, `ConfirmCalStore` EEPROM bank write, `DiagnosticFaultHalt`, `AcalRecommended`, and non-wiring `ProtocolStepGate`).

## [0.8.1] - 2026-12-29

### Added
- **Pandora 0.8.x Phase 2 — Live Post-Capture Uncertainty Recalculation Engine (`pandora-core`)**:
  - Added `CaptureHardwareContext` and `CaptureModeFlags` (`live_eval.rs`) on `RangePointResult`, `AcFlatnessPointRecord`, and `LinearityPointRecord` so captured datapoints preserve participating `FootprintId`s, IAL `driver_id`s, numeric SI hardware ranges, range tokens, and datasheet-affecting mode flags (True-Ohms/OCOMP, Fluke 5725A booster, Keithley 1801 preamp, HP 3458A stability tier, Fluke 5790A input/HiRes, external shunt resistance, AC filter band).
  - Added evaluated uncertainty/verdict fields (`spec_ppm`, `ref_uncert_ppm`, `tur`, `pct_of_spec`, `grade`, `spec_source`) to `LinearityPointRecord` and `tur`/`grade`/`spec_source` to `AcFlatnessPointRecord` so all three measurement result families participate uniformly in post-capture evaluation.
  - Added `EvaluationProfile`, `FootprintSpecProfile`, `FootprintSpecSelection` (`PublishedInterval`, `AsCalibratedReport`, `CustomFixedPpm`), and `UserPointOverride` keyed by collision-free `(point_id, footprint_id)` keys (`point_footprint_override_key`), decoupled from the immutable physical execution plan.
  - Added `lookup_driver_spec_ppm()` and global `recalculate_all()` (`recalculate_range_point`, `recalculate_ac_flatness_point`, `recalculate_linearity_point`) to recompute non-user-overridden specifications, combined RSS reference uncertainties, TUR, `% of Spec`, and `SpecGrade` verdicts across Main Results, AC Flatness/WBV, and Linearity/INL sweeps — supporting both per-instrument published intervals and attached `DigitalCalReport` as-calibrated certificates while preserving explicit per-point operator overrides.
  - Added `ResolvedTestPlan::physical_plan_sha256` (`compute_physical_sha256`, `verify_physical_sha256`) sealing only the physical execution plan (setpoints, ranges, NPLC, soak, samples, safety limits) so post-capture spec profile changes do not invalidate the physical campaign seal.
  - Bumped dataset schema version to `DATASET_SCHEMA_VERSION = 4` (`record_upgrade.rs`) with pure forward-migration `dataset_v3_to_v4` that honestly derives partial `CaptureHardwareContext` from legacy `instrument_roles` / `readback_source` without inventing unavailable fields.

### Fixed
- **Per-Instrument Spec Interval Isolation (`pandora-core`)**:
  - Fixed `evaluate_point_uncertainty()` in `uncertainty_budget.rs` to evaluate source calibrator specifications using `cal_spec_interval` rather than reusing `ref_spec_interval` for both source and reference instruments.

## [0.8.0] - 2026-12-29

### Added
- **Pandora 0.8.x Phase 1 — Instrument Abstraction Layer (IAL) Core & Persistent Footprint Inventory (`pandora-instruments`)**:
  - Added the 4-axis Instrument Abstraction Layer (`ial.rs`) cleanly separating persistent physical laboratory assets (`InstrumentFootprint`, `FootprintInventory`, `FootprintId`) from per-setup functional roles (`InstrumentType`: `Dut`, `MeasurementReference`, `Standard`, `Auxiliary`), instrument families (`InstrumentFamily`: `Calibrator`, `Source`, `Multimeter`, `Voltmeter`, `FixedPointStandard`, `ManualDevice`, `Interconnect`), and declarative drivers (`InstrumentDriver`, `InstrumentDriverMeta`, `DriverRegistry`, `ControlMode`, `TerminalSpec`, `DriverSpecInterval`).
  - Populated `DriverRegistry::with_builtin_drivers()` with clean-room descriptors, terminal specs, spec intervals, and hardware input-protection envelopes for all supported calibrators, multimeters, nanovoltmeters, resistance bridges, fixed-point standards, manual devices, and passive interconnects, supporting dynamic 1-to-8+ instrument `BenchSetup` configurations with zero hardcoded model bleed.
- **Dynamic Downstream Hardware Protection Envelopes (`pandora-transport`)**:
  - Added `ProtectionEnvelope` and `check_gate_with_envelope()` in `gate.rs` so output voltage/current ceilings are derived dynamically from the intersection of active downstream instrument drivers while unconditionally preserving all safety invariants (`WriteGateMode`, >100 V HV interlock, `FORMAT ALL` ban, `CAL` guard, and emergency `STBY`).
- **Canonical `DigitalCalReport` Model (`pandora-core`)**:
  - Added `cal_report.rs` (`DigitalCalReport`, `CalReportPoint`, `CalReportFormat`, `MeasureFunction`, `UncDistribution`) with exact/nearest-point as-calibrated uncertainty lookup, PDF SHA-256 integrity hashing, and JSON round-trip support for live post-capture uncertainty recalculation.
- **Point-to-Point Connection Netlist & draw.io XML Export/Import (`pandora-core`)**:
  - Added `netlist.rs` (`ConnectionNetlist`, `TerminalRef`, `NetlistEdge`, `SignalRole`, `NetlistDiff`) replacing closed wiring-group assumptions with general 1-to-8+ instrument point-to-point netlist diffing for Block Diagram connection gates.
  - Added pure-Rust uncompressed draw.io XML (`<mxfile>`) export (`export_drawio_xml`) and import (`import_drawio_xml`) carrying explicit `pandora_*` object attributes so users can edit, rearrange, and annotate block diagrams in draw.io and re-import them with full instrument, terminal, and interconnect linkages preserved.
- **Native Pandora Protocol Script v2.0 (`pandora-core`)**:
  - Added `pps_v2.rs` (`PpsV2Document`, `parse_pps_v2`, `export_pps_v2`) supporting instrument-agnostic `@footprint`, `@cal_report`, `@bench`, `@netlist`, and generalized `@spell` (`version = 2.0`) sections with lossless text and JSON round-trip.

## [0.7.25] - 2026-12-28

### Fixed
- **Datron 4708 / 4808 Web Calibrator Family Switching & Range Selection (`pandora-gui`, `pandora-core`)**:
  - Updated `POST /api/bench/config`, `POST /api/config/update`, and persisted session restore in `Pandora-Calibration` so switching the active calibrator family between Fluke and Datron automatically swaps the active test-point table to the incoming family's default table (`R1..R8` for Datron 4708 / 4808), updates simulated endpoint profiles, and disarms write-gates / HV unlock to match desktop behavior.
  - Hardened Datron custom-point range resolution in the campaign engine so non-`R*` fallback range tokens infer the minimum valid Datron range for the requested amplitude instead of falling back to `R5` (`1 V`).
- **Pause & Resume Activity Log Recording (`pandora-core`)**:
  - Fixed a regression where pausing or resuming a campaign via `EngineChannels::set_paused()` (used by desktop, TUI, and web interfaces) updated the atomic pause flag before the command router inspected it, causing both `"Campaign paused by operator"` and `"Campaign resumed by operator"` activity-log lines to be skipped.
  - Added explicit router-side transition tracking (also reset on Emergency Standby) and updated the regression test to exercise `set_paused(true)` / `set_paused(false)` directly.
- **Web Results Table Desktop Parity & HV Tooltip Alignment (`pandora-gui`)**:
  - Updated the `Pandora-Calibration` web results table (`#tbl-cal-results`) to match the desktop 19-column layout verbatim, adding the **DMM Range** column (`dmm_range_label`) and aligning **Calibrator Output**, **Standard Reading**, and **Verdict** (column 17) with the desktop table.
  - Updated the remaining `"HV >100 V transitions"` tooltip on the AC Flatness panel to `"HV >42 V transitions"` to match the 42 V high-voltage safety interlock threshold.

## [0.7.24] - 2026-12-28

### Added
- **Datron / Wavetek 1281 Full Per-Function / Per-Range External Calibration Matrix & Standalone Selfcal (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added a pre-start stimulus mode selector (**Calibrator-Driven** via Fluke 57xx / Datron 4808 with automatic manual-gate fallback for external-only standards, or **Semi-Manual** with operator confirmation gates per point).
  - Implemented full per-function, per-range Datron 1281 external calibration coverage with user-editable exact target values: **DCV** (5 ranges × Zero / +FR / -FR, nominal 100% FR defaults), **ACV** (5 ranges × LF 1 kHz Zero / LF FR / optional HF 60 kHz & 30 kHz flatness with `TFER_ON` and `1000 V @ 1 kHz` LF / `500 V @ 30 kHz` HF defaults), **Normal Ohms 4W** (`100 Ω..10 MΩ`), **TruΩ** (`10 Ω` default plus optional `100 Ω..100 kΩ` checkbox), **HiΩ** (`100 MΩ`, `1 GΩ` via `HI_OHMS ...,FILT_ON,RESL6,FWR`), **DCI** (5 ranges × Zero / +FR / -FR on AUX terminals), and **ACI** (5 ranges × LF 300 Hz Zero / LF FR / optional 5 kHz HF on AUX terminals).
  - Added optional post-external **Clear Selfcal Memory** (`ENBCAL SPECIAL` -> `CLRMEM SELF`, explicit unchecked opt-in), **Internal Source Characterization** (`ENBCAL EXTNL` -> `SRCE_CAL?`), **Post-Adjustment Selfcal** (`ENBCAL SELF` -> `*CAL?`), and quoted 8-character **`EXITCAL "<date>"`** commit/lock support.
  - Added standalone **Run Selfcal (`*CAL?`)** and **`SELFCORR ON` / `SELFCORR OFF`** controls directly in **Service & Backups** and the **Adjustments** toolbar without requiring the full adjustment unlock password.
- **Measurements International Model 6010B DCC Resistance Bridge Integration (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added a clean-room IEEE-488 GPIB driver (`Mil6010bDriver`), write-gate allowlist, and simulated bench responder for the **MIL 6010B** Direct Current Comparator (DCC) Resistance Bridge (`S`, `Q`, `I`, `T`, `A`, `B`, `M`, `J`, `L`), supporting ratio (`Rx/Rs`) and direct resistance acquisition with live rolling mean, median, stddev, min, and max statistics in Ohms and ppm.
  - Added a dedicated **DCC Bridge (6010B)** left-rail workspace tab with full endpoint setup, parameter controls, live readout bezel, sample table, and CSV export.
  - Added an **Options** drawer toggle (**"Also expose MIL 6010B as Resistance Reference in Main Sequencer"**) so users can A/B test both the dedicated DCC Bridge tab and Main Sequencer integration within a single binary.

### Fixed
- **Datron 1281 Calibration Protocol & Capability Limits (`pandora-instruments`, `pandora-transport`)**:
  - Corrected `ENBCAL` scopes to `SELF`, `EXTNL`, and `SPECIAL` with optional passnumber (`0..999999`), switched external calibration zero/gain steps to query-form `CAL?` / `CAL? <exact_value>` (supporting negative DCV/DCI polarity points and eliminating invalid `ZERO?` calls while calibration is enabled), and replaced invalid `ENBCAL OFF` with `EXITCAL` / `EXITCAL "<date>"`.
  - Fixed `HI_OHMS` command syntax (omitting unsupported `FAST_OFF` and emitting `FWR`/`TWR`), routed `10 MΩ` via `OHMS 1E7,...` and `100 MΩ`/`1 GΩ` via `HI_OHMS`, updated `DATRON1281_MAX_ACV_VOLT_HZ` to `3.0e7 V·Hz`, and extended `DATRON1281_MAX_TRUE_OHMS` / `DATRON1281_TRUE_OHM_RANGES` to `100 kΩ`.

## [0.7.23] - 2026-12-28

### Fixed
- **Release Publishing Reliability (`.github/workflows/publish-release.yml`)**:
  - Replaced `softprops/action-gh-release@v2` concurrent asset uploads with a sequential `gh release` workflow featuring exponential-backoff retries (up to 5 attempts per API call/asset), `--clobber` idempotency, draft-state clearance (`--draft=false`), and post-upload asset completeness verification so transient GitHub 5xx errors cannot leave a release stuck in draft or missing binaries.

## [0.7.22] - 2026-12-28

### Added
- **Live Reference DMM Status Window Statistics (`pandora-gui`)**:
  - Restored live burst statistics (**MEDIAN**, **STDDEV**, **MIN**, and **MAX**) in the top Reference DMM VFD status bezel across all 11 supported Reference DMMs (both HP 3458A and non-3458A meters), displaying each metric simultaneously in absolute SI units and relative ppm (or ppm FS on zero points) alongside live **UNCERT**, **Period**, and **ETA**.
- **Published Uncertainty Spec Dispatch for All 11 Reference DMMs (`pandora-core`)**:
  - Wired published manufacturer uncertainty lookup tables in `primary_dmm_uncertainty_ppm` and `primary_dmm_zero_uncertainty_ppm_fs` for **Datron 1281**, **Datron 1271**, **Datron 4950**, **Fluke 8508A**, **HP 34420A**, **Keithley 182**, and **Keithley 2182A** (joining HP 3458A, Keithley 2002, Keithley 2001, and Siglent SDM3065X) so live status-bezel uncertainty and downstream uncertainty calculations resolve accurately across every supported Reference DMM.

### Fixed
- **Reference DMM Unit & Range Display Mismatches (`pandora-instruments`, `pandora-gui`)**:
  - Added canonical `unit()` helpers to `Datron1281Function`, `Datron1271Function`, `Datron4950Function`, and `Fluke8508aFunction` and replaced hardcoded empty unit strings in `HeaderPanel` so resistance (`Ω`) and current (`A`) readings and ranges no longer fall back to `V` on Datron 1281 / 1271 / 4950 and Fluke 8508A.
  - Added `HeaderPanel::resolve_dmm_unit_hint` so descriptive unit labels from **Siglent SDM3065X** (`"Ω (2W)"`, `"Ω (4W)"`, `"A DC"`, `"A AC"`) and extended function tokens (`OHM2W`, `OHM4W`, `TRUE_OHMS`, `HI_OHMS`, `PRT`, `FREQ`) resolve to the exact SI unit instead of falling back to `V`.
  - Added explicit VFD bezel state arms and range-unit formatting for **HP 34420A**, **Keithley 182**, and **Keithley 2182A** so HP 34420A resistance mode displays `Ω` and active range instead of falling back to `DCV` / `V`.

## [0.7.21] - 2026-12-28

### Fixed
- **VXI-11 Bridge-First Recovery & RPC Socket Timeout Margin (`pandora-transport`, `pandora-core`, `pandora-instruments`)**:
  - Increased the `rpc_socket_timeout()` allowance above the wire `io_timeout` from `<= 50 ms` to a gateway-safe margin (`250 ms..=1500 ms`) so LAN/GPIB bridges finish unwinding internal GPIB timeouts and return clean VXI-11 `IoTimeout (15)` RPC replies instead of Pandora tearing down the TCP socket mid-`DEVICE_READ`/`DEVICE_WRITE`.
  - Updated `Vxi11Session::clear()` to execute ordered bridge-first recovery whenever a VXI-11 gateway session is `desync_suspected` or stale: `device_abort` -> VXI-11.2 bridge Interface Clear (`IFC`, `device_docmd 0x20010` on the parent interface such as `gpib0`, with graceful fallback if unsupported) -> clean link reconnect (`DESTROY_LINK` + `CREATE_LINK`) -> per-instrument `DEVICE_CLEAR` (`SDC`).
  - Updated `Vxi11Session::prepare_write_and_gate()` to propagate `clear()` failures on emergency writes instead of discarding them and transmitting onto a wedged bridge.
  - Upgraded **Clear Interfaces** (`handle_clear_bus_interfaces`) to flush stale pooled sockets and issue VXI-11.2 `IFC` (`0x20010`) on each unique VXI-11 bridge interface before sending per-instrument `DEVICE_CLEAR` (`SDC`).
  - Hardened the GPIB bus scanner (`scan_gpib_bus`) so a bridge clear/reconnect failure on a VXI-11 gateway triggers a single bridge `IFC` attempt and cleanly aborts scanning that wedged gateway rather than probing remaining addresses.

## [0.7.20] - 2026-12-28

### Changed
- **Header Bar Cleanup & Global Options Consolidation (`pandora-gui`)**:
  - Removed the duplicate **Tools** dropdown and moved **Session** (`New Fresh Session...`, `Save Diagnostic Log`) and **Config** (`Save Config Now`, `Export/Import Config Bundle`, `System & Display Settings`) actions out of the top header bar into the slide-out **Options** drawer across all calibration suites, freeing horizontal header space for status pills and toast messages.
  - Removed the duplicate **Web & OS Service** left-rail navigation page (`WorkspaceTab::WebAndService` / `DriftLabSubView::WebAndService`) and folded advanced network binding (Localhost / All IPs / Custom IP + TCP Port), Control Unlock PIN management, and `.service` / `.ps1` / `.plist` service script export into a collapsible **Advanced Network, Port, PIN & Service Scripts** section directly inside **Options**.

## [0.7.19] - 2026-12-28

### Added
- **Standalone Built-In Self-Test Buttons in `Service & Backups` (`pandora-core`, `pandora-gui`)**:
  - Added `PrimaryDmmSession::run_dmm_self_test`, `EngineCommand::RunDmmSelfTest`, and `EngineEvent::DmmSelfTestDone` supporting native built-in self-tests across all Reference DMM families (`TEST` on HP 3458A; `*TST?` on Datron 1281 / 1271 / 4950, Fluke 8508A, Keithley 2001 / 2002 / 2182 / 182, HP 34420A, and Siglent SDM3065X).
  - Added dedicated **Run Self-Test** buttons directly on both the Calibrator card and the Active Reference DMM card in **Service & Backups**, with live PASS/FAIL result badges.

### Fixed
- **Datron 4708 / 4808 Post-DCL `Q0` Framing Reset & `STB=0x60` Cascade Recovery (`pandora-instruments`, `pandora-core`)**:
  - Updated `Datron4708Driver::standby()` to inspect `V2=` framing flags (`Q2`, `K0`, `L0`) and automatically re-assert `K0=`, `L0=`, `Q2=` whenever an IEEE-488 Device Clear (`DCL`) or power cycle resets the unit to power-on `Q0` (SRQ-enabled) mode.
  - Updated `Datron4708Driver::verify_stb_clean()` to recover cleanly from `Q0` SRQ-ready `STB=0x60` (`error_code == Some(0)`) by re-asserting `Q2=` and re-polling once, while still rejecting genuine non-zero hardware/overload fault codes (`1..=31`), syntax errors (`bit 7`), and regulator compliance limits.
  - Added a brief post-`SPOLL` settle guard before `O1=` output engagement on real hardware and an automatic one-shot `standby()` + framing resync retry on transient Datron transport timeouts during verification campaigns so a single write timeout never cascades across subsequent points.
- **I/O Stream Log `Clear Interfaces` All-Endpoints Reliability (`pandora-core`, `pandora-gui`)**:
  - Renamed **Clear Interface** to **Clear Interfaces** across the I/O Stream Log toolbar and bus scanner.
  - Fixed `handle_clear_bus_interfaces` to label the active reference meter with `config.primary_dmm.short_label()` (instead of hardcoded `"HP 3458A"`), apply 3458A framing only when HP 3458A is actually active, increase the per-interface open timeout from `3 s` to `8 s` so busy secondary VXI-11 gateways are reliably cleared alongside the calibrator, and remove the duplicated `"Cleared N bus interface(s):"` log prefix.
- **Active Reference DMM Labels in PDF Reports & UI (`pandora-core`, `pandora-gui`)**:
  - Fixed PDF certificate headers so non-3458A reference meters (such as Datron 1281, Fluke 8508A, or Fluke 5790A transfer standard) report their own manual specification label instead of hardcoded `(3458A HFL (2 ppm/yr))`.
  - Replaced remaining hardcoded `"HP 3458A"` / `"3458A direct"` strings in **Service & Backups**, **Sequencer** function checkboxes, and Datron campaign error messages with the active Reference DMM's model name and direct-current rating.

## [0.7.18] - 2026-12-28

### Added
- **Datron 1281 Service Manual Adjustment Workflow (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added dedicated transport write-gate `WriteGateMode::MeterDatron1281CalUnlocked` permitting only validated Datron 1281 calibration commands (`ENBCAL SELF|EXT|ALL|OFF`, `*CAL?`, `ZERO?`, bounded `CAL <value>`, input/guard routing, and `SELFCORR`), while blocking calibration writes in `ReadOnly` and `VerificationOutput` modes.
  - Added `Datron1281Driver` calibration methods (`enable_calibration`, `disable_calibration`, `run_selfcal`, `run_external_zero`, and `run_external_standard_cal`) plus full Datron 1281 calibration command simulation in `SimDatron1281State`.
  - Added `ArtifactDatron1281Config` and `run_datron1281_artifact_adjustment` in `pandora-core` supporting pre-adjustment `*TST?` + snapshot backup, rear-panel `CAL ENABLE` verification gate, optional pre/post-adjustment internal Selfcal (`*CAL?`), guided 4-wire `ZERO?` shorts (`Front`, `Rear Ch A`, `Rear Ch B`), certified `10 V DC` and `10 kΩ` primary standards, optional decade resistance standards (`10 Ω` through `10 MΩ`) and `ACV` / `DCI` / `ACI` external standards, `SELFCORR ON`, and unconditional `ENBCAL OFF` re-locking + safe `1000 V` parking on completion or abort.
  - Added Datron 1281 dry-run protocol generation in `simulate_adjustment_plan` and illustrated Datron 1281 wiring schematics in operator confirmation modals.

### Fixed
- **Active Reference DMM Adaptation in `5. Adjustments` (`pandora-gui`)**:
  - Replaced hardcoded `"Adjust 3458A"` procedure card badges, titles, summaries, run-control start button labels, and right-hand setup panels with dynamic active-DMM rendering so selecting **Datron 1281** displays **External & Selfcal Adjustment for Datron 1281** and its Service Manual settings card, selecting **HP 3458A** displays **HP 3458A Artifact Adjustment Setup**, and other reference DMMs display an accurate status card.

## [0.7.17] - 2026-12-28

### Added
- **Universal 4-Second Post-Range-Switch Pre-Operate Settle Delay (`pandora-instruments`)**:
  - Added a mandatory 4.0-second settle delay before engaging calibrator output (`O1=` on Datron 4708 / 4808; `OPER; *WAI` on Fluke 5700A / 5720A / 5730A) whenever the calibrator function or range changes, while keeping same-range amplitude and frequency steps fast.
- **Datron 1281 Analog Filter Toggle (`pandora-core`, `pandora-gui`)**:
  - Added a configurable `datron1281_dc_filter` setting (`Analog Filter (FILT_ON)` checkbox in **Setup and settings**, defaulting to `FILT_OFF` for fast `TRUE_OHMS` acquisitions while allowing opt-in `FILT_ON`).

### Fixed
- **Datron 4808 `R8` (1 kV) Range Latch & Remote Sense Guard (`pandora-instruments`, `pandora-core`)**:
  - Tightened `datron_s1_allowed` so remote sense (`S1=`) is restricted to `R5..R7` (`1 V..200 V`) on DCV and never sent on `R8` (`1000 V`).
  - Eliminated redundant `S0=`/`S1=` writes in `write_sense_and_range_in_o0`, added standalone `R8=` and combined `F<f>R8M<val>=` fallback sequencing for 4808 firmware revisions that defer `R8` latching until amplitude programming, and included decoded `STB` bytes in range/function mismatch errors.
  - Kept `0 V (Locked R8)` in the High-Voltage wiring stage (`ProtocolWiringStage::Voltage2WHv`) so it no longer triggers a spurious `<= 42 V` lead-change prompt between `R7` and `R8` HV points.
- **Datron 1281 `TRUE_OHMS` Read Timeout & Post-Timeout Desync Cascade (`pandora-instruments`, `pandora-core`)**:
  - Scaled `Datron1281Driver::trigger_and_read()` minimum read timeout dynamically (`>= 75 s` for `TRUE_OHMS` + `FILT_ON` at 7.5/8.5 digits, `>= 45 s` for `TRUE_OHMS` / 8.5-digit / AC modes, `>= 20 s` otherwise) to prevent premature `X?` timeouts on slow integrations.
  - Added `PrimaryDmmSession::clear_link()` (`device_clear` + `*CLS`) and invoked it on DMM burst errors across Verification, Linearity, and AC Flatness so a single point fault under `Don't stop with faults` never leaves the transport session desynchronized for subsequent points.
- **Locked Datron Range Labels (`pandora-core`)**:
  - Fixed `RangePointResult::clean_test_point()` to resolve the actual `CalFunction` from `self.function` instead of hardcoding `CalFunction::DcVolts`, so locked resistance and current zero points display their true range (e.g. `0 Ω (10 Ω)` and `0 A (1 mA)` instead of `(1 mV)`).
- **Active Reference DMM Direct Input Envelope & Skip Reasons (`pandora-core`)**:
  - Derived direct ACV, V·Hz, and current input limits and calibrator transport gate mode from the active `PrimaryReferenceDmm` capabilities (allowing direct `1000 V RMS` ACV up to `2e7 V·Hz` on Datron 1281 / 1271 / 4950 and Fluke 8508A when HV is unlocked) and replaced hardcoded `"HP 3458A"` skip/report messages with the active DMM name.
- **Real-Time Live Samples & Active DMM Bezel Updates in Linearity & AC Flatness (`pandora-core`)**:
  - Added `PrimaryDmmSession::read_burst_streaming_with_live_state()` to emit the active non-3458A DMM live-state event (`Datron1281State`, `Datron1271State`, `Fluke8508aState`, etc.) after every reading during streaming bursts.
  - Emitted 0-based `EngineEvent::LiveSample` events during Datron Linearity bursts and fixed 0-based `sample_index` in Datron AC Flatness and Datron Verification bursts so live sample counters and status windows update in real time.

## [0.7.16] - 2026-12-28

### Fixed
- **Chart Height Auto-Resize & Floor-Snap Regression (`pandora-gui`)**:
  - Switched `LinearitySweepPanel::show_inl_chart_card` and `AcFlatnessPanel::show_scatter_plot_card` to a bottom-up remaining-space layout (`egui::Layout::bottom_up`) so external bottom legends (including wrapped multi-trace legends) are reserved before sizing the plot canvas, eliminating the ~+10 px/frame runaway expansion and minimum-height floor-snap that overrode manual user resize drags.
  - Compacted `draw_external_legend` row height (`interact_size.y = 16.0`) so external chart legend bars take less vertical space across all panels.
  - Added draggable `resizable_chart_height` / `resizable_chart_handle` controls to the three Deep CalCheck Analyzer plots (`deep_cal_historical_trends_plot`, `deep_cal_thermal_scatter`, and `deep_cal_ab_delta_bars`) so every chart pane supports manual height locking.
  - Added multi-frame headless `egui::Context` height-lock regression tests covering `LinearitySweepPanel` (wide and narrow/wrapped viewports plus live point arrival), `AcFlatnessPanel` (all four plot modes with 8-amplitude wrapped legends), and `resizable_chart_height`.

## [0.7.15] - 2026-12-28

### Added
- **Multi-Input Terminal Selector in Setup and Settings, TUI, and Session Persistence (`pandora-gui`)**:
  - Exposed an **Input** terminal selector directly inside **Setup and settings** (in addition to **Bench Connection**) and the TUI **5:Config** tab whenever **Datron 1281** (`Front`, `Rear Ch A`, `Rear Ch B`, ratio/difference modes, `Off`), **Datron 1271** (`Front`, `Rear`, `Off`), or **Fluke 8508A** (`Front`, `Rear`, `Ratio F/R`, `Off`) is selected as the Primary Reference DMM.
  - Persisted `datron1281_input_terminal`, `datron1271_input_terminal`, and `fluke8508a_input_terminal` in `LastSessionSnapshot` (`*.local.json`) so the selected input terminal routing is preserved across restarts instead of silently reverting to `INPUT FRONT`.

### Fixed
- **Datron 1281 / 1271 Metrology Initialization & Trigger Configuration (`pandora-instruments`, `pandora-core`, `pandora-transport`)**:
  - Added `initialize_for_metrology` on `Datron1281Driver` and `Datron1271Driver` (invoked on connect and before every metrology run) to send `*CLS`, `INPUT <selected>`, `GUARD LCL`/`REM`, `TRG_SRCE EXT`, `DELAY 0`, and `SELFCORR ON/OFF` prior to function/range configuration, ensuring `X?` triggers a fresh full-resolution integration on the selected input terminal instead of returning stale buffered readings.
  - Added `SELFCORR` and `TRG_SRCE` to the `CalibrationUnlocked` transport command gate allowlist.
- **Datron / Fluke 8508A Overload Sentinel Detection (`pandora-instruments`)**:
  - Lowered `DATRON1281_OVERLOAD_THRESHOLD`, `DATRON1271_OVERLOAD_THRESHOLD`, `DATRON4950_OVERLOAD_THRESHOLD`, and `FLUKE8508A_OVERLOAD_THRESHOLD` from `9.89e37` to `1.0e34` so Datron `±199.999999E+33` (`±2×10^35`) overload replies are cleanly classified as `Overload` instead of being recorded as numeric readings.
- **`Reset All` Safe 1000 V Parking Gate Mode & Emergency Standby Abort Guards (`pandora-core`)**:
  - Opened the non-3458A Reference DMM reset session in `Reset All` with `VerificationOutput` (no HV) instead of `ReadOnly` so `park_safe_1000v()` succeeds without `GATE_REFUSED`.
  - Guarded calibrator output programming and `operate()` transitions against mid-point Emergency Standby aborts and synchronized the paused `Reset All` test checkpoint.

## [0.7.14] - 2026-12-28

### Fixed
- **`Pandora-Calibration` Web UI Recognition & Full Datron 4708 / 4808 Selection (`pandora-gui`)**:
  - Updated the embedded web interface (`web_ui.html`) to recognise the unified `calibration` app flavor: it now opens directly on the **Calibration** workspace under `Pandora - Calibration` (instead of falling through to the mixed `3458A Drift & U180 Lab` layout) and displays the correct title in the browser tab and **About** dialog.
  - Exposed all five supported calibrator families (`Fluke 5720A`, `Fluke 5700A`, `Fluke 5730A`, `Datron / Wavetek 4808`, `Datron 4708 Autocal`) and all virtual bench profiles in both **Bench Connection** and **Calibration Settings**, switching Datron options, default GPIB PAD (`16` vs `4`), range tables, and service cards dynamically from the active calibrator family so saving settings never overwrites a configured Datron with a Fluke.
  - Updated `/api/ac-flatness/config` and `/api/ac-flatness/start` validation to detect Datron mode from `run_config.calibrator_family` as well as app flavor.
- **Web UI Wideband (`WBV`) Option Availability (`pandora-gui`)**:
  - Exposed `wbv_option_available` in `GET /api/state` matching the desktop `CalApp::wbv_option_available()` rule so the left-rail **6b. WBV Test** entry greys out when neither the calibrator nor the reference meter has a Wideband AC option.
- **Unified `> 42 V` High-Voltage Interlock Prompts, Labels & Logs (`pandora-core`, `pandora-gui`)**:
  - Unified all high-voltage safety interlock prompts, unlock checkboxes, header/TUI badges, skipped-point reasons, and authorization log lines across desktop, web (via `hv_gate_threshold_v` in `/api/state`), and TUI to derive their voltage directly from `HV_GATE_THRESHOLD_V` (`42 V`) instead of hardcoded `100 V` strings.
- **Pause & Resume Activity Logging (`pandora-core`)**:
  - Added activity-log entries whenever an operator pauses or resumes a running calibration campaign (from desktop, web, TUI, or MCP), recording the step/point where execution was held and the elapsed hold duration on resume.
- **Datron 4808 AC Voltage Broadband Specification Cells (`pandora-core`)**:
  - Restored the six Datron 4808 AC voltage Broadband specification cells for the `1 mV`, `10 mV`, and `100 mV` ranges (`1 year` `100–330 kHz`: `0.1% + 50 ppm FS + 5 µV`; `90 days` `300 kHz–1 MHz`: `0.15% + 500 ppm FS + 20 µV`) to match the printed Broadband column of the Datron / Wavetek 4808 User's Handbook (Section 6.3, p. 6.3-5).
- **`0.7.x` README Alignment (`README.md`)**:
  - Updated `README.md` on the `0.7.x` release line to document `Pandora-Calibration` as the published binary (replacing retired `Pandora-57xx` / `Pandora-Datron` commands) and to reflect the current web access rules (all-interfaces `0.0.0.0:6380` default without a PIN, and `401` authentication enforcement on state/analysis/CSV/control routes when an optional Control PIN is configured).

## [0.7.13] - 2026-12-28

### Fixed
- **Datron / Wavetek 1281 & 1271 IEEE-488.2 Protocol Conformance (`pandora-instruments`, `pandora-transport`)**:
  - Removed non-existent `INPUT?` and `SELFCORR?` queries from `Datron1281Driver::sync_live_state` and `Datron1271Driver::sync_live_state` (both `INPUT` and `SELFCORR` are command-only headers; querying them caused an ~86 s GPIB timeout and session desynchronization on live hardware). Commanded state is tracked locally after `INPUT <term>` and `SELFCORR ON/OFF` writes.
  - Fixed `*OPT?` option decoding in `Datron1281Options::parse` and `Datron1271Options::parse` to decode the standard 7-flag positional format (`x1,x2,x3,x4,x5,x6,x7`, e.g. `1,1,1,1,0,0,0` for AC/Current/Ohms/Rear) while retaining fallback support for named/numbered tokens.
  - Aligned Datron 1281/1271 measurement and service commands with the IEEE-488.2 programming manual: standalone `GUARD LCL` / `GUARD REM` commands (instead of invalid inline `INT_GRD`/`EXT_GRD`), `TWR`/`FWR` resistance wiring modifiers (instead of `TWO_WR`/`FOUR_WR`), dedicated `TRUE_OHMS` and `HI_OHMS` (> 2 MΩ, max `RESL6`) function roots, removal of unsupported `FAST_ON`/`FAST_OFF` from `ACV`/`ACI`, `RESL6` DCI / `RESL5` ACI resolution clamping, and `EXQ?` / `DDQ?` error-queue draining (instead of `ERR?`).
- **I/O Stream Log DMM / Detector Target Labels & Non-3458A Bus Framing (`pandora-gui`, `pandora-core`)**:
  - Replaced hardcoded `HP 3458A (HPL)` and `Instrument: HP 3458A` labels in the **I/O Stream Log** target selector and instrument filter with **DMM / Detector** and expanded the filter to match all supported reference DMMs and detectors.
  - Fixed primary DMM bus target formatting across calibration, backup, linearity, and AC flatness flows so non-3458A reference DMMs (such as Datron 1281/1271/4950, Fluke 8508A, and Keithley 2002/2001) no longer inherit the `3458A` log prefix or 3458A-specific LF-EOI framing.

## [0.7.12] - 2026-12-27

### Added
- **Table Right-Click Clipboard Export (`pandora-gui`)**:
  - Added right-click context menu actions (**Copy as text** for tab-delimited text and **Copy as CSV** for RFC 4180 comma-separated values) to all interactive data grids including **Results & Plots** and **I/O Stream Log**.
- **Full Session Persistence for Setup & Workspace Settings (`pandora-gui`)**:
  - Extended `LastSessionSnapshot` (`*.local.json`) to persist and restore the selected primary Reference DMM, Fluke 5790A/B model, Keithley 2002/2001 integration/autozero/OCOMP/preamp settings, Novice mode, active verification point profile, all customized Test Points Editor rows, selected adjustment mode, and Linearity / AC Flatness / WBV sweep configurations across restarts.

### Changed
- **Calibration Header, Sidebar & Setup Layout (`pandora-gui`)**:
  - Shortened the `Pandora-Calibration` header subtitle to **Calibration**, removed the redundant `CALIBRATION WORKFLOW` sidebar block, and halved vertical spacing between sidebar page selectors.
  - Renamed **Calibration Settings** to **Setup and settings** with an accent-colored page title and updated the metrology terminology banner.
  - Removed the separate Keithley 2002 controls box and duplicate **Datron Model & Installed Options** / **Laboratory Environment and Sensors** cards from **Bench Connection** (all reference DMM settings live in **Setup and settings**).
  - Hid **Deep Cal Analyzer** when **Novice Mode** is enabled and removed the legacy **Upgrade file...** toolbar button.
- **Generalized Reference DMM Wording (`pandora-core`, `pandora-gui`)**:
  - Replaced hardcoded `3458A` labels in multi-DMM contexts (GPIB Bus Scanner `Use as DMM` / `PAD {} -> Reference`, Bench Connection disabled/calibrator-only notices, diagnostics log `DMM=` / `DMM <model>`, resolved plan fallback `Unknown DMM`, and Help Manual header badge) with the active Reference DMM model or generic DMM wording while preserving legitimate HP 3458A-specific features.
- **Unified Fluke Base SI Programming (`pandora-instruments`)**:
  - Standardized Fluke 5790A/B `RANGE` commands (including `1000 V` park/connect) and Fluke 57xx `CAL_REF` commands to canonical NR3 exponent notation with base SI units (`V`, `A`, `OHM`, `HZ`).
- **Results Table Lead Setup Notes (`pandora-core`)**:
  - Recorded `Lead setup <RSx>` in point notes only on the first point following a lead change/gate rather than repeating it on every subsequent point.

### Fixed
- **Datron / Wavetek 4808 1000 V (`R8`) Range Latch Verification (`pandora-instruments`)**:
  - Added a post-`FxRx=` settle delay (200 ms standard, 400 ms entering `R8`) and `V2=` status verification with up to 2 automatic retries before sending `M...=` and `O1=`, resolving `Datron range mismatch: expected R8, got R7` on 1 kV DCV/ACV transitions.
- **Dropdown Selector Arrow Direction on Window Resize (`pandora-gui`)**:
  - Added a custom downward-only `ComboBox` icon painter across `pandora-gui` so dropdown triangles never flip upward when resizing the window.
- **Fast GPIB Bus Scanner & 3458A-Only `TEMP?` Probing (`pandora-instruments`, `pandora-gui`)**:
  - Clamped per-PAD GPIB scan timeout strictly under 2 s (default 1.5 s), skipped `TEMP?` unless `ID?` explicitly returns `HP3458A`, and expanded the `ID? / *IDN? Reply`, `REV / FW`, and `TEMP?` columns across the full available width.

## [0.7.11] - 2026-12-27

### Added
- **Full Interactive `5:Config` Tab in `--tui` Across `Pandora-Calibration` and All Companion Apps (`pandora-tui`, `pandora-gui`)**:
  - Added a reusable schema-driven `ConfigFormState` / `ConfigField` widget (`crates/pandora-tui/src/config_form.rs`) and a fifth `5:Config` workspace tab supporting section grouping, boolean toggles, enumerated choice cycling, bounded numeric stepping, inline text/numeric editing (without colliding with global TUI hotkeys while preserving `Ctrl+E` Emergency Standby), and `Ctrl+S` persistence.
  - Wired full live configuration and local JSON persistence (`*.local.json`) into `Pandora-Calibration --tui` (all five Fluke 57xx / Datron 4708/4808 calibrators, calibrator/meter/5790A endpoints, current post / 5725A booster, Datron Opt 20..70 options, primary Reference DMM selector, split Calibrator & Reference Spec Limits intervals, operation mode, NPLC, readings/discard counts, I/O timeout, >42 V HV authorization, adjustment mode, sim options, output directory, and web bind/PIN) as well as `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway`.

### Fixed
- **Headless & `--tui` Web Server Reachability and LAN URL Reporting (`pandora-gui`)**:
  - Updated `resolve_web_launch_policy` so legacy saved loopback bind addresses (`127.0.0.1:<port>`, `localhost:<port>`, `[::1]:<port>`) in existing `*.local.json` files automatically upgrade to `0.0.0.0:<port>` in `--headless`, `--run-service`, and `--tui` modes unless the operator explicitly passes `--web 127.0.0.1:<port>` on the command line.
  - Replaced misleading `http://127.0.0.1:<port>` startup and TUI header URLs with `format_reachable_web_url` / `format_compact_web_url` using `detect_primary_lan_ipv4()`, displaying the host's reachable LAN IPv4 address (`http://<lan-ip>:<port>`) whenever bound to `0.0.0.0:<port>`.

## [0.7.10] - 2026-12-27

### Fixed
- **Windows Interactive `--tui` & Non-Console Exit Handling (`pandora-gui`, `pandora-tui`)**:
  - Removed the `windows_subsystem = "windows"` PE header override from `Pandora-Calibration`, `Pandora-3458A`, `Pandora-PPA`, and `Pandora-Gateway` so `cmd.exe` and PowerShell wait for `--tui` sessions and deliver `q`, `Esc`, and `Ctrl+C` directly instead of competing for console input; desktop GUI launches from Explorer/shortcuts automatically detach their freshly-created console (`FreeConsole`) so no stray console window remains open.
  - Updated `pandora_tui::is_interactive_tty()` on Windows to require a valid attached console window (`GetConsoleWindow() != 0`) in addition to TTY stdin/stdout checks, so `--tui` launched without a console (detached or `CREATE_NO_WINDOW`) exits immediately with exit code `1` and the standard guidance message instead of hanging silently.
- **Linux Missing-Display Plain-Language Startup Error (`pandora-gui`)**:
  - Added an upfront Linux graphical display check (`DISPLAY`, `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`) and clean `eframe::run_native` error reporting across all desktop entrypoints so launching without a display exits with code `1` and a plain-language message naming `--headless` and `--tui` instead of printing an internal `winit` debug struct with build-machine paths.
- **All-Interfaces Default Web Bind for `--headless` and `--tui` (`pandora-core`, `pandora-gui`)**:
  - Changed the default embedded Web UI bind address to `0.0.0.0:6380` (Calibration / Metrology), `0.0.0.0:6381` (PPA), and `0.0.0.0:6382` (Gateway) so `--headless` and `--tui` serve the web interface on all network interfaces by default without requiring `--web 0.0.0.0:...` (while keeping `--mcp --attach` defaulting to `http://127.0.0.1:6380` and Desktop mode Web UI off by default unless `--web` is passed).

## [0.7.9] - 2026-12-27

### Fixed
- **Post-Timeout Late-Reply MAV Draining (`pandora-transport`)**:
  - Added a post-timeout IEEE-488.2 Message Available (`MAV`, STB bit `0x10`) drain guard to `PrologixSession` and `Vxi11Session` (both VXI-11 gateway and direct LXI VXI-11) after timeout/desync recovery via `clear()`, probing the status byte and discarding any late reply retained across device clear before transmitting subsequent commands/queries.
  - Documented the raw TCP SCPI socket (`port 5025`) protocol limitation in `LxiRawSession` where no out-of-band IEEE-488.2 Device Clear or Status Byte MAV bit exists.
- **Datron 4708 / 4808 AC Voltage Specifications & AC Current Frequency Limits (`pandora-core`, `pandora-instruments`)**:
  - Tightened the remaining 7 Datron AC voltage specification cells in `datron_specs.rs` to match the printed Section 6 tables: 4708 24-hour `100 V` (`100..200 kHz`, `30 ppm + 10 ppm FS = 50 ppm`), 4808 1-year `1/10/100 mV` (`100..330 kHz`, `350 ppm + 5 µV`), and 4808 90-day `1/10/100 mV` (`330 kHz..1 MHz`, `850 ppm + 5 µV`).
  - Capped Datron 4708 / 4808 AC current frequency limits on `R3` (`10 mA` / `20 mA` FS) and `R4` (`100 mA` / `200 mA` FS) at `5 kHz` (matching the documented `10 Hz..5 kHz` envelope across all ranges).
- **Fluke 57xx Resistance Range Lookup Between Cardinal Rows (`pandora-core`)**:
  - Updated `lookup_fluke57xx_spec_with_booster` for resistance to select the smallest covering cardinal resistance range rather than snapping logarithmically down to a lower row, ensuring intermediate test points (e.g., 60% of `1.9 MΩ` or `19 MΩ`) evaluate against their covering range specification.

## [0.7.8] - 2026-12-27

### Fixed
- **Web Results Table Authoritative Verdict Display (`pandora-gui`)**:
  - Exposed each completed point's authoritative ILAC-G8 conformance `verdict` and `verdict_label` (`PASS`, `PASS*`, `INDET`, `FAIL*`, `FAIL`, `SKIP`) directly from `RangePointResult::stage_verdict` in `/api/state`.
  - Updated `web_ui.html` to render the server-computed verdict and chip color directly instead of comparing signed `pct_of_spec <= 100`, fixing a bug where negative out-of-specification errors displayed `PASS`.
- **Web Fresh Session & Help Caption Parity (`pandora-gui`)**:
  - Aligned calibration and study Fresh Session / Help captions in `web_ui.html` with the desktop UI (`Archive Current Results & Start Fresh Session` for calibration sessions, `Archive & Reset to Idle Day-0` and `Wiring & Procedure Help` for 3458A study sessions).

## [0.7.7] - 2026-12-27

### Added
- **Keithley 2002 Low-Frequency Mode RMS ACV Specifications (`pandora-instruments`)**:
  - Ported `Keithley2002AcvMode`, the 51-cell `KEITHLEY2002_ACV_LFRMS_SPECS` table (`1 Hz..2 MHz`), and mode-aware lookup helpers into `0.7.x`.
- **Fluke 57xx 180-Day Specification Interval & 5725A Booster Spec Lookup (`pandora-core`, `pandora-gui`)**:
  - Ported `CalInterval::Days180` across Fluke 5700A / 5700A-EP / 5720A / 5730A (desktop and web UI, plus conservative `1y` fallback on DMMs without a 180-day table) and `lookup_fluke57xx_spec_with_booster` wired to `CurrentPostChoice::Boost5725A`.
- **Approved Pandora Branding Assets (`pandora-gui`, `pandora-core`, `pandora-tui`)**:
  - Ported approved Pandora color/mono/ASCII branding assets, Windows executable icon embedding (`build.rs`), desktop header/modal/window icons, web UI `/favicon.ico` & banner, TUI header, PDF report branding, and README header.
- **Complete Instrument Protocol & Command Conformance (`pandora-instruments`, `pandora-transport`)**:
  - Ported complete Datron 4708/4808 IEEE-488 R2D2 command set (`datron4708/commands.rs`), HP 3458A documented command set & `ACAL` security code support (`hp3458a/commands.rs`), and Keithley 2002 memory-option trace limits, calibration acceptance windows, and AC detector function validation (`build_ac_detector_func_cmd`).

### Changed
- **Calibrator-Only `0.7.x` Release Line & Legacy Obsoletion Cleanup**:
  - Scoped `.github/workflows/publish-release.yml` on `release/0.7.x` to build, smoke-check, and publish `Pandora-Calibration` only (`Pandora-3458A` and `Pandora-PPA` remain on the `0.6.x` `main` release line).
  - Removed orphaned legacy binary entrypoints (`crates/pandora-gui/src/bin/57xx_cal.rs` and `crates/pandora-gui/src/bin/datron_cal.rs`) and updated `.github/workflows/ci.yml`, `CONTRIBUTING.md`, and `README.md` to reference `Pandora-Calibration`.
- **Web UI, `/mcp`, & Security Hardening (`pandora-gui`, `pandora-core`)**:
  - Ported optional Web Control PIN with unrestricted LAN binding, `/mcp` PIN enforcement on state-reading tools, CSP-clean `/favicon.ico`, web/desktop table column and caption alignment, and desktop-matching numeric input bounds (preserving `0.7.6`'s `> 42 V` HV gate and split Cal/Ref spec controls).

### Fixed
- **Transport Conformance & Timeout Desync Recovery (`pandora-transport`)**:
  - Ported LXI raw socket IEEE 488.2 definite-length binary block framing, bare-LF response framing, VXI-11 link cleanup & `device_local` errors, Prologix SAD validation & pre-command drain, and post-timeout desync refusal with extended post-clear/reconnect late-reply draining.
- **Datron 4708/4808 Specs, Limits, & Fluke `RCOMP OFF` Scoping (`pandora-core`, `pandora-instruments`)**:
  - Ported tightened Datron 4708 24-hour specification tables, Datron R2 ACI `5 kHz` cap, 4808 R6 `10.99999 A` cap, and scoped Fluke 57xx `RCOMP OFF` handling.
- **Core, Formatting, & Modal Stability (`pandora-core`, `pandora-gui`, `pandora-datavisualization`, `pandora-instruments`)**:
  - Ported `config_bundle` modal directory caching & fixed scroll area height, MCP stdio framing recovery & long-session campaign scaling, non-positive AC flatness ppm guard, SI prefix rounding & `-0` formatting fixes, and monotonic transport journal sequence numbers.

## [0.7.6] - 2026-12-26

### Added
- **Split Calibrator & Reference Specification Limits (`pandora-core`, `pandora-gui`)**:
  - Split **Specification Limits** into two independent controls — **Calibrator Spec Limits** (`cal_spec_interval`) for calibrator (UUT) tolerance lookups and **Reference Spec Limits** (`ref_spec_interval`) for Reference DMM / transfer standard uncertainty & TUR calculations — across desktop GUI, presets, session snapshots, resolved test plans, PDF certificates, and the embedded web UI.
- **All-Range Zero-Ohm (`0 Ω`) Resistance Coverage (`pandora-core`, `pandora-gui`)**:
  - Added `expand_zero_ohm_points_for_dmm` so every resistance function (`OHM` 4-wire and `OHM2W` 2-wire) generates a `0 Ω` test point across every available resistance range of the selected Reference DMM for all supported calibrator and DMM models.
- **Live Sample-to-Sample Reference DMM Status, Uncertainty, Sampling Period, & ETA (`pandora-gui`)**:
  - Updated the Top Status Monitor Reference DMM bezel (for both HP 3458A and all non-3458A Reference DMMs) to stream each incoming sample live in the primary readout alongside live manufacturer-specification uncertainty (computed from value, active range, and selected Reference specification interval).
  - Added measured sampling period calculation between the 2nd and 3rd sample of each burst and live remaining-time ETA for completing the current test point; displays `N/A • IDLE` or `N/A • TRIGGER WAIT` when no reading is active or a measurement cycle has finished.

### Changed
- **High-Voltage Safety Gate Threshold Lowered to `> 42 V` (`pandora-core`, `pandora-gui`)**:
  - Triggered the High-Voltage safety interlock and 2-wire HV wiring gate for any DC or AC voltage above `42 V` (`HV_GATE_THRESHOLD_V = 42.0`) across verification protocols, linearity sweeps, AC flatness sweeps, and resolved plans.
- **Results Table Column Layout & Clean DMM Range Labels (`pandora-core`, `pandora-gui`)**:
  - Reordered Results & Plots table columns so **Calibrator Output** follows **Test Point**, **Standard Reading** sits between **DMM Range** and **Error**, and **Verdict** sits immediately before **Flags / Notes**.
  - Formatted **DMM Range** cells as clean range value and unit only (e.g. `200 kΩ`, `10 V`), removing redundant instrument model prefixes/suffixes.
- **Test Workspace Naming & Wideband Option Gating (`pandora-gui`)**:
  - Renamed **DUT Linearity**, **DUT AC Flatness**, and **DUT WBV Test** to **Linearity**, **AC Flatness**, and **WBV Test** across desktop and web UIs.
  - Disabled and grayed out **WBV Test** when neither the calibrator source nor the reference meter has a Wideband option configured/detected, keeping it enabled whenever at least one instrument provides Wideband capability.

### Removed
- **Removed Custom Ref Uncert Override (`pandora-core`, `pandora-gui`)**:
  - Removed the invalid **Custom Ref Uncert** control from desktop settings, per-point protocol editor, and web UI; reference uncertainty is always derived from the selected Reference DMM / transfer standard's published specification tables (while retaining serde backwards compatibility when loading legacy saved files).

### Fixed
- **Keithley 2002 / 2001 4-Wire `100 kΩ` & `1 MΩ` Overload Fix (`pandora-instruments`)**:
  - Corrected `KEITHLEY2002_MAX_OCOMP_OHMS` from `200 kΩ` to `20 kΩ` per `SPEC-2002` / `2002-900-01` (matching Keithley 2001's `20 kΩ` OCOMP ceiling).
  - Fixed SCPI command ordering in both `Keithley2002Driver::configure_measurement` and `Keithley2001Driver::configure_measurement` to send `:SENS:{RES|FRES}:OCOM OFF` *before* `:SENS:{RES|FRES}:RANG` when switching to ranges above `20 kΩ`, preventing the meter from clamping to the `20 kΩ` range and overloading on `100 kΩ` and `1 MΩ` 4W points.
- **Environment (THP) Chart Vertical Height Stability & Linked Sub-Charts (`pandora-gui`)**:
  - Replaced dynamic `available_height`-dependent default sizing with a fixed default height and a single shared persistence key wrapped in a vertical scroll area so Temperature, Relative Humidity, and Pressure sub-charts stay linked when resized and never self-resize.
- **Dynamic Meter Make/Model in Gate Wiring Diagrams (`pandora-gui`, `pandora-core`)**:
  - Updated Fluke and Datron gate wiring diagrams and protocol gate prompts to display the selected Reference DMM's make/model instead of hardcoded `HP 3458A Reference DMM`.

## [0.7.5] - 2026-12-26

### Fixed
- **Keithley 2002 SCPI Configuration, Range Selection, & Burst Reliability (`pandora-instruments`, `pandora-core`)**:
  - Split `Keithley2002Driver::configure_measurement` into short individual SCPI subsystem writes (< 100 bytes each) instead of a single >300-byte compound string so older GPIB input buffers never overrun.
  - Formatted Keithley 2002 manual `:RANGe` values in clean plain decimal (`0.2`, `2`, `20`, `200`, `1000`, `0.0002`, etc.) instead of signless scientific exponents (`2E0`, `2E1`).
  - Refined `optimal_dmm_range_for_point` to keep low-level points on the lowest covering hardware range unless the next range up provides at least a 2% lower total uncertainty, preventing microvolt points (e.g. `10 µV`) from stepping up from `200 mV` to `2 V`.
  - Added a single settle retry on the initial sample after range/relay switching and SCPI error-queue draining on persistent overload in `PrimaryDmmSession::read_burst_streaming_cancellable`.
- **Dynamic Reference DMM Specification Limits & Uncertainty Dispatch (`pandora-core`, `pandora-gui`)**:
  - Renamed `"Specification & 3458A:"` in **Reference Measurement & Bus Timing** to **"Specification Limits:"**, showing the active Reference DMM's published tolerance window (`24 Hours`, `90 Days`, `1 Year`, `2 Years`) and gating the 3458A stability tier selector (`Opt 002` / `Standard` / `HFL`) strictly to when HP 3458A is selected.
  - Added `primary_dmm_uncertainty_ppm` and `primary_dmm_zero_uncertainty_ppm_fs` and wired them across verification, linearity, and AC flatness engines so TUR calculations load published tolerances from the selected Reference DMM (e.g. Keithley 2002, Keithley 2001, Siglent SDM3065X, HP 3458A).
- **Top Status Monitor Live Statistics & Calibrator Feedback (`pandora-gui`, `pandora-core`)**:
  - Restored full two-pane live burst analytics (`DEV`, `MEAN`, `SPREAD`, and `Sample X/Y`) inside the Top Status Monitor VFD bezel for all non-3458A Reference DMMs, matching the HP 3458A and Fluke 5790A bezels.
  - Emitted live `CalibratorState` standby updates whenever Datron calibrators enter `O0=` standby (after points, on error, or on abort) and live Reference DMM state updates after configuration and bursts so the Top Status deck always reflects actual hardware feedback.
- **Deep Cal Analyzer Datron 4708 / 4808 Support (`pandora-core`, `pandora-gui`)**:
  - Added `datron_manifest_to_history_rows` and `import_datron_cal_backups_to_sn_store` to extract per-range `X0..X6` calibration constants from SHA-256 Datron `X0..X8` backup archives into isolated per-S/N stores automatically on backup and on demand via **"Import Datron X0..X8 Backups -> S/N Store"**.
  - Adapted Deep Cal Analyzer controls and labels when Datron 4708/4808 is active to analyze Datron `X0..X6` constant trends and changes rather than Fluke `CalCheck` / `CalReport` datasets.
- **Reference Measurement & Bus Timing Spacing & Dynamic DMM Target Labels (`pandora-gui`, `pandora-core`)**:
  - Tightened `Reference Measurement & Bus Timing` grid spacing and replaced nested vertical `add_enabled_ui` wrappers on OCOMP / True-Ohms rows with uniform single-line horizontal controls so rows around `K2002 Ohms OCOMP` have consistent margins.
  - Removed hardcoded `"3458A"` prefixes from `format_bus_target` calls for non-3458A Reference DMMs (eliminating `"3458A 2002"` / `"3458A Keithley 2002"` in the I/O Stream log) and updated diagnostic log headers to dynamically report the active Reference DMM's model, tag, settings, and live state.

## [0.7.4] - 2026-12-26

### Added
- **Siglent SDM3065X / SDM3065X-SC 6½-Digit Reference DMM Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 / SCPI driver (`siglent_sdm3065x`) supporting DCV (`200 mV–1000 V`), ACV True-RMS (`200 mV–750 V`, `3 Hz–300 kHz`), DCI/ACI (`200 µA–10 A`), and 2-wire / 4-wire Resistance (`200 Ω–100 MΩ`) with discrete NPLC snapping (`0.005`, `0.05`, `0.5`, `1`, `10`, `100`), `ZERO:AUTO` auto-zero control, `VOLT:DC:IMP 10G|10M` high-Z input impedance on `200 mV`/`2 V`, front-panel display control (`DISP ON|OFF`), `*TST?` self-test, `SYST:ERR?` error-queue draining, `+9.9E+37` overload detection, and hardware input ceiling enforcement.
  - Added published `24 Hours`, `90 Days`, and `1 Year` Siglent SDM3065X accuracy specification tables and uncertainty lookup (`sdm3065x_uncertainty_for_value`), integrated into the uncertainty budget engine and optimal Reference DMM range selector.
  - Added built-in `SimSiglentSdm3065xState` simulator support, SCPI write-gate allowlist entries, instrument probe/scanner recognition, embedded offline reference documentation, and full `Pandora-Calibration` GUI controls (Bench Connection, Top Status Monitor bezel, NPLC presets, Linearity/AC Flatness selector, and Vault self-test snapshot).

## [0.7.3] - 2026-12-26

### Fixed
- **Unified Multi-DMM Engine Dispatch (`pandora-core`)**:
  - Replaced hardcoded `Hp3458ADriver` instantiations across Fluke 57xx, Datron 4708/4808/4600, Linearity Sweep, AC Flatness, Quick Health Check, Display Blank, Disconnect/Local, Emergency Reset, and Vault Backup paths with a unified `PrimaryDmmSession` dispatch layer covering all 10 supported Reference DMMs (`HP 3458A`, `Keithley 2002`, `Keithley 2001`, `Fluke 8508A`, `Datron 1281`, `Datron 1271`, `Datron 4950`, `HP 34420A`, `Keithley 182`, `Keithley 2182/2182A`).
  - Selected non-3458A Reference DMMs (such as Keithley 2002) now transmit only their own documented SCPI/GPIB/DDC command sets during every measurement, verification, calibration, and service workflow.
- **Documented SCPI / GPIB Command Conformance Across DMM Drivers (`pandora-instruments`, `pandora-transport`)**:
  - **Keithley 2002 & 2001**: Removed invalid `:NPLC:AUTO OFF` subcommand (avoiding SCPI `-113` error), added AC detector function/bandwidth setup (`:DET:FUNC RMS|LFRM`, `:DET:BAND`), and added `:CAL:PROT:COUN?` query to calibration status snapshots.
  - **HP / Agilent 34420A**: Removed invalid 3rd channel-list argument on `CONF:VOLT:DC` (`ROUT:TERM FRON1|FRON2` already routes terminals) and corrected 4-wire offset-compensated ohms short form to `SENS:FRES:OCOM`.
  - **Fluke 8508A & Datron 1281 / 1271 / 4950**: Corrected `OHMS` modifiers (`TRUE_OHMS`, `LOI_ON`, `HIV_ON`), Fluke 8508A Front/Rear ratio command (`INPUT F_R`), and AC bandwidth filter tokens (`FILT100HZ`, `FILT40HZ`, `FILT10HZ`, `FILT1HZ`).
  - **Keithley 2182 / 2182A**: Corrected ratio and delta mode SCPI nodes to `:SENS:VOLT:DC:RAT` and `:SENS:VOLT:DELT`.
- **Calibrator-First Test Points, Optimal Reference DMM Range Selection, & DMM-Aware Timing (`pandora-core`, `pandora-gui`)**:
  - Added `optimal_dmm_range_for_point` and `apply_optimal_dmm_ranges_to_points` so default test point tables conform to calibrator source scales first and automatically select the fixed Reference DMM range that minimizes combined total uncertainty for the active DMM.
  - Replaced the per-point DMM range input in the Test Points Editor with a dropdown listing the active DMM's native hardware ranges (`Auto` + discrete ranges) and added a dedicated **DMM Range** column to the Calibration Results list (matching the PDF report).
  - Updated Reference Measurement & Bus Timing and Linearity Sweep controls to dynamically adapt NPLC bounds/presets (e.g. `0.01..50` NPLC on Keithley 2002, `0.01..10` on Keithley 2001), resolution selectors (`RESL4..8` on Datron/Fluke DMMs), OCOMP/True-Ohms toggles, AutoZero/Line Sync, and direct-current shunt ceilings.
- **DMM-Aware Calibration Vault, Bench Connection Metrology Card, & Top Status Monitor (`pandora-gui`, `pandora-core`)**:
  - Updated the Calibration Constants & Backups panel to expose model-specific self-test (`*TST?`) and non-volatile calibration constants backup (`:CAL:PROT:DATA?` + lock/date/count queries on Keithley 2002/2001; identity & self-test snapshots on other DMMs).
  - Made the Bench Connection Metrology Settings card and Top Status Monitor VFD bezel dynamically reflect the active Reference DMM's identity, live reading, function, range, integration/resolution, terminals, and condition annunciators.
- **Chart Vertical Axis Precision (`pandora-gui`, `pandora-core`)**:
  - Fixed `bounded_dynamic_y_axis_formatter` to derive decimal precision from the actual minimum inter-tick spacing so adjacent Y-axis ticks are never rounded to duplicate labels (e.g. `0.1, 0.1, 0.1`).
  - Attached precision-aware Y-axis grid spacers and formatters to Deep Cal Analyzer GUI plots and dynamic tick precision to Deep Cal PDF vector charts.

## [0.7.2] - 2026-12-25

### Fixed
- **Unified Test Point Protocol Gates & Wiring Diagrams (`pandora-core`, `pandora-gui`)**:
  - Unified explicit `Test Points Editor` `GATE` rows (`OperatorGate::ProtocolStepGate`) with interactive bench wiring diagrams and a per-gate wiring diagram selector dropdown (`EditableTestPoint::wiring_group`), pre-populated automatically on default protocols.
  - Removed duplicate automatic `WiringChange` popups during `CustomTable` Test Points Editor runs so protocol `GATE` rows are the single source of truth for cable/wiring confirmation (while preserving hardware safety interlocks and terminal checks).
  - Fixed a wiring-state comparison mismatch in `require_wiring_with_func_hint` that caused ACV runs with combined cable harnesses to pause and prompt for wiring confirmation after every point.
- **Deep Cal Analyzer Multi-Page PDF Export & Open Modal (`pandora-core`, `pandora-gui`)**:
  - Fixed `write_deep_cal_pdf_report` so **all** calibration constants and **all** A/B comparison rows are exported across paginated A4 landscape pages instead of truncating after the first 28/32 rows (which previously exported only alphabetical `ACI` entries).
  - Added vector trend / shift overview charts and A/B delta bar charts directly into the exported Deep Cal Analyzer PDF report.
  - Added a clickable **Open PDF** / **Open File** button both in a confirmation modal popup and on the inline export status banner.
- **Calibration Results PDF Export (`pandora-core`)**:
  - Added the missing **DMM Range** column (`RangePointResult::dmm_range_label` / `human_dmm_range`) displaying the actual reference meter / transfer standard range used for each measurement point.
  - Increased inter-column gutter margins in the calibration results table for cleaner visual separation.
- **Results & Plots, Chart Legends, Instrument Dropdowns, and Test Points Editor (`pandora-gui`)**:
  - Fixed the relative-scale GUM / Monte Carlo X-axis title from `"Deviation from Nominal (ppm)"` to `"Deviation from Standard (ppm)"`.
  - Moved chart legends beneath the plot area using the compact external legend strip and removed redundant separate `"<series> pts"` / `"Pts"` point-marker legend entries.
  - Converted remaining button-bar instrument selectors (`Reference:` in the Uncertainty Editor, `ACTIVE CALIBRATOR` and Datron `Hardware Model:` in Bench Connection) to consistent dropdown combo boxes.
  - Hid idle vertical column divider lines in the `Test Points Editor` tables while keeping all columns smoothly resizable on hover/drag.

## [0.7.1] - 2026-12-25

### Changed
- **CI & Release Build Speed Optimization (`.github/workflows/ci.yml`, `.github/workflows/publish-release.yml`, `Cargo.toml`)**:
  - Added per-target/per-runner `Swatinem/rust-cache@v2` (with `cache-on-failure: true`) to both CI and Release workflows so compiled crates.io dependencies are reused across runs without affecting Linux `cargo-zigbuild` glibc 2.28 checks, Windows static CRT checks, or Docker LTS container smoke tests.
  - Added cross-platform pip wheel caching (`actions/cache@v4` with `PIP_CACHE_DIR`) ahead of `suncal` installation in both workflows.
  - Removed the redundant cold `cargo build --release` step from `ci.yml` while preserving all formatting, Clippy (`-D warnings`), workspace test (with real `suncalf` CLI), and headless `--smoke` checks, since `publish-release.yml` builds and verifies all release binaries.
  - Enabled parallel LLVM codegen in `[profile.release]` by removing `codegen-units = 1` (keeping `opt-level = 3`, `lto = "thin"`, and `strip = "symbols"`).

## [0.7.0] - 2026-12-25

### Added
- **Unified `Pandora-Calibration` Application (`pandora-gui`, `pandora-core`)**:
  - Merged the Fluke 57xx (`5700A`, `5700A/EP`, `5720A`, `5730A`) and Datron/Wavetek (`4708`, `4808`) calibration workflows into a single `Pandora-Calibration` executable with runtime calibrator switching.
  - Defaults to `Fluke 5720A` on fresh launch with strict zero auto-probing until explicit operator connection or validation.
  - Added per-model persistent sub-profiles (`CalibratorSubProfile`) stored inside `Pandora-Calibration.local.json`, with automatic non-destructive first-launch import of existing `Pandora-57xx.local.json` (`57xxCal.local.json`) and `Pandora-Datron.local.json` (`DatronCal.local.json`) configurations so GPIB endpoints, hardware options, and custom test point tables are preserved independently per calibrator.
  - Added safe runtime switching (`switch_calibrator_family`) that blocks changes while a run is active, automatically disarms write-gates, HV unlock, and `FORMAT RNG` armed states, clears live telemetry, and dynamically adapts UI panels, GPIB monitor presets, wiring guides, and vault controls to the active calibrator's capabilities.
- **Datron Model 4600 Transconductance Amplifier — Slave & Solo Mode (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - **Slave Mode (`R6`, up to `±11 A` / `20 kHz`)**: Enabled Model 4600 Slave current range (`R6`) verification support on both **Datron 4708** (Opt 30 + Opt 10/20, fw >= 5.00) and **Datron 4808** (Opt 60 + Opt 40).
  - **Solo Mode (`1 A/V` Standalone)**: Added `CurrentPostChoice::Datron4600Solo` selectable with Fluke `5700A/5720A/5730A` and Datron `4708/4808` host calibrators, enforcing a hard `|V_ref| <= 11.0 V` software and hardware `LIMIT` clamp to protect Model 4600 INPUT terminals, handbook Section 4 relative and RSS-combined host+4600 uncertainty calculations, and frequency-dependent handbook settling times (`1 s` DCI, `10 s` / `3 s` / `1 s` ACI).
- **Expanded Deep CalCheck / CalReport Analyzer, Per-S/N Dataset Isolation & A/B Comparison Studio (`pandora-core`, `pandora-gui`)**:
  - **Strict Per-S/N Dataset Isolation**: Automatically stores CalCheck and CalReport shift histories and exported reports under `<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/` with `manifest.json` metadata, strict serial-number mismatch rejection on capture/import (`verify_serial_match`), and one-click non-destructive migration of legacy flat CSV files.
  - **Dedicated Deep Cal Analyzer Workspace Page**: Added `WorkspaceTab::DeepCalAnalyzer` with Historical Constant & Shift Trend plots, Drift & Thermal Analytics (OLS linear regression, Theil-Sen robust slope, MAD-based step-jump detection, 30/90/180/365-day drift forecasts, and temperature-coefficient correlation), and **A/B Comparison Studio** supporting both Same-Instrument Time A/B and Cross-Instrument S/N A/B comparisons with delta bar charts and isolated per-S/N CSV and PDF report exports.

### Changed
- **0.7.x Release Packaging**: Updated the `release/0.7.x` GitHub Actions release workflow to build, verify standalone linkage, smoke-check, and stage `Pandora-Calibration`, `Pandora-3458A`, and `Pandora-PPA` as standard GitHub Releases.

## [0.6.120] - 2026-12-25

### Fixed
- **Flatness Gain, Number Formatting, Allan EDF, 3458A Resistance Specs & Web Polish (`pandora-core`, `pandora-instruments`, `pandora-gui`)**:
  - **Non-Positive Flatness Gain Handling**: Added `flatness_gain_db` returning `NaN` (rendered as `—` in desktop/web/PDF tables and blank in CSV/DSV exports) instead of clamping non-positive gains to `-360 dB`.
  - **Unit-Threshold Rounding & Negative-Zero Suppression**: Fixed `format_elapsed_engineering` and `format_count_eng` so rounded values advance to the next unit instead of printing threshold values such as `120.0 s` (now `2.00 min`) or `1000k`, and normalized `-0.0` / sub-LSB negative values across `time_axis`, `formatting`, `protocol`, `datalogger`, `units`, and Web UI `fmtSigned`.
  - **Web AC Flatness & Wideband Precision Parity**: Updated Web UI AC Flatness and Wideband measured-value cells from `toPrecision(8)` (7 decimals) to `toFixed(8)` (8 decimals with unit) to match desktop tables.
  - **Web Source Title & Favicon Handling**: Normalized Fluke model formatting in the Web UI and report headers so models like `Fluke5720A` render as `Fluke 5720A` instead of `Fluke Fluke5720A`, added `<link rel="icon" href="data:," />` to both Web UIs, and added public `GET /favicon.ico` (`204 No Content`) routes in both `web_server` and `ppa_web`.
  - **Allan Deviation Shortest-Interval EDF**: Required at least three well-supported strides (`used >= 6`) before departing from White FM in `compute_stability_and_noise`, ensuring short 10-point independent series report the exact White FM shortest-interval EDF (`6.23` instead of `7.07`).
  - **HP 3458A 10 MΩ & 100 MΩ Specification Tables**: Removed the unprinted 2-wire lead-resistance offset adder from `OHM`/`OHMF`/`RES4W` at `>= 10 MΩ` (keeping it exclusively for explicit `RES2W`/`OHM2W`), so 10 MΩ and 100 MΩ limits match the published `50 + 10 = 60 ppm` and `500 + 10 = 510 ppm` tables exactly.
  - **Instrument Reference Documentation**: Corrected Datron 4808 DCV maximum (`1100 V`), Datron ACV per-range digit limits (`4.5d` on `1 mV`, `5.5d` on `10 mV`, `6.5d` on `100 mV..1000 V`), removed non-existent `AUX` from Fluke 5790A/B operation docs, and removed the out-of-range constant reference from HP 3458A service docs.
- **Session-Length Independent Performance (`pandora-core`, `pandora-gui`)**:
  - **Incremental MCP State Synchronization (`O(Δ)`)**: Added epoch/sequence cursors to `McpTrackedState` and updated `WebMcpSync::pull_into` to incrementally sync `completed_results`, `activity_log`, and `bus_events` instead of deep-cloning full session histories on every status read and `wait_until` poll tick.
  - **Constant-Time (`O(1)`) 3458A Stability CSV Append**: Replaced two full-file `fs::read_to_string` calls in `append_sample_csv_noted` with a single leading-header snippet read (`<= 8 KiB`), keeping per-poll CSV append cost independent of session length (only reading the full file during one-time legacy header migration).

## [0.6.119] - 2026-12-25

### Fixed
- **Web Console Settings, Numeric Validation, 3458A Stability UI & Session Reset (`pandora-core`, `pandora-gui`)**:
  - **Specification Interval Deserialization**: Added lowercase/snake_case serde aliases on `CalInterval` (`hours24`, `days90`, `year1`, `years2`) and aligned the Web UI `Spec Interval` selector options so `POST /api/config/update` saves settings cleanly across Fluke 57xx and Datron apps.
  - **HP 3458A Stability Sample Log & Epoch Origin**: Fixed Web UI sample field lookup to read `cal72` (via `sampleCal72`) so the `CAL? 72` column displays numeric readings and right-click **Set as Epoch / Origin** and **Reset Epoch / Origin to Start** operate reliably.
  - **Strict Server-Side Numeric Bounds**: Replaced silent clamping and unvalidated acceptance across `POST /api/config/update`, `POST /api/ac-flatness/config`, `POST /api/ac-flatness/start`, `POST /api/linearity/config`, `POST /api/linearity/start`, and `POST /api/test-points` with strict HTTP `400` rejection matching desktop control limits (including 3458A `APER` `5e-7..=1.0 s`, `NPLC` `0.001..=1000.0`, soak delays, sample/reject counts, amplitude/frequency ranges, and settling thresholds), and added matching HTML `min`/`max` bounds.
  - **Datron Fresh Session Reset**: Extended `POST /api/session/reset` to clear `completed_results`, AC flatness, wideband, and linearity records for both `Pandora-57xx` and `Pandora-Datron` (with flavor-matched archive filenames).
  - **HP 3458A Web Wiring-Change Prompt Card**: Rendered the interactive operator gate card (`renderPendingGateCard`) inside both the 3458A Stacked Monitor and Deep Stability Analyzer views so wiring-change and safety prompts can be resolved directly from the web console.
- **Pandora-PPA Web Server & Manual Console (`pandora-core`, `pandora-gui`)**:
  - **Stale Tab Conflict Protection (`409 Conflict`)**: Enforced `control_seq` validation on mutating `Pandora-PPA` web control routes (`/api/run`, `/api/idn`, `/api/clear-data`, `/api/preset`, `/api/config`, `/api/bus-scan`, `/api/manual-io`), rejecting stale or missing sequence numbers with HTTP `409 Conflict` while keeping safety stops (`/api/emergency-off`, `/api/stop`, `/api/bus-scan-cancel`) unconditional.
  - **PPA Web Config Save & Error Surfacing**: Fixed mismatched `SmuSenseMode` (`two_wire`) and `DeltaDetectorKind` (`keithley2001_or2002`, `generic_scpi_voltmeter`) `<option>` values in the PPA Web UI and surfaced HTTP error/conflict responses directly in the status banner.
  - **PPA Manual Console Guard & Flight Log Deduplication**: Checked `WriteGateMode::SmuCharacterization` before emitting `Tx` in both simulated and hardware manual console operations (emitting `GateRefused` instead of `Tx` for refused commands such as `smua.cal.save()`), and eliminated duplicate flight-log writes by forwarding session `BusMonitor` events directly for hardware sessions and recording simulated bus events once.
- **MCP Framing, LXI Raw Socket Performance, 3458A Memory & Prompt Logging (`pandora-transport`, `pandora-core`)**:
  - **MCP Stdio Resynchronization**: Updated `read_mcp_frame_checked` to resynchronize onto subsequent `Content-Length:` headers or newline-delimited JSON-RPC requests after oversized (`4 GB`), `usize::MAX`, or negative `Content-Length` headers accompanied by unconsumed short bodies.
  - **LXI Raw Socket Linear-Time Reads (`O(N)`)**: Changed `LxiRawSession::read_bytes_to_eoi` to scan only newly received bytes for line terminators (with 64 KiB read chunks), eliminating quadratic `O(N^2)` buffer re-scanning on multi-megabyte replies.
  - **HP 3458A Long-Session RAM Compaction**: Reduced in-memory full 253-constant snapshot retention (`KEEP_FULL_253_IN_RAM`) from `64` to `4` recent cycles (preserving baseline index `0` and full on-disk `.dsv`/CSV snapshots) and skipped serializing empty `extra_constants` maps.
  - **Operator Prompt Activity Logging**: Logged every resolved `OperatorGate` decision deterministically inside `await_operator_gate` and `await_meter_only_gate` so operator answers are always recorded in the activity log across desktop, web, and MCP runs.

## [0.6.118] - 2026-12-25

### Fixed
- **Instrument Safety Boundaries & Command Guard Hardening (`pandora-transport`, `pandora-instruments`, `pandora-core`)**:
  - **Datron 4708/4808 AC High-Voltage Interlock**: Lowered the Datron AC voltage high-voltage interlock threshold from `100 V` to `75 V RMS` per Datron 4708/4808 manual danger sheets and marked `100 V` R7 AC verification points as requiring explicit HV unlock.
  - **Keithley 2400-LV Voltage Envelope**: Added dedicated `Keithley2400Model::K2400Lv` (`±21 V / ±1.05 A`, `22 W`) and matched `2400-LV` / `2400LV` before `2400` during `*IDN?` auto-detection so 2400-LV units are never permitted up to `210 V`.
  - **Keithley Electrometer Emergency-Off Allowlist**: Added `:SOUR:VOLT:STAT OFF` / `0`, `:SYST:ZCH ON` / `1`, and `:SOUR:VOLT 0` to unconditional emergency safe-state commands across all write-gate modes.
  - **Datron Standby Calibration Backup & Self-Diagnostics**: Changed standby range probing in NVM backup and self-diagnostics to explicit Output-OFF `O0F0R8=` / `O0F1R8=` and allowed standby-only `O0` range probes (with no `O1`, magnitude `M`, or cardinal `A1`/`A2`) through the command guard while keeping energized or magnitude-bearing `R8` commands locked behind HV unlock.
  - **HP 4142B Plug-In Discovery & Delta-Mode Detector Guard**: Added `UNT?` and `:MEAS:VOLT:DC?` to the read-only/verification allowlists, added `:CONF:VOLT:DC` to safe meter configuration, and opened PPA Delta-Mode detector sessions in `VerificationOutput` (no HV unlock) so HP 3458A (`DCV AUTO`, `NPLC`, `TARM SGL`) and generic SCPI voltmeters (`:CONF:VOLT:DC AUTO`, `:MEAS:VOLT:DC?`) operate cleanly.
- **HP 3458A Command Conformance (`pandora-instruments`, `pandora-gui`, `docs`)**:
  - Replaced out-of-range `NDIG 9` with `NDIG 8` (maximum valid display/output digit count per HP 3458A Command Reference) across metrology setup, datalogger setup, burst acquisition, and reference docs.
  - Forced `FIXEDZ OFF` on `OHM` and `OHMF` resistance functions in `configure_for_datalogger` so the 10 MΩ DCV input impedance network is never placed in parallel with resistance terminals.
  - Sent `INBUF ON` prior to `TEST` with a `90 s` write timeout floor in `run_self_test_cancellable` so built-in self-test does not stall or time out at `10 s`.
  - Removed out-of-range `CAL? 2941` from `read_service_footprint` (valid `CAL?` constants are `1..=253`).
- **Reply Parsing, Skipped-Point Activity Logging & Web Wideband Reference Meter (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Hardened `parse_and_normalize_uncert` to reject non-finite nominals, overload sentinels, and overflowing scaled `ppm` / `abs_value` results.
  - Ensured every skipped verification point across Fluke 57xx (including 5725A-required and gate-skipped rows) and Datron 4708/4808 campaigns emits a `Verification: skipped ...` warning log line.
  - Restricted the Web UI Wideband (WBV) detector selector to `Fluke 5790A/B` (matching desktop) and rejected non-5790A WBV API requests with HTTP `400` instead of silently substituting a different reference meter.

## [0.6.117] - 2026-12-24

### Added
- **Native Keithley 2450 / 2460 / 2470 Touch SourceMeter Series Driver (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added dedicated `SmuFamily::Keithley2450Series` and `pandora_instruments::smu::keithley2450` supporting both **Native 2450 SCPI** and **Native 2450 TSP (Lua)** command sets via a per-instrument selector (`Keithley2450CommandSet`).
  - Added exact per-model discrete voltage/current ranges, Front/Rear terminal routing, Output Off-Mode (`Normal`, `High-Z`, `Zero`, `Guard`), Source Readback, Auto-Zero, Repeat/Moving digital averaging filter, >100 V high-voltage interlock enforcement in both SCPI and TSP modes, and unconditional `ReadOnly` emergency output-OFF (`:OUTP OFF` / `smu.source.output = smu.OFF`).
- **Manual-Verified Discrete Hardware Parameters & Read-from-Instrument for Thermal Controllers (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Replaced free-form continuous inputs on Keithley 2510 / 2510-AT (`Keithley2510ResistanceRange`, `Keithley2510Excitation`) and Arroyo 5300 (`10 µA` / `100 µA` discrete thermistor excitation) with manual-verified discrete selectors.
  - Added Fluke 1529 Chub-E4 sampling/filtering settings (`UNIT:TEMP`, `SENS:AVER:STAT`, `SENS:AVER:COUN`) and an explicit opt-in guard (`allow_write_probe_table`, disabled by default) to protect lab-calibrated probe tables in non-volatile memory.
  - Added non-blocking **Read from Instrument** (`ReadOnly`) configuration query support for Keithley 2510, Arroyo 5300, and Fluke 1529.
  - Added an explicit **Manual-Verified Hardware Parameters** panel (`PpaHardwareParamConfig`) in `Hardware Setup` exposing discrete fixed ranges, manual-valid NPLC steps, Auto-Zero, Offset Compensation, Hi-Z Input Impedance, Front/Rear terminals, 4W Kelvin sense, Driven Guard, and Digital Filter for every configured SMU and DMM detector.
- **Automatic Realtime `dt(s)` & Dynamic Sample-Count Calculation (`pandora-core`, `pandora-gui`)**:
  - In time-unit duration modes (`Seconds`, `Minutes`, `Hours`), manual `dt(s)` editing is replaced with automatic runtime measurement of the real hardware capture period between sample 2 and sample 3 (skipping sample 1-to-2 startup overhead), dynamically dividing preprogrammed segment durations by the measured `dt(s)` to determine exact sample counts.
- **Annotated Planned SV Chart, Double Trapezoid Default Preset & Automatic Duration Unit Conversion (`pandora-core`, `pandora-gui`)**:
  - Added exact segment boundary markers, duration annotations (`A..I`, `X..Y`), and vertex temperature callouts (`T1..T5`) on the *Time Series — Planned SV* chart.
  - Added **Load Default (Double Trapezoid)** preset (`T1 = T3 = T5 = +23.0 °C`, `T2 = +28.0 °C`, `T4 = +18.0 °C`, `A = I = 4 h`, `B = D = F = H = 8 h`, `C = E = G = 2 h`, auto-scaled to active duration unit).
  - Switching `Duration Units` between `Seconds`, `Minutes`, and `Hours` now automatically converts all configured segment durations (`A..I`, etc.).

### Changed
- **Unified Top-Header Run / Stop & Independent Subsystem Active Controls (`pandora-gui`)**:
  - Removed standalone Start/Stop buttons from `Thermal Control A`, `Thermal Control B`, and `Datalogger`, unifying start/stop under the single top-header **Run / Stop** controls (while preserving emergency `TEC Output OFF` and `Reset All (Esc)` safety controls).
  - Added independent **Active** toggles for `VI-Tracer (SMU Sweep)`, `Datalogger`, `Thermal Control A`, and `Thermal Control B`, highlighting active workspace labels in green in the left navigation pane.
- **Streamlined Horizontal Parameter Layout & User-Resizable Charts Everywhere (`pandora-gui`)**:
  - Reflowed `Thermal Control A/B` parameter cards into a streamlined horizontal layout across the available screen width.
  - Wired draggable vertical resize handles (with double-click reset) to all remaining fixed-height charts across `Pandora-PPA` (Thermal Time Series, TC Curve, Datalogger Summary/Detail/Histogram, Wiring Diagram), `Pandora-Gateway`, and `Sequencer`.
- **Dynamic Multi-Instrument & Thermal Wiring Diagram (`pandora-gui`)**:
  - Updated `Wiring & Connections` to render the full active hardware rack (including multi-instrument SMU + DMM setups, 0-SMU detector-only setups, and active `Thermal Control A/B` TECs + `Fluke 1529` probes).

## [0.6.116] - 2026-12-24

### Added
- **Keithley / Tektronix DMM6500 Driver & Full Pandora DMM Detector Suite in `Pandora-PPA` (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added typed SCPI driver `pandora_instruments::dmm6500` supporting DCV, ACV, DCI, ACI, 2W/4W Ohms, Capacitance, Temperature, Frequency, Period, Diode, Continuity, Ratio, NPLC (`0.0005..=15`), Auto-Zero, Offset Compensation, Hi-Z / 10 MΩ input impedance, and 10-channel scanner routing.
  - Expanded `DeltaDetectorKind` and `SmuFamily::ExternalDmm` so all Pandora DMMs (HP 3458A, Fluke 8508A, Datron 1281/1271/4950, Keithley 2001/2002/2182A/182/DMM6500, HP 34420A, Fluke 5790A, Generic SCPI) are available as PPA detectors alongside SMUs.
- **Zero-SMU Configurations & PPA Datalogger Workspace (`pandora-core`, `pandora-gui`)**:
  - Added `PpaOperatingMode::Datalogger` and the dedicated **Datalogger** workspace modeled on `Pandora-3458A` (Combined All-Detectors Time-Series Chart with ppm/absolute toggle, Per-Channel Detail Chart with Mean line, GUM Type A Distribution Histogram, live KPI statistics, and CSV export) allowing both DMMs and SMUs to operate as detectors without sweeping parameters, including zero-SMU setups for manual or non-remote sources.
- **Keithley 236 & Keithley 238 Source-Measure Unit Support (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added `SmuFamily::Keithley236` (±110 V / ±100 mA, 11 W) and `SmuFamily::Keithley238` (±110 V / ±1 A, two-tier SOA: ±1 A up to ±15 V and ±100 mA up to ±110 V) alongside `Keithley237` with shared IEEE-488.1 DDC command generation and per-model Safe Operating Area validation.
- **Dual Parallel Thermal Control (`Thermal Control A` & `Thermal Control B`) & Extended Slope Algorithms (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Renamed `Thermal Sweep & TC` to **Thermal Control A** and added an independent second instance **Thermal Control B** for dual-chamber setups, each with a master **ACTIVE (Parallel Sync)** toggle so active thermal controllers operate coherently in parallel with VI-Tracer sweeps and Datalogger sampling.
  - Added **Double Trapezoid** (`T1..T5`, durations `A..I` with base temperatures at start, middle, and end), **Static Point**, and **Step Point** (`T1` for `X` -> `T2` for `Y`) software-slope algorithms.
  - Added `ThermalDurationUnit` switching all step, ramp, and hold durations across every algorithm between **Seconds**, **Minutes**, **Hours**, and **Samples**.
  - Added full TEC temperature sensor parameter controls (type, sensor current, Callendar-Van Dusen / Steinhart-Hart calibration coefficients, offset/gain, resistance limits) and per-channel reference thermometer settings (`CH1..CH4` sensor type, current, calibration model & coefficients, and limits).

### Changed
- **Refactored `Hardware Setup` Workspace & High-Contrast Titles (`pandora-gui`)**:
  - Renamed `Instrument & Modules` to **Hardware Setup**, moved it to the top of the `Pandora-PPA` page selector, and added one-click **+ Add DMM Detector** and **0-SMU Detector-Only Setup** controls.
  - Audited and applied high-contrast `Palette::table_chart_title` coloring to remaining page and chart titles across `Pandora-PPA` and `Pandora-3458A`.

## [0.6.115] - 2026-12-24

### Added
- **Pandora Gateway Workbench (`Pandora-Gateway`) Standalone Utility (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added the new `Pandora-Gateway` binary built around an extensible multi-gateway profile abstraction (`GatewayProfileKind`: Agilent/Keysight E5810A, Standard VXI-11/VXI-11.2, and preview Prologix profiles) with explicit capability provenance (`standard-defined`, `firmware-present`, `wrapper-blocked`, `hardware-verified`, `failed/degraded`, `unknown`).
  - Added 8 operator workspaces: **Connect & Overview** (direct IP/portmapper resolution with zero UPnP requirement and named profile persistence in `Pandora-Gateway.local.json`), **Instruments** (PAD/SAD selection and explicit operator-initiated NDAC listener discovery separating bus presence from documented ID queries), **I/O Console** (text/hex write/read/query, configurable termination/timeout, hex + decoded view, partial-reply preservation, STB/Trigger/Clear/Local/Remote/Lock/Unlock, and honest abort fallback), **GPIB Bus** (Bus Status LEDs and typed VXI-11.2 interface operations with bus-wide warnings), **E5810A Advanced** (opt-in VXI-11 introspection, packed selector 9, buffer/hint controls, and isolated SICL-LAN parallel poll, local lockout, and T1 timing keeping requested vs quantized readback separate), **Serial Terminal** (SICL-LAN `COM1` / `COM1,488` I/O, serial framing, modem lines, BREAK, and non-mutating status snapshots), **Gateway Health & Configuration** (strictly non-mutating HTTP/XML health polling and temperature/gap graphing, complete-form configuration diffing, explicit Save & Reboot confirmation, and A.01.10 UPnP/SSDP guidance), and **Records & Diagnostics** (transfer/capability journal with JSON, CSV, and Markdown report export supporting optional identity redaction).
  - Added unified launch modes (`--gui`, `--tui`, `--headless` embedded HTTP Web UI with `X-Pandora-Request-Id` write-replay protection, `--sim`, and `--smoke`) plus a deterministic simulated E5810A bench and CI smoke coverage.

## [0.6.114] - 2026-12-24

### Added
- **Pandora-PPA Multi-Instrument Engine (Up to 32 Instances) (`pandora-core`, `pandora-gui`)**:
  - Added `PpaInstrumentInstance`, `PpaInstrumentRole`, and `MAX_PPA_INSTRUMENTS = 32` to `pandora_core::vi_tracer::ViTracerConfig`, allowing up to 32 independent instrument instances (same model on different buses or completely different SMU/electrometer drivers) with per-instance enable toggles, aliases, roles, endpoints, modular slot configs, and duplicate physical endpoint detection.
  - Added an interactive **Multi-Instrument Experiment Rack** manager in `Instrument & Modules` and **Top Status Screen Instrument Tabs** in the `Pandora-PPA` readout deck so operators can view active instrument states at a glance and click any tab to inspect or edit that instrument.
  - Extended `Reset All (Esc)` to send emergency output-off and GPIB clear/reset across all active configured instruments.
- **Pandora-PPA Generic Host GUI Controls, Fault History Log & Service Workspace (`pandora-core`, `pandora-gui`)**:
  - Added a slide-out **Global Options & System State** drawer matching `Pandora-57xx` with Dark/Light theme switching, **UI Scale / Rescale** (`75%–225%` presets, DragValue, and `Ctrl + Mouse Wheel` live zoom persisted in settings), **Full-Screen Mode** (`F11` shortcut and toggle button), left-panel toggle (`Ctrl+B`), Config JSON export/import, PDF/CSV/JSON/RAW data export/import, and Update check.
  - Added a **Fault History Log** subtab inside `I/O Stream Log` recording session, sweep, and instrument error-queue faults with one-click error-queue query, CSV export, and clear controls.
  - Added a dedicated **Service & Diagnostics** workspace (`CharWorkspace::Service`) supporting dialect-aware **Identify (`*IDN?`)**, **Self-Test (`*TST?`)**, **Autozero Once / ON / OFF**, **Query Error Queue**, **Clear Status (`*CLS`)**, and **Reset / Preset (Outputs OFF)** on any selected instrument or in batch across all active instruments, complete with a timestamped Service Procedure History table and CSV export.

## [0.6.113] - 2026-12-24

### Added
- **Unified Timestamp-Based Epoch Origin Across All Graphed Meters & Series (`pandora-core`, `pandora-gui`)**:
  - **Shared UTC Epoch Resolution (`pandora_core::cal72_monitor`)**: Added generic `resolve_epoch_index_for_timestamp`, `resolve_cal72_epoch_index_at_utc`, `reanchor_samples_at_epoch_utc`, and `parse_epoch_utc_input` helpers so setting an epoch captures a single UTC timestamp and synchronizes every series to its earliest valid (non-FAULT) sample at or after that timestamp while re-anchoring `elapsed_hours` to the shared UTC timeline. Series starting after the epoch remain completely intact without losing data, and `FAULT` rows are always excluded from epoch anchoring.
  - **Synchronized Multi-Meter Epoch in `Pandora-3458A` (Desktop GUI, Deep Analyzer & Web UI)**: Right-clicking any datapoint and selecting **Set as Epoch / Origin** now applies that UTC timestamp globally across all loaded meters and graphed series (Stacked Monitor, SN18A drift-limit cone, OLS/bivariate drift regressions, Allan deviation, Deep Analyzer, Recent Readings, and Raw Log table highlights).
  - **Direct UTC Date/Time Epoch Control & Lockstep Reset**: Added a **Global Epoch (UTC)** input (`YYYY-MM-DD HH:MM:SS UTC` / `YYYY-MM-DD`) and active epoch badge in both the Desktop GUI and Web UI Stacked Monitor toolbars, plus lockstep **Reset Epoch / Origin to Start** across all meters and `/api/deep` support for `epoch_origin_utc`.

## [0.6.112] - 2026-12-24

### Changed
- **High-Contrast Table & Chart Titles Across All GUI Apps (`pandora-gui`)**:
  - Added the semantic `Palette::table_chart_title` token (`#FFD700` gold in Dark themes, `#0057B7` cobalt blue in Light themes) and applied it consistently to table and chart titles across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` (Calibration Results, Error vs Specification & Environmental THP charts, Test Points Editor, AC Flatness & Linearity Sweep charts/tables, CalCheck & Fault History, Calibration Vault, I/O Stream & Activity Log, 3458A 2x2 Stability/Tempco/Hysteresis/Distribution/Allan/Forecast/Budget/Step charts & tables, Multi-Meter Datalogger charts & summary table, 3458A Service History, and Pandora-PPA VI-Tracer, Thermal Sweep & TC charts, and Measurement Data Table).

### Fixed
- **Test Points Editor Gate Row Merged Prompt Field (`pandora-gui`)**:
  - Fixed Gate rows (`Func = GATE`) in the Custom Editable Test Points Editor table so the operator gate message text box merges all unused columns (`Range` through `Gate`, columns 2..=15) into a single continuous full-width editor matching the web interface, adapting dynamically to live column resizes, clipping cleanly to the table's horizontal scroll viewport, and preserving full click-to-edit and right-click context menu interaction across the entire merged span.

## [0.6.111] - 2026-12-24

### Added
- **Pandora-PPA Phase 1 Temperature Controllers, Software-Slope Thermal Sweeps & TC Analysis (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - **TEC & Thermometer Drivers (`pandora_instruments::thermal`)**: Added typed SCPI drivers for the **Keithley 2510 / 2510-AT TEC SourceMeter** (RTD Callendar-Van Dusen & Thermistor Steinhart-Hart transducers, 4-wire remote sense, PID tuning, and hardware V/I/T protection limits), **Arroyo 5300 Series (5305 / 5310) TECSource** (`TEC:MODE:T`, `TEC:SENSOR`, `TEC:PID`, `TEC:LIM:*`, `TEC:T`, `TEC:OUT`), and **Fluke / Hart Scientific 1529 Chub-E4** 4-channel standards thermometer (`READ? 1..4`), plus a deterministic `SimThermalChamber` model for offline and CI verification.
  - **Write-Gate Safety Boundaries (`pandora-transport`)**: Added unconditional emergency output-off allowlisting for Arroyo `TEC:OUT 0` / `TEC:OUT OFF` alongside `:OUTP OFF`, read-only query allowlisting for TEC and Fluke 1529 telemetry, and automatic TEC output disable on sweep completion, stop, abort, or error.
  - **Host-Calculated Software-Slope Sweep Engine & TC Analysis (`pandora_core::thermal_sweep`)**: Implemented host-side per-point setpoint calculation (`SimpleRamp`, `LymexStep` mid-ramp dwell, and `XdevsCycle` bipolar cycle) that programs every target temperature directly into the TEC controller rather than relying on fast internal controller ramps. Added selectable reference temperature sensors (`TEC Internal PV`, `Fluke 1529 Ch 1..4`, or `Ambient THP`), optional linear time-drift detrending, **Box-Method TC** (`ppm/°C`), **1st-Order Linear** and **2nd-Order Quadratic** ($\alpha$, $\beta$, turnover $T_0$, $R^2$) fits, mid-span thermal hysteresis, semicolon-delimited `.dsv` export/import, and Landscape A4 vector TC PDF reports.
  - **Pandora-PPA Thermal Sweep & TC Workspace (`pandora-gui`)**: Added the **Thermal Sweep & TC** tab to `Pandora-PPA` with live TEC/thermometer/safety-limit controls, software-slope profile editor, live reference-sensor switching, dual real-time plots (Time Series + TC & Hysteresis curve with Quadratic/Linear fits and Box-Method envelope), and one-click `.dsv` and TC PDF report exports.

## [0.6.110] - 2026-12-24

### Fixed
- **Rust 1.101 Clippy Compliance (`pandora-instruments`, `pandora-gui`)**:
  - Moved inline `#[cfg(test)]` modules (`reference_docs_tests` in `crates/pandora-instruments/src/lib.rs`, `tests` in `crates/pandora-instruments/src/units.rs`, `upgrade_flag_tests` in `crates/pandora-gui/src/lib.rs`, and `linearity_grid_regression_tests` in `crates/pandora-gui/src/panels/calcheck_service.rs`) to the end of their respective files so all non-test items precede test modules, resolving `clippy::items_after_test_module` under Rust 1.101.0 `-D warnings`.

## [0.6.109] - 2026-12-24

### Changed
- **Reference DMM Drop-Down Selection Boxes (`pandora-gui`)**:
  - Replaced the horizontal rows of Reference DMM buttons with compact drop-down combo boxes (matching the Fluke 5790A/5790B model selector) across **Bench Connection** (`Primary DMM`), **Linearity** (`Reference Meter`), and **DUT AC Flatness** (`Reference Meter`) in `Pandora-57xx` and `Pandora-Datron`, reducing toolbar clutter.
  - Updated the non-5790A Linearity pill (e.g., resistance sweeps) to reflect the active configured Primary Reference DMM label instead of a hardcoded HP 3458A label.

### Fixed
- **Wideband (WBV) Flatness Restricted to Fluke 5790A / 5790B Standards (`pandora-gui`, `pandora-core`)**:
  - Locked the **DUT WBV Test** (Option 03 Wideband ACV) workspace UI to `WBV (Wideband ACV)` and `Fluke 5790A / 5790B (WBND)` only, hiding unsupported additional DMMs and `ACV`/`ACI` function buttons.
  - Enforced the Fluke 5790A/5790B-only requirement in the core AC Flatness sweep engine and web API endpoints so wideband sweeps cannot be started against unsupported DMMs.
- **Continue Across Faults in Fluke 57xx Self-Diagnostics & CalCheck (`pandora-instruments`, `pandora-core`)**:
  - Updated `Fluke5700Driver::execute_cal_check_monitored` (`CAL_CHK`) to arm `DIAGFLT CONT` (and restore the prior `DIAGFLT` posture on exit), drain mid-run `EAV` (`0x08`) faults continuously so the 16-slot FIFO never overflows, and auto-resume (`DIAG CONT`) if the instrument pauses on a fault.
  - Updated `RunSelfTest` (`*TST?` + `DIAG`) so mid-run fault pauses no longer block on an operator halt dialog, instead logging every fault (`code` and `EXPLAIN?` text) immediately and automatically continuing through all remaining diagnostic steps (unless operator-aborted).
  - Logged every individual fault from both `CAL_CHK` and Self-Diagnostics into the application log history and Fault Queue Viewer so operators see the complete fault list after completion.

## [0.6.108] - 2026-12-24

### Added
- **Test Points Editor Multi-Row Right-Click Context Menu (`pandora-gui`)**:
  - Added a right-click context menu on the Custom Editable Test Points Editor table across both `Pandora-57xx` and `Pandora-Datron` supporting bulk manipulation of single or multi-row selections: **Disable points**, **Enable points**, **Cut**, **Copy**, **Paste**, and **Delete** (preserving multi-row selections when right-clicking any cell on an already-selected row).

### Fixed
- **Fluke 5790A I/O Timeout & AC Flatness Retry-Once Fault Recovery (`pandora-instruments`, `pandora-core`)**:
  - Fixed `Fluke5790ADriver::measure_settled` (`UNCERT?` / `CAL_SPEC?`) and `drain_errors` (`ERR?`) using hardcoded 3-second timeouts instead of honoring the configured I/O timeout, which could trigger premature VXI-11 write timeouts and leave the session desynchronized mid-sweep.
  - Added `Fluke5790ADriver::clear_and_resync` to automatically clear/resync the link and invalidate cached range state after a transport timeout or measurement error so subsequent commands never inherit a desynchronized VXI-11 session.
  - Updated both Datron 4708/4808 and Fluke 57xx **DUT AC Flatness** sweeps so that when **Don't stop with faults or errors** mode is active, any non-operator-abort configure, calibrator-programming, or measurement fault (including Fluke 5790A and reference DMM errors) clears/resyncs the link, retries the affected point once, and skips to the next point if the retry also fails instead of aborting the sweep.

## [0.6.107] - 2026-12-24

### Added
- **Keithley Model 2002 8½-Digit Reference DMM Calibration App Integration (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Wired the Keithley Model 2002 driver (`pandora_instruments::keithley2002`), full 2-series range tables (`DCV` `200 mV`–`1000 V`, `ACV` `200 mV`–`750 V`, `DCI`/`ACI` `200 µA`–`2 A`, 2W `OHMS` `20 Ω`–`1 GΩ`, 4W `OHMS` `20 Ω`–`2 MΩ`), and published `SPEC-2002` accuracy specifications (`24 Hours`, `90 Days`, `1 Year`, `2 Years`) into both `Pandora-57xx` and `Pandora-Datron` calibration app flavors as a selectable **Primary Reference DMM (`Keithley 2002`)** and **Linearity / AC Flatness Reference Meter**.
  - Added deterministic `SimKeithley2002State` simulator backend (`keithley2002` profile, 8½-digit readback, `*OPT?` memory/scanner reporting, `:CAL:PROT:SWIT?` / `:CAL:PROT:LLEV:SWIT?` status), GPIB bus scanner identification (`GpibScannedKind::Keithley2002`), and `:CAL:PROT:LLEV:SWIT?` read-only write-gate allowlisting.
  - Added **Keithley 2002 8½-Digit DMM Controls** in the Bench Connection panel (NPLC `0.01`–`50`, Offset-Compensated Ohms `OCOMP` up to `200 kΩ`, Line Sync, Normal / Synchronous Autozero mode, and live firmware / `*OPT?` memory status readout) alongside automatic `ReferenceInstrumentKind::Keithley2002` uncertainty-budget linking.

## [0.6.106] - 2026-12-24

### Added
- **Datron / Wavetek Model 4950 Multifunction Transfer Standard Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 driver (`pandora_instruments::datron4950`) covering `DCV` (`100 mV`–`1000 V`, `±1000 V` ceiling), `ACV` (`1 mV`–`1000 V`, `10 Hz`–`1 MHz`, `1000 V rms` / `2×10^7 V·Hz`), 2W/4W `OHMS`, `TRUE_OHMS` (offset-compensated up to `10 kΩ`), `LOI_OHMS`, `HV_OHMS` (`1 Ω`–`100 MΩ`), `DCI` and `ACI` (`100 µA`–`1 A` internal, extendable to `10 A` with explicit companion **Model 4953** external 10 A current shunt gating), with `*OPT?` option decoding (Options 10/20/30/40), resolution (`RESL4`..`RESL8`), guard (`INT_GRD` / `EXT_GRD`), `SELFCORR ON/OFF`, `*TST?` self-test, and safe `1000 V` DCV parking.
  - Added **High-Resolution ACV** support (`RESL6` 6½-digit resolution with `FAST_OFF`, selectable AC/DC coupling `ACCP`/`DCCP`, and selectable or frequency-adaptive analog bandwidth filtering `FILT100`/`FILT40`/`FILT10`/`FILT1`) and **Front / Rear Input Terminal Switching** (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF` with Option 40 gating).
  - Added printed Datron / Wavetek 4950 transfer-stability and accuracy specification tables (`24 Hours`, `30 Days` transfer stability, `90 Days`, `1 Year`) wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Datron4950`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimDatron4950State` simulator backend, GPIB bus scanner identification (`GpibScannedKind::Datron4950`), non-disruptive configuration probe (`InstrumentProbeKind::Datron4950`), and **Primary Reference DMM (`Datron 4950`)** + **Datron 4950 Transfer Standard Controls** in Bench Connection, Linearity, and AC Flatness panels across `Pandora-57xx` and `Pandora-Datron`.

## [0.6.105] - 2026-12-24

### Added
- **Fluke 8508A 8½-Digit Reference Multimeter Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 driver (`pandora_instruments::fluke8508a`) covering 2-series ranges for `DCV` (`200 mV`–`1000 V`, up to `±1050 V`), `ACV` (`200 mV`–`1000 V`, `1050 V rms` / `2×10^7 V·Hz`), 2W/4W `OHMS`, `TRUE_OHMS` (current-reversal offset compensation up to `20 kΩ`), `LOI_OHMS`, `HV_OHMS` (`2 Ω`–`20 GΩ`), `DCI` and `ACI` (`200 µA`–`20 A`), and `PRT` (Platinum Resistance Thermometer), with `*OPT?` Option 01 decoding, resolution (`RESL5`..`RESL8`), guard (`INT_GRD` / `EXT_GRD`), `*TST?` self-test, and safe `1000 V` DCV parking.
  - Added **High-Resolution ACV** support (`RESL6` 6½-digit resolution with `FAST_OFF`, selectable AC/DC coupling `ACCP`/`DCCP`, and selectable or frequency-adaptive analog bandwidth filtering `FILT100`/`FILT40`/`FILT10`/`FILT1`) and **Option 01 Front / Rear / Ratio Input Routing** (`INPUT FRONT`, `INPUT REAR`, `INPUT RATIO`, `INPUT OFF`).
  - Added printed Fluke 8508A accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`) wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Fluke8508a`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimFluke8508aState` simulator backend, GPIB bus scanner identification (`GpibScannedKind::Fluke8508a`), non-disruptive configuration probe (`InstrumentProbeKind::Fluke8508a`), and **Primary Reference DMM (`Fluke 8508A`)** + **Fluke 8508A Advanced Controls** in Bench Connection, Linearity, and AC Flatness panels across `Pandora-57xx` and `Pandora-Datron`.

## [0.6.104] - 2026-12-24

### Added
- **Datron / Wavetek Model 1271 8½-Digit Reference DMM Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 driver (`pandora_instruments::datron1271`) covering `DCV`, `ACV`, 2W/4W `OHMS`, `TRUE_OHMS`, `LOI_OHMS`, `HV_OHMS`, `DCI`, and `ACI` with input protection ceilings (`±1000 V` DCV, `1000 V rms` / `2×10^7 V·Hz` ACV, `1 A` fused current), `*OPT?` option decoding (Options 10/20/30/40), resolution (`RESL4`..`RESL8`), guard (`INT_GRD` / `EXT_GRD`), `SELFCORR ON/OFF`, `*TST?` self-test, and safe `1000 V` DCV parking.
  - Added **High-Resolution ACV** support (`RESL6` 6½-digit resolution with `FAST_OFF`, selectable AC/DC coupling `ACCP`/`DCCP`, and selectable or frequency-adaptive analog bandwidth filtering `FILT100`/`FILT40`/`FILT10`/`FILT1`) and **Front / Rear Input Terminal Switching** (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF` with Option 40 gating).
  - Added printed Datron 1271 accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`) wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Datron1271`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimDatron1271State` simulator backend, GPIB bus scanner identification (`GpibScannedKind::Datron1271`), non-disruptive configuration probe (`InstrumentProbeKind::Datron1271`), and **Primary Reference DMM (`Datron 1271`)** + **Datron 1271 Advanced Controls** in Bench Connection, Linearity, and AC Flatness panels across `Pandora-57xx` and `Pandora-Datron`.

## [0.6.103] - 2026-12-24

### Added
- **Keithley Model 2182 / 2182A 7½-Digit Dual-Channel Nanovoltmeter Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 / SCPI driver (`pandora_instruments::keithley2182`) with automatic Model 2182 vs. Model 2182A variant detection (`*IDN?`), Channel 1 DCV (`10 mV`, `100 mV`, `1 V`, `10 V`, `100 V`; `±120 V` peak ceiling), Channel 2 DCV (`100 mV`, `1 V`, `10 V`; `±12 V` peak ceiling, explicitly rejecting `10 mV` / `100 V` on CH2), CH1/CH2 Ratio (`:SENS:VOLT:CHAN1:MEAS:RAT`), and Model 2182A-gated Delta Mode (`:SENS:VOLT:CHAN1:MEAS:DELT`).
  - Added full SCPI configuration (`0.01`–`50` PLC, `4`–`8` digits, autozero `AZER`, front-end autozero `FAZ`, line sync `LSYN`, analog low-pass filter `LPAS`, moving/repeating digital filter `DFIL`, overload sentinel `±9.9E37` detection), zero-point relative nulling (`acquire_zero_point_null` via `:SENS:VOLT:CHAN<n>:REF:ACQ` / `:REF:STAT ON`), polarity-reversed thermal EMF cancellation (`compute_2182_thermal_reversal`: `(+V − (−V)) / 2` and `(+V + (−V)) / 2`), front-panel VFD display text (`:DISP:WIND1:TEXT:DATA`), safe `CH1 100 V DCV` parking, and BIPM/GUM-compliant **Adjustment** routines (pre-adjustment `:CAL:PROT:DATA?` backup, Standard DC Adjustment `STEP1`–`STEP4`, and Low-Level PCAL Adjustment `PCAL:STEP0`–`STEP2` + `STEP1`–`STEP4` + `DATE`/`NDUE`/`SAVE`/`LOCK`, strictly gated behind `WriteGateMode::CalibrationUnlocked`).
  - Added published Keithley 2182 and Keithley 2182A (`24 Hours`, `90 Days`, `1 Year`) CH1/CH2 DCV accuracy specification tables and typical peak-to-peak noise floors (`15 nV p-p` on 2182A vs. `35 nV p-p` on 2182 at `10 mV`, 5 PLC) wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Keithley2182` and `ReferenceInstrumentKind::Keithley2182A`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimKeithley2182State` simulator backend, GPIB bus scanner identification (`GpibScannedKind::Keithley2182`), non-disruptive configuration probe (`InstrumentProbeKind::Keithley2182`), and **Primary Reference DMM (`Keithley 2182 / 2182A`)** + **Keithley 2182 / 2182A Nanovoltmeter Controls** + automatic **External Precision Divider (`< 100 mV`)** integration in Bench Connection, Linearity, and AC Flatness panels.

## [0.6.102] - 2026-12-24

### Added
- **Keithley Model 182 / 182-M 6½-Digit Sensitive Digital Voltmeter (Nanovoltmeter) Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.1 Device-Dependent Command (DDC) driver (`pandora_instruments::keithley182`) covering all five DC voltage ranges (`3 mV` at 1 nV, `30 mV`, `300 mV`, `3 V`, and `30 V`, all `> 10 GΩ` input resistance) with strict enforcement of the `±40 V` peak HI-LO continuous input protection ceiling, `5½`/`6½`-digit resolution (`B0`/`B1`), `3 ms`/`1 PLC`/`100 ms` integration (`S0`/`S1`/`S2`), analog filter (`O0`/`O1`), digital filter (`P0`–`P3`), and overload detection (`ODCV` prefix and `±9.9E37` sentinel).
  - Added zero-point relative nulling (`acquire_zero_point_null` via `Z0X`/`Z1X`), polarity-reversed thermal EMF cancellation (`compute_182_thermal_reversal`: `(+V − (−V)) / 2` and residual thermal EMF `(+V + (−V)) / 2`), front-panel VFD messaging (`A1,'<text>'X` / `A0X`), `U0X`/`U1X`/`U2X`/`U11X`/`U14X` status and constant queries, safe `30 V` (`R5`) parking, and BIPM/GUM-compliant **Adjustment** routines (Standard Digital Adjustment and Low-Level Comprehensive PCAL Adjustment with divider-assisted `3 mV`/`30 mV` polarity reversal and `L1X` NVRAM store, strictly gated behind `WriteGateMode::CalibrationUnlocked`).
  - Added published Keithley Model 182 (`24 Hours`, `90 Days`, `1 Year`) DCV accuracy specification tables wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Keithley182`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimKeithley182State` simulator backend, GPIB bus scanner kind (`GpibScannedKind::Keithley182`), non-disruptive configuration probe (`InstrumentProbeKind::Keithley182`), and **Primary Reference DMM (`Keithley 182`)** + **Keithley 182 / 182-M Nanovoltmeter Controls** + automatic **External Precision Divider (`< 100 mV`)** integration in Bench Connection, Linearity, and AC Flatness panels.

## [0.6.101] - 2026-12-24

### Added
- **HP / Agilent / Keysight 34420A 7½-Digit NanoVolt / Micro-Ohm Meter Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 / SCPI-1994.0 driver (`pandora_instruments::hp34420a`) covering Channel 1 DCV (`1 mV`–`100 V`, `±150 V` peak ceiling), Channel 2 DCV (`10 mV`–`10 V`, `±12 V` peak ceiling, explicitly rejecting `1 mV` / `100 V` on CH2), CH1/CH2 Ratio (`VOLT:DC:RAT`), CH1−CH2 Difference (`VOLT:DC:DIFF`), 2-Wire and 4-Wire Ohms (`1 Ω`–`1 MΩ`), Offset-Compensated Ohms (`FRES:OCOMP`), Low-Power 4W Ohms (`1 Ω`–`100 kΩ`), and Voltage-Limited / Dry-Circuit 4W Ohms (`1 Ω`–`1 kΩ`, `20 mV` / `100 mV` / `500 mV` clamp).
  - Added zero-point nulling (`acquire_zero_point_null` via `CALC:FUNC NULL; CALC:NULL:OFFS; CALC:STAT ON`), polarity-reversed thermal EMF cancellation (`compute_thermal_reversal`: `(+V − (−V)) / 2` and residual thermal EMF `(+V + (−V)) / 2`), analog/digital input filter controls, overload sentinel (`±9.9E37`) detection, `*TST?` self-test, safe `CH1 100 V DCV` parking, and BIPM/GUM-compliant **Adjustment** routines (both Standard and Low-Level PCAL steps gated behind `WriteGateMode::CalibrationUnlocked` and `CAL:SEC:STAT OFF`).
  - Added printed HP/Agilent 34420A (`24 Hours`, `90 Days`, `1 Year`) accuracy specification tables wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Hp34420a`), plus embedded offline reference documentation (`all_reference_docs()`) referencing public nanovoltmeter and divider technical guides.
  - Added deterministic `SimHp34420aState` simulator support, GPIB bus scanner identification (`GpibScannedKind::Hp34420a`), non-disruptive configuration probe (`InstrumentProbeKind::Hp34420a`), and **Primary Reference DMM (`HP 3458A` / `Datron 1281` / `Keithley 2001` / `HP 34420A`)** + **HP 34420A Nanovoltmeter Controls** in Bench Connection, Linearity, and AC Flatness panels.
- **External Precision Low-Voltage Divider (`Keithley 262` & Custom/DIY) for `< 100 mV` Extended Calibration (`pandora-core`, `pandora-gui`)**:
  - Added `pandora_core::divider` with a built-in **Keithley Model 262** preset (`÷10` through `÷100000`) and **Custom / DIY Divider** profiles, full asset & environmental metadata (`make`, `model`, `serial_number`, ambient temperature/RH/pressure, characterization timestamp, notes), and JSON profile persistence.
  - Added safe calibrator voltage planning (`compute_calibrator_source_voltage` enforcing both calibrator and divider max-input ceilings and standby-before-tap-change checkpoints), polarity-reversed thermal EMF cancellation (`compute_thermal_emf_reversed`), RSS divider ratio uncertainty propagation (`propagate_divider_uncertainty_ppm`), a built-in bench tap characterization helper (`characterize_divider_tap`), and Bench Connection GUI controls.

## [0.6.100] - 2026-12-24

### Added
- **HP / Agilent / Keysight 3458A 253-Constant Calibration Table & Error Annotation (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added the complete 253-entry HP 3458A calibration constants reference table (`pandora_instruments::hp3458a::HP3458A_CAL_CONSTANTS`, `lookup_cal_constant`, `extract_cal_constant_id_from_error`, and `annotate_hp3458a_error_with_cal_constant`) covering constants `1..=253` with official constant/range names, derivation routines (`CAL`, `ACAL DCV`, `ACAL OHMS`, `ACAL AC`, `SCAL`), and probable hardware assemblies per the 3458A Calibration Manual (`03458-90017`) and Assembly-Level Repair Manual (`03458-90011`).
  - Wired automatic constant-number decoding into `Pandora-3458A` error findings, Service footprint/self-test/fault-queue readouts, and stability-monitor error cells so `CAL VALUE OUT OF RANGE <id>` and `TEST VALUE OUT OF RANGE <id>` messages immediately identify the affected range and probable assembly.

### Fixed
- **HP 3458A Multi-Assembly Hardware Error Classification (`pandora-core`)**:
  - Fixed `classify_hp3458a_error` so multi-assembly and non-A3 errors — including `CAL VALUE OUT OF RANGE`, `TEST VALUE OUT OF RANGE`, `TIMEOUT: UNABLE TO READ A/D`, `INTERNAL OVERLOAD`, `Isolator`, `Slave Test: Overload/Convergence/Interpolator`, and A1/A2 DAC convergence errors — are no longer misclassified as `Hp3458aErrorKind::A3HardwareFault`.
  - Restricted `A3HardwareFault` strictly to A3-specific faults per the 3458A Assembly-Level Repair Manual (`03458-90011`, Table 9: `multislope rundown convergence`, `Interpolator Level Seek`, `Interpolator DAC Convergence`, `Reference Control Loop Failure`, `Slave Self Test`, `Slave Test: Gate Array`, `Unexpected Slave Processor Reset`), and added accurate multi-assembly probable-cause guidance in `diagnose_hp3458a_error_text`.
- **Decoupled Column Resizing & Wider First Columns in 3458A Deep Analyzer Tables (`pandora-gui`)**:
  - Scoped `theme::show_bidirectional_table` contents with a per-table `push_id` and isolated the `Cumulative Forecast Horizons (+1d to +1 Year)` and `Time to Consume 3458A Metrology Budgets (Point & 95% CI)` tables in `cal72_analyzer_ui.rs` so resizing vertical columns in one table no longer resizes the adjacent table.
  - Increased the initial first-column widths (`160 px` for Forecast Horizons and `310 px` for Metrology Budgets) so row labels fit cleanly on a single line.

## [0.6.99] - 2026-12-24

### Changed
- **Datron 4708 / 4808 Alternate 5790A ACV Protocol (`pandora-core`)**:
  - Replaced both the `"5790A ACV"` and `"5790A Granular ACV"` built-in test point matrices for Datron 4708 / 4808 with the updated 1,069-point envelope-verified protocol (`R2` `1 mV` through `R8` `1000 V`, `10 Hz .. 1 MHz`, locked Fluke 5790A ranges `2.2 mV .. 1000 V`) via `pandora_core::protocol::datron_5790a_acv_points()`.

### Fixed
- **AC Flatness 2D Surface & PDF Export Across Multiple Runs (`pandora-core`, `pandora-gui`)**:
  - Updated `write_ac_flatness_pdf_report` (both Page 1 Deviation vs Frequency and Page 2 2D Interpolated Surface) and the live GUI 2D Flatness chart in `Pandora-Datron` and `Pandora-57xx` to span all measured records from past runs and reruns rather than clamping to the last sweep's configured `Start..Stop` amplitude and frequency bounds.
  - Grouped Page 1 amplitude traces by canonical programmed amplitude instead of `amp_index` so reruns with different amplitude lists never cross-connect.
- **2-Wire Local Sense (`S0=`) for DCV Verification & Flatness (`pandora-core`)**:
  - Enforced 2-wire Local Sense (`S0=`, `remote_sense = false`) across all Datron 4708 / 4808 DCV verification ranges (`R1..R8`), editable/custom DCV verification points, and Datron DCV flatness/linearity sweeps (matching Fluke 57xx `EXTSENSE OFF` DCV behavior).
- **2-Wire Wiring Map for ACV & DCV Tests (`pandora-core`, `pandora-gui`)**:
  - Updated Datron 4708 / 4808 verification and autocal wiring gates (`engine.rs`) and `infer_datron_diagram_setup` (`modals.rs`) so ACV, DCV, and 2W Ohms display the 2-wire local-sense wiring diagram (`OUTPUT HI/LO + GUARD`, `SENSE HI/LO` open) rather than 4-wire Kelvin resistance wiring.
  - Updated Fluke 57xx `required_dmm_wiring_group` so ACV tests always display 2-wire voltage wiring (`DmmVoltageLeads` for `<= 200 V pk`, `DmmHighVoltage2WireLeads` for `> 200 V pk`) when starting tests, regardless of active multi-wire harness selection.

## [0.6.98] - 2026-12-24

### Added
- **Keithley Model 2001 7½-Digit Reference DMM & Model 1801 Nanovolt Preamp Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 / SCPI-1991.0 driver (`pandora_instruments::keithley2001`) covering DCV, ACV, 2W/4W Ohms (with offset-compensated ohms up to `20 kΩ`), DCI, and ACI with input protection ceilings (`±1100 V` peak DCV, `750 V rms` / `2×10^7 V·Hz` ACV, `2 A` fused current), `0.01..=10.0` NPLC, `3½`–`7½` digit resolution, idle-gated autozero, `*OPT?` decoding, `*TST?` self-test, and safe `1000 V` DCV parking.
  - Added **Keithley Model 1801 Nanovolt Preamp** option support (`20 µV`, `200 µV`, `2 mV` DCV; `500 µV` low-frequency ACV; `2 mΩ`–`200 Ω` 4W Ohms; `Slow`/`Medium`/`Fast` preamp filter; and WriteGate-protected 1801 zero/gain/save/lock adjustment routines following BIPM/GUM adjustment vs. calibration terminology).
  - Enforced strict **B-series firmware gating** (`*IDN?` main firmware beginning with `'B'`) in both the driver and UI: Keithley 2001 units reporting A-series firmware automatically lock out all Model 1801 preamp controls and adjustment commands.
  - Added printed Keithley Model 2001 (`24 Hours`, `90 Days`, `1 Year`) and Model 1801 Nanovolt Preamp accuracy specification tables wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Keithley2001`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimKeithley2001State` simulator profiles (`keithley2001` B-firmware with 1801 preamp and `keithley2001_afw` A-firmware), GPIB bus scanner identification (`GpibScannedKind::Keithley2001`), non-disruptive configuration probe (`InstrumentProbeKind::Keithley2001`), and **Primary Reference DMM (`HP 3458A` / `Datron 1281` / `Keithley 2001`)** + **Keithley 2001 & Model 1801 Preamp Controls** across `Pandora-57xx` and `Pandora-Datron`.

## [0.6.97] - 2026-12-24

### Added
- **Datron / Wavetek 1281 8½-Digit Reference DMM Support (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added standalone IEEE-488.2 driver (`pandora_instruments::datron1281`) covering DCV, ACV, 2W/4W Ohms, True-Ohms (`TRUE_OHMS`), Low-Current/High-Voltage Ohms, DCI, and ACI with input protection enforcement (`±1000 V` DCV, `1000 V rms` / `2×10^7 V·Hz` ACV, `1 A` fused current), option decoding (`*OPT?` Options 10/20/30/40), resolution control (`RESL4`–`RESL8`), guard switching (`INT_GRD`/`EXT_GRD`), SelfCorr control (`SELFCORR ON/OFF`), self-test (`*TST?`), and safe `1000 V` DCV parking.
  - Added full **High-Resolution ACV** support (`RESL6` 6½-digit, `FAST_OFF`, selectable `ACCP`/`DCCP` coupling, and selectable `FILT100`/`FILT40`/`FILT10`/`FILT1` or frequency-adaptive analog bandwidth filtering) and **Rear-Input / Dual-Channel Ratio** switching (`INPUT FRONT`, `INPUT CH_A`, `INPUT CH_B`, `INPUT DIV_B` [A/B], `INPUT SUB_B` [A-B], `INPUT DEVTN` [(A-B)/B], and `INPUT OFF`).
  - Added printed Datron 1281 accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`) wired into the **Test Points Uncertainty Editor** and **Uncertainty Calculation PDF Report** (`ReferenceInstrumentKind::Datron1281`), plus embedded offline reference documentation (`all_reference_docs()`).
  - Added deterministic `SimDatron1281State` simulator support, GPIB bus scanner identification (`GpibScannedKind::Datron1281`), non-disruptive configuration probe (`InstrumentProbeKind::Datron1281`), and **Primary Reference DMM (`HP 3458A` / `Datron 1281`)** + **Datron 1281 Advanced Controls** in Bench Connection, Linearity, and AC Flatness panels across both `Pandora-57xx` and `Pandora-Datron`.

## [0.6.96] - 2026-12-24

### Fixed
- **SICL/LAN Callback Handle Registration Race (`pandora-transport`)**:
  - Pre-register the callback handle in the isolated `0x0607ae` `SiclLanCallbackServer` handle map *before* issuing `LAN_SET_CALLBACK` (with rollback to the previous entry on RPC or SICL error), ensuring that an immediate SRQ or INTR callback arriving while the `LAN_SET_CALLBACK` reply is still in flight always resolves `lid = Some(session_lid)` rather than `None`.
  - Added a deterministic regression test verifying early-callback `lid` resolution and handle rollback on rejected `LAN_SET_CALLBACK` registrations.

## [0.6.95] - 2026-12-24

### Fixed
- **Full-Message HP 3458A Error Classification (`pandora-core`, `pandora-instruments`)**:
  - Removed all numeric error-code-based classification and decision branches in HP 3458A error handling (`pandora_core::cal72_monitor::classify_hp3458a_error`, `Hp3458aErrorSummary::format_findings`, and `pandora_instruments::hp3458a::operations`).
  - All A3 ADC fault, A5 NVRAM/CalRAM checksum warning, A2 AC flatness/board warning, and non-fatal parameter-error decisions are now made strictly from the full `ERRSTR?` explanatory message text rather than generic/overloaded error code numbers. Bare numeric error codes without explanatory text no longer trigger hardware fault classifications.
  - Updated `U180HealthVerdict::CriticalHardwareFault` badge text from `"A3 FAULT (114/205)"` to `"A3 FAULT"`, matching the Web Console.

## [0.6.94] - 2026-12-24

### Fixed
- **Printed Manufacturer Specification Tables (`pandora-core`, `pandora-instruments`)**:
  - **Datron 4708 & 4808 (`pandora_core::datron_specs`)**: Replaced formula-derived AC voltage and AC current limits and approximate DC/resistance values with exact printed Section 6 specification tables for both models across DCV, ACV, DCI, ACI, and 4W/2W Resistance using the documented `2 × range` full-scale convention (`ppm of output + ppm of FS + floor`), plus a dedicated `lookup_datron_cal_uncertainty` helper for absolute uncertainty budgets.
  - **Fluke 5700A, 5700A-EP, 5720A & 5730A (`pandora_core::fluke57xx_specs`, `manual_specs`)**: Replaced single-constant model multipliers and derived 24-hour/1-year factors with complete printed manufacturer specification tables for Fluke 5700A/5700A-EP, 5720A Series II, and 5730A across DCV, ACV, Resistance, DCI, and ACI (both `95%` and `99%` confidence levels). Uses `95%` Relative-to-Standards limits for short-term (`<= 24h`) intervals and `95%` Absolute limits for `90d` / `1y` / `2y` intervals by default.
  - **Keithley Model 2002 (`pandora_instruments::keithley2002::specs`)**: Fixed Normal Mode RMS AC voltage range-floor terms on the `200 mV` and `2 V` ranges (`100 Hz`–`100 kHz`: `0.01%` = `100 ppm` of range) to match the printed Appendix A specification table.

### Added
- **Test Points Uncertainty Editor & Detailed Uncertainty Calculation PDF Report (`pandora-core`, `pandora-gui`)**:
  - Added `pandora_core::uncertainty_budget` supporting per-point uncertainty recalculation across Fluke 5700A/5700A-EP/5720A/5730A, Datron 4708/4808, HP 3458A, Fluke 5790A/B, and Keithley 2002, with configurable confidence level (`95%` default / `99%`), global and per-point source/reference overrides, external shunt/divider contributors, and named additional contributors (`ppm of value + ppm of range + floor SI` with coverage divisor, RSS-combined into TUR).
  - Added the **Test Points Uncertainty Editor** view inside `Test Points Editor` and an **Export Uncertainty Calculation PDF** action (`write_uncertainty_budget_pdf_report`) generating a multi-page Landscape A4 vector PDF listing every printed specification component, override, additional contributor, RSS formula, and TUR for manual review.

## [0.6.93] - 2026-12-23

### Added
- **Non-Disruptive Instrument Configuration Test / Validate & Front-Panel Display Labeling (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - **Capability-Gated Instrument Probe (`pandora_instruments::probe`)**: Added a strictly `WriteGateMode::ReadOnly` configuration validation engine (`validate_instrument_endpoint`, `write_display_label`, `restore_display_normal`, `restore_endpoint_display`) that verifies link health, model ID, serial number (where reported), firmware revision, and last calibration date without ever enabling outputs or altering calibration state.
  - **Documented Per-Driver Protocol Support**: Uses each instrument family's documented native/SCPI queries (`*IDN?` + `CAL_DATE? CAL` on Fluke 5700A/5720A/5730A; `*IDN?` + `CAL_DATE? AC, ACTIVE` on Fluke 5790A/5790B; `V3=` + `X8=` with R2D2 framing and `STB` fallback on Datron 4708/4808; `ID?` + `REV?` + `CALSTR?` on HP 3458A; `*IDN?` + `:CAL:PROT:DATE?` on Keithley 2002/2400; `U0X` on Keithley 237), with clean fallback behavior when optional queries are unavailable.
  - **Front-Panel Display Label & Persistent "Keep Display Name" Option**: Added sanitized front-panel display label writes (`DISP MSG,'<label>'` / `DISP ON` on HP 3458A; `:DISP:WIND1:TEXT:DATA` / `:DISP:WIND1:TEXT:STAT ON|OFF` on Keithley SCPI instruments) gated behind explicit per-driver capability flags, plus a persisted `keep_display_name` option (`RunConfiguration::keep_display_name` and `Cal72SlotConfig::keep_display_name`) that keeps the instrument's configured display name active while connected/monitoring and cleanly restores normal display (`DISP ON`) on Stop, Disconnect, or Local Release.
  - **Desktop GUI, Web Console & CLI Integration**: Added inline **Test / Validate**, **Identify on Display**, **Restore Display**, and **Keep display name** controls with live validation badges across `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A` (Desktop GUI Bench Connection & 3458A slot cards, Web Console `/api/bench/validate` & `/api/bench/restore-display`, and CLI `--validate [--identify-display]`).

## [0.6.92] - 2026-12-23

### Added
- **Web Console Host-App Control & Workspace Parity (`pandora-gui`)**:
  - **1. Bench Connection & Instrument Configuration (`/api/bench/config`, `/api/bench/precheck`, `/api/bench/scan-visa`)**: Added full interactive instrument setup cards in the Web Console for the Source Calibrator (Fluke 5700A/5720A/5730A or Datron 4708/4808 + installed options), HP 3458A Reference DMM (enable, Option 002), and Fluke 5790A/5790B AC Measurement Standard (enable, model), with per-instrument User Tags, full transport backend configuration (Host VISA, Prologix Ethernet/USB, VXI-11 LAN, Simulated Bench, LXI Raw TCP, LXI VXI-11), Host VISA discovery, and Bench Precheck reporting.
  - **Lab Configuration Modal (`/api/lab-config`)**: Added topbar and sidebar `Lab Config` controls exposing laboratory identity (name, operator, location, facility notes), environmental sensor topology (Disabled, Manual Ambient Fallback, Combined THP TCP/HTTP, Separate Channels), manual T/RH/P fallback values, and opt-in outdoor weather toggle with bidirectional host sync.
  - **2. Calibration Settings Control Bar & Function Suites**: Added host-parity Basic Calibration and Extended Calibration mode cards, dedicated `Start Basic Calibration` and `Start Extended Calibration` action buttons, Function Suite quick-select presets (`All Available`, `DCV + OHM`, `DC Only`, `AC Only`, `Ohms Only`, `Current Only`, `Clear`), Spec Interval (`24h`/`90d`/`1yr`), 3458A Reference Tier, `OCOMP` mode, and Current Post selection.
  - **5. Adjustments Workspace (`/api/adjustments/unlock`)**: Added the password-locked Instrument Adjustments page with constant-time unlock/lock verification, 3 NVM adjustment mode selectors, backup & write-readiness status, certified external artifact inputs (`732B +10 V/-10 V`, `742A 10 kOhm/1 Ohm`), and strict HTTP `403` enforcement when adjustments are locked.
  - **8. Service & Backups Workspace (`/api/service/backup-calibrator`, `/api/service/backup-meter`, `/api/service/reset-range-constants`, `/api/service/manual-query`)**: Added SHA-256 Calibrator EEPROM/Store backup, HP 3458A `CAL?` + optional 2 KB `U132` NVRAM dump, unlock-gated `FORMAT RNG` reset, and a read-only SCPI/GPIB diagnostic query console.
  - **Enhanced Top Instrument Status Bezels**: Upgraded the Web Console top instrument status deck to display full host-app telemetry including calibrator front-panel annunciator tiles (`SENSE`, `GUARD`, `CUR POST`, `BOOST 5725A`, `CAL SW` / Datron `FUNCTION`, `SENSE`, `GUARD`, `CAL KEY`, `OUTPUT`), active range lock state, live uncertainty, cal temp/fault status, HP 3458A range/temp/Opt 002/certainty, and a dedicated 3rd bezel card for Fluke 5790A/B when enabled or online.

## [0.6.91] - 2026-12-23

### Fixed
- **High-Voltage (>100 V) Interlock Unit Conversion & Case-Sensitive SI Prefix Handling (`pandora-transport`)**:
  - Closed a critical high-voltage interlock bypass in `WriteGate` (`commands_high_voltage`, `smu_commands_high_voltage`, and `check_3458a_input_envelope`) where voltage values written with millivolt/microvolt/nanovolt prefixes (e.g. `OUT 100500 mV, 0 HZ`, `OUT 500000mV`, `OUT 200000000 uV`) skipped conversion to volts and bypassed the `> 100 V` interlock in locked guard modes.
  - Enforced strict case-sensitive SI engineering prefix scaling across `OUT`, `CAL_RNG`, `LIMIT`, and SMU `:SOUR:VOLT` guard checks: lowercase `m` (`mV`, `mA`, `mOHM`) scales by `1e-3` (milli), while uppercase `M` (`MV`, `MA`, `MOHM`, `MHZ`) scales by `1e6` (Mega) and is never silently interpreted as milli.
- **Canonical Exponent Notation for Output Programming Commands (`pandora-instruments`)**:
  - Updated `format_out` and Fluke 57xx `CAL_RNG` command formatting to normalize values to base SI units (`V`, `A`, `OHM`, `HZ`) using canonical IEEE 488.2 NR3 exponent notation (`format_nr3`, e.g. `OUT 2.20000000E-01 V, 1.000000E+03 HZ`) instead of engineering-prefix unit shortcuts.

## [0.6.90] - 2026-12-23

### Changed
- **Calibration Data Vault & Transport Cleanup (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Replaced internal calibrator lookup tables with documented-manual behavior and clean synthetic simulator constants; Calibration Data Vault archive diffs compare Active EEPROM against the instrument's `PREVIOUS` bank or another saved `.cal5700.json` archive.
  - Simplified write-gate checks to rely on strict documented command allowlists without listing non-user service commands.

## [0.6.89] - 2026-12-23

### Removed
- **Non-User Service Constant-Restore Path (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Removed non-user constant-write service commands, session guards, simulator handlers, transport write-gate entries, engine/vault restore workflows, GUI restore controls, tests, and documentation references.
  - Preserved read-only Calibration Data Vault SHA-256 backups (`CAL_CLST? CAL` / `PREV`, `CAL_SLST? CAL`), active-vs-previous constant comparisons, and documented `FORMAT RNG` range-multiplier reset.

## [0.6.88] - 2026-12-23

### Added
- **Opt-In E5810A VXI-11 Extensions & Capability Provenance (`pandora-transport`)**:
  - Added the opt-in `E5810AVxi11` wrapper (`E5810AVxi11Interface` / `E5810AVxi11Device` in `e5810a`) over `Vxi11Session::device_docmd` and `Vxi11InterfaceSession::device_docmd`, keeping portable VXI-11 sessions strictly standards-compliant while exposing E5810A-specific `device_docmd` extensions: packed board bus-status selector `9` (`0x20001[9]` -> `E5810APackedBusStatus`), device address and session introspection (`0x05`–`0x09`, `0x0f`, `0x10`), transfer hints (`0x0c`), GPIB buffer sizing (`0x13`), SRQ state servicing (`0x2000e`), and IFC pulsing (`0x2000f`).
  - Added a structured gateway capability provenance table (`E5810A_A01_10_CAPABILITIES`, `CapabilityEvidence`, `SessionKind`, `CapabilityBackend`, `lookup_e5810a_capability`, `e5810a_capabilities_with_evidence`) distinguishing standard VXI-11 operations, VXI-forwarded E5810A extensions, VXI-wrapper-blocked SICL/LAN capabilities, and degraded/unqualified abort behavior.
- **Isolated SICL/LAN (`0x0607ac`) RPC Backend (`pandora-transport`)**:
  - Added `SiclLanSession` (`sicl_lan`) and `TransportError::SiclLan` on dedicated TCP connections and isolated `0x0607ae` client callback servers (completely separate from VXI-11 `0x0607af`/`0x0607b1` links), implementing `LAN_CONNECT` (9-word `SiclLanConnectInfo` reply), `LAN_NULL`, `LAN_WRITE`, `LAN_READ`, `LAN_READSTB`, `LAN_TRIGGER`, `LAN_CLEAR`, `LAN_REMOTE`, `LAN_LOCAL`, `LAN_LOCK`, `LAN_UNLOCK`, `LAN_SET_CALLBACK` (SRQ/INTR), `LAN_SET_INTR_COND`, `LAN_DOCMD`, `LAN_ABORT` (`0x0607ad`), and `LAN_DISCONNECT`.
  - Added typed SICL/LAN-only GPIB `LAN_DOCMD` helpers for parallel poll (`0x20005`, `0x20006`, `0x2000b`), GPIB local lockout (`0x20008`), and GPIB T1 delay read/set (`0x2000c`, `0x2000d`, with `E5810AT1Setting` and `model_e5810a_t1_quantization` tracking requested vs quantized 30.3 ns hardware tick readback without drift).
  - Added typed external RS-232 serial port (`COM1` / `COM1,488`) `LAN_DOCMD` controls and read-only status snapshots (`0x40000`–`0x40008`, `SerialStatusSnapshot`, baud/parity/stop-bits/data-bits/flow-control, modem input/output lines, input/output END modes, and break signaling) while excluding mutating buffer-clear and console-diagnostic selectors from passive status queries.

## [0.6.87] - 2026-12-23

### Added
- **VXI-11 Connection Pooling, Secondary GPIB Addressing (SAD), & VXI-11.2 Interface Procedures (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added `Vxi11ConnectionPool` (integrated into `TransportHub` with `MAX_VXI11_CONNECTIONS_PER_HOST = 8`, hard-capped at `VXI11_MAX_POOL_LIMIT = 15`) to multiplex VXI-11 device and interface links over bounded TCP core connections with connection-generation tracking and stale-link invalidation on stream replacement.
  - Added optional secondary GPIB addressing (`sad: Option<u8>`) to `EndpointConfig::Vxi11Lan`, `PhysicalEndpointKey::Vxi11Lan`, CLI `vxi11:<HOST>[:INTF][:PAD[:SAD]]` parsing, MCP endpoint parsing, and GUI `EndpointFormState`, with `normalize_gpib_sad`, `validate_gpib_address` (`0..=30` PAD, `0..=30` or `96..=126` SAD), `format_vxi11_device_name`, and `check_gpib_target_vs_controller`.
  - Added typed `Vxi11ErrorCode` mapping standard VXI-11 error codes (`0` through `29`) while preserving unknown raw codes via `TransportError::Vxi11`, explicit `Vxi11IoOptions` (binary-safe defaults and optional LF termination), `Vxi11MaxRecvPolicy`, `Vxi11AbortCapability`, `Vxi11TimeoutSpec` / `compute_vxi11_timeout`, `Vxi11PartialRead`, and `Vxi11PartialWrite`.
  - Implemented remaining standard VXI-11 core/abort/interrupt RPC procedures on `Vxi11Session`: `NULL` (`ping_null`), `device_trigger`, `device_remote`, `device_lock`, `device_unlock`, `device_abort` (`0x0607b0`), `create_intr_chan`, `destroy_intr_chan`, `device_enable_srq`, and a non-blocking client-side SRQ callback listener (`0x0607b1` proc 30) with fixed-size opaque handles (`Vxi11SrqNotification`).
  - Added `Vxi11InterfaceSession` (`TransportHub::open_vxi11_interface_session`) implementing typed VXI-11.2 Table B.1 GPIB interface `device_docmd` procedures (`send_command` `0x20000`, `bus_status` `0x20001` selectors 1–8, `set_atn` `0x20002`, `set_ren` `0x20003`, `pass_control` `0x20004`, `set_bus_address` `0x2000a`, `ifc` `0x20010`) and NDAC-based GPIB listener discovery (`discover_listeners_ndac`).

### Fixed
- **VXI-11 ONC-RPC Wire Conformity & Error Recovery (`pandora-transport`)**:
  - Updated ONC-RPC reply parsing (`parse_rpc_reply`) to dynamically parse variable-length reply verifiers (`verf_len` with 4-byte XDR padding) and bounded multi-fragment TCP records instead of assuming a fixed 24-byte header offset.
  - Updated `create_link` `maxRecvSize` validation (`validate_max_recv_size`) to report/enforce nonconforming `< 1024` server advertisements per VXI-11 B.6.3 instead of silently clamping upward and exceeding the server's receive buffer.
  - Honored actual server-reported byte counts in `device_write` (recording `Vxi11PartialWrite` on partial/failed writes without blind replay) and preserved already-received bytes in `Vxi11PartialRead` when `device_read` times out or errors mid-message.
  - Replaced silent automatic `DEVICE_CLEAR` calls inside write/read/STB timeout paths with explicit connection invalidation and replacement on ambiguous RPC socket timeouts, and removed the hardcoded `"3458"` target-name substring heuristic in favor of explicit `Vxi11IoOptions`.

## [0.6.86] - 2026-12-23

### Fixed
- **Fluke 5700A / 5720A / 5730A Command & Safety Conformity (`pandora-instruments`)**:
  - Updated `parse_and_normalize_uncert` to reject negative `UNCERT?` first fields (e.g. `-1.0`, indicating no specification) and non-finite values instead of taking `abs()` and reporting `1 ppm` or `1 V`.
  - Tightened `Fluke5700Driver::begin_range_cal_with_post` (`CAL_RNG`) to accept only documented unit tokens (rejecting `OHMS` and `GOHM`), validate range-token unit compatibility, and enforce the documented 45% to 95% full-scale magnitude window on voltage and current ranges before any bus I/O.
  - Updated `validate_3458a_safe_output` and `validate_output_for_mode` to convert `DBM` outputs (into 50 Ω) to equivalent RMS voltage and enforce the full HP 3458A RMS, peak, V·Hz, HV-bandwidth, and 1100 V extended-mode limits, and to reject unrecognized output units.
  - Updated Fluke 5730A `CAL_SECURE OFF` formatting to always quote the passcode string (including digits-only passcodes) per the 5730A Operators Manual.
  - Replaced naive `name,value` line parsing for `CAL_SLST?` with a structured parser (`parse_cal_slst` / `read_cal_shift_list`) that validates the count line, range header lines, and 7-float shift rows.
- **Fluke 5790A / 5790B Command Conformity & Input Protection (`pandora-instruments`, `pandora-transport`, `pandora-core`)**:
  - Updated `Fluke5790ADriver::identify` to recognize 5790B wideband option tokens (`WBEX`, `WBAF`) alongside `WBND` in `*OPT?` replies, and to switch any non-1000 V input (including 5790B `AUX`, `SHUNT`, and `WBND`) to `INPUT INPUT2; RANGE 1000` on connect before any source is energized.
  - Replaced invalid `TRIG?` query syntax with `TRIG` (and `HIRES ON`) in generated 5790A/5790B adjustment plans (`pandora-core`).
  - Added `ABORT` to the transport write-gate allowlists and 5790A simulator, tightened the 5790A simulator to require two parameters on `CAL_DATE?` and `ACTIVE|STORED|CONSTS` on `CAL_RPT?`, and updated embedded 5790A/5790B service/operation docs to match.

## [0.6.85] - 2026-12-23

### Fixed
- **Bit-Exact JSON Floating-Point Roundtrip (`Cargo.toml`, `pandora-core`)**:
  - Enabled the `float_roundtrip` feature on workspace `serde_json` so loading and re-saving measurement datasets, journals, and upgraded records (`--upgrade-records`) preserves every stored IEEE-754 `f64` value bit-for-bit without 1-ULP drift.
- **Datron Campaign Skipped-Point Logging & Summary Counts (`pandora-core`)**:
  - Logged an explicit `Warn` line naming each skipped verification point in Datron 4708/4808 campaigns (HV safety lock, external-standard envelope, skipped lead setup, or below 5790A minimum measurable voltage) and updated the completion summary to report measured and skipped counts separately.
- **Bus & Activity Error Logging on Transport Disconnects (`pandora-transport`, `pandora-core`)**:
  - Emitted `BusDirection::Error` events on all non-timeout I/O failures (including peer disconnects before reply) across `PrologixSession` and `Vxi11Session` (`write`, `read_bytes_to_eoi`, `read_stb`, `go_local`) as well as failed manual bus session opens, and logged a warning to the activity log whenever a manual bus command fails.
- **Prologix Definite-Length Binary Block Framing (`pandora-transport`)**:
  - Added IEEE 488.2 definite-length binary block header parsing (`#<d><len><data>`) in `PrologixSession::read_until_eot_into` so embedded `0x04` bytes inside the declared payload length do not prematurely trigger the Prologix `++eot_char 4` terminator, and truncated blocks return an error rather than `Ok`.
- **VXI-11 `maxRecvSize` Below 1024 Bytes & Bounded RPC Socket Timeouts (`pandora-transport`)**:
  - Honoured server-advertised `maxRecvSize` values below 1024 bytes in `Vxi11Session` (falling back to 1024 only when a server advertises `0`) so `device_write` chunks stay within the server's declared receive limit.
  - Reduced the extra RPC socket timeout margin in `rpc_socket_timeout` from a fixed 2 s to `min(timeout / 10, 50 ms)` (and avoided blocking on `reconnect_link` after raw socket timeouts against silent servers) so silent VXI-11 servers time out promptly near the caller's bound.

## [0.6.84] - 2026-12-23

### Fixed
- **Exact Student-t & Chi-Squared Quantiles Across Integer and Fractional Degrees of Freedom (`pandora-core`)**:
  - Replaced linear table interpolation in `student_t_crit_95` and `student_t_crit_99` with an exact regularized incomplete-beta inversion (`student_t_quantile_two_sided`) so coverage factors for any real degrees of freedom `>= 1.0` (including fractional Welch-Satterthwaite DOF such as `1.5` and `2.5`) match exact Student-t quantiles without understating.
  - Replaced the coarse bucketed lookup table in `datalogger::student_t_95_factor` with `student_t_crit_95(dof as f64)` so Datalogger 95% expanded uncertainties match JCGM 100:2008 Table G.2 across all sample counts.
  - Added exact regularized incomplete-gamma chi-squared quantiles (`chi2_quantile`) for variance and Allan deviation confidence bounds.
- **Datalogger Significant-Digit Preservation (`pandora-core`)**:
  - Updated `format_datalog_sample_pipe_line` to format sub-unit and very large magnitudes in 11-significant-digit scientific notation (`{:.10e}`) while keeping fixed 10-decimal formatting in `[1.0, 1e12)`, preserving at least 9 significant digits at every magnitude for 8.5-digit meter logs.
- **Conformance Grade and Guard-Banded Verdict Alignment (`pandora-core`)**:
  - Updated `RangePointResult::stage_grade_by_total_uncert` so any point whose deviation exceeds the specification limit (`|err| > spec_ppm`) never receives an in-limit grade (`Good`, `Pass`, or `Weak`), regardless of measurement uncertainty magnitude.
  - Updated `RangePointResult::stage_verdict` for `U >= T` to follow ILAC-G8:09/2019 §4.2 with guard band `w = U`: deviations in `(T, T + U]` are reported as `ConditionalFail` (`FAIL*`) rather than unconditional `Fail`.
- **Uncertainty Chart Consistency With Conformance Verdict (`pandora-core`)**:
  - Updated `compute_point_gum_mc` to use the same outlier-free sample centre (`effective_mean_ppm` / `outlier_free_mean`), outlier-free Type A repeatability (`outlier_free_stdev_ppm`, `effective_clean_count`), and `k95 = max(t_95(nu_eff), 2.0)` coverage factor as the conformance verdict.
  - Removed the fallback that substituted the UUT specification (`spec_ppm`) as Type B reference uncertainty when `ref_uncert_ppm` is absent; missing reference uncertainty now computes Type A only and sets `GumMcDistribution::ref_uncert_missing = true`.
- **3458A Drift Regression Small-Sample DOF & Allan Deviation Confidence Bounds (`pandora-core`)**:
  - Fixed `fit_univariate_ols_with_ci95` (`n = 3`, `df = 1`) and `fit_bivariate_time_temp_full` (`n = 4`, `df = 1`) in `cal72_monitor` so small-sample degrees of freedom clamp to `1.0` instead of `2.0`, eliminating the 66% confidence-interval understatement at `df = 1`.
  - Replaced the Wilson-Hilferty approximation in `cal72_analyzer::allan_ci95_bounds` with exact chi-squared quantiles and added NIST SP 1065 §5.6 / Table 5 power-law noise-regime identification (`White FM`, `Flicker FM`, `Random Walk FM`) so overlapping Allan deviation EDF and 95% confidence bounds reflect the observed noise type.

## [0.6.83] - 2026-12-23

### Fixed
- **Bounded In-Memory Retention for Long-Running 3458A Sessions (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added bounded in-memory ring buffers for `BusMonitor::recent` (`MAX_IN_MEMORY_BUS_EVENTS = 8_192`), `SharedWebSnapshot` / `Cal5700App` / `McpTrackedState` `bus_events` (`8_192`) and `activity_log` (`4_096`) while preserving lossless full history in the rotating on-disk flight log, bus journal, and activity log files.
  - Bounded `Cal72MonitorWorker` in-memory per-slot history (`4_096` samples while retaining the initial baseline at index 0), compacted older historical 253-constant maps in RAM beyond the newest 64 cycles (full snapshots remain on disk in `.dsv` and CSV logs), and stopped forcing full 253-constant dumps on passive read-only simulated polls after baseline.
- **PPA Web Server Connection Resets Under Rapid & Concurrent Polling (`pandora-gui`)**:
  - Switched accepted `TcpStream` connections in `ppa_web::handle_http_connection` back to blocking mode (`set_nonblocking(false)`) with `set_nodelay(true)` before reading HTTP headers so accepted sockets inherited from the non-blocking `TcpListener` wait for request bytes instead of returning `WouldBlock` and closing with TCP RST.
  - Increased `PpaWebServer` connection headroom (with loopback reserve), returned clean `503 Service Unavailable` JSON instead of silently dropping over-capacity sockets, reduced accept-loop idle sleep to `5 ms`, and added graceful write-half shutdown after flushing responses.
- **MCP Stdio Framing Hardening Against Malformed & Oversized Frames (`pandora-core`)**:
  - Enforced `MAX_MCP_FRAME_BYTES` (4 MiB) and bounded header/line readers (`read_bounded_line`) in `mcp.rs`, reading `Content-Length` bodies via `reader.take(len)` without pre-allocating arbitrary sizes so oversized `Content-Length` headers (such as 4 GB or `usize::MAX`) cannot trigger OOM or capacity-overflow panics.
  - Updated `serve_mcp_stdio_with` and `handle_jsonrpc_value` to reject malformed UTF-8, invalid JSON, deeply nested JSON (e.g. 100,000 nesting levels), truncated frames, and non-object JSON-RPC requests with structured `-32700` / `-32600` JSON-RPC error responses and continue serving subsequent requests cleanly.
- **Complete Web Console Support for All Campaign Operator Prompts (`pandora-gui`)**:
  - Added interactive Web Console gate cards in `web_ui.html` for `ProtocolStepGate`, `ConfirmHighVoltage` (with Fluke 57xx / Datron HV lead safety warnings and standby confirmation badges), `DiagnosticFaultHalt` (`DIAG CONT` / `DIAG ABORT`), and a generic fallback card so campaigns started from the web page never stall on an unrendered prompt.
  - Synchronized `allow_hv_above_100v` in `web_server::POST /api/gate/resolve` when a `ConfirmHighVoltage` gate is resolved with `proceed`.

## [0.6.82] - 2026-12-23

### Fixed
- **Skipped and Faulted Points Recorded Without Zero Readings, Deviations, or Grades (`pandora-core`, `pandora-gui`)**:
  - Added `RangePointResult::is_skipped()` and `RangePointResult::skip_reason_text()` and populated `skipped_reason` on `dont_stop_on_faults` unmeasured fault placeholders so skipped and faulted-without-reading points are handled uniformly across all exports and views.
  - Updated `export_results_csv` so skipped and faulted points leave `uut_output`, `measured_freq_hz`, `as_found_std_reading`, `as_found_deviation`, `as_found_rel_dev_ppm`, `as_found_median_ppm`, `as_found_dmm_uncert_ppm`, `as_found_total_uncert_ppm`, `ref_dmm_uncert_ppm`, `tur`, `as_found_pct_total_uncert`, `as_found_grade`, `applied_adjustment`, and all `as_returned_*` columns empty while retaining `SKIP` verdicts and `skipped_reason`.
  - Updated the Desktop Results table (`panels::results`), Plots detail view (`panels::plots`), TUI runner (`tui_runner`), and Web Console Results table (`web_ui.html`) so skipped points display `—` for readings, deviations, uncertainties, and `% Spec`, show a `SKIP` verdict with their skip reason (adding `Verdict` and `Reason / Notes` columns to the Web Results table), and are tallied separately as `Skipped` rather than `Good`.
- **Certificate Summary Counts and Per-Point Blocks for Skipped Points (`pandora-core`)**:
  - Updated `generate_stage_pdf_report_inner` (`compute_stage_summary_counts` / `format_stage_summary_line`) to exclude skipped points from `Points:` and grade (`Good`/`Pass`/`Weak`/`Fail`/`Bad`) tallies and report `Skipped: N` separately.
  - Updated PDF per-point sample scatter pages and attached `CAL_CHK` verification tables so skipped points render `SKIPPED (no reading)` and their skip reason instead of printing `UUT: 0 | Std: 0 (+0.00 ppm)` or plotting a zero-deviation line.

## [0.6.81] - 2026-12-23

### Fixed
- **PPA Sweep Fault Handling for Malformed, Non-Finite, and Overload Replies (`pandora-core`, `pandora-instruments`, `pandora-gui`)**:
  - Removed silent fallback values (`(level, 0.0, false)` / `0.0`) when parsing SMU and Delta-Mode detector replies during live sweeps in `vi_tracer`; malformed replies, unprintable control characters, `NaN`/`inf`, and IEEE-488/SCPI overload sentinels (`>= 9.9e36`, e.g. `9.91E+37`) now emit `ViTracerEvent::Error`, abort the sweep cleanly with outputs forced OFF, return non-zero CLI exit status, and never store fabricated or overload values as measurements.
  - Prevented overload sentinels in the Keithley 2400 `:READ?` status word from saturating to `u64::MAX` and falsely flagging `compliance_hit`.
  - Preserved the fault reason in the PPA web/runtime `status_banner` when a sweep aborts due to a measurement error.
- **Instrument Reply Parser Validation (`pandora-instruments`)**:
  - Hardened `DeltaDetectorKind::parse_voltage_reply`, `keithley237::parse_g5_reading`, `SmuProtocol::parse_keithley2400_read`, `SmuProtocol::parse_keithley26xx_iv`, and `SmuProtocol::parse_single_scpi_reading` to reject overload markers (`9.9E37`, `9.91E+37`), non-finite floats (`NaN`, `inf`, `1e999`), incomplete scientific exponents (e.g. `1.0E`), and unprintable control characters.
  - Updated `units::parse_out` and `Fluke5790ADriver::measure_settled` to return parse errors on malformed, negative, non-finite, or overload frequency/value fields instead of silently substituting `0.0 Hz`.
- **Non-Finite Value Handling in SunCAL YAML Export (`pandora-core`)**:
  - Updated `format_yaml_sci` and datalogger `fmt_signed_sci` to emit YAML 1.1/1.2 canonical non-finite literals (`.nan`, `.inf`, `-.inf`) instead of writing `0.000000000000e+00`.
  - Updated `export_suncal_yaml_stage` and `export_linearity_suncal_yaml` to refuse exporting SunCAL YAML files when measurement inputs contain non-finite (`NaN`/`Inf`) values.

## [0.6.80] - 2026-12-23

### Fixed
- **HP/Agilent 3458A 4-Wire Resistance on 10 MΩ+ Ranges (`pandora-instruments`)**:
  - Removed the silent downgrade of `CalFunction::Resistance4W` to 2-wire `OHM` at `>= 10 MΩ` in `Hp3458ADriver::configure_measurement_with_freq`, so four-wire resistance requests always emit `OHMF <range>` (e.g., `OHMF 10000000` on the 10 MΩ range) while preserving `OCOMP OFF` / `DELAY -1` above `100 kΩ`.
- **Keithley 2400 / 6430 & Keysight U2722A SMU Sweep Source-Level Updates (`pandora-instruments`, `pandora-core`)**:
  - Added explicit `SmuProtocol::set_source_level_command` for every supported SMU family and reordered `configure_channel_commands` so compliance limits and NPLC are configured before the source-level command.
  - Updated `vi_tracer` sweep stepping and Delta-mode polarity alternation to send `SmuProtocol::set_source_level_command` (e.g., `:SOUR:VOLT:LEV` / `:SOUR:CURR:LEV`) on every subsequent point instead of repeating the trailing `:SENS:*:NPLC` command.
- **Fluke 57xx Wideband Output Command & Fault Check (`pandora-instruments`, `pandora-transport`)**:
  - Switched Fluke 5700A/5720A/5730A wideband output selection from undocumented `WIDEBAND ON; *WAI` to the documented `WBAND ON; *WAI` command, added `WBAND` / `WBAND?` to the write-gate allowlists and simulator, and added an immediate error-queue check (`drain_faults()`) after `WBAND ON` before programming `OUT`.
- **LXI Raw TCP Socket Late-Reply Isolation After Timeout (`pandora-transport`)**:
  - Updated `LxiRawSession::clear()` to shut down, drop, and reconnect the TCP socket whenever `desync_suspected` or `io_broken` is set (such as after a query timeout), preventing late in-flight replies from an earlier timed-out query from being returned for subsequent queries.

## [0.6.79] - 2026-12-23

### Added
- **Duplicate Instrument Connection Endpoint Validation Across All Backends & Interfaces (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added canonical physical endpoint key normalization (`PhysicalEndpointKey`, `EndpointConfig::physical_endpoint_key`, `EndpointConflict`, `detect_duplicate_endpoints`, `validate_unique_endpoints`) covering Host VISA (case/whitespace normalization, `GPIB<n>::<pad>[::<sad>]`, and `TCPIP` VXI-11/LXI cross-backend equivalence), Prologix Ethernet (`host:port` + PAD/SAD), Prologix USB (`port_name` + PAD/SAD), VXI-11 LAN (`host/interface` + PAD), LXI Raw TCP (`host:port`), and LXI VXI-11 (`host/device`), while continuing to allow different GPIB PADs on a shared Prologix/VXI-11 gateway and independent simulated endpoints.
  - Added `duplicate_endpoint_conflicts()` and `validate_unique_endpoints()` across `RunConfiguration` (calibrator + HP 3458A + Fluke 5790A), `Cal72MonitorConfig` (multi-slot 3458A monitor), `DatalogSessionConfig` (multi-meter 3458A datalogger), and `ViTracerConfig` (PPA primary SMU + Delta-Mode nanovoltmeter).
  - Enforced duplicate-endpoint rejection in the core engine (`ConnectAndPoll`, `PrecheckBench`, `StartCampaign`, `StartLinearitySweep`, `StartAcFlatnessSweep`, `StartCal72Monitor`, `TriggerCal72PollNow`, `StartDatalogger`, and `ViTracerConfig::validate`), Desktop GUI setup/action bars (with plain-English conflict banners naming both conflicting roles and the duplicated address), Web UI servers (`/api/state` `endpoint_conflicts` + HTTP 400 rejections without advancing `control_seq` + live alert banner in the Web Console), and TUI/CLI runners.
  - Added unit tests covering VISA normalization, Prologix Ethernet/USB, VXI-11 LAN, LXI, simulated endpoints, engine campaign rejection, and Web API rejection.

## [0.6.78] - 2026-12-23

### Fixed
- **3458A Monitor Test Synchronization (`pandora-core`)**:
  - Eliminated a CI startup timing race in `cal72_no_enabled_slots_pauses_monitor_instead_of_spinning` by waiting for the initial `EngineEvent::Cal72Status` event before running the 800 ms quiet-window spin check.
  - Hardened `cal72_shutdown_during_acal_wait_preserves_monitoring_active_checkpoint` to wait deterministically for an active `Cal72Status` event before issuing `Shutdown` rather than relying on a fixed 300 ms sleep.

## [0.6.77] - 2026-12-23

### Fixed
- **Stop Writing Empty Transport/Connection `FAULT` Rows into 3458A Measurement CSVs (`pandora-core`, `pandora-gui`)**:
  - Updated `Cal72MonitorWorker::record_slot_fault` so GPIB/LAN transport and connection failures (`connect`, `reconnect`, `ID?`, `IEEE-488 STB poll`, `prepare`, `CAL? suite readback`) no longer append blank `NaN` `FAULT` rows to `slot_*_cal72.csv` or in-memory measurement histories.
  - Added `EngineEvent::Cal72SlotFault` and a per-slot `COMM FAULT` status indicator (with UTC timestamp and detail tooltip, automatically cleared on the next valid measurement) alongside session warning logs so communication dropouts remain visible without polluting metrology CSV records.
  - Logged a warning when an optional trailing 253-constant readback fails while preserving the valid `CAL? 72` and `TEMP?` measurement row.
- **3458A Custom Epoch & Legacy `FAULT`-Row `NaN` Plotting Fixes (`pandora-gui`)**:
  - Filtered non-finite (`NaN`/`Inf`) points in the Stacked Monitor `TEMP?` (°C) chart and stripped non-finite coordinates inside `decimate_minmax_pts` so legacy `FAULT` rows never fracture temperature traces or poison decimation buckets.
  - Excluded `FAULT` rows from right-click **Set as Epoch / Origin** snapping (`resolve_cal72_context_target`), and aligned `Cal72SlotUiState::effective_epoch_idx`, `slot_origin_unix_for`, per-unit cards, Recent Readings, and the raw CSV table with `reanchor_samples_at_epoch` by advancing past legacy `FAULT` placeholders to the first valid measurement sample.
  - Fixed Stacked Monitor `Timestamp` mode hover tooltips (`CAL? 72` and `TEMP?`) to compute `Elapsed` time relative to the hovered slot's own Epoch origin, and anchored the SN18A drift-limit cone to the focused/custom-epoch slot when visible slots have differing custom Epochs.
  - Included `slot.effective_epoch_idx()` in `cal72_deep_cache`'s cache key so Deep Analyzer updates reliably whenever a slot's Epoch changes.

## [0.6.76] - 2026-12-23

### Fixed
- **HP/Agilent 3458A Error 114 Subsystem Classification & Cleared Historical Fault Handling (`pandora-core`, `pandora-gui`)**:
  - Replaced bare numeric token scanning in `err_codes_have_a3_fault` with structured per-entry `ERRSTR?` parsing (`parse_hp3458a_err_codes`, `Hp3458aErrorKind`, `Hp3458aErrorSummary`) that splits on `|` and code-delimited `;` without breaking internal semicolons in syntax errors.
  - Stopped misclassifying `114:SYSTEM ERROR -- Nonvolatile ram checksum` (and other A5 NVRAM/battery/checksum errors) as an A3 ADC / multislope rundown `CriticalHardwareFault` (`A3 FAULT (114/205)`). NVRAM/checksum `114` errors are now surfaced separately as **A5 NVRAM / battery warnings** with the actual recorded `ERRSTR?` message and UTC timestamp.
  - Reclassified `204:HARDWARE FAILURE -- FLATNESS DAC CONVERGENCE` (A2 AC converter board) as a non-A3 hardware warning rather than an A3 ADC rundown fault, while keeping real A3 `114` multislope rundown/convergence errors, `205` (`CAL VALUE OUT OF RANGE`), and `209` (`TIMEOUT: UNABLE TO READ A/D`) as confirmed A3 hardware faults.
  - Distinguished single cleared historical A3 faults (followed by clean subsequent cycles) from active/recurring A3 faults so a cleared one-off historical event no longer permanently locks the slot verdict to `CriticalHardwareFault`, while still surfacing the actual `ERRSTR?` text and timestamp in Monitor findings and Deep Analyzer expert notes.
  - Preserved full `ERRSTR?` message text when importing 3458A diagnostic logs and updated the Multi-Meter Summary table to distinguish `A3 ERR!`, `NVRAM!`, and `WARN` badges.

## [0.6.75] - 2026-12-23

### Added
- **Full `CAL_RPT? CAL` Calibration Shifts Parser & Feature Parity with CalCheck (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added structured Fluke 5700A/5720A/5730A calibration report parsing (`parse_fluke_cal_report`, `ParsedFlukeCalReport`, `FlukeCalReportKind`, `FlukeCalStandardUsed`, `FlukeCalInternalRef`, `FlukeCalShiftRow`) extracting report kind (`CAL` vs `CHECK`), specification interval & confidence, previous/most-recent calibration dates and temperatures, `STANDARDS USED`, `EXTERNALLY CALIBRATED INTERNAL REFERENCES`, per-point `% of spec`, and over-spec counts.
  - Extended Fluke shift report parsing to include Wideband AC Voltage (`WIDEBAND VOLTAGE OUTPUT SHIFTS` -> `WBV`, supporting `ppm`, `%`, and `dB`) and `5725A AMPLIFIER` output shift sections.
  - Added dedicated `<model>_<serial>_cal_shifts_history.csv` persistence (`append_cal_shifts_csv`), **Load Report `.txt`** file import (`build_calcheck_execution_from_text`, `pick_open_cal_report_txt`), independent `CalCheck (CAL_RPT? CHECK)` / `Calibration Shifts (CAL_RPT? CAL)` mode switching in **Service & Backups**, `Shift (ppm)` / `% of Spec` Y-axis toggling, parsed KPI summary pills, and PDF export for `CAL_RPT? CAL`.
- **Function-Grouped Constant & Range Shift Charts (`pandora-gui`)**:
  - Split **Constant & Range Shift Trends** in **Service & Backups** into dedicated per-function charts (`REF`, `DCV`, `DCI`, `ACV`, `ACI`, `OHM`, `WBV`, `OTHER`) with independent Y-axis scaling, stripped function prefixes on X-axis labels, and per-group max-shift summary pills.

### Changed
- **Vertically Resizable Service & Backups Sections & Full-Width Raw Report Output (`pandora-gui`)**:
  - Added draggable vertical resize handles to every per-function shift trend chart, **CalCheck / Calibration History Records**, **Instrument Fault Queue Viewer** (including when 0 faults are queued), and **Raw Output — CalCheck / Calibration Report** (as well as the Fluke 5790A calibration report viewer).
  - Updated **Raw Output** report viewers to occupy the full available horizontal width inside a recessed bidirectional scroll container with selectable monospace text.

## [0.6.74] - 2026-12-23

### Added
- **Per-Point 2W / 4W Remote Sense Control in Test Points Editor (`pandora-core`, `pandora-gui`)**:
  - Added `SenseModeChoice` (`Auto`, `2W`, `4W`) on `EditableTestPoint` with `.pps` protocol spell serialization (`sense=2w` / `sense=4w`) and a dedicated `Sense` column in the Test Points Editor across both `Pandora-Datron` and `Pandora-57xx`.
- **Datron 4708 / 4808 `1 mV (R2)` ACV Range Support (`pandora-core`, `pandora-gui`)**:
  - Added `1 mV (R2)` ACV range entries to the Datron AC Flatness, DUT Linearity, and Test Points Editor range selectors, Datron Linearity auto-range mapping, and standard Datron ACV verification tables.

### Fixed
- **Disable Default 4-Wire Remote Sense (`S1=`) for ACV & Execute Pre-Run Custom Commands in All Tests (`pandora-core`)**:
  - Changed ACV default remote sense to 2-wire local sense (`S0=` on Datron 4708/4808, `EXTSENSE OFF` on Fluke 57xx) across calibration verification, autocalibration, DUT AC Flatness, and DUT Linearity sweeps unless explicitly overridden to `4W` by the user in Test Points Editor.
  - Executed configured `Pre-Run Custom SCPI / GPIB Commands` (calibrator and HP 3458A meter) at the start of DUT AC Flatness and DUT Linearity sweeps in addition to Basic and Extended Calibration campaigns.
- **Datron 4708 / 4808 DUT Linearity Overrange Limit (`pandora-gui`, `pandora-core`)**:
  - Raised the DUT Linearity `% FS` span control limit from `±110.0%` to `±199.999%` (with 3-decimal precision) for Datron 4708/4808 calibrators, and extended the >100 V HV safety unlock check to evaluate the maximum overrange sweep setpoint.
- **1 mV @ 1 kHz ACV Keep-Alive & Live Frequency-Only Stepping Without Standby (`pandora-instruments`, `pandora-core`)**:
  - Added `Datron4708Driver::keep_alive_1mv_1khz_same_range` and `Fluke5700Driver::program_and_verify_output_live_keep_alive` so active `"Do not turn off source (1 mV keep-alive)"` mode reprograms ACV outputs to `1 mV @ 1 kHz` on the same range without dropping to `O0=` / `STBY`.
  - Avoided unnecessary `O0=` / `STBY` transitions between consecutive AC points across both Datron and Fluke 57xx verification and AC Flatness sweeps when only frequency changes on the same range, amplitude, and sense state.

## [0.6.73] - 2026-12-23

### Added
- **Universal Vertical Chart Resizing Across All Applications (`pandora-gui`)**:
  - Promoted the Datalogger draggable vertical resize bar into shared theme helpers (`chart_resize_handle`, `resizable_chart_height`, `resizable_chart_handle`) with double-click height reset and per-chart persisted heights.
  - Enabled vertical drag-resizing on every chart in the Stacked Monitor, Per-Slot Monitor, Deep Analyzer (2x2 stability/tempco/temperature/reference/Allan/residual/THP panes, hysteresis/histogram row, projection cone, and step-jump views), Service CalCheck drift plot, and shared THP environment charts across all Pandora applications.
- **3458A Service Self-Test & Condition History Controls, Persistence & Import/Export (`pandora-gui`)**:
  - Added a vector **Eraser** icon button (with inline confirmation) to clear Self-Test & Fault / Condition History.
  - Added a vector **`[+]`** icon button to append custom condition history observations with editable UTC timestamps (including a one-click `Now` shortcut and optional FAULT status flag), automatically persisted to `3458a_service_condition_history.json` alongside Self-Test and Footprint records.
  - Added portable **Export...** and **Import...** actions (`pandora_3458a_service_history` schema v1 JSON) with duplicate-safe chronological merging for sharing instrument condition histories across compatible Pandora stations.

### Fixed
- **HP 3458A Artifact Calibration (`CAL 0`, `CAL 10`, `CAL 10E3`, `SCAL`) Timeout (`pandora-instruments`, `pandora-core`)**:
  - Replaced blocking `INBUF OFF` + immediate `ERRSTR?` (15 s timeout) execution in `run_artifact_cal_zero`, `run_artifact_cal_10v`, `run_artifact_cal_10k_with_options`, and `run_artifact_scal` with the non-blocking `INBUF ON` + IEEE-488 STB Ready (`0x10`) polling protocol (matching `ACAL` and `TEST`), restoring `HP3458A_CAL_ZERO_TIMEOUT_SECS` to `600 s` and wiring cancellation through the campaign emergency-stop flag.
  - Prevents premature ~15 s timeouts during multi-minute zero/artifact calibrations while keeping the GPIB bus responsive and cleanly draining `ERRSTR?` only after the 3458A asserts Ready.
- **Suppress Relative `Δppm` Vertical Scales Below 0.001% of Range (`pandora-core`, `pandora-gui`)**:
  - Added `signal_supports_relative_ppm` (`MIN_RELATIVE_PPM_RANGE_FRACTION = 1e-5`) and `effective_datalog_range` to suppress relative `Δppm` right-hand Y axes and ppm tempco/strip-chart scales whenever the measured signal is below `0.001%` of full-scale range (such as shorted/zero inputs), falling back cleanly to absolute SI units across live charts and exported PDF reports.

## [0.6.72] - 2026-12-23

### Fixed
- **Header Notification Toast Close Icon & Vertical Alignment (`pandora-gui`)**:
  - Replaced the font-rendered `"×"` close button in the shared top-header notification banner (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`) with a crisp vector-drawn rounded-square close icon with rounded-cap diagonal strokes and hover/press feedback, eliminating font-baseline drift across platforms and DPI scales.
  - Refactored the toast row layout (`HeaderPanel::toast_row_rects`) so the severity icon, single-line notification message, and right-aligned close icon share the exact same vertical centerline without overlapping or drifting inside the banner.

## [0.6.71] - 2026-12-23

### Added
- **Fluke 5790A Calibration Report Readout (`ACTIVE` / `STORED` / `CONSTS`), Structured Parser & PDF Export (`pandora-instruments`, `pandora-core`, `pandora-gui`, `pandora-transport`)**:
  - Added typed `Fluke5790ACalReportKind` (`Active`, `Stored`, `Consts`) and `parse_5790a_cal_report` to read and analyze `CAL_RPT? ACTIVE` (ACTIVE vs. STORED shifts), `CAL_RPT? STORED` (STORED vs. OLD shifts), and `CAL_RPT? CONSTS` (calibration constant tables), extracting calibration dates/temperatures, per-range measurement shifts (normalizing `ppm` and `%` units), 90-day specs, `% of spec` metrics, over-spec counts, and constant tables.
  - Added `write_5790a_cal_pdf_report` in `pandora-core` and an **Export 5790A PDF Report** action with KPI summary pills in the Service Functions panel (`Pandora-57xx`).
- **Automatic Fluke 5725A Booster Detection from `*IDN?` & UI Gating (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added `fluke_idn_has_5725a` to parse the third `+`-delimited firmware field of Fluke 5700A/5720A/5730A `*IDN?` responses (e.g., `1.4+B+*` standalone vs. `1.4+B+-` with an active 5725A amplifier), populating `boost_5725a` immediately on identification.
  - Deactivated (grayed out) the **5725A Voltage Diag (`DV5725`)** and **5725A Current Diag (`DI5725`)** self-test buttons with explanatory hover tooltips whenever no active 5725A amplifier is detected.

### Fixed
- **Fluke 5790A Self-Test & Calibration Report Timeouts (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Fixed `Fluke5790ADriver::run_self_test` sending unsupported 5700A-series `DIAGFLT CONT` / `DIAG ALL` / `DIAG ABORT` commands after `*TST?`, which caused an immediate command error (`STB=0x88`) and 180 s polling timeout on real 5790A hardware; self-test now executes `*CLS`, `*TST?` (120 s timeout), and `ERR?` drain cleanly.
  - Fixed `Fluke5790ADriver::read_calibration_report` issuing gate-refused bare `CAL_DATE?` and invalid bare `CAL_RPT?` queries that caused infinite read timeouts; it now issues `*CLS`, `CAL_RPT? ACTIVE|STORED|CONSTS` with a 300 s minimum hardware timeout, `*CLS`, and `ERR?` drain, extracting calibration dates directly from the report header.
- **5725A-Aware Test Point Protocol Filtering (`pandora-core`, `pandora-gui`)**:
  - Added `fluke_point_requires_5725a` and `default_editable_points_for_profile_with_5725a`, and updated `fluke_5790a_granular_acv_points` and `default_editable_points_for_5790a_ac` to omit `AC1100V` points outside standalone 5700A/5720A/5730A limits (`40 Hz` and `> 1 kHz` at `600 V` / `1000 V`, plus current `> 2.2 A`) when no 5725A booster is attached, preventing Fault `820` ("Calibrator Can't Source That Value") errors.
  - Added a runtime guard in `run_performance_verification_points` so user-customized tables also cleanly skip 5725A-only points when no 5725A is attached.

## [0.6.70] - 2026-12-22

### Fixed
- **Plot Bounds Sanitization & Runaway Tick Allocation OOM Prevention (`pandora-core`, `pandora-gui`)**:
  - Added `MAX_PLOT_ABS_COORD` (`1e12`), `sanitize_axis_bounds`, and `sanitize_plot_bounds` in `theme.rs` to guard all interactive plots against extreme, non-finite, inverted, or zero-span bounds.
  - Hardened `choose_utc_timestamp_ticks` and `choose_elapsed_ticks` (`time_axis.rs`) plus `choose_125_step_for_max_intervals`, `compute_bounded_dynamic_y_ticks`, `bounded_dynamic_y_grid_spacer`, and `bounded_dynamic_y_axis_formatter` (`theme.rs`) with overflow-safe half-span arithmetic, non-finite guards, and bounded tick counts so degenerate or extreme plot bounds can never trigger runaway loops or multi-gigabyte memory allocations.
- **`Pandora-3458A` Deep Analyzer Allan Deviation Stability & Linked X-Axis Switching (`pandora-gui`)**:
  - Fixed linked X-axis synchronization in `apply_plot_zoom_and_bounds_inner` and `reset_single_plot_zoom` (`theme.rs`) by tracking freshly mounted plots and authoritative linked X bounds, preventing erratic rescaling or clobbering of zoomed X bounds when switching between `Ref`, `Allan`, and `Resid` bottom-right charts.
  - Hardened `Cal72AnalyzerPanel` (`cal72_analyzer_ui.rs`) by filtering non-finite Allan stride points, sanitizing log-log Allan Deviation bounds, guarding `format_log10_tau_hours` / `format_log10_ppm` against out-of-range exponents, aligning `x_link` nonce scoping with `GraphTimeAxisMode`, using scroll-invariant `remaining_viewport_height` and consistent `side_plot_h`, and converting LTZ1000 external calibration markers and trend lines accurately across Timestamp and Elapsed-Time modes.

## [0.6.69] - 2026-12-22

### Added
- **Interactive Web Console Test Points Editor & `.pps` Import/Export (`pandora-gui`)**:
  - Added `/api/test-points`, `/api/test-points/export`, and `/api/test-points/import` endpoints with input validation, active-run and NVM write-lock enforcement, and full Web UI parity for adding, editing, deleting, reordering, and bulk-toggling test points and wiring gates (including `Disable >100 V`), loading built-in profiles, and importing/exporting `.pps` protocol files.
- **Web Console DUT Linearity Tab, Sweep Controls & CSV/DSV/JSON/PDF Exports (`pandora-gui`)**:
  - Added a dedicated **DUT Linearity** Web Console tab with full sweep configuration, start/pause/stop, clear, and CSV/DSV/PDF export endpoints (`/api/linearity/config`, `/api/linearity/start`, `/api/linearity/clear`, `/api/linearity/export`).
  - Added **DUT AC Flatness / WBV** configuration, clear, and CSV/DSV/PDF export endpoints (`/api/ac-flatness/config`, `/api/ac-flatness/clear`, `/api/ac-flatness/export`) with `keep_data_on_reruns` preservation and Fluke 5790A input/detector parameter parity in `/api/config/update`.
  - Added **Calibration Results** CSV/JSON/PDF certificate exports and JSON import (`/api/results/export`, `/api/results/import`), plus wiring-gate resolution (`/api/gate/resolve`) and `Copy TSV` table controls.
  - Added bidirectional host-app synchronization (`Cal5700App::sync_from_shared_web`) so Web Console and MCP configuration, test-point, sweep, and result updates synchronize cleanly back into the running desktop GUI.

### Fixed
- **Web Console HiDPI Canvas Exponential Vertical Growth (`pandora-gui`)**:
  - Fixed `setupCanvas(id)` in `web_ui.html` overwriting the HTML `height` attribute with the DPR-scaled pixel height on every poll tick, which caused the Live Deviation vs Frequency (ppm) and other charts to grow exponentially on HiDPI displays (`devicePixelRatio > 1`); base CSS height is now preserved across redraws without compounding DPR.
- **Uncapped I/O Stream Log Across All Web Consoles (`pandora-gui`)**:
  - Removed the 100-entry I/O log truncation in `web_server.rs` (`/api/state`) and the 150/120-entry truncation in `Pandora-PPA` (`ppa_web.rs`, `ppa_web_ui.html`), added dedicated `/api/io-log` and `/api/io-log/export` endpoints, live filtering/search, total event count badges, and `.log` file export across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`.

## [0.6.68] - 2026-12-22

### Added
- **Native Network LXI Transport Backends (`pandora-transport`, `pandora-core`, `pandora-instruments`, `pandora-gui`, `DESIGN.md`)**:
  - **LXI Raw TCP Socket (`EndpointConfig::LxiRaw`)**: Added a pure-Rust raw TCP SCPI socket client (`crates/pandora-transport/src/lxi.rs`: `LxiRawSession`, `LxiTerminator` with `LF` / `CR+LF`, default port `5025`) with bounded connect/I/O timeouts, `TCP_NODELAY`, `WriteGateMode` / HV safety gate enforcement, bounded response buffering, `desync_suspected` detection on timeout or peer drop, `clear()` stream resynchronization, and full bus-monitor logging — requiring no Host VISA runtime.
  - **Direct LXI VXI-11 (`EndpointConfig::LxiVxi11`)**: Extended `Vxi11Session` (`crates/pandora-transport/src/vxi11.rs`: `new_direct_lxi`, `new_direct_lxi_with_timeout`) to connect directly to LAN-attached LXI instruments using a raw VXI-11 device name (default `"inst0"`) over pure-Rust ONC-RPC without a GPIB-to-LAN gateway or Host VISA.
  - **Transport Hub, Conflict Detection & MCP Integration**: Wired `lxi_raw` and `lxi_vxi11` endpoints through `TransportHub`, canonical endpoint conflict detection (`engine.rs`), resolved-plan redaction checks (`resolved_plan.rs`), scanner passthrough (`scanner.rs`), and the MCP `pandora_configure_endpoint` tool (`mcp.rs`).
  - **GUI, Web & CLI Endpoint Configuration Across All Apps**: Added **LXI Raw TCP Socket (Port 5025)** and **LXI VXI-11 Direct (`inst0`)** backend selectors and host/port/terminator/device fields across the Connection Panel (`Pandora-57xx`, `Pandora-Datron`), `Pandora-3458A` Cal72 Monitor instrument slots, and `Pandora-PPA` Characterization (GUI and Web Console `/api/config` & `/api/state`), plus CLI `--endpoint` specs `lxi-raw:<HOST>[:PORT]` (including bracketed IPv6) and `lxi-vxi11:<HOST>[:DEVICE]`.
  - Updated `DESIGN.md` to document both native Network LXI transport backends.

## [0.6.67] - 2026-12-21

### Added
- **Height-Aware Y-Axis Scale Ticks & Boundary Labels Across All GUI Apps (`pandora-gui`)**:
  - Added `compute_bounded_dynamic_y_ticks`, `bounded_dynamic_y_grid_spacer`, and `bounded_dynamic_y_axis_formatter` in `theme.rs`, guaranteeing explicit tick marks at both the bottom and top of the visible vertical scale with evenly spaced 1-2-5 interior ticks scaled dynamically to rendered plot height so labels remain tight and legible without overlapping text.
  - Preserved `±spec` priority ticks on calibrator specification charts without displacing bottom/top scale bounds, and aligned subtle horizontal grid lines with the dynamic Y-axis ticks.
- **Per-Graph Reset-Zoom Icon Button Across All Zoomable Charts (`pandora-gui`)**:
  - Added a compact top-right `↺` Reset Zoom icon button (`draw_plot_reset_zoom_button`, `reset_single_plot_zoom`) to all 30 zoomable/pannable charts across `Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`, and `Pandora-PPA`.
  - Clicking a graph's reset icon resets both X and Y zoom/pan for that graph alone while keeping shared/linked X-axis time windows synchronized across sibling stacked charts without disturbing sibling graphs' independent Y zoom.

### Changed
- **Standard 90°-Rotated Vertical Y-Axis & Non-Empty X-Axis Titles Everywhere (`pandora-gui`)**:
  - Restored standard 90°-rotated vertical Y-axis titles along the left edge of every chart across all four GUI applications and removed all empty X-axis title suppressions so every chart displays both vertical and horizontal axis titles clearly.
- **Consolidated `Pandora-3458A` Daemon Status to a Single 3-State Header Badge (`pandora-gui`)**:
  - Removed the duplicated left-rail `"BACKGROUND DAEMON"` card, redundant right header pill, and setup-drawer status pill in `Pandora-3458A`.
  - Replaced ambiguous `"Idle, pending"` wording with a single authoritative top-header status badge (`study3458a_daemon_status_badge`) mapping unambiguously to `STOPPED` (no schedule/datalogger active), `TRIGGERED • HH:MM:SS` (schedule armed and counting down to next cycle), and `RUNNING • ACAL` / `RUNNING • Datalogger` / `RUNNING • ACAL + Datalogger` (actively executing).

## [0.6.66] - 2026-12-21

### Added
- **20-Stop Diverging AC Flatness Color Ramp & Selectable Linear / Non-Linear Scale (`pandora-core`, `pandora-gui`)**:
  - Added a shared 20-interval (21-stop) symmetric diverging color ramp (`flatness_diverging_rgb_f32`, `flatness_diverging_rgb_u8`, `flatness_symmetric_bound_ppm`, `flatness_ppm_to_ramp_u`, `flatness_ramp_u_to_ppm`) anchored at `0 ppm = #00DD00` (green) in the exact midpoint of symmetric `[-M, +M]` bounds, shifting smoothly to `#0000FF` (blue) at `-M` and `#FF0000` (red) at `+M`.
  - Added selectable **Linear** vs **Non-Linear (`<50 ppm` enhanced `asinh`)** color scale (`AcFlatnessColorScale`) shared between the in-app **DUT AC Flatness / WBV** 2D plot and PDF report, with a 20-interval / 21-tick colorbar legend in both.
- **"Keep data on reruns" Toggle & "Clear Data" Button (`pandora-core`, `pandora-gui`)**:
  - Added a persistent **Keep data on reruns** toggle (default OFF) and explicit **Clear Data** button to both **DUT AC Flatness** (including **DUT WBV Test**) and **DUT Linearity** panels across `Pandora-57xx` and `Pandora-Datron`. When ON, reruns append new measurements as additional rows without overwriting prior run history.
- **"Keep source live" Same-Range Stepping in DUT AC Flatness (`pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Added a **Keep source live** toggle (default OFF) for **DUT AC Flatness** / **DUT WBV Test** across `Pandora-57xx` and `Pandora-Datron`. When ON, consecutive sweep points staying on the exact same calibrator range reprogram live without dropping to Standby; range transitions, HV `>100 V` boundaries, start, completion, abort, and faults still enter Standby cleanly.
- **50 ms Post-Programming Settle Delay in Calibrator Drivers (`pandora-instruments`)**:
  - Added a 50 ms settle delay (on real hardware endpoints only; skipped in simulation) immediately after output programming (`OUT ...; *WAI`, `WIDEBAND ON; *WAI`, `EXTSENSE`/`EXTGUARD`/`RANGELCK`, Datron `A`/`M`/`H`) and `OPER; *WAI` / `O1=` to eliminate post-operate `FAULT?` / status-query timeouts on real GPIB hardware.

### Changed
- **In-App 2D AC Flatness Color Scatter Clarity (`pandora-gui`)**:
  - Updated the in-app 2D Freq x Amp scatter chart to use the shared signed 20-stop diverging ramp, reduced interpolated area opacity with distance-based fading around measured grid coordinates, and crisp signed-deviation markers.
- **Calibration Settings Action Bar Placement (`pandora-gui`)**:
  - Moved the **Start / Pause / Stop / Test Points Editor** action bar above the **Calibration Mode** selector card in **Calibration Settings** across `Pandora-57xx` and `Pandora-Datron`.
- **Decoupled Independent GUI Controls Across All Pandora Apps (`pandora-gui`)**:
  - **Web Server Controls**: Starting/stopping the embedded Web Server no longer mutates **Auto-start on launch**; clicking Web Console URL links while stopped shows a `"Start Web-server first, please!"` modal instead of auto-starting; **Save Configuration & Close** no longer starts a stopped Web Server; editing GUI Listen Interface/Port no longer overwrites the OS Service Bind field.
  - **Results / Plots Stage Selector**: Viewing As-Found vs As-Returned in Results or Plots no longer mutates the next-run capture stage configuration.
  - **Workspace Tab Switching**: Navigating between Calibration Settings, Test Points Editor, and Adjustments no longer resets operation mode, adjustment flags, or custom phase overrides.
  - **Datron Protocol Profiles & Virtual Bench Preset**: Selecting a built-in Datron protocol profile no longer overwrites custom test points; selecting **Virtual Bench (Offline)** no longer silently enables **Auto-Confirm Wiring Prompts in Simulation**.
  - **AC Flatness & Linearity**: Switching ACV/ACI no longer resets user-configured frequency sweep bounds (out-of-range hardware frequencies are validated with a clear warning on Start); changing Linearity **Cal Range** no longer resets custom **Source Digits**.
  - **PPA Characterization**: Changing **Topology** preserves HV unlock, settle samples, and delta settings (relying on validation banners for mismatches); **Target SMU Family** maintains independent per-SMU configurations so switching away from HP 4142B and back restores all slot/endpoint/HV settings; changing Electrometer or External Detector model no longer overwrites GPIB PAD.

## [0.6.65] - 2026-12-20

### Added
- **Shared `pandora-tui` Widget Suite & Multi-Tab Shell (`crates/pandora-tui`)**:
  - Added matched readout deck widget (`readouts.rs`: `ReadoutRole`, `ReadoutCard`, `render_readout_deck`) displaying equal-height source, reference, environmental, and status telemetry cards with truthful `STATE UNKNOWN` defaults and HV/compliance indicators, gracefully compacting on narrow terminals.
  - Added O(viewport) virtualized data table widget (`table.rs`: `TuiTableColumn`, `TuiTableModel`, `TuiTableState`, `render_virtual_table`) consuming `pandora_datavisualization::Cell` with vertical/horizontal scrolling and selection preservation on large datasets.
  - Added uncapped scrollable activity & GPIB I/O log pane (`logs.rs`: `LogEntryView`, `LogPaneState`, `render_log_pane`) with tail-follow that automatically pauses when scrolling up to inspect historical bus frames.
  - Added deterministic live measurement sparkline widget (`sparkline.rs`: `SparklineSeries`, `SparklineSummary`, `render_sparkline`) with safe handling of non-finite (`NaN`/`±inf`), empty, and constant series.
  - Added shared multi-tab application shell and keymap (`shell.rs`: `TuiTab`, `TuiAction`, `TuiShellState`, `TuiFrameModel`, `map_key_event`, `render_app_frame`) with `Overview` / `Table` / `Logs` / `Plots` tabs, `[Esc]` / `Ctrl+E` Emergency Standby bindings, and interactive TTY polling helpers (`is_interactive_tty`, `poll_key_event`) in `terminal.rs`.
- **Interactive `--tui` Mode Across All Four Pandora Executables (`pandora-gui`, `DESIGN.md`)**:
  - Added `crates/pandora-gui/src/tui_runner.rs` (`run_metrology_tui`) and wired `--tui` into `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A` (`cli.rs`, `lib.rs`, `web_server.rs`), sharing the same `EngineChannels` worker, `SharedWebSnapshot`, `HardwareStateCertainty` indicators, RAII `TuiSafetyGuard` (parking outputs to `STBY` and stopping monitors on exit/panic), and concurrent embedded Web UI by default (`--no-web` opts out).
  - Upgraded `Pandora-PPA` interactive `--tui` / `tui` mode (`crates/pandora-gui/src/characterization/ppa_cli_tui.rs`) to render through the shared `pandora-tui` shell (`render_app_frame`) when attached to an interactive TTY while preserving line-oriented fallback for non-TTY pipes/scripts.
  - Updated `DESIGN.md` (§5.4) to document the implemented Phase 2 `pandora-tui` architecture across all four executables.

## [0.6.64] - 2026-12-20

### Added
- **Shared `pandora-tui` Crate Scaffold & Terminal UI Dependencies (`Cargo.toml`, `crates/pandora-tui`, `pandora-gui`)**:
  - Pinned `ratatui` (`0.29`) and `crossterm` (`0.28`) in workspace dependencies and `Cargo.lock`, adding `crates/pandora-tui` as a first-party workspace member wired into `pandora-gui`.
  - Added initial `pandora-tui` foundations: semantic dark-mode instrumentation palette (`TuiPalette`, `HardwareBadgeKind`, `LogLevel` styling), panic-safe RAII `TerminalSession` (`crossterm` raw mode + alternate screen restore on drop), TTY-free `TestBackend` rendering helper (`render_to_test_buffer`), renderer-independent `Cell` styling, and shared `HeaderStatus` / `render_status_header` widget with unit tests.
  - Updated `DESIGN.md` §3.1 to include `pandora-tui` in the workspace crate table.

## [0.6.63] - 2026-12-20

### Added
- **Unified Typed CLI Parser & Consistent Web UI Launch Policy Across All Four Binaries (`pandora-gui`, `DESIGN.md`)**:
  - Added a shared, zero-dependency typed CLI parser and launch-policy resolver (`crates/pandora-gui/src/cli.rs`: `LaunchMode`, `CommonCliArgs`, `MetrologyCliArgs`, `PpaCliArgs`, `ServiceCliAction`, `resolve_web_launch_policy`, and `cli_args_need_console`) shared by `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`.
  - Standardized the embedded Web UI launch policy across all four executables:
    - **Desktop** (default): Web UI is **OFF** by default (`--web [ADDR:PORT]` opts in; `--no-web` suppresses it).
    - **Headless** (`--headless`) and **Service** (`--run-service`): Web UI is **ON** by default; `--no-web` is rejected with a CLI error.
    - **TUI** (`--tui` / `tui`): Web UI is **ON** by default; `--no-web` opts out cleanly.
    - Unified bind address precedence across all modes: CLI `--web` override -> non-empty saved bind -> application default (`127.0.0.1:6380` for metrology apps, `127.0.0.1:6381` for `Pandora-PPA`).
  - Added `--no-web` flag handling and inline `--upgrade-records=<path>` support in metrology binary entrypoints (`crates/pandora-gui/src/lib.rs`) and routed headless web daemon startup (`crates/pandora-gui/src/web_server.rs`) through `resolve_web_launch_policy`.
  - Migrated `Pandora-PPA` CLI parsing and launch policy (`crates/pandora-gui/src/characterization/mod.rs`, `crates/pandora-gui/src/characterization/ppa_cli_tui.rs`) onto the shared parser, removing duplicated manual argument parsing.
  - Documented the Web UI default matrix and planned Phase 2 shared `pandora-tui` terminal UI architecture in `DESIGN.md` (§5.3 and §5.4).

## [0.6.62] - 2026-12-20

### Fixed
- **Release Workflow `cargo-zigbuild` Version Check (`.github/workflows/publish-release.yml`)**:
  - Fixed Linux release builds (`linux-amd64`, `linux-arm64`, `linux-i386`, and `linux-armhf`) failing before compilation with `error: unexpected argument '--version' found` by invoking `cargo-zigbuild --version` directly instead of `cargo zigbuild --version` (whose `zigbuild` subcommand does not accept `--version`).

## [0.6.61] - 2026-12-20

### Fixed
- **Linux LTS Compatibility Across All Linux Release Targets (`GLIBC_2.43` Regression on `linux-amd64`)**:
  - Pinned all four Linux release targets (`linux-amd64`, `linux-arm64`, `linux-i386`, and `linux-armhf`) in `.github/workflows/publish-release.yml` to **`glibc 2.28`** using `cargo-zigbuild` (`x86_64-unknown-linux-gnu.2.28`, `aarch64-unknown-linux-gnu.2.28`, `i686-unknown-linux-gnu.2.28`, and `armv7-unknown-linux-gnueabihf.2.28`), resolving the `GLIBC_2.43` symbol version regression on `linux-amd64` and decoupling published binaries from GitHub runner OS upgrades while preserving dynamic `dlopen()` support for X11, Wayland, OpenGL, and Host VISA (`libvisa.so`).
  - Pinned Linux x86-64 CI and release runners from floating `ubuntu-latest` to `ubuntu-24.04`.
  - Enforced mandatory `glibc_max: "2.28"` (and zero `GLIBC_PRIVATE` symbols) plus a strict base-runtime `DT_NEEDED` allowlist (`libc`, `libm`, `libgcc_s`, `libdl`, `libpthread`, `librt`, `ld-linux*`) across every Linux release target, including `pandora-linux-amd64`.
  - Added automated Linux LTS Docker container smoke tests in `.github/workflows/publish-release.yml` running all four `linux-amd64` binaries (`--version`, `--smoke`, `ldd` resolution, plus `Pandora-PPA` headless CLI `--help`, `status --json`, and `presets --json`) inside minimal `ubuntu:20.04`, `ubuntu:22.04`, `ubuntu:24.04`, and `debian:12` containers with zero X11/Wayland/OpenGL libraries installed.
  - Documented the verified `glibc 2.28+` Linux LTS support matrix (Ubuntu 20.04/22.04/24.04/26.04, Debian 10/11/12/13, Raspberry Pi OS Bullseye/Bookworm/Trixie, and RHEL/Rocky/Alma 8/9/10) in `README.md`, `CONTRIBUTING.md`, and release notes.

## [0.6.60] - 2026-12-20

### Added
- **Bidirectional (Vertical + Horizontal) Scrolling on All Tables Across All Applications (`pandora-gui`)**:
  - Added shared 2D table scroll helpers (`show_bidirectional_table`, `show_bidirectional_grid`, and `finish_bidirectional_table_grid`) in `crates/pandora-gui/src/theme.rs` that wrap `egui_extras::TableBuilder` and tabular `egui::Grid` views in bounded scroll containers with `ScrollBarVisibility::VisibleWhenNeeded`, finite viewport-bounded vertical scroll heights, and `drag_to_scroll(false)` so rectangular cell-range selection, column resizing, Shift+wheel horizontal scrolling, and edge drag auto-scroll work seamlessly.
  - Applied bidirectional scrolling consistently across all 26 `TableBuilder` instances and all `Pandora-PPA` data/scanner/I-O/reference tables across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` (`results`, `sequencer`, `ac_flatness`, `calcheck_service`, `cal72_monitor`, `cal72_analyzer_ui`, `datalogger_3458a`, `service_3458a`, `gpib_monitor`, `vault`, and `characterization`), adding minimum widths (`at_least(...)`) on trailing remainder columns so narrow viewports scroll horizontally instead of collapsing columns.
  - Added layout and interaction regression tests (`bidirectional_table_enables_horizontal_and_vertical_scroll_on_narrow_short_viewport`, `bidirectional_table_preserves_grid_selection_and_clipped_viewport`, and `bidirectional_grid_bounds_both_axes_on_narrow_short_viewport`) and updated `DESIGN.md` §3.3 (Tables).

## [0.6.59] - 2026-12-20

### Fixed
- **Reset All (Esc) Stops HP 3458A ACAL Cycling & Stays Stopped (`pandora-core`)**:
  - Wired `EngineCommand::EmergencyStandby` ("Reset All (Esc)") through the command router to set the 3458A monitor emergency stop and stop flags and forward `EmergencyStandby` directly to `Cal72MonitorWorker`.
  - Aborted in-flight ACAL waits (`wait_acal_interruptible`), active ACAL/constant capture cycles, and datalogger ticks immediately upon Reset All without emitting trailing `LOCAL` or datalogger-resume commands, draining queued/deferred commands, persisting `monitoring_active = false` so the monitor stays stopped, and sending GPIB clear + HPL `RESET` (`emergency_reset_all()`) to active 3458A slots.
  - Preserved `EngineCommand::Shutdown` auto-resume checkpoint behavior across normal app close / OS reboot, and ensured `StartDatalogger` clears the monitor stop flags on subsequent starts.

## [0.6.58] - 2026-12-20

### Added
- **Pandora-PPA Command-Line Tool (CLI) (`pandora-core`, `pandora-gui`)**:
  - Added full non-interactive CLI subcommands and flags to `Pandora-PPA` for headless automation and bench scripting: `status` (`--status`), `presets` (`--list-presets`), `sweep` (`--run-sweep`), `idn` (`--idn`), `scan` (`--scan-bus`), `query <CMD>` (`--query`), and `emergency-off` (`--emergency-off`), with `--json` machine-readable output support.
  - Added CLI sweep & hardware overrides (`--family`, `--topology`, `--sim`, `--endpoint`, `--start`, `--stop`, `--points`, `--compliance`, `--hv-ack`, `--config`), Web Control PIN management (`--set-pin`, `--clear-pin`), and direct headless result export (`--export-csv`, `--export-json`, `--export-pdf`, `--export-xlsx`).
- **Pandora-PPA Headless CLI-TUI + Embedded TCP Web UI (`pandora-core`, `pandora-gui`)**:
  - Added interactive terminal CLI-TUI mode (`Pandora-PPA --tui` / `Pandora-PPA tui`) designed for headless Linux/Windows/macOS servers and SSH sessions (zero X11/Wayland/OpenGL required), featuring live ASCII I-V curve plotting, real-time V/I/P readout, extracted semiconductor parameters, configuration & validation summary, live data table, GPIB bus log, and interactive commands (`run`, `stop`, `off`, `idn`, `preset`, `sim`, `scan`, `query`, `export`, `clear`, tabs `1..5`, `quit`).
  - Added embedded HTTP/1.1 + JSON Web UI server (`--headless` and `--web [ADDR:PORT]`, default `127.0.0.1:6381`) hosted automatically alongside `--tui` (unless `--no-web` is specified) and optionally alongside the desktop GUI. Both the CLI-TUI and Web UI share the same live `PpaRuntime` worker so sweeps, bus scans, and emergency stop actions synchronize immediately.
  - Built self-contained offline `ppa_web_ui.html` (zero CDN dependencies) with interactive HTML5 `<canvas>` I-V plotting, hover tooltips, log-|Y| toggle, compliance markers, instrument/sweep/endpoint configuration, virtual channel mapping, Delta-Mode settings, GPIB bus scanner & manual SCPI/DDC console, CSV/JSON/PDF/Excel downloads, offline per-family reference docs, PIN-protected non-loopback LAN security, and PIN-free `EMERGENCY OUTPUTS OFF`.

## [0.6.57] - 2026-12-20

### Added
- **DUT AC 2D Flatness Reference Point (`Ref Amp` + `Ref Freq`) Measured First (`pandora-core`, `pandora-gui`)**:
  - Added user-configurable `Ref Amp` alongside `Ref Freq` in `AcFlatnessSweepConfig` and the `DUT AC Flatness` / `DUT WBV Test` panels across `Pandora-57xx` and `Pandora-Datron`.
  - Regardless of whether `(Ref Amp, Ref Freq)` lies inside the configured `(Start A .. Stop B)` × `(Start C .. Stop D)` sweep grid, the engine now measures the configured reference point first (`is_reference_point = true`) and computes all relative flatness (`Δppm`) and logarithmic gain (`mdB`) metrics against that measured reference.
- **HP 3458A `APER` (Aperture in Seconds) for ACV & ACI (`pandora-instruments`, `pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Added `APER` (`5e-7 ..= 1.0` s, default `0.01` s) support to `Hp3458ADriver`, `Sim3458AState`, `Meter3458ALiveState`, `RunConfiguration`, `AcFlatnessSweepConfig`, `EditableTestPoint` (`aper_override`), and `.pps` Protocol Spell parsing/export (`aper=...`).
  - Exposed HP 3458A `APER (s)` controls in Calibration Settings, `Test Points Editor` (`NPLC / APER(s)` column switching automatically to `APER (s)` for `ACV`/`ACI`/`WBV` rows), `DUT AC Flatness`, `DUT WBV Test`, and the embedded Web Console.
- **Pandora Protocol Spell (`.pps`) Language & Formatting Guide (`docs/PROTOCOL_SPELL_GUIDE.md`, `docs/PROTOCOL_SPELL_GUIDE.pdf`, `pandora-core`, `pandora-gui`)**:
  - Added a comprehensive `.pps` language reference and formatting guide covering `@spell` headers, `STEP` attributes (`nplc` vs `aper`), standalone/inline `GATE` prompts, `@for` list/linear/logarithmic loops, `@macro`/`@call` repeat operations, and end-to-end Fluke/Datron examples.
  - Added `write_protocol_spell_guide_pdf()` and a `Spell Guide (PDF)` export button in `Test Points Editor`.
- **Full-Parity Embedded Web Console Across App Variants (`pandora-gui`)**:
  - Mirrored live `DUT AC Flatness`, `DUT WBV Test`, `Fluke 5790A`, `RunConfiguration`, `Test Points Editor`, `I/O Stream Log`, and pause/progress state into `SharedWebSnapshot` and `/api/state`.
  - Added authenticated, sequence-checked control endpoints (`/api/config/update`, `/api/campaign/start`, `/api/campaign/pause`, `/api/ac-flatness/start`) and upgraded `web_ui.html` to reflect the active app variant with interactive settings, sweep controls, live progress/settling bar, and live AC Flatness / WBV plots and tables.

### Changed
- **Exported PDF for DUT AC 2D Flatness (`pandora-core`)**:
  - Increased color gradient legend resolution to 11 labeled ticks (`0..=10`) recalculated strictly from captured min..max deviation with a high-contrast 7-stop color ramp.
  - Added dashed approximation lines connecting datapoints per amplitude trace on the Deviation from Programmed Amplitude chart.
  - Locked the 2D Interpolated Deviation Surface X and Y coordinate scales strictly to configured `Start C .. Stop D` frequencies and `Start A .. Stop B` amplitudes with a low-contrast dashed grid.
- **Test Points Editor & Clean Pane Naming (`pandora-gui`)**:
  - Renamed `Test Point Protocol` to `Test Points Editor` across calibrator apps and removed legacy `Protocol CSV` import/export controls in favor of the Protocol Spell (`.pps`) engine.
  - Redesigned `GATE` rows in `Test Points Editor` to remove inapplicable measurement parameter columns (`Range`, `Value`, `Freq`, `Detector`, `NPLC/APER`, `Soak`, `Ref Unc`, `DMM Range`, `Samples`, `Reject`, `Retries`) and provide a wide, multiline operator prompt field spanning the freed table space.
  - Removed numeric prefixes (`1. `, `2. `, ...) from sidebar and workspace pane names across the GUI and Web Console.

### Fixed
- **DUT 2D Freq × Amp Color Scatter Scale Limits (`pandora-gui`)**:
  - Fixed X and Y axis scale limits in the `2D Freq × Amp Color Scatter` view to strictly match the configured `Start C .. Stop D` frequency and `Start A .. Stop B` amplitude bounds.
- **DUT WBV Test Calibrator Ranges (`pandora-gui`)**:
  - Restricted the `Calibrator Range` selector in `DUT WBV Test` strictly to wideband-port ranges (Fluke Option 03 `WB1.1MV`..`WB3.5V`; Datron 4808 Option 70 `R3` 10 mV .. `R6` 10 V).

## [0.6.56] - 2026-12-19

### Added
- **Full RAW Sample Storage, `Export RAW data`, and `Import RAW data` Across All Applications (`pandora-core`, `pandora-gui`)**:
  - Extended `SampleBurstStats` (`full_raw_readings`, `full_discarded_readings`, `all_raw_kept_readings()`, `all_raw_discarded_readings()`) so every captured individual reading is preserved losslessly even for bursts exceeding `4096` samples while keeping GUI plot vectors responsive.
  - Extended `LinearityPointRecord`, `LinearityMeterReading`, and `AcFlatnessPointRecord` (for both DUT AC Flatness and WBV sweeps) to store all captured primary and auxiliary `raw_readings` and `discarded_readings`.
  - Added portable `PandoraRawDataFile` (`pandora_core::raw_data`) serialization and exposed `Export RAW data` and `Import RAW data` buttons across `Pandora-57xx`, `Pandora-Datron` (Test Point Protocol Results, Linearity/INL Sweep, DUT AC Flatness, and WBV Test), `Pandora-3458A` (Stability Monitor and Continuous Datalogger), and `Pandora-PPA` (V-I Tracer).
- **Real-Time `"Samples to settle"` Algorithm & Controls Across All Sampling Apps (`pandora-core`, `pandora-gui`)**:
  - Added `pandora_core::settling` (`SamplesToSettleConfig`, `SamplesToSettleEvaluator`, `SettlingStatus`) to analyze incoming kept samples in real time over a configurable trailing sample window (`window_samples`) and stop collecting additional samples early once the window reaches a flat response area with minimized OLS linear drift.
  - Defaults the stability and drift limiter automatically to the active reference detector's short-term uncertainty (`ref_uncert_ppm`) while allowing an explicit operator-configured ppm threshold override (`0 = auto`).
  - Wired `"Samples to settle"` Enabled/disabled toggle, integer window parameter, and optional threshold control into `Pandora-57xx`, `Pandora-Datron` (Test Point Protocol, Linearity, AC Flatness, WBV), `Pandora-3458A` (Datalogger), and `Pandora-PPA` (V-I Tracer), with real-time early-stop integration in the HP 3458A and Fluke 5790A burst sampling loops.
- **Hover Data-Value Callouts & Right-Click Context Menus Across All Charts (`pandora-gui`)**:
  - Added shared `GenericPlotPoint`, `snap_generic_plot_point`, and `handle_generic_plot_hover_and_context_menu` in `pandora-gui::theme` and wired them into Test Point Protocol Overview (`plots.rs`), Linearity/INL Sweep (`calcheck_service.rs`), DUT AC Flatness & WBV (`ac_flatness.rs`), 3458A Datalogger Combined Summary (`datalogger_3458a.rs`), and PPA V-I Tracer (`multi_vi.rs`), bringing datapoint hover readouts and 3458A-style right-click menus (`Copy Point Values`, `Copy Raw Value`, `Show in Table / Select Point`, `Reset Plot Zoom / Auto-Fit`) to all apps without interfering with pan or box-zoom.

### Changed
- **Compact Engineering SI Suffix Formatting on I/O Stream & Activity Log Badges (`pandora-gui`)**:
  - Added `format_count_eng` (`19538` -> `"19.5k"`, `20000000` -> `"20.0M"`) and applied it to I/O Stream Log and Activity & Fault Log badges/tabs across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`, with exact uncapped counts shown in hover tooltips.

### Fixed
- **Scrollbar Active-Zone Containment Across All Applications (`pandora-gui`)**:
  - Replaced unbounded `TableBuilder::max_scroll_height(f32::INFINITY)` and default 800 px table heights with `bounded_table_scroll_height` clamped to `ui.available_height()` across Results Matrix, I/O Stream Log, GPIB Scanner, Activity Log, Vault, 3458A Summary Matrix, and Datalogger tables.
  - Bounded `begin_plot_safe_scroll_area` to finite available height (`ScrollBarVisibility::VisibleWhenNeeded`) and tightened global `ScrollStyle` (`bar_width = 12.0`, `handle_min_length = 24.0`, `bar_outer_margin = 1.0`) so scrollbars stay strictly within their active scrolled areas across all apps.

## [0.6.55] - 2026-12-18

### Added
- **Selectable Record UTC Timestamp & Elapsed-Since-Epoch X-Axis Mode Across All Time-Series Graphs (`pandora-core`, `pandora-gui`)**:
  - Added a shared `GraphTimeAxisMode` enum (`ElapsedSinceEpoch` default to preserve existing elapsed-time bench graph behavior, with `Timestamp` as a persisted option) in `pandora_core::time_axis`, persisted in `.local.json` settings (`LastSessionSnapshot.graph_time_axis_mode`) and accessible from both the `Options` drawer and compact `[ Elapsed | Timestamp ]` toolbar toggles directly on time-series graph panels.
  - Wired both `ElapsedSinceEpoch` (adaptive engineering units `s`, `min`, `h`, `d`, `mo` relative to session start or custom right-click `Set as Epoch` origin) and `Timestamp` (adaptive, non-overlapping UTC tick labels `HH:MM:SS`, `MM-DD HH:MM`, `YYYY-MM-DD` with explicit UTC axis label) consistently across the desktop GUI, embedded web dashboard, and vector PDF exports:
    - **`Pandora-3458A` Stability Monitor**: Stacked CAL? 72 drift, internal `TEMP?`, Lab THP environmental overlay, ADC noise/linearity, and per-unit cards.
    - **`Pandora-3458A` Unit Deep Analyzers**: Stability, `TEMP?`, Reference/Constants (`CAL? 2,1` / `CAL? 1,1`), OLS Residuals, Detrended Step Innovations, and 30-Day Forward Forecast (extending smoothly into future UTC dates in Timestamp mode).
    - **`Pandora-3458A` Datalogger (GUI & Vector PDF Reports)**: Combined Summary, Per-Meter, and Environmental (T/RH/P) time-series charts, with manual `T Min` / `T Max` / `Auto-Fit` controls working in both modes.
    - **`Pandora-57xx` / `Pandora-Datron` / `Pandora-PPA` & Embedded Web Dashboard**: Live strip chart time mode, CALCHECK PDF history chart, and all web dashboard time-series canvases (`cv-stack-*`, `cv-deep-drift`, `cv-deep-temp`, `cv-deep-resid`).
  - Preserved all plot interactions (left-click jump to Raw Log row, right-click `Set as Epoch` / `Reset Epoch`, hover tooltips displaying both exact UTC timestamp and elapsed time, zoom/pan) and kept all drift, regression, and forecast math invariant to the display mode; non-time physical plots (Tempco °C scatter, TEMP? histogram, Allan deviation τ, Test Point #, Frequency Hz, Linearity %FS, I-V sweeps) remain on their natural physical X-axes.
  - Updated `DESIGN.md` and `docs/SETTINGS-AND-LIMITS.md` and added unit tests covering default `ElapsedSinceEpoch` mode, `.local.json` persistence round-trip, adaptive UTC tick formatting, default/custom epoch origins, and PDF vector chart rendering in both modes.

## [0.6.54] - 2026-12-18

### Changed
- **Pipe-Delimited (`|`) Log Format Across All Applications (`pandora-transport`, `pandora-instruments`, `pandora-core`, `pandora-gui`)**:
  - Standardized all Pandora logs across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` on the pipe bar (`|`) field delimiter with explicit `# pandora_schema_version=<N>` headers and lossless single-line escaping (`\\`, `\|`, `\r`, `\n`) via `pandora_transport::pipe_log`, retaining uncapped retention and 100 MiB line-boundary rotation (with schema and column headers repeated at the top of every rotated `.partNNNN` segment).
  - Converted **Activity & Fault Logs** (`<app>_activity_*.log`, schema `v2`) from space/bracket lines to `timestamp_utc|level|message`.
  - Converted **Flight Logs, Bus Session Journals & Session Recordings** (`<app>_flight_*.log` and `BusMonitor` session logs, schema `v2`) from JSONL to `seq|timestamp_utc|backend|target|direction|payload|eoi|stb|elapsed_us`, while keeping `BusMonitor::load_recorded_events` compatible with both migrated pipe-delimited files and legacy JSONL files across rotated segments.
  - Bumped **Per-Run Record Journals** (`pandora_records_<run_id>.log`, `JOURNAL_SCHEMA_VERSION` `3 -> 4`) to pipe-delimited `schema|kind|run_id|timestamp_utc|meta|payload_json` with a lossless `v3 -> v4` upgrade step in `record_upgrade.rs`, golden `journal.v3.jsonl.txt` fixture, and full round-trip of `run_start` (including `resolved_plan`), `point`, and `run_end` records.
  - Bumped **3458A Stability-Monitor Slot Logs** (`SLOT_CSV_SCHEMA_VERSION` `2 -> 3`), **253 Cal Constants DSV Logs** (`*_cal_constants_latest.dsv` / `*_cal_constants_history.dsv`, schema `v2`), and **Continuous Datalogger Session Logs** (`datalog_session_*.log`, schema `v2`) to pipe-delimited (`|`) format with a `v2 -> v3` upgrade step and golden `slot_csv.v2.csv` fixture, while preserving external third-party log import parsers and explicit user-initiated spreadsheet CSV exports.
  - Updated **Saved Debug Logs & Diagnostic Bundle `.log` Files** (`diagnostics.rs`, `app.rs`) to emit `# pandora_schema_version=2` and pipe-delimited activity and I/O stream rows.

### Added
- **Safe, Atomic, Idempotent Automatic Startup Log Migration (`pandora-core::log_migration`)**:
  - On startup of all four applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`), automatically scans active `diagnostics`, `reports`, and `cal72_logs` directories for legacy/pre-pipe Pandora logs (including rotated `.partNNNN` segments) and converts them to the current pipe-delimited schema.
  - Preserves a non-destructive byte-identical `<filename>.pre-migration` backup before atomically replacing each file via temporary file + `flush` + `sync_all` + rename, skips files already at the current schema version on subsequent startups, and surfaces any failure via the standing storage-fault indicator and Activity Log without crashing or blocking startup.
  - Updated `DESIGN.md`, `docs/RECORD-FORMATS.md`, `docs/RECORD-JOURNAL.md`, and `docs/SETTINGS-AND-LIMITS.md` with pipe-delimited schema specifications, escaping rules, and startup migration guarantees.

## [0.6.53] - 2026-12-17

### Changed
- **Uncapped Log Retention Across All Apps & Layers (`pandora-transport`, `pandora-core`, `pandora-gui`)**:
  - Removed all arbitrary in-memory entry-count caps on bus traces and activity/fault logs across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, `Pandora-PPA`, the embedded web server, and the MCP server (`MAX_IN_MEMORY_BUS_EVENTS`, `MAX_UI_BUS_EVENTS`, `MAX_UI_ACTIVITY_LOG`, `MAX_PPA_BUS_EVENTS`, `MAX_WEB_BUS_EVENTS`, `MAX_WEB_ACTIVITY_LOG`, `persist_local_state` trim, and hardcoded MCP `bus_events`/`activity_log` caps and `pandora_get_bus_events` 250-entry ceiling), preserving full session history while keeping UI log tables virtualized (`body.rows` / `show_rows`) and adding `offset` pagination to `pandora_get_bus_events`.
- **100 MiB Line-Boundary Log Rotation With No Deletion (`pandora-transport::rotating_log`, `pandora-core::record_journal`)**:
  - Added a shared `RotatingLineWriter` (`DEFAULT_LOG_ROTATION_BYTES = 100 * 1024 * 1024`) that rolls over cleanly on line boundaries into deterministic sequential segments (`<base>.<ext>`, `<base>.part0002.<ext>`, `<base>.part0003.<ext>`, ...) with no file-count cap, no overwrites, and no deletion of rotated segments, preserving storage-fault reporting and recovery.
  - Wired 100 MiB line-boundary rotation across all continuous on-disk logs: per-session `.jsonl` flight logs, optional bus session journals (`BusMonitor::journal_path`), session recordings, per-run record journals (`pandora_records_<run_id>.jsonl`), and new always-on per-session Activity & Fault Logs (`<app>_activity_<timestamp>.log` in `diagnostics/`) across all four applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`).
  - Updated `BusMonitor::load_recorded_events`, `load_activity_log_lines`, `record_upgrade::upgrade_journal_path`, and `--upgrade-records` to read and replay multi-segment rotated logs seamlessly in chronological order.
  - Updated `DESIGN.md`, `docs/RECORD-JOURNAL.md`, and `docs/SETTINGS-AND-LIMITS.md` and replaced cap-enforcement tests with uncapped retention and line-boundary rotation unit tests.

## [0.6.52] - 2026-12-17

### Fixed
- **Transport & Safety Gate Hardening (`pandora-transport`, `pandora-core`)**:
  - Added stateful per-session Datron 4708/4808 R2D2 gate tracking (`DatronSessionGateState`, seeded from `V2=` status replies) so splitting function, range, magnitude, cardinal, or frequency tokens across separate GPIB writes cannot bypass `> 100 V` HV interlocks or HP 3458A input limits.
  - Serialized all `TransportHub` sessions per physical bus using a reentrant bus lock (`BusSerializedSession`) so out-of-band emergency standby and background monitors cannot interleave mid-transaction with active campaign workers on VISA/VXI-11 links.
  - Re-issued hardware `LIMIT` on Fluke 57xx calibrators immediately after mid-run operator `> 100 V` HV approval and aligned current `LIMIT` with `CurrentPostChoice::Boost5725A` + shunt (`11 A`).
  - Scoped `CalibrationPhase::Meter3458AArtifactCal` in mixed-phase campaigns to confirm calibrator `STBY`, temporarily switch the 3458A session to `Meter3458AArtifactCalUnlocked`, and unconditionally restore the prior gate mode afterward.
  - Filtered Datron 4708/4808 AutoCal execution by the selected calibration phase(s) and enabled functions instead of running the entire AutoCal table on any unlock-class phase.
  - Preserved a partial-adjustment record and best-effort post-partial-adjustment 3458A backup when an artifact adjustment stops mid-sequence; handled `AbortToStandby` and `SkipStep` at the closing `ACAL ALL` gate and avoided stamping `CALSTR` when required closing `ACAL ALL` was skipped.
  - Aligned 5-wire/6-wire harness operator prompts with the DCV unified-harness policy and removed dead DCV peak calculation code.
  - Clamped VISA `VI_ATTR_TMO_VALUE` to `u32::MAX - 1` (preventing accidental `VI_TMO_INFINITE`), bounded VXI-11 total RPC reply size/fragment counts and `device_read` total bytes/empty chunks/deadline, and guarded `wait_with_countdown_and_abort` against huge finite settle times.
- **Instrument Drivers & Metrology Math (`pandora-instruments`, `pandora-core`)**:
  - Aligned `human_datron_range_label` and `default_source_digits` resistance labels with `DatronResistanceRangeBase::R2ToR9` (`R2 = 10 Ω` .. `R9 = 100 MΩ`).
  - Scaled `%`/`PCT` values by `10,000` in the fallback `CAL_RPT? CHECK` parser, propagated `CAL_RPT? CHECK` transport errors instead of storing empty/zero shifts, and avoided writing `0.000000` for empty shift summaries.
  - Rejected unknown `UNCERT?` unit strings in `parse_and_normalize_uncert` instead of silently scaling by `1.0`, and rejected AC/Wideband sourcing at `0 Hz` (or DC/Resistance at non-zero frequency).
  - Scaled SI units (`MV`/`UV`/`KV`/`MA`/`UA`/`MOHM`) before safety, `CUR_POST`, and `EXTSENSE` checks in `begin_range_cal_with_post`, stored `effective_ext_sense`, and made `query_limits` fail closed on parse errors.
  - Restored `DIAGFLT` on every exit path of `execute_diagnostics_monitored`, and restored `INBUF OFF` after HP 3458A `ACAL` completes.
  - Removed the duplicate VXI-11 `InteractiveConsole` pre-probe loop in `ScanGpibBus` and added passive `read_stb()` listener detection in `scan_gpib_bus` so non-listening addresses receive no `clear()` or writes.
  - Added sanity bounds for non-range-tweak constants during full calibrator vault restores and documented `payload_sha256` as accidental-corruption detection.
- **Data Integrity, GUI Responsiveness & Web/MCP Hardening (`pandora-core`, `pandora-gui`)**:
  - Cleared `artifact_3458a.security_code` before persisting local settings snapshots and surfaced settings save failures via storage faults instead of silently repointing `profiles_path` to `%APPDATA%`.
  - Logged and emitted `EngineEvent::StorageFault` when service report or CSV/DSV writes fail instead of silently ignoring errors.
  - Reconciled all slot-index UI state in `Cal5700App::remove_cal72_slot` and clamped `cal72_import_slot_idx` so removing a 3458A slot cannot misdirect imports; aligned `cal72_monitor`'s All 253 Constants viewer with `effective_epoch_idx()`.
  - Eliminated per-frame full-history sorts in collapsed Recent Readings, shared `Arc<Vec<u64>>` row IDs in `Grid::new_shared`, cached directory listings in the 3458A file browser and CalRAM backup picker, moved native dataset file dialogs off the UI thread, and added RAII panic recovery on 3458A Service workers.
  - Bounded `Pandora-PPA` in-memory `bus_events` (`VecDeque`, 5,000 cap), virtualized the PPA I/O log with `show_rows`, and made `Pandora-PPA.local.json` saves atomic with error logging.
  - Raised web server connection limits with per-IP capping and loopback emergency headroom so idle connections cannot starve emergency standby, and enforced Host header validation on unspecified (`0.0.0.0`/`::`) binds.
  - Confined MCP `pandora_export_reports` `output_dir` to the configured output directory, correlated `ManualEndpointQuery` / `ManualQueryReply` by monotonic `request_id`, and validated MCP endpoint numeric arguments with `try_from`.

## [0.6.51] - 2026-12-17

### Added
- **Immutable Resolved Test Plan Persistence (`pandora-core::resolved_plan`, `DESIGN.md` Section 5.2)**: Every calibration and verification campaign now resolves and freezes its complete test plan (`ResolvedTestPlan`) at run start before the first instrument command is sent, sealed with a canonical SHA-256 digest (`plan_sha256`):
  - **Complete Plan Capture**: Records every resolved test point and explicit operator `GATE` row in execution order (`ResolvedTestPoint`: `point_id`, function, range token, nominal, unit, frequency, detector route, effective clamped NPLC/samples/reject/soak/retries, specification limit, HV interlock requirement, parallel triggers), deduplicated range summaries (`ResolvedRangeSummary`), effective metrology & procedure settings (`ResolvedRunSettings`), and active hardware/safety limits (`ResolvedRunLimits`).
  - **Privacy-Safe by Construction**: Stores model/family labels, points, ranges, settings, and limits only — never serial numbers, VISA/IP addresses, host/user names, or calibration passcodes/security codes.
  - **Persisted Across Run Records**: Written into the `run_start` line of every per-run record journal (`pandora_records_<run_id>.jsonl`), emitted via `EngineEvent::RunPlanResolved`, and persisted in `resolved_plans` on saved calibration dataset files (`Save Data` / `CalibrationDatasetFile`) and `ExportCsvJson` bundles (`JsonBundle`), including MCP exports.

### Changed
- **Record Schema v3 & Non-Destructive Upgrade Chain**: Bumped `JOURNAL_SCHEMA_VERSION` and `DATASET_SCHEMA_VERSION` from `2` to `3` in `pandora-core::record_upgrade` with lossless `v2 -> v3` upgrade steps (leaving `resolved_plan` / `resolved_plans` absent on legacy v1/v2 records rather than inventing data), golden v2 fixtures (`dataset.v2.json`, `journal.v2.jsonl.txt`), and updated `docs/RECORD-FORMATS.md` and `docs/RECORD-JOURNAL.md`.

## [0.6.50] - 2026-12-17

### Added
- **Standalone Keithley Model 2002 SCPI & Options Library (`pandora-instruments::keithley2002`)**: Added a standalone, manual-verified IEEE-488.2 / SCPI-1991.0 driver, capabilities, and options library for the Keithley Model 2002 8½-digit multimeter (`crates/pandora-instruments/src/keithley2002/`):
  - **Capabilities & Range Tables**: Full range tables for DCV (`200 mV..1000 V`), ACV (`200 mV..750 V`), DCI/ACI (`200 µA..2 A`), 2-wire ohms (`20 Ω..1 GΩ`), and 4-wire ohms (`20 Ω..2 MΩ`), with canonical range covering, metrology range labels, and input ceiling validation (`±1100 V` peak DCV, `750 V rms` ACV, `2 A` fused current).
  - **Hardware Options Decoder (`*OPT?`)**: Typed parsing and enforcement for `STD` (8 kB volatile, 1 setup), `2002/MEM1` (32 kB NV, 5 setups), `2002/MEM2` (128 kB NV, 10 setups), and internal scanner cards (`2001-SCAN` 10-channel, `2001-TCSCAN` 9-channel) including `*SAV`/`*RCL` slot bounds and `:ROUT:CLOS` channel validation.
  - **Protocol, Measurement & Service Operations**: `*IDN?` validation, idle-gated `:SYST:AZER` updates (`:INIT:CONT OFF; :ABOR`), `:SYST:FRSW?`, `:SYST:LFR?`, `:SYST:ERR?` FIFO draining, `+9.9E37` overload detection, offset-compensated ohms (`:OCOM`), digital filter (`MOV`/`REP`), VFD display control, trace buffer operations, `*TST?` self-test, calibration lock inspection (`:CAL:PROT:SWIT?`, `:CAL:PROT:LLEV:SWIT?`), non-destructive `:CAL:PROT:DATA?` backup, unprotected `:CAL:UNPR:ACC` AC self-calibration, and typed comprehensive calibration step builders.
  - **Embedded Offline Reference Docs & Unit Tests**: Added `docs/operation.md`, `docs/communication.md`, and `docs/service.md` (included in `all_reference_docs()`) plus unit and mock-session integration tests.

## [0.6.49] - 2026-12-17

### Added
- **Pre-Populated Explicit `GATE` Rows in Default Protocols**: Default editable verification protocols across `Pandora-57xx` (`ServiceManual`, `Dmm3458AAligned`, `Fluke5790AAcv`), `Pandora-Datron`, and Fluke 5790A AC tables now pre-populate explicit, editable `GATE` rows (`insert_required_protocol_gates`) at every required physical lead change and high-voltage (`> 200 V`) / high-current (`> 1.05 A`) safety boundary, while automatically pruning orphaned `GATE` rows when a subset of functions is selected.
- **Plain Left-Click Graph-to-Table Jump on `Pandora-3458A` Plots**: Stationary primary left-clicking on any snapped datapoint across `Pandora-3458A` `Stacked Monitor` and `Unit Deep Analyzers` plots now immediately jumps to, highlights, and scrolls to that exact sample's row in the Raw Log / CSV table without interfering with left-drag pan, double-click zoom reset, or right-click point context menus.

### Changed
- **Fluke 5790A/5790B `1200.0 V rms` Input Ceiling Alignment & OEM Spec Documentation**: Aligned the `fluke5790a` driver `INPUT1`/`INPUT2` software ceiling (`FLUKE_5790A_MAX_INPUT_RMS_V`) to `1200.0 V rms` to match `WriteGateMode::ExtendedStandardOutput` in `gate.rs`, and documented the Fluke 5790A/5790B OEM manual ratings (`1000 V` top nominal range, `1050 V rms` upper range limit, `1200 V rms` Maximum Non-destructive Input, `1 × 10⁸ V·Hz` product) in `docs/SETTINGS-AND-LIMITS.md` and `crates/pandora-instruments/src/fluke5790a/docs/`.
- **Dual PDF Certificate Naming (`<base>_summary.pdf` + `<base>_full.pdf`)**: Standardized full PDF certificate exports to `<base>_full.pdf` alongside `<base>_summary.pdf` (`full_pdf_path_for` / `summary_pdf_path_for`) and updated export tooltips.
- **Architecture Documentation Cleanup**: Removed the stale top-bar `REC` session recording reference from `DESIGN.md` to match the `.jsonl` streaming toggle inside `Options`.

## [0.6.48] - 2026-12-17

### Added
- **Shared `pandora-environmentals` Crate**: Created the canonical `pandora-environmentals` workspace library unifying laboratory identity (`LabIdentity`), standardized environmental sensors (`LabSensorsConfig`), opt-in offline-safe location weather (`WeatherConfig`, `WeatherReading`), explicit sample freshness/staleness tracking (`FreshnessState`: `FRESH` / `STALE` / `UNKNOWN`, never synthetic `0.0`), tolerance checking, and OLS environmental correlation helpers (`compute_env_correlation`), while preserving full backward compatibility for existing `pandora_instruments::thp_sensor` APIs and saved `.local.json` configurations.
- **Unified `Lab Configuration` Menu Across All Four Pandora Applications**: Added a dedicated `Lab Config` button and non-modal **Lab Configuration** panel to `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` as the single visible home for:
  - **Static Laboratory Details**: Lab Name, Location (room/bench, city/region, or optional lat/lon), Operator / Metrologist Name, and Facility Notes (empty by default; unconfigured fields omitted cleanly from reports).
  - **Standardized Lab Sensors (T / RH / P)**: Supports Combined THP probes (LAN TCP DewK / BME280, SCPI over TCP, HTTP JSON/CSV, Simulated), Separate per-channel sensors (independent Temperature, Relative Humidity, and Barometric Pressure probes), and Manual Ambient Fallback, with non-blocking live `"Test Lab Sensor"` verification and freshness badges.
  - **Optional Location-Based General Weather**: Strictly opt-in (`enabled: false` by default) asynchronous background outdoor weather recording (outdoor T/RH/P, conditions, timestamp, and Open-Meteo source attribution) that degrades cleanly to `UNKNOWN` when offline with zero UI or measurement stalls.
  - **Operator-Controlled Inclusion & Tolerance Flagging**: Independent checkboxes controlling inclusion of Lab Sensors and General Weather in **Analysis**, **Graphs**, and **Reports & Exports**, plus optional environmental tolerance limits.

### Changed
- **Single Visible Home for Environmental Controls**: Consolidated duplicated inline THP sensor editors out of `1. Bench Connection` and `3458A Meters & Schedule` into compact status summaries linking directly to **Lab Configuration**, and wired calibration/verification PDF reports, `Pandora-PPA` PDF reports, and `3458A` Datalogger environmental charts to respect `LabIdentity` and `EnvInclusionPolicy` settings.

## [0.6.47] - 2026-12-17

### Security
- **Results CSV Spreadsheet Formula Protection**: Protected exported CSV text cells across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` (calibration results, editable point lists, linearity/flatness sweeps, datalogger exports, VI-Tracer curve families, and 3458A slot CSVs) by prefixing text fields starting with `=`, `+`, `-`, or `@` with a leading apostrophe (`'`) while leaving true numeric columns unchanged.

### Fixed
- **3458A Monitor Fixed-Rate Scheduling**: Scheduled the next `CAL? 72` monitor due time from the planned cycle start time instead of cycle completion time so hourly and periodic runs stay aligned to the clock instead of drifting by ACAL duration.
- **3458A Monitor Pause When No Slots Enabled**: Paused the monitor and cleared `next_due_utc` when all slots are disabled instead of retrying every 250 ms.
- **3458A Atomic "New Fresh Session" Archive Rollback**: Rolled back any previously moved slot CSVs if moving a later slot's CSV fails (e.g. locked by another process) so disk files and in-memory histories never fall out of sync.
- **3458A Slot CSV Sanitization, Multiline Round-Trip & Torn-Line Recovery**: Stripped ASCII control bytes and replacement characters on CSV write, switched slot CSV loading to an RFC-4180 multiline record parser so notes containing newlines never lose rows, and checked for a trailing newline before appending so a torn last line from a crash cannot swallow the next sample.
- **Consistent Outlier-Free Sample Set for Conformance Verdicts & Type A Uncertainty**: Evaluated `stage_verdict`, `stage_pct_of_uut_spec`, `stage_pct_of_total_uncert`, and Type A repeatability (`u_A` and Welch-Satterthwaite degrees of freedom) over the exact same outlier-free sample set (`effective_mean_ppm`, `outlier_free_stdev_ppm`, `effective_clean_count`), lowered the outlier floor from `2.0 ppm` to `0.25 ppm` to catch sub-2 ppm glitches on quiet bursts, and added `conformance_sample_set_label()`.
- **57xx Linearity & AC Flatness 3458A Sample Count**: Read `samples_per_step + reject_first_samples` on the HP 3458A linearity and AC flatness paths (matching the Fluke 5790A path) so the full requested number of samples is kept after rejecting initial readings.
- **Campaign In-Flight Command Deferral**: Queued non-abort commands received during an active campaign into `deferred_cmds` so manual queries, exports, and disconnects run cleanly after the campaign completes instead of being silently dropped.
- **Bounded In-Memory Log Queues & Single Per-Meter Constants Snapshot**: Capped in-memory bus event and activity log queues in `BusMonitor` (5,000 events; full unbounded history remains on disk in the session journal/flight log), GUI state (4,000 bus / 2,000 log), and web state (2,000 / 2,000), and switched 253-constant DSV dumps to atomically update one `<meter>_cal_constants_latest.dsv` file alongside the rolling `<meter>_cal_constants_history.dsv` instead of creating unbounded per-cycle snapshot files.

## [0.6.46] - 2026-12-16

### Security
- **Enforce `WriteGateMode::ReadOnly` on MCP Read-Only Query Tool**: Routed `pandora_manual_readonly_query` (and `ManualEndpointQuery` / `ManualReadOnlyQuery`) through `WriteGateMode::ReadOnly` instead of `InteractiveConsole`, refusing state-changing commands such as `OUT 10 V`, `OPER`, and `DCV 10` while permitting read-only queries (`TEMP?`, `ID?`, `*IDN?`, `OUT?`).
- **Unified PIN Brute-Force Lockout Across Header and `/api/auth`**: Consolidated PIN verification and exponential lockout accounting into a single shared check (`verify_pin_with_lockout`) covering both `POST /api/auth` and the `X-Pandora-Pin` / `X-Cal5700-Pin` request headers, returning `429 Too Many Requests` on both paths once locked out.
- **Enforce Custom PIN Requirement on Live Non-Loopback Web Binds**: Refused clearing the Control PIN or resetting it to the factory default (`901`) in Options while bound to a non-loopback address, and stopped any running non-loopback server immediately inside `sync_shared_web_security` if its PIN policy is violated.
- **PIN-Protected Telemetry & Incremental Sample Delta Streaming on `/api/state`**: Required PIN authentication for `/api/state`, `/api/deep`, and `/api/csv/*` whenever a Control PIN is configured (updating the browser UI to authenticate CSV downloads and handle 401 prompts cleanly), and added per-slot incremental sample and completed-results delta streaming (`slot_counts`, `slot_epochs`, `results_len`, `results_epoch`) so idle 1.5 s polls transmit zero redundant history.
- **Enforce `Origin` Check on Emergency Standby Endpoints**: Removed the `Origin` exemption on `POST /api/emergency-standby` and `POST /api/reset-all` so cross-origin web pages cannot trigger standby while keeping same-origin and direct native requests PIN-free.
- **Validate Non-Loopback PIN Policy Before OS Service Install**: Checked the configured Control PIN policy inside `install_os_service` before registering a Windows Service or Linux systemd unit so `--install-service` with default LAN binding refuses early with remediation instructions instead of creating a service that fails on startup.

## [0.6.45] - 2026-12-16

### Fixed
- **Calibrator-Only Mode (Both HP 3458A and Fluke 5790A Disabled)**: Fixed an issue in `Pandora-57xx` and `Pandora-Datron` where disabling both reference standards in `1. Bench Connection` still populated the default Fluke 5790A `HostVisa` endpoint (`GPIB0::6::INSTR`) and attempted to open a VISA session. Disabling both reference meters now keeps `meter_5790a_endpoint` as `None`, stops auto-enabling Fluke 5790A when HP 3458A is unchecked, updates connection labels/readiness and reference bezel status for calibrator-only checks and backups, and passes `PrecheckBench` and `CaptureCalibratorBackup` with zero bus traffic to disabled meters.
- **Process-Lifetime Caching for Host VISA Runtime (`visa64.dll` / `libvisa`)**: Pinned the dynamically loaded host VISA library handle in a process-lifetime cache inside `pandora-transport` so failed or closed VISA sessions no longer invoke `FreeLibrary` on `visa64.dll` mid-process, preventing foreign SEH/C++ exceptions (`fatal runtime error: Rust cannot catch foreign exceptions, aborting`) on Windows hosts.

## [0.6.44] - 2026-12-16

### Fixed
- **3458A Monitor Idle CPU & Event-Driven Wake-Up**: Replaced the fixed 100 ms idle GUI redraw timer when the web server is active with an event-driven wake-up forwarder for engine events and mutating web/MCP requests, cached per-slot available calibration constants (computed in a single O(N) pass), switched `epoch_samples()` to return a borrowed slice with zero per-frame deep copies, and made `--web` ephemeral for the current run only instead of persisting as enabled.
- **3458A Failed First Cycle Baseline Integrity**: Stopped writing synthetic `1.0` / `35.0 °C` placeholder values into `FAULT` rows; `FAULT` rows now write empty numeric fields in CSV and are excluded from baseline selection, `cal72_ppm` renormalization, temperature histograms, and drift/tempco fits.
- **3458A Transient Communication Fault Resilience**: Stopped aborting unattended multi-meter monitoring permanently on a single failed connect or `ID?` query; transient faults now record a `FAULT` row, allow other healthy meters in the cycle to continue, and keep the schedule active until 5 consecutive completely failed cycles occur.
- **3458A Slot CSV Lossy Recovery & Diagnostics**: Switched slot CSV loading to read raw bytes with lossy UTF-8 recovery and per-line fault skipping so a single truncated/corrupt byte from a crash no longer discards the entire recorded history; skipped lines and load failures are logged and surfaced without silently wiping in-memory history.
- **3458A Auto-Resume Preservation Across Shutdown, `Esc`, and Calibrator Emergency Stop**: Separated the independent 3458A stability monitor stop signal from calibrator `EmergencyStandby`, checked the app shutdown flag before `handle_stop()` in every in-cycle wait/poll check so closing the app mid-cycle preserves auto-resume, and ignored `Esc` while a text field or widget wants keyboard input.
- **3458A ACAL Wait Re-Entrancy Protection**: Queued non-stop commands received during `wait_acal_interruptible` and datalogger trigger waits so a web or UI `Poll Now`, import, or reload cannot start a second cycle on top of an active ACAL cycle.
- **3458A Service Tab Shared Bus Lock**: Wired all 3458A Service tab workers (footprint, self-test, reset, CalRAM backup/write/verify, constants dump) to share the engine's `TransportHub` per-bus locks and disabled Service hardware actions while a monitor cycle is actively polling.
- **Atomic Settings Persistence & Corrupt Load Protection**: Switched settings file writes (`save_to`) to atomic temp-file + `sync_all` + rename, preserved unreadable/corrupt settings files under unique dated `.corrupt.<timestamp>.json` backups, and paused auto-save with a clear UI warning banner until the operator explicitly confirms saving new settings.
- **3458A External Log Import Backup & Merge Deduplication**: Always archive any existing slot CSV to a unique dated copy in `archive/` before an import rewrites it (refusing to overwrite if the backup fails), and deduplicate rows sharing the same timestamp and meter identity when merging imported logs.

## [0.6.43] - 2026-12-16

### Fixed
- **3458A Stacked Monitor Vertical Scrollbar**: Removed the tall-viewport bypass that omitted the vertical `ScrollArea` on `Pandora-3458A` Stacked Monitor and made the plot-safe vertical scrollbar always visible so operators can scroll through all charts and recent readings during analysis.
- **Scroll-Invariant Stacked Chart Layout**: Switched `StackedMonitor` chart height allocation to use scroll-invariant remaining viewport height so charts maintain steady heights without stretching or jumping while scrolling.

## [0.6.42] - 2026-12-16

### Added
- **3458A Datalogger Combined All-Meters Summary Chart**: Added a combined multi-meter overlay chart in `Pandora-3458A` using the global minimum and maximum across all active meters, with manual controls to force and adjust vertical (`Y Min` / `Y Max`) and horizontal time (`T Min` / `T Max`) scales plus an `Auto-Fit` reset. Included in both PDF and CSV exports.
- **Right-Side Relative PPM Scale & Bracketed PPM Uncertainty Budget**: Time-series charts (both live GUI and vector PDF) now display a second vertical axis on the right showing ppm deviation relative to the median of the first 4 captured samples. Statistics and GUM uncertainty budgets (`Mean`, `Std Dev s`, `Pk-Pk`, `u_A`, `U(k=2)`, `U_95`) display relative ppm in square brackets (`[... ppm]`) alongside SI units.
- **Time-Aligned THP Environmental & Tempco Analysis Charts**: Added time-aligned ambient Temperature / Relative Humidity / Barometric Pressure charts and an OLS Tempco scatter + linear trendline analysis (`ppm/°C` and `R²`) in both the live Datalogger UI and exported PDF reports whenever THP environmental data is available.
- **Collapsible Per-Meter Configuration & Resizable Chart Panes**: Added a `Hide` / `Show` toggle inside the Per-Meter Datalogger Configuration pane and draggable vertical resize handles (plus pixel height controls) on all Datalogger chart panes.

### Changed
- **Timestamp-Aligned Wide-Format Combined Datalogger CSV**: `datalog_combined_*.csv` now aligns rows chronologically by timestamp with one data column per active meter and shared THP environmental sensor columns.
- **3458A `SCAL` Adjustment Timeout**: Reduced `HP3458A_SCAL_TIMEOUT_SECS` from `180 s` to `15 s` to match the 10-second maximum duration of HP 3458A high-frequency `SCAL` steps.

### Fixed
- **Combined Summary PDF Shows All Active Meters**: Fixed the 4-meter cap in the combined Datalogger PDF report by paginating per-meter vector time-series panes across continuation pages so all 6+ active meters are rendered.
- **Engineering Timescale Ticks Without Overlap**: Added equally-spaced major timescale ticks in engineering units (`s`, `min`, `h`, `d`, `mo`) with overlap prevention on all Datalogger charts.
- **PDF Summary Table Text Contrast**: Fixed a PDF fill-color bug where summary table text inherited the light-blue header rectangle fill color; all summary text now renders in high-contrast dark ink on light backgrounds.
- **Suncal Export Generates HTML Results**: Fixed YAML indentation in Datalogger Suncal `.yaml` exports so host `suncalf` parses them cleanly and produces `.html` reports, with a built-in GUM HTML results fallback whenever `suncalf` is unavailable.
- **3458A Web Console OFF by Default**: Ensured the embedded web console server stays OFF by default in `Pandora-3458A` (including when loading legacy local config files from earlier versions) unless explicitly enabled by the operator in Options or via `--web`.

## [0.6.41] - 2026-12-16

### Added
- **Older record files are upgraded, never changed**: Every saved record format now carries a schema version. Results files, record journals and stability-monitor slot CSVs from earlier releases are upgraded step by step when read; a field that cannot be worked out from the old file stays empty and is shown as unknown. `--upgrade-records <file-or-folder>` (all four applications) and an **Upgrade file...** button in the results window write an upgraded copy named `<name>.v<N>.<ext>` beside the original, which is left byte-for-byte unchanged. A file written by a newer Pandora is refused with a clear message. `docs/RECORD-FORMATS.md` lists every format and the procedure for the next change.
- **More in each measurement record**: a stable point ID (the same across runs of the same plan), the time of the readback, and every failed attempt with its time and reason.
- **Earlier As-Returned results are shown**: a row whose As-Returned stage was rerun is marked `R×N` and lists the earlier results on hover; the results CSV writes them as extra rows marked `superseded`.
- **3458A CalRAM write takes a backup first and verifies afterwards**: the current image is saved before anything is written (no write if the backup fails), and all 2048 bytes are read back and compared after the write; a mismatch names the first differing offset and the backup file.
- **`Pandora-PPA` update check**: the About window can check for a newer release, like the other applications.
- **Stale browser tabs cannot send commands**: the web page's control commands carry a sequence number; a request from an out-of-date tab, or a replayed Start, is refused with "This tab is out of date - reload". Stop and emergency stop are always accepted.

### Changed
- **One flight log per session**: the always-on bus flight log is now `<app>_flight_<UTC start>.jsonl`, one file per session, never rotated or overwritten (previously one file, rotated at 25 MB).
- **Storage failures are reported, and a campaign pauses if its record cannot be written**: failed journal, flight-log and diagnostics writes now show a lasting `STORAGE ERROR` in the header and an Error log entry. If the record journal cannot be written, the campaign pauses; points not yet written are kept and written on Resume.
- **Automatic diagnostics bundles are saved in `diagnostics/` next to the executable.**
- **Datron 4708 / 4808 output is put in standby when its driver is dropped** after the output was engaged, so an unexpected exit does not leave the output on.
- **Results CSV**: six columns added at the end (`row_kind`, `point_id`, `run_id`, `attempt`, `readback_at_utc`, `failed_attempts`).
- **Stability-monitor slot CSVs** begin with a `# pandora_schema_version=2` line.
- **Web token header** is now `X-Pandora-Token`; `X-Cal5700-Token` is still accepted. Scripts that call the web control API directly must send the `X-Pandora-Seq` value from the latest state snapshot.
- **Retries column** reads "Retries (attempts = retries + 1)".
- **Documentation**: `DESIGN.md`, `README.md` and the design principles now describe four applications, the retry count, and the rule that an instrument is set up for one application at a time; `Pandora-PPA` is added to the release checksum instructions.

## [0.6.40] - 2026-12-16

### Added
- **32-bit release builds for legacy hosts**: Releases now include 32-bit Windows (`*-windows-i386.exe`), 32-bit x86 Linux (`*-linux-i386`) and 32-bit ARMv7 Linux (`*-linux-armhf`, for a Raspberry Pi 2, 3 or 4 running a 32-bit OS) files for all four applications, each with its `.sha256` file. The two x86 builds run the full test suite as 32-bit code before release; the ARMv7 build is smoke-checked under emulation. The Linux builds need glibc 2.35 or newer. ARMv6 boards (Raspberry Pi 1 and Zero) are not covered. These builds have not yet been tried on real 32-bit hardware. While a platform is new its build cannot hold back a release, so its files appear on a release only when that build passed; check the release's file list.
- **In-app update check on 32-bit builds**: The update check recognises the three new platforms and offers the matching file.
- **VISA library search on 32-bit Linux**: The loader also looks in the 32-bit x86 and ARM library folders.

### Fixed
- **Linux ARM64 files were missing from v0.6.39**: The first Linux ARM64 build stopped on a lint error in a test helper that only exists where C characters are unsigned, so v0.6.39 was published without its `*-linux-arm64` files. The helper is corrected and the files are built from this release on.
- **Idle-repaint test no longer fails at random**: The test checked a single frame, so a background status query finishing on that frame failed it. It now fails only on a run of immediate repaints, which is what a repaint loop looks like.

### Changed
- **Platform documentation**: `README.md`, `DESIGN.md` and `CODE_SIGNING_POLICY.md` list the 32-bit files, their baselines and how to verify them.

## [0.6.39] - 2026-12-16

### Added
- **Linux ARM64 release builds (Raspberry Pi 4 / 5 with a 64-bit OS)**: Releases now include `Pandora-57xx-linux-arm64`, `Pandora-Datron-linux-arm64`, `Pandora-3458A-linux-arm64` and `Pandora-PPA-linux-arm64`, each with a `.sha256` file. They are built and tested on a native ARM64 Linux runner and need glibc 2.35 or newer (Raspberry Pi OS Bookworm or newer, Debian 12+, Ubuntu 22.04+); the build fails if a binary needs a newer glibc. The in-app update check already looks for these file names on ARM64 Linux. Not yet tried on Raspberry Pi hardware.
- **A new platform cannot hold back a release**: while Linux ARM64 is new, a failure of its build is reported but the Windows and Linux x86-64 files are still published.

### Changed
- **Platform documentation**: `README.md`, `DESIGN.md` and `CODE_SIGNING_POLICY.md` list the Linux ARM64 files, their glibc baseline and how to verify them.

## [0.6.38] - 2026-12-16

### Added
- **Sort the results table by any column**: Click a column header of the results table, or of the constants comparison table, to sort ascending; click again for descending, and a third time to return to procedure order. A small triangle after the header text shows the direction. Sorting changes only what is shown: the recorded results, saved datasets, exports and the order in which the procedure runs are untouched. Empty values sort last and equal values keep procedure order. The sort is not saved.
- **Click a plot point to find its row on the AC flatness and linearity plots**: A plain left click on a point selects its row in the table beside the plot and scrolls to it, and the selected point is outlined. New points arriving during a sweep do not move the selection; a `Follow live` button appears while a row is selected and returns to the newest row.

### Changed
- **Selecting a whole column on the two sortable tables is now Ctrl+click on its header**, because a plain click sorts.
- **Full-precision copy (`Ctrl+Shift+D`) now protects header and unit cells**: a header or unit that starts with `=`, `+`, `-` or `@` is written so that a spreadsheet treats it as text, as text cells already were. Numbers are unchanged.

## [0.6.37] - 2026-12-16

### Fixed
- **Windows CI stability for simulated campaign tests**: Widened simulated multi-point campaign test deadlines in `pandora-core` (`extended_calibration_and_3458a_artifact_adjustment_run_cleanly` and sibling campaign tests) so parallel CI test contention with per-point record journal disk flushes does not cut runs short.
- **Explicit campaign-completion check in Extended Calibration test**: Added an explicit `CampaignFinished` assertion in `extended_calibration_and_3458a_artifact_adjustment_run_cleanly` so any future test timeout reports the missed completion event directly instead of failing downstream point assertions.

## [0.6.36] - 2026-12-16

### Added
- **Click a plot to find its row**: A left click on a bar of the % of spec plot, or on a point of the temperature, humidity or pressure plots, selects that result and scrolls the results table to it. The selected mark is outlined. Ctrl+click, right-click and middle-click keep their cursor and zoom functions.
- **Per-run record journal**: Every calibration run writes `pandora_records_<run id>.jsonl` to its output folder while it runs: a start line, one line per point as it completes, and an end line that says whether the run was aborted. Each line is flushed as it is written, so a crash or power loss keeps every point already taken. The log names the file. A journal that cannot be written never stops a run. See `docs/RECORD-JOURNAL.md`.
- **More context on each point record**: Point records now state what their ppm values are relative to (`units_basis`), which instrument took the readings (`readback_source`), the role each instrument played (`instrument_roles`, model labels only), and the age of the environment reading (`env_age_secs`). Files written by earlier releases load unchanged.
- **Datalogger marks missed readings**: When readings are missed, the next good sample records the length of the gap and the number of failed reads. The plot line breaks at the gap and both CSV files gain a trailing `gap_before_s` column. Statistics are unchanged.
- **Stability monitor remembers carried-forward temperatures**: Slot files gain a trailing `temp_imputed` column, so a temperature that was carried forward from an earlier sample stays excluded from the regression after the file is reloaded.

### Changed
- **An As-Returned rerun keeps the earlier result**: Repeating the As-Returned stage of a point still shows the newest result, and the result it replaced is now kept in the saved dataset (`superseded_post`) with the run it came from. Earlier releases discarded it.
- **Selection follows the record**: A selected result stays selected when new points arrive, when an As-Returned result is merged into its row, and when a dataset is appended.
- **Stability monitor slot files written by earlier releases are upgraded on the next sample**: the header and every row gain the new column, no value changes, and the untouched original is kept beside the file as `<name>.pre-migration`. If that copy cannot be made the file is left as it is and a warning is logged.
- **Each instrument driver is split into capability, protocol, operation and service files**: code moved without change; the drivers' public names are the same.
- **`docs/SETTINGS-AND-LIMITS.md`** source locations now refer to this release, and the rows for the 3458A calibration stamp, the 3458A calibration timeouts and the sweep soak time state what the code enforces today.

## [0.6.35] - 2026-12-16

### Added
- **Instrument reference inside the applications**: The `Help & Wiring` window in `Pandora-57xx`, `Pandora-Datron` and `Pandora-3458A` gains an `Instrument Reference` tab with Operation, Communication and Service pages for the 3458A, the 5700A/5720A/5730A, the Datron 4708/4808 and the 5790A. The pages are built into the application; browsing them sends nothing to an instrument and starts no network listener. The Operation and Service pages are new and were written from, and checked against, the driver code.
- **Run identity on point records**: Each calibration point record now carries the run it came from (`run_id`), which try produced it (`attempt`) and the capture stage of that run (`capture_stage`). They are saved in dataset and export JSON. Files written by earlier releases load unchanged.

### Changed
- **Printable help opens without the web server**: `Open Printable View in Browser` and the service panel's printable help link now open a local copy of the built-in guide from the temporary folder. They no longer start the embedded web server. The `/help` page is still served when the web server is running.
- **Instrument command references moved beside their drivers**: The four command reference documents moved from `docs/commands/` to `crates/pandora-instruments/src/<family>/docs/communication.md`, so each instrument family keeps its driver and its documents together. `docs/commands/README.md` links to the new places.
- **Internal structure, no change in behaviour**: Each instrument driver now has its own folder, and the table model (cells, selection rules, summaries and clipboard text) moved into a new `pandora-datavisualization` crate that does not depend on the GUI toolkit.

### Fixed
- **Linux build checks**: Two lint errors in the channel mapping panel made the Linux lint step fail; the build checks pass on Linux again.

## [0.6.34] - 2026-12-16

### Fixed
- **Cross-platform Linux/macOS CI build (`dead_code` under `-D warnings`)**: Gated `cli_args_need_console` in `crates/pandora-gui/src/lib.rs` with `#[cfg(any(windows, test))]` so non-Windows builds no longer fail with an unused-function error when compiling `pandora-gui` under `-D warnings`.
- **Cross-platform unit test coverage preserved**: Kept `cli_args_need_console` enabled under `#[cfg(test)]` on all platforms so the `entrypoint_tests` CLI console-attachment regression suite continues to run on Linux, macOS, and Windows.

## [0.6.33] - 2026-12-16

### Changed
- **Renamed to Pandora Parametric Analyzer (`Pandora-PPA`)**: Renamed the standalone characterization application, binary, window title, CLI banners, and release assets from `Pandora-Characterization` to `Pandora Parametric Analyzer (PPA)` (`Pandora-PPA`), with automatic local settings migration from `Pandora-Characterization.local.json` to `Pandora-PPA.local.json`.
- **Flexible Keithley 2400 Series & 2600 Series multi-model / multi-instrument support**: Replaced fixed single-model Keithley 2400, 2602, and 2635A entries with universal **Keithley 2400 Series** (11 models: 2400, 2401, 2410, 2420, 2425, 2430, 2440, 2450, 2460, 2461, 2470; up to 4 stacked units) and **Keithley 2600 Series** (10 single- and dual-channel models: 2601A/B, 2602A/B, 2604B, 2611A/B, 2612A/B, 2614B, 2635A/B, 2636A/B, 2651A, 2657A; up to 4 TSP-Link nodes / 8 channels) with per-model SOA envelopes and `*IDN?` model auto-detection.

### Added
- **Virtual Channel Mapping & Slot Rewiring workspace**: Added a dedicated `Channel Mapping & Rewiring` tab in `Pandora-PPA` so operators can map any installed physical mainframe slot, SMU channel, or stacked unit to Primary Sweep, Secondary Step, Common/Return (LO/GNDU), and Voltage Sense/VMU roles with custom bench terminal labels.
- **PDF and Excel (`.xlsx`) export + Clear All Data**: Added Landscape A4 vector PDF characterization report export (with header metadata, extracted KPIs, vector I-V curve plot, and paginated measurement table), multi-sheet OOXML Excel (`.xlsx`) export (`Summary` + `Measurements` with full-precision numeric cells), and a `Clear All Data` action in `Data Table & Export`.
- **GPIB Bus Scanner & Manual I/O Console in PPA**: Upgraded the `I/O Stream Log` workspace in `Pandora-PPA` to match `Pandora-57xx` with a `GPIB Bus Scanner` subtab (with `Use as Primary` / `Use as Detector` assignment), `.log` diagnostic export, `Clear Interface (DCL)`, and a persistent manual `Query` / `Write` / `Read` / `Clear` console.
- **Rendered Markdown Reference Docs**: Replaced raw plain-text rendering in `Reference Docs` with a native Markdown renderer supporting headings, striped tables, fenced code blocks with copy buttons, lists, blockquotes, and inline bold/code spans.
- **Keithley 6517 Series, 6485/6487, and 487 Electrometers**: Added support for Keithley 6517 / 6517A / 6517B electrometers, 6485 and 6487 picoammeters, and legacy IEEE-488.1 DDC Keithley 487 picoammeters/voltage sources, complete with Zero Check / HV interlock handling and embedded offline reference docs.
- **Keithley 6430 Sub-Femtoamp Remote SourceMeter**: Added support for Keithley 6430 in both **Mainframe Only** (10 pA resolution) and **Mainframe + Remote PreAmp** (10 aA / 1 pA range) configurations with embedded offline reference docs.
- **Delta-Mode Low-Resistance configuration**: Added a `Delta-Mode Low-R` topology and universal external detector pairing (Keithley 2182 / 2182A nanovoltmeter, HP 3458A, Keithley 2001/2002, or generic SCPI voltmeter) usable with any supported current source, implementing 3-point alternating `+I / -I / +I` thermal EMF and linear drift cancellation.

### Fixed
- **VI-Tracer plot overflow and stale instrument axis labels**: Fixed `Multi-VI` pane width/height allocation in `Pandora-PPA` so plots never overflow off the right edge of the window across Single, Dual, and 8-pane Multi-VI layouts (enforced in the `--smoke` check), and synchronized pane titles, bound channels, and axis labels immediately whenever the active instrument family, model, or modular slot configuration changes.

## [0.6.32] - 2026-12-16

### Fixed
- **Silent desktop GUI launch from console / batch scripts**: Launching `Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`, or `Pandora-Characterization` from a Windows console or batch script no longer attaches to the parent console or prints startup title/credits back into the command prompt. Explicit CLI subcommands (`--help`, `--version`, `--smoke`, `--headless`, `--mcp`, `--export-qa-pack`, and service commands) still attach to the parent console and print their expected output.

### Added
- **Web UI offline host indicator**: When the browser remote loses connection to the running Pandora host application, the header now displays `Offline, missing connection to the host app` while preserving the last received state. On reconnect, the badge clears automatically and the browser refreshes to the host's live state; the host application continues running uninterrupted regardless of browser disconnects.

### Changed
- **Architecture & platform documentation**: Updated `DESIGN.md` and `docs/architecture/design-principles.md` to record 32-bit platform support as a required target (legacy 32-bit Raspberry Pi and older PC hosts), document shared GPIB controller busy-wait behavior (waiting and respecting configured per-app I/O timeouts), and specify the browser remote offline header and host continuity behavior.

## [0.6.31] - 2026-12-16

### Fixed
- **Datron sweeps shortened the soak time**: On Datron calibrators the linearity sweep waited at most 30 s and the AC flatness sweep at most 60 s per step, whatever soak was set (the sweep panels allow up to 600 s). Both now wait the full requested time, show the countdown, and can be aborted during the wait; the source is driven to standby on abort. Fluke sweeps already honoured the full soak and are unchanged.
- **Settings loaded from files used different limits from their controls**: Readings per point from a workflow preset was capped at 2,000 (control: 1,000,000), OCOMP delay was accepted up to 10 s (control: 5 s), and the high-current shunt value had no bound when loaded. Each now uses its control's limit.

### Added
- **File format tests**: New tests and fixture files pin every file format the applications read back or write (dataset and export JSON, slot CSV, bus journal, and the results, linearity, AC flatness, datalog and curve-trace exports), so existing files keep loading as record fields are added.

### Changed
- **Design document corrected**: `DESIGN.md` now gives the `ACAL ALL` driver timeout as 1500 s and names the web interface's start setting as it is in the configuration (`web_security.enabled`, off by default), matching the code.

## [0.6.30] - 2026-12-16

### Fixed
- **Emergency-standby settling abort test stability on loaded Windows CI runners**: Relaxed the wall-clock upper bound in `engine_emergency_standby_aborts_settling_immediately` from `500 ms` to `3 s` (against the 10-second `DC220MV` settling window being aborted) and widened channel receive timeouts so scheduler jitter under parallel test load does not cause spurious failures.
- **Parallel 3458A `ACAL` monitor test deadline stability**: Extended the 4-slot constant-readback collection deadline and blackhole VXI-11 abort window in `parallel_acal_broadcasts_before_readback_records_all_constants_and_aborts_on_blackhole_vxi11` so parallel Windows test runs complete all 4 simulated slots cleanly while preserving `ACAL ALL` bus-ordering and 2-second I/O timeout checks.

## [0.6.29] - 2026-12-16

### Fixed
- **Lost meter link marked the wrong instrument**: When the HP 3458A link failed during a measurement point, the calibrator was shown as `STATE UNKNOWN` instead of the meter. The instrument whose link failed is now the one marked. The meter is still sent its safe state (trigger hold, 1000 V DC range) and the source is still driven to standby.
- **Settings loaded from files bypassed the control limits**: Per-point retries (0 to 10), HP 3458A NPLC (0.001 to 1000), the HP 3458A 10 V and 10 kΩ artifact values (9.5 to 10.5 V, 9500 to 10500 Ω) and the external shunt resistance (0.001 to 10 Ω) are now held to the same limits as their controls when read from saved settings, presets or imported plans. A value that is not a number falls back to the default.

### Changed
- **Design: cross-process device lock dropped**: `DESIGN.md` no longer plans a lock between separate applications. An instrument is set up for one experiment and driven by one application at a time; access to a shared bus stays serialized within an application.

## [0.6.28] - 2026-12-16

### Changed
- **Workspace crates renamed to the `pandora-` prefix**: `cal5700-transport`, `cal5700-instruments`, `cal5700-core` and `cal5700-gui` are now `pandora-transport`, `pandora-instruments`, `pandora-core` and `pandora-gui` (Rust imports `pandora_*`), completing the crate naming migration of `DESIGN.md` section 3.1. Executable names, release asset names and application behaviour are unchanged.
  - Names stored on users' machines are deliberately kept: the `.cal5700.json` backup extension, legacy settings locations, web PIN hashing, request headers, environment variables and default output file names. Existing backups, settings and PINs keep working.
  - Developers: build and smoke commands now use `-p pandora-gui` (see `CONTRIBUTING.md`).

### Added
- **Stored-name guard tests**: New tests in `pandora-core` and `pandora-gui` fail if any name stored on users' machines or exchanged with their browsers changes.
- **Regression tests**: An unselected reference endpoint receives no bus traffic on connect, precheck or run; interrupted runs (emergency standby, transport loss mid-point) keep completed points and leave the source in standby; header controls do not overlap at narrow window widths.
- **Settings and limits inventory**: New `docs/SETTINGS-AND-LIMITS.md` lists configurable parameters with unit, default, enforced bounds and source location.

## [0.6.27] - 2026-12-16

### Added
- **HP 3458A Parallel Multi-Meter Datalogger Workspace (`Pandora-3458A`)**:
  - Added the **Datalogger** pane between **Meters & Schedule** and **Tempco & CSV Logs** for timed parallel sampling across all active 3458A meters.
  - Added unique per-meter configuration parameters: Function (`DCV`, `ACV`, `OHM` 2W, `OHMF` 4W, `DCI`, `ACI`, `FREQ`), human-readable fixed or `AUTO` Range, floating-point `NPLC`, `OCOMP` (`ON`/`OFF`), `Delay` (`ON`/`OFF` + seconds), Input Impedance (`10M` via `FIXEDZ ON` / `HiZ` via `FIXEDZ OFF`), ACV Mode (`SYNC`, `Random`, `Analog`), floating-point `Aperture` (`APER`), and ACV Bandwidth (`ACBAND <start>,<stop>`).
  - Implemented one-time per-meter configuration followed by parallel `INBUF ON; TARM SGL` triggering, STB readiness polling, parallel readback, live Time-Series + GUM Type A uncertainty distribution charts, and per-sample LAN THP environmental capture when enabled.
  - Integrated automatic ACAL schedule coordination: when a scheduled `ACAL` cycle becomes due during active datalogging, datalogging pauses cleanly, executes the full `ACAL` & constant-capture cycle, reconfigures every active meter with its user-defined parameters, and resumes datalogging seamlessly.
  - Added **PDF** (vector time-series + GUM histogram/PDF), **Sandia Suncal** (`.yaml` + host `suncalf` runner), and **CSV** exporters producing both individual per-meter files and a combined multi-meter summary report.
- **HP 3458A High-Frequency AC Service Calibration (`SCAL`) & Standalone `CALSTR` Programming**:
  - Added `03458-90017` Page 32 High-Frequency AC Service Adjustment steps (`Line A: SCAL 1E5`, `Lines B-D: SCAL 10`, `Lines E-F: SCAL 1`, `Lines G-H: SCAL .1`) placed between `10000 Ω Resistance External Reference (CAL 10000)` and post-adjustment `ACAL ALL`, with explicit manual connection/synthesizer operator gates, vector wiring diagram, and `WriteGateMode::Meter3458AArtifactCalUnlocked` validation.
  - Added HP 3458A `CALSTR` manual validation (1-75 printable ASCII characters, excluding quotes and `;`) with live character counter and a password-protected **Program CALSTR Stamp** button that writes and verifies via `CALSTR?`.
- **10 kΩ Resistance Adjustment `OCOMP` & `DELAY` Sequencing**:
  - Added `OCOMP ON/OFF` toggle (default `ON`) and floating-point `DELAY` setting (default `0.2 s`) to the 10 kΩ resistance adjustment step, unconditionally transmitted in order (`OCOMP` -> `DELAY` -> `CAL`) before every resistance calibration step.

### Changed
- **HP 3458A Adjustment Timeouts, Labels & Plain-Text Security Inputs**:
  - Updated adjustment procedure timeouts to fit full hardware durations: `CAL 0` (Front & Rear) = `430 s`, `CAL 10` = `180 s`, `CAL 10000` = `680 s`, `SCAL` = `180 s`, and `ACAL ALL` >= `900 s`.
  - Displayed the Adjustment Unlock Password and 3458A Security Code in plain text instead of masked wildcard characters.
  - Renamed step labels to `10 V DC External Reference (CAL 10):` and `10000 Ω Resistance External Reference (CAL 10000):`.

## [0.6.26] - 2026-12-15

### Changed
- **Emergency Stop Redesigned into True "Reset All" Across All Pandora Applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, `Pandora-Characterization`, Web UI, MCP)**:
  - Raised a monotonic abort/epoch fence (`reset_epoch`) and discarded pending queued commands in both the calibration/verification and `CAL? 72` monitor workers the instant **Reset All** (or `Esc` / `POST /api/reset-all` / `POST /api/emergency-standby` / `pandora_reset_all`) is triggered, preventing any aborted worker from sending trailing hardware commands.
  - Issued OEM dialect-specific Standby/Output-OFF -> IEEE-488 Device Clear (`clear()`) -> Reset sequences across every supported instrument family: SCPI (`STBY` / `:OUTP OFF` -> `clear()` -> `*RST` + `*CLS`, parking Fluke 5790A/B safely on `1000 V`), HP 3458A HPL (`clear()` -> `RESET`, never `*RST`), Datron 4708/4808 R2D2 (`O0=` -> `clear()` -> `O0=`, never `*RST`), Keithley 2602/2635A TSP (`smua/smub.source.output = 0` -> `clear()` -> `reset()`), Keithley 237 DDC (`N0X` -> `clear()` -> `J0X`), and HP 4142B (`CL` -> `clear()` -> `DZ` + `*RST` + `*CLS` + `CL`).
  - Returned application state cleanly to Start/Idle with zero subsequent bus polling or keep-alive traffic and renamed Emergency Stop controls consistently to **Reset All** across desktop headers, left rails, Characterization, Web UI, and MCP.

### Fixed
- **Hardware Safety, Interlocks, Calibration Backups & Transport Hardening**:
  - **Paused Emergency Stop Safety (`engine.rs`)**: Made `wait_if_paused()` return `Result<(), CampaignAbort>` and checked abort immediately at all 6 pause sites so pressing Reset All while paused never energizes (`OPER`) the next point.
  - **Mandatory Pre-Calibration Backups (`engine.rs`, `vault.rs`)**: Enforced actual capture and on-disk verification of mandatory calibrator EEPROM backups inside `PreflightAndBackup` (aborting if backup fails), switched Datron X0..X8 store backups to checked atomic temp-file write + rename + read-back verification, and sanitized pre-restore backup filenames using the live unit's serial with checked `fs::rename`.
  - **Honest Standby & Post-Fault Verification (`fluke5700.rs`, `engine.rs`)**: Stopped `standby()` from treating unparseable `ISR?` replies as confirmed standby, fixed the real-hardware retry branch, propagated write/readback errors from `reset_safe_after_fault()` so unconfirmed standby reports `InstrumentStateUnknown` instead of "halted safely", and always attempted calibrator `standby()` before clearing the bus on point timeouts even with "Don't stop on faults" enabled.
  - **Real Electrical HV 2-Wire Sense-Lead Interlock (`engine.rs`)**: Implemented the passive `10 kOhm` 2-wire (`OHM`) vs 4-wire (`OHMF`) electrical interlock before `> 200 V` 2-wire HV energization so connected 3458A `HI/LO SENSE` leads trip a safety abort.
  - **Self-Test, Zero & 3458A Backup Integrity (`fluke5700.rs`, `fluke5790a.rs`, `hp3458a.rs`)**: Treated unreadable `*TST?` / `AUXERR?` replies and 5790A `DIAG ALL` / `CAL_ZERO` timeouts as errors instead of pass, and failed 3458A calibration backups if `CALNUM?`, `TEMP?`, or any requested `CAL?` constant fails to query or parse.
  - **Write Gate, Instrument Limits & Polarity (`gate.rs`, `fluke5790a.rs`, `engine.rs`, `smu/mod.rs`)**: Blocked embedded CR/LF newlines inside GPIB commands in `check_gate()`, enforced the Fluke 5790A/B `1000 V` INPUT 1/2 ceiling, preserved true signed DC readings from the 5790A instead of forcing nominal sign, rejected unsupported functions in Datron linearity sweeps instead of falling through to DC volts, and kept `SmuOutputGuard` armed until all output-OFF writes succeed.
  - **VXI-11 & Prologix `clear()` Recovery (`vxi11.rs`, `prologix.rs`)**: Reconnected broken VXI-11 links inside `clear()` before sending `DEVICE_CLEAR` (never clearing `desync_suspected` on failure), and updated Prologix `clear()` to send `++clr` without bus-wide `++ifc` by default, drain until quiet, restore shared timeouts, and preserve `desync_suspected` on I/O errors.

## [0.6.25] - 2026-12-15

### Changed
- **Clean Application, CLI & Web Page Titles Across All Pandora Applications (`Pandora-57xx`, `Pandora-3458A`, `Pandora-Datron`, `Pandora-Characterization`, Web UI)**:
  - Removed the `— Made possible by instock901.com` attribution suffix from desktop window title bars, `--version` / startup title banners, and embedded Web UI static `<title>` and dynamic `document.title` values.
  - Preserved `instock901.com` credits in `README.md` and the in-app `About` dialogs.

## [0.6.24] - 2026-12-15

### Changed
- **Refined Attribution & Technical Reference Placement Across All Pandora Applications (`Pandora-57xx`, `Pandora-3458A`, `Pandora-Datron`, `Pandora-Characterization`, Web UI, README)**:
  - Removed `xDevs.com` from desktop window title bars, browser `<title>` / `document.title`, Web UI About badge chips, CLI startup/help/version/headless banners, and the top `README.md` banner, keeping `instock901.com` (and BCC shoutout) in those placements.
  - Scoped `xDevs.com` mentions in the desktop/Web `About` dialogs and `README.md` to citing used technical reference materials and published metrology articles (matching `PANDORA.md`).

## [0.6.23] - 2026-12-15

### Added
- **Point & Row Annotations Across Graphs, Tables, Exports, and Reports (`Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`, `Pandora-Characterization`, Web UI)**:
  - Added optional backward-compatible `annotation: Option<String>` (`#[serde(default)]`) fields to `Cal72Sample`, `RangePointResult`, `LinearityPointRecord`, `AcFlatnessPointRecord`, and `ViSamplePoint`, persisted in a trailing optional `annotation` CSV column (existing logs without the column load cleanly) and included in JSON datasets, CSV/TSV copy-paste, CSV exports, and PDF certificate notes.
  - Added an **`Annotate`** action to the graph-point right-click context menu (both native desktop `egui_plot` and embedded Web UI canvas) that jumps to the exact row in the data table and focuses its inline **Annotation** editor for immediate text entry.
  - Added inline **`Annotation`** editing columns to the `Pandora-3458A` Raw Log / CSV table (persisted atomically via `EngineCommand::SetCal72SampleAnnotation` and `POST /api/cal72/annotate`), `Pandora-57xx` / `Pandora-Datron` Calibration Results matrix (respecting `wants_keyboard_input()` so grid shortcuts and drag-selection copy continue to work seamlessly), and `Pandora-Characterization` Data Table.
  - Displayed existing point annotations in graph hover tooltips and marked annotated points with diamond cues on `Pandora-3458A` drift plots.

### Changed
- **Credits, Window Titles, About Dialogs, README & CLI Launch Banners Across All Pandora Applications**:
  - Credited **instock901.com** (`http://instock901.com/` — thanking the awesome team there with a shoutout to **BCC**) alongside **xDevs.com** (`https://xdevs.com/`) with clickable links in the desktop `About` dialogs (`Pandora-57xx`, `Pandora-3458A`, `Pandora-Datron`, `Pandora-Characterization`), embedded Web UI `About` modal, and repository `README.md`.
  - Updated window title bars, browser `<title>` / `document.title`, and compact CLI startup/help/version/headless banners across all four Pandora executables to credit both **`xDevs.com`** and **`instock901.com`** (with shoutout to **BCC** in CLI banners).

### Fixed
- **HP 3458A VFD Display State Sync on Restart / Upgrade (`Pandora-3458A`)**:
  - Updated `Cal72Worker::handle_load_or_resume()` and delayed-start monitoring to synchronize every enabled 3458A slot's front-panel VFD state asynchronously off the UI thread (respecting `prepare_for_queries()` and `release_to_free_run_keeping_display()`), re-applying persisted `DISP OFF,' '` blanking (verified via `DISP?`) when resuming with blanking enabled or polling `DISP?` non-destructively so the UI immediately reflects the physical meter's live VFD state on startup/upgrade and on every subsequent cycle.

## [0.6.22] - 2026-12-15

### Added
- **Keithley 237 High-Voltage SMU Driver Library & Offline Reference Docs (`cal5700-instruments::smu::keithley237`, `Pandora-Characterization`)**:
  - Added full native IEEE-488.1 Device-Dependent Command (DDC) driver support for the **Keithley 237** High-Voltage Source-Measure Unit (`236 / 237 / 238` family): `U0X` identification, `N0X`/`N1X` Standby/Operate, `O0X`/`O1X` 2-wire Local / 4-wire Kelvin Remote sense, `F0,0X`/`F1,0X` DC and `F0,1X`/`F1,1X` Sweep modes, `V0X`/`V1X` 1100 V range control, `L` compliance, `B` bias, `Q1`/`Q2` linear and logarithmic sweeps, `S0X`–`S3X` integration times, `G5,0,0X` Source+Measure parsing with hardware `N`/`O` compliance prefix detection, `H0X` immediate trigger, and read-only `U1X`–`U9X` status/error diagnostics.
  - Modeled the two-tier Keithley 237 Safe Operating Area (`±110 V` @ `±100 mA` and `±1100 V` @ `±10 mA`, `11 W` max, `10 fA` 5-digit resolution), Triax Driven Guard wiring schematics, and 3-pin mini-DIN lid Interlock safety checklist, plus embedded offline `operation.md`, `communication.md`, and `service.md` documentation.
  - Extended `WriteGateMode::SmuCharacterization` to unconditionally permit `N0X` emergency standby, block `C<step>X` calibration writes, and require explicit `> 100 V` high-voltage unlock for `V1X`, `B`/`A`/`L` > 100 V, and `Q` sweeps > 100 V.
- **Configurable Single / Dual / Multi-VI Curve Display Grid (`Pandora-Characterization`)**:
  - Replaced the single-plot VI-Tracer view with a configurable **Single VI**, **Dual VI (Side-by-Side)**, **Dual VI (Stacked)**, and **Multi-VI Grid** workspace scaling up to **`8` concurrent VI plots** to match maximum modular mainframe / multi-SMU channel capacity (including a one-click **`Match HW Channels`** action).
  - Added independent per-pane configuration (`⚙`): bound hardware channel/slot, X/Y physical quantities (`Voltage`, `Current`, `Power`, `Step`, `Conductance`), Linear or Log10 scaling on either axis, Auto vs Fixed plot bounds, Compliance Limit badges (`I-LIMIT` / `V-LIMIT`) with cross markers, and dashed **Golden Reference** trace overlays (`Pin Golden Ref` / `Clear Ref`).

### Changed
- **xDevs Attribution Across All Pandora Applications (`Pandora-57xx`, `Pandora-3458A`, `Pandora-Datron`, `Pandora-Characterization`, Web UI)**:
  - Added **`Made possible by xDevs`** to every desktop window title bar, embedded Web UI `<title>` / `document.title` and About modal, and CLI launch/help/version/headless startup banners across all four Pandora executables.

## [0.6.21] - 2026-12-15

### Added
- **New Standalone Application: `Pandora - Characterization` (`Pandora-Characterization`, first function: `VI-Tracer`)**:
  - Added a standalone interactive I-V curve tracer and semiconductor/component characterization executable (`Pandora-Characterization`) with independent local settings (`Pandora-Characterization.local.json`), non-blocking background sweep worker, and headless `--smoke` verification.
  - **Multi-Family SMU Driver Library & Embedded Offline Docs (`cal5700-instruments::smu`)**:
    - Added typed capabilities, compliance/power SOA envelopes, command generators, reply parsers, RAII drop-to-output-off guards (`SmuOutputGuard`), and co-located offline reference guides (`operation.md`, `communication.md`, `service.md`) for:
      - **Keithley 2400** (SCPI, ±210 V / ±1.05 A / 22 W, 2W/4W Kelvin, Guard)
      - **HP / Agilent 4142B** (Modular 8-slot DC Source/Monitor mainframe + plug-in module catalog: `41420A` HPSMU, `41421B` MPSMU, `41422A` HCU, `41423A` HVU, `41424A` VS/VMU, `41425A` AFU, and `GNDU`, with `UNT?` slot parsing)
      - **Keithley 2602** (Dual-Channel TSP/Lua `smua`/`smub`, ±40.4 V / ±3.03 A / 40.4 W per channel)
      - **Keithley 2635A** (Low-Current TSP/Lua `smua`, ±202 V / ±1.515 A, `1 fA` resolution, Triax Guarded Force/Sense, mandatory hardware Safety Interlock above 40 V)
      - **Keysight / Agilent U2722A** (3-Channel USB Modular SMU SCPI `@1`/`@2`/`@3`, ±20 V / ±120 mA per channel)
  - **VI-Tracer Core Sweep Engine & Parameter Extraction (`cal5700-core::vi_tracer`)**:
    - Supports 2-terminal topologies (Diode/LED, Zener/Breakdown, Resistor/Linear) and 3-terminal transistor families (BJT `Ic` vs `Vce` stepped `Ib`, MOSFET `Id` vs `Vds` stepped `Vgs`, JFET `Id` vs `Vds` stepped `Vgs`) with Linear, Dual/Hysteresis, and Logarithmic sweep spacing, automatic parameter extraction (`R`, `Vf`, `Vz`, `hFE`, `gm`, `Idss`, `Pmax`, compliance count), physics-based offline simulated DUT bench, and full-precision CSV/JSON export.
  - **Test-Specific Connection & Wiring Diagrams (`Pandora-Characterization`)**:
    - Added an interactive visual schematic workspace tailored to the active SMU family, plug-in module, 2-wire vs 4-wire Kelvin sense, driven guard/triax shield, and 2-terminal or 3-terminal DUT pinout, paired with a pre-output compliance & interlock safety checklist.
  - **SMU Transport Safety Gate (`cal5700-transport`)**:
    - Added `WriteGateMode::SmuCharacterization { allow_hv_above_100v }` enforcing `> 100 V` high-voltage unlock across SCPI, HP 4142B native, and TSP/Lua voltage commands, blocking calibration/NVM writes, and unconditionally permitting emergency output-off commands (`:OUTP OFF`, `CL`, `smua/smub.source.output = OUTPUT_OFF`, `OUTP OFF, (@1:3)`) in every mode.

## [0.6.20] - 2026-12-15

### Added
- **Non-Destructive `Set as Epoch / Origin` & `Reset Epoch / Origin to Start` (`Pandora-3458A`, `cal5700-core`, Web UI)**:
  - Added **`Set as Epoch / Origin`** to the graph-point right-click context menu across all `Pandora-3458A` Stacked Monitor and Unit Deep Analyzer plots (both desktop and embedded Web UI).
  - Non-destructively re-anchors elapsed time (`Day 0.000` / `0.0 h`) and baseline constant `c0` (`Δ = 0.000 ppm`) to the selected sample, recalculating all drift regressions (`ppm/day`, `ppm/yr`), SN18A verdicts, confidence bands, residuals, projections, Allan deviation, 253-constant deltas, and Raw Log / Sample Log table `Δ ppm` from that origin forward while keeping underlying CSV logs completely untouched.
  - Added a discoverable **`Reset Epoch / Origin to Start`** control in both the plot right-click menu and the analysis toolbars (alongside `Full Session` / `Reset Zoom` in `Stacked Monitor`, `Unit Deep Analyzers`, Raw CSV Log, and Web UI), paired with an unmistakable active origin badge displaying the exact origin sample number and UTC timestamp whenever a custom epoch is active.

### Changed
- **Unnumbered Peer Navigation Labels (`Pandora-3458A`, Web UI)**:
  - Removed sequential numeric prefixes (`1.`, `2.`, ..., `7.`) from `Pandora-3458A` left-rail navigation items (`Stacked Monitor`, `Meters & Schedule`, `Tempco & CSV Logs`, `I/O Stream Log`, `Session & Data Import`, `Adjustment`, `Service`), collapsed header view selector, section headings, inline help cross-references, and the embedded Web UI rail.

## [0.6.19] - 2026-12-15

### Added
- **LAN THP Environmental Stability Correlation & Charts (`Pandora-3458A`, `cal5700-core`)**:
  - Wired active LAN THP sensor polling (`env_temp_c`, `env_rh_pct`, `env_pressure_hpa`) into every scheduled `Pandora-3458A` capture cycle when enabled.
  - Added `ThpEnvironmentalAnalysis` to `DeepSlotAnalysis` computing OLS sensitivity (`ppm/°C`, `ppm/%RH`, `ppm/hPa`), `R²`, and internal-minus-ambient thermal rise (`TEMP? - env_temp_c`).
  - Added a dedicated **`THP`** mode to the Deep Analyzer Tab 1 bottom-right chart with Ambient °C / Humidity %RH / Pressure hPa scatter plots and OLS trend lines.
- **Mouse-Wheel Selector Stepping (`Pandora-3458A`)**:
  - Rolling the mouse wheel while hovering over dropdown selectors (`Constant:` in Deep Analyzer and Stacked Monitor, `Cycle Mode:`, `Focus Unit:`, and `Target 3458A:` in Adjustment/Service) increments/decrements the selected parameter without opening the dropdown (preserving `Ctrl+Wheel` UI zoom).
- **HP 3458A `6. Adjustment` Workspace (`Pandora-3458A`)**:
  - Added the password-protected external artifact adjustment procedure (`CAL 0` Front/Rear, `CAL 10`, `CAL 10E3`, post-adjustment `ACAL ALL`, security code, and `CALSTR` stamp) directly into the `Pandora-3458A` left navigation rail.
- **HP 3458A `7. Service` Workspace: Self-Test, Diagnostics & CalRAM Read/Write (`Pandora-3458A`, `cal5700-instruments`, `cal5700-transport`)**:
  - Added Instrument Footprint & Condition readout (`ID?`, `REV?`, `OPT?`, `TEMP?`, `CALSTR?`, `CALNUM?`, decoded 15-bit `AUXERR?` register, `ERRSTR?` queue drain, `CAL? 2941` overloads, `CAL? 2,1`, `CAL? 1,1`, `CAL? 72`).
  - Added non-blocking built-in Self-Test (`TEST`), service `ACAL` actions (`DCV`, `OHMS`, `AC`, `ALL`), `SETACV SYNC` A2 PCBA diagnostic mode, `RESET + PRESET NORM`, 253-constant `.dsv` dump, and a unified Self-Test & Fault/Condition History table.
  - Added `U132` (`DS1220Y`, 2048-byte) CalRAM **Read/Backup** (open, no password required) and **Test Write / 4-Phase Staged NMI Write / 2048-Byte Verify** (strictly gated by both the unlock password and `WriteGateMode::Meter3458ACalRamWriteUnlocked`), with attribution to Ian Johnston's WinGPIB in the Service workspace and About modal.
- **`CALSTR?` History Recording (`Pandora-3458A`, `cal5700-core`)**:
  - Queries `CALSTR?` during monitoring cycles, persists it in a backward-compatible `calstr` CSV column on `Cal72Sample`, and displays it in the Deep Analyzer header and Raw Log table.

### Changed
- **Idle State Label (`Pandora-3458A`, `cal5700-core`)**:
  - Renamed scheduled idle/pending state displays from `"SOAK"` / `"WARMING UP"` to **`"Idle, pending"`** (and `"IDLE"` in compact rail badges).
- **Streamlined Left Navigation Rail (`Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`)**:
  - Removed the duplicate `"5. Web & OS Service"` left-rail pane in `Pandora-3458A` (covered by the right-side **Options** drawer).
  - Removed the duplicate `"◀ Hide"` button inside the left panel, keeping the header **`◀ Panels`** toggle as the single collapse/expand control.

### Fixed
- **Non-Aborting Fault Capture During Monitoring Runs (`cal5700-core`)**:
  - Cycle faults and `ERRSTR?` errors are now captured directly into the affected meter's history log (`event_kind = "FAULT"`, `err_codes`) without aborting the multi-meter monitoring schedule when instruments remain responsive.

## [0.6.18] - 2026-12-14

### Changed
- **Intuitive Front-Panel VFD `ON` / `OFF` Toggle (`Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`)**:
  - Replaced the `"Blank VFD (DISP OFF,' ')"` checkbox and separate `"VFD ON"` badge with a unified segmented **`Front Panel VFD: [ ON | OFF ]`** toggle control across `Pandora-3458A` slot cards and the HP 3458A settings panel in `Pandora-57xx` / `Pandora-Datron`.
  - Directly reflects confirmed hardware `DISP?` state and displays explicit **`Pending...`** / **`Pending (cycle)...`** or **`UNKNOWN`** status pills whenever a command is queued/in-flight or hardware state is unverified.

### Fixed
- **HP 3458A Front-Panel VFD Command Ordering, Error Visibility & Trigger Release (`cal5700-instruments`, `cal5700-core`, `Pandora-3458A`)**:
  - Fixed a Device Clear ordering race where toggling VFD blanking on a fresh `Hp3458ADriver` session wrote `DISP OFF,' '` before `prepare_for_queries()`, causing the subsequent `DISP?` query to issue IEEE-488 Selected Device Clear right on top of `DISP OFF,' '` and read back `1` (`VFD ON`). `prepare_for_queries()` now runs strictly before `DISP OFF,' '` / `DISP ON`.
  - Restored free-running trigger arm (`TARM AUTO`) after every live VFD toggle via `release_to_free_run_keeping_display()` (when blanked) or `release_to_free_run()` (when ON) so the 3458A is never left stuck in `TARM HOLD`.
  - Eliminated silent swallowing of leased-meter, bus-lock timeout, connection, write, and `DISP?` verification failures: all failures now log explicit warnings and set hardware VFD state to `UNKNOWN` rather than leaving a stale `VFD ON` indicator.
  - Persisted `Pandora-3458A` per-slot VFD preference via `persist_local_state()` on toggle and preserved a slot's `OFF` preference across one-shot `Capture Now` runs while still restoring `DISP ON` on Stop, Abort, Disconnect, and Release to Local.

## [0.6.17] - 2026-12-14

### Fixed
- **Datron 4708 / 4808 Combined `FxRx=` Function & Range Switching (`cal5700-instruments`)**:
  - Updated `Datron4708Driver` to emit atomic combined `FxRx=` R2D2 strings (e.g. `F2R1=` for `100 µA` DCI, `F3R1=` for `100 µA` ACI, `F0R6=` for `10 V` DCV, `F4R2=` for `10 Ω` Resistance) whenever switching function or range in `O0=` standby, preventing Option 40 DCI/ACI function-switch rejections when transitioning from higher-numbered voltage/resistance ranges (`R6..R9`), while preserving single-range linearity sweeps without redundant `FxRx=` writes.
- **Datron `RS1` & `RS3` Wiring Diagrams and Operator Prompts (`Pandora-Datron`)**:
  - Fixed `RS1` 4-Wire Kelvin DCV/ACV wiring diagram and help text so Datron `I+` and `I-` route to `INPUT HI` and `INPUT LO` on the 3458A for 4-wire Kelvin voltage sensing (while keeping `RS1-4W` resistance routing `I+`/`I-` to `HI SENSE`/`LO SENSE`).
  - Fixed `RS3` Direct Current and `RS3` External Shunt (`A40B` / `4600`) wiring diagrams and help text so return current routes from Datron `I-` (not `Lo`) to `3458A INPUT LO` and `Shunt I-`.
- **Fluke 5790A / 5790B Bench Connection & Independent Alternate ACV / ACI Suites (`Pandora-Datron`, `Pandora-57xx`)**:
  - Restored the `Fluke 5790A / 5790B AC Measurement Standard` configuration card in `1. Bench Connection -> Optional Configurations` for `Pandora-Datron` alongside `Datron Model & Installed Options`.
  - Prevented `Connect & Verify` from attempting to open a VISA/GPIB session to a Fluke 5790A/5790B when 5790A is not enabled or selected.
  - Restored independent separation between standard HP 3458A `ACV`/`ACI` suites and `Alternate ACV via Fluke 5790A` / `Alternate ACI via Fluke 5790A` so operators can run standard 3458A ACV/ACI alone, Alternate 5790A ACV/ACI alone, or both in the same campaign.
  - Hidden Fluke 5790A/5790B configuration rows (`5790A Input`, `5790A Guard`, `5790A Resolution`, `5790A Digital Filter`, and `Fluke 5790A pre-run commands`) inside `Reference Measurement & Timing` whenever 5790A is inactive.
- **Top Header Narrow-Screen Wrapping & Deduplicated Controls (`Pandora-Datron`, `Pandora-57xx`)**:
  - Switched the wrapped right-hand top-bar control cluster to `horizontal_wrapped` on narrow/tiny viewports so top-bar buttons wrap cleanly across rows without overlapping.
  - Kept a single left-panel hide/show control on calibrator suites (`◀ Hide` in the left rail / `☰ Show Panels ▶` in the top bar) and removed duplicate `Config` / `Session` actions from `Options` and `Tools` on calibrator suites.

## [0.6.16] - 2026-12-14

### Added
- **Fluke 5790B Support & Auto-Detection (`Pandora-57xx`, `Pandora-Datron`)**:
  - Added `Fluke5790Model` (`Fluke 5790A` / `Fluke 5790B`) selection in `1. Bench Connection` with automatic `*IDN?` model detection during GPIB bus scans and bench connection.
- **Fluke 5790A / 5790B Maintenance & Diagnostics (`Service & Backups`)**:
  - Added dedicated controls for **Self-Test** (`*TST?` + `DIAG ALL` with `DIAGFLT CONT`), **Calibration Report Readback** (`CAL_DATE?` + `CAL_RPT?` with extended 120 s timeout and `.txt` export + inline viewer), and **Internal DC Zero** (`CAL_ZERO`) across both `Pandora-57xx` and `Pandora-Datron`.
- **Dual PDF Certificate Export (`Results & Plots`)**:
  - Saving a PDF certificate from `Results & Plots` now writes two paired files in the same output directory: a **Simplified Summary PDF** (`*_summary.pdf`, containing the Calibration & Verification Certificate table and Performance Overview chart) and the **Full PDF** (`*.pdf`, adding the Per-Point Sample Readings & Measurement Uncertainty pages).
- **New `8. DUT WBV Test` Workspace (Option 03 Wideband ACV Flatness)**:
  - Added a dedicated `DUT WBV Test` section between `DUT AC Flatness` and `Service & Backups` for `10 Hz .. 30 MHz` Wideband ACV flatness characterization using calibrator Option 03 (`WIDEBAND ON`) / Datron Option 70 and Fluke 5790A/5790B Option 03 `WBND` input (`<= 7.0 V RMS`).
- **Explicit Standalone `GATE` Rows in `3. Test Point Protocol`**:
  - Added a `+ Add Gate` button and `GATE` function row type in `3. Test Point Protocol` (reorderable via drag handle and editable inline) so operator wiring/safety pauses can be authored explicitly inside any protocol.

### Changed
- **Fluke 5790A / 5790B AC Voltage Envelope Raised to 1200 V RMS**:
  - Raised `WriteGateMode::ExtendedStandardOutput` (Fluke `OUT` and Datron `F1`) and `Fluke5790ADriver` `INPUT1`/`INPUT2` ACV ceilings to `1200 V RMS` (`~1697 V pk`) while keeping HP 3458A `VerificationOutput` strictly locked at `700 V RMS / 1000 V pk`.
- **DUT AC Flatness & WBV Interpolated 2D Surface, Minor Ticks & Log10 PDF Report**:
  - Replaced the round-dot 2D `Freq x Amp` scatter plot with a smooth inverse-distance interpolated 2D color surface (with measured grid markers overlaid) and added minor ticks on both logarithmic and linear frequency axes.
  - Updated `write_ac_flatness_pdf_report` with a dedicated Page 2 interpolated 2D surface chart and an enforced `log10` horizontal frequency scale (`1 Hz .. 1.2 MHz` for AC Flatness; `10 Hz .. 30 MHz` for WBV).
- **Cleaner Header Bar, Table Cell Margins & Context-Aware `NPLC`**:
  - Removed trailing `v` indicators from header dropdown buttons, deduplicated `Config` vs `Options` menu entries, and removed the redundant `REC` button from the top header.
  - Added 2 px inner cell margins around all table text in `Grid` and bumped protocol row heights to prevent clipping.
  - Disabled/grayed out `NPLC` controls (with explanatory tooltip) across `2. Calibration Settings`, `3. Test Point Protocol`, `DUT Linearity`, `DUT AC Flatness`, and `DUT WBV Test` whenever Fluke 5790A/5790B is the active detector and HP 3458A is not used.

### Fixed
- **DUT AC Flatness Frequency Readback Mismatch**:
  - Rounded logarithmic and sweep programmed frequencies to integer Hz and aligned Fluke 57xx frequency readback verification tolerance with hardware 4-significant-digit quantization so valid points no longer fail with false `Output readback verification failed` errors.
- **HV Gate Wiring Input Respecting Configured `INPUT 1` / `INPUT 2`**:
  - Fixed `WiringGroup::Extended5790AAcv` to respect the user's configured `meter_5790a_input` (`INPUT 1` vs `INPUT 2`) instead of prompting `INPUT 2` above `220 V` when `INPUT 1` is selected for all points.
- **Header Notification Banner Padding & Truncation**:
  - Expanded the header toast clip region to prevent border stroke clipping, aligned vertical height with header buttons, and explicitly bounded label width so long notifications truncate cleanly with `...` without clipping the dismiss button.

## [0.6.15] - 2026-12-14

### Fixed
- **Cross-Platform Linux/macOS Compilation (`cal5700-gui`)**:
  - Split `hidden_command` in `service_manager.rs` into explicit `#[cfg(windows)]` and `#[cfg(not(windows))]` implementations so non-Windows builds with `-D warnings` no longer fail on an unused `mut` binding when `CREATE_NO_WINDOW` is omitted.

## [0.6.14] - 2026-12-14

### Added
- **Graph Point Right-Click Context Menu (`Pandora-3458A` Desktop & Web UI)**:
  - Stationary right-clicks on plotted datapoints (without interfering with right-drag box zoom) open a context menu displaying **`Time Stamp`** (exact UTC timestamp + elapsed day; clicking copies to clipboard) and **`Show in table`** (jumps to the Raw Log / CSV table, scrolls to the exact sample row, and highlights it).
- **`6. Session & Data Import` Workflow Step (`Pandora-3458A`)**:
  - Added a dedicated numbered left-panel step consolidating **Session Data Reload** (reload saved CSV histories), **New Fresh Session** (archive CSVs & reset Day-0), and **Import Data for Analysis** (all supported external log importers and example templates).

### Changed
- **Upright Horizontal Y-Axis Labels (`Pandora-3458A`)**:
  - Replaced sideways 90°-CCW vertical Y-axis text with crisp upright horizontal axis labels positioned cleanly above the left Y-axis gutter across Stacked Monitor, Small Multiples, and Unit Deep Analyzer plots.
- **Streamlined `Pandora-3458A` Top Bar & Left Panel**:
  - Moved the **Background Daemon** status card to the top of the left rail and removed redundant left-panel banner text and the redundant `"Resumed active background CAL? 72 monitoring schedule"` status line.
  - Removed the top-bar `Session` and `Import Log` dropdowns (eliminating the duplicate `Stop Monitoring` entry), consolidated diagnostic log saving into the `Options` drawer, and moved the live **`Next cycle: HH:MM:SS`** countdown to the left side of the top bar.
  - Renamed **`Capture Cycle`** to **`Capture Now`** across the desktop header, embedded Web UI, and empty-plot guidance text.

### Fixed
- **Non-Blocking OS Service Queries & Controls (`Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`)**:
  - Moved OS service status queries (`sc.exe`, `systemctl`, `launchctl`) and service install/start/stop/restart/uninstall actions onto background worker threads with `CREATE_NO_WINDOW` on Windows, eliminating the first-click stall when opening the `Options` drawer or `Web & OS Service` panel and showing an explicit `CHECKING...` indicator while queries run.

## [0.6.13] - 2026-12-14

### Added
- **HP 3458A Front-Panel VFD Display Blanking (`Pandora-3458A`, `Pandora-57xx`, `Pandora-Datron`)**:
  - Added HPL `DISP OFF,' '`, `DISP ON`, and `DISP?` support in the `Hp3458ADriver` and behavioral simulator (including `WriteGateMode::ReadOnly` allowance so passive monitoring and cleanup paths can always query and restore the VFD).
  - Exposed a persisted **`Blank VFD during runs (DISP OFF,' ')`** option (default OFF / display ON) per-slot in `Pandora-3458A` (`2. Meters & Schedule`) and in `HP 3458A Metrology Settings` (`1. Bench Connection`) in `Pandora-57xx` and `Pandora-Datron`.
  - Supports live toggling during active remote runs and monitoring, displays the queried/known `VFD OFF` / `VFD ON` state in settings and on the 3458A readout header, and always restores `DISP ON` cleanly on Stop, Abort, Disconnect, and **Release Instruments to Local Control**.
- **ARM64 & Intel macOS Release Asset Mapping**:
  - Extended the on-demand GitHub Releases updater (`updater.rs`) with explicit platform labels and binary asset mappings for `linux-arm64`, `windows-arm64`, and `macos-amd64` alongside existing `windows-amd64`, `linux-amd64`, and `macos-arm64` targets.

### Fixed
- **Live Scheduled Interval Rescheduling (`Pandora-3458A`)**:
  - Changing the scheduled ACAL/monitoring interval (or simulated accelerated tick) in `2. Meters & Schedule` while a session is already running now propagates immediately to the active monitor worker via `UpdateCal72Schedule`, recalculating `next_due_utc` from `last_cycle_utc + new_interval` (running promptly if already past due), persisting the updated checkpoint, and refreshing the live countdown without requiring Stop and Restart.
- **Linux ARM64 (`aarch64-unknown-linux-gnu`) VISA FFI Portability**:
  - Switched VISA C-string function pointers and description buffers in `cal5700-transport/src/visa.rs` from `i8` to `std::ffi::c_char` (while keeping binary I/O payloads as `u8`) and added `/usr/lib/aarch64-linux-gnu/libvisa.so` to the Linux VISA search list so ARM64 builds compile cleanly without `E0308` signedness mismatches.
- **`Same-TEMP? Match` Legend Entry (`Pandora-3458A`)**:
  - Added the gold open-circle **`Same-TEMP? Match`** marker to the external legend of Deep Analyzer Tab 1 (`1. Performance metrics`) whenever iso-thermal matched points are plotted.

## [0.6.12] - 2026-12-14

### Added
- **Novice Mode & Cleaner Header (`Pandora-57xx` & `Pandora-Datron`)**:
  - Added a **`Novice Mode`** toggle button in the top header that hides advanced workspace sections (`Test Point Protocol`, `Adjustments`, `DUT AC Flatness`, `Service & Backups`, `I/O Stream Log`, and `Web & OS Service`) for simplified beginner operation without altering underlying functionality.
  - Removed duplicated settings controls from the top header (Zoom, Dark/Light, Display Bezel, ENG/SCI, and Enter Full Screen) since they are already managed inside the `Options` drawer.
- **PPS Loops, Macros, Parallel Triggers & Explicit Protocol Gates**:
  - Added `@macro` / `@call` and `@for` (`in` list, linear `step`, and logarithmic `log`) expansion to the Pandora Protocol Script (`.pps`) parser.
  - Added `PARALLEL <dev1> <dev2>` / `parallel=...` multi-device trigger directives in `.pps` scripts and `EditableTestPoint`.
  - Added `GATE "<prompt>"` / `gate=...` operator confirmation gates in `.pps` scripts AND an explicit **`Gate`** column in `3. Test Point Protocol` so operators can insert STBY pause/confirmation gates directly inside any verification protocol.
- **Protocol Editor Drag-Reorder & Contextual Row Insertion (`Pandora-57xx` & `Pandora-Datron`)**:
  - Added a `≡` drag handle in the `Action` column of `3. Test Point Protocol` to reorder test points by dragging.
  - Clicking **`+ Add Point`** now inserts the new row directly beneath the currently selected row.
- **Fluke 5725A Amplifier Self-Diagnostics & Per-Calibrator Fault History**:
  - Added dedicated **`5725A Voltage Diag (DV5725)`** and **`5725A Current Diag (DI5725)`** buttons in `Service & Backups`.
  - Switched self-diagnostics to **`DIAGFLT CONT`** with realistic duration estimates (`~12 min` for mainframe, `~20 min` with `5725A`, `~7 min` for dedicated `5725A` tests), automatic `5725A` detection from `*OPT?`, and per-calibrator fault history CSV logging (`<model>_<serial>_diag_history.csv`).
- **`I/O Stream Log` Command & Fault Highlighting**:
  - Color-highlighted `OPER` (green), `STBY` (amber), and `OUT` / `OUT?` (cyan) commands in `I/O Stream Log`, and colored error and fault rows in light red across both the Bus Trace and Activity Log tables.

### Changed
- **GPIB I/O Timeout in Floating-Point Seconds**:
  - Changed `GPIB I/O Timeout` in `1. Bench Connection` and `2. Calibration Settings` from milliseconds back to floating-point seconds (`s`).
- **Lab Ambient Temp Moved to `1. Bench Connection`**:
  - Moved the manual `Lab Ambient Temp` setting out of `Reference Measurements & Bus Timing` into the `LAN THP Environmental Sensor` card in `1. Bench Connection`.
- **Unified `Sample Chart` Tab**:
  - Combined `Live / Strip Chart` and `Sample Detail` into a single unified **`Sample Chart`** tab in `Results & Plots`.
- **Embedded Web Server Auto-Start Off by Default**:
  - Changed `WebSecurityConfig::default().enabled` to `false` so the embedded Web UI server does not start automatically on launch unless enabled by the user.
- **Full-Width Stacked `Service & Backups` Layout**:
  - Repositioned `Instrument Fault Queue Viewer` below `CalCheck History Records` as stacked full-width cards with horizontally auto-scaling columns.
- **5790A Keep-Alive Amplitude (`1 mV`)**:
  - Updated the Alternate `5790A` ACV keep-alive output from `0.1 mV` to **`1 mV`** (`OUT 0.001 V, <freq> HZ; *WAI`).
- **Removed Duplicated `5790A Pre-Run Cmds` Field**:
  - Removed the redundant single-line `5790A Pre-Run Cmds:` control in `2. Calibration Settings` (retained in `Pre-Run Custom SCPI / GPIB Commands`).

### Fixed
- **Header Notification Box Clipping & Auto-Dismiss**:
  - Anchored and clipped the top header notification banner strictly inside the empty horizontal gap between existing header buttons so it never overlaps controls, and added automatic dismissal timeouts for all live messages.
- **DMM Range Significant Digits in Test Point Protocol**:
  - Fixed the `DMM Range` editor in `3. Test Point Protocol` to display full significant digits (e.g. `0.0022` instead of `0.00`).
- **Opaque, Consistent-Width GUM Histogram Bins**:
  - Enforced opaque (`alpha = 255`) histogram bars with a consistent minimum width floor relative to the X-axis span so bins never collapse into thin vertical lines on tight distributions.
- **Captured Resistance Points Display Calibrator `OUT?` Readback**:
  - Fixed `compute_point_gum_mc` for `OHM` / `OHM2W` points to use the actual calibrator `OUT?` resistance readback (`point.nominal`) instead of the rounded nominal setpoint when inspecting captured points in SI units.
- **No `RANGELCK ON/OFF` During ACV / ACI Tests**:
  - Suppressed `RANGELCK ON` and `RANGELCK OFF` commands on AC voltage and AC current functions where calibrators do not support range locking.
- **Default 57xx Protocol `DC1100V` Minimum Voltage & `10 MΩ` / `19 MΩ` 4-Wire Support**:
  - Removed the invalid `0 V` locked-range zero point on `DC1100V` (minimum output on the `1100 V` range is `±100 V`, preventing Fault `804`).
  - Raised the `OHM` 2-wire guarded wiring threshold from `10 MΩ` to `50 MΩ` so `10 MΩ` and `19 MΩ` run in 4-wire `EXTSENSE ON` (`OHMF`) configuration while `100 MΩ` remains 2-wire guarded.
- **Out-of-Band Transport Error Recovery**:
  - On out-of-band transport/timeout errors during long operations (`CAL_CHK`, `*TST?`, `DIAG`, or verification points), Pandora now clears the interface (e.g. VXI-11 `DEVICE_ABORT` + `DEVICE_CLEAR`) and returns immediately to idle with the error message instead of issuing follow-up `STBY`/`ISR?` commands that stall the bus.

## [0.6.11] - 2026-12-13

### Added
- **Per-Point Measurement Retries (`Test Point Protocol`)**:
  - Added a configurable `Retries` column (default `2`, range `0..=10`) to each test point row in `3. Test Point Protocol` so transient measurement faults retry cleanly before aborting or recording a fault.
- **Alternate `Fluke 5790A` Source Keep-Alive (`"Do not turn off source"`)**:
  - Added `"Do not turn off source (0.1 mV keep-alive between 5790A AC points)"` under `2. Calibration Settings` for Alternate 5790A ACV/ACI runs to hold a `0.1 mV` low-potential output between points instead of dropping to `STBY`, avoiding floating cables during range and frequency transitions.

### Changed
- **Simplified Desktop Table Chrome**:
  - Removed the extra `Copy`, `Copy with Headers`, `Copy Data`, and `Copy Table with Headers` toolbar buttons, the white focus outline around tables, and extra right-click context-menu chrome so desktop tables retain the clean `v0.6.9` appearance while preserving mouse click-and-drag multi-row/cell selection and `Ctrl+C` (`Cmd+C`) keyboard copy.
- **Global Session-Only Diagnostics Mode (`"Don't stop with faults or errors"`)**:
  - Made `dont_stop_on_faults` strictly session-only (`#[serde(skip)]`, always **OFF** on application launch) and wired it globally across **Performance Verification**, **DUT AC Flatness**, and **DUT Linearity** sweeps in both `Pandora-57xx` and `Pandora-Datron`.
- **Explicit Units in CalCheck Shift Reports & Tables**:
  - Formatted every shift entry in both the CalCheck PDF report and the `Service & Backups` CalCheck History table with explicit `ppm` or `%` units.

### Fixed
- **Full-Width Header Notification Banner**:
  - Removed the 80-character text cap on the top header notification box so messages fill the full available horizontal space between `Help & Wiring` and `Web Off`, ellipsizing only when text genuinely exceeds the available pixel width.
- **`Fluke 5790A` Transient Low-Level `Underrange` (`status = 5`) Recovery**:
  - Added automatic transient `status = 5` (`Underrange`) retries in `Fluke5790ADriver::measure_settled()` when the commanded nominal voltage is above the `600 µV` thermal RMS floor, absorbed transient underrange conversions during `reject_first` settling discards, and skipped redundant `INPUT`/`RANGE`/`DFILT` bus re-writes when staying on the same locked range across adjacent frequencies.

## [0.6.10] - 2026-12-13

### Added
- **Unified Spreadsheet-Grade Table Selection & Copy (`Grid` engine)** across `Results & Plots`, `Test Point Protocol`, `DUT AC Flatness`, `Service & Backups` (CalCheck, Fault Queue, Calibration Vault), `I/O Stream Log`, `Activity Log`, and `Pandora-3458A` `CAL? 72` / `Recent Readings`:
  - Single-cell click selection (synchronized with active plot point in `Results`), rectangular range drag, column-1 whole-row drag, `Ctrl+Click` / `Cmd+Click` disjoint row toggle, `Shift+Click` / `Shift+Arrows` range extension, `Ctrl+A` / `Cmd+A` visible dataset selection, `Shift+Space` current-row selection, and `F2` / double-click / right-click inline substring inspection.
  - Three structured clipboard modes: `Ctrl+C` / `Cmd+C` (exact displayed text without headers, including single `1×1` cells), `Ctrl+Shift+H` / `Cmd+Shift+H` (displayed text with headers), and `Ctrl+Shift+D` / `Cmd+Shift+D` (**Copy Data** — full-precision IEEE-754 numeric values for spreadsheets and `pandas`, unit headers or companion unit columns for mixed ranges, split THP columns, and formula-injection protection on text starting with `=`, `+`, `-`, `@`).
  - Selection and copy keyboard shortcut documentation in [`README.md`](README.md#selecting-measurements-and-copying-tables).
- **Web UI Structured Table Copy & Incremental Log Polling**:
  - Multi-cell selection + TSV copy (`Ctrl+C`, `Copy`, `Copy Data`), live-update deferral during active drag/selection, and stale-response rejection in the embedded Web UI, covered by `crates/cal5700-gui/tests/web_copy.cjs`.
  - Monotonic `activity_log_seq` and optional `?log_seq=<N>` incremental delta responses (`activity_log_delta: true`) on `GET /api/state` while keeping bare `GET /api/state` full-history compatible.
- **Embedded Unicode PDF Typography**:
  - Embedded `DejaVuSans.ttf`, `DejaVuSans-Bold.ttf`, and updated `DejaVuSansMono.ttf` with glyph-advance measurement across regular, bold, and monospace faces for clean `±`, `Ω`, `µ`, and `°C` rendering and copy-paste across PyMuPDF, PDFium, and `pypdf`.

### Changed
- **Uncapped Full-Session I/O Stream & Activity Logs**:
  - Removed the 5,000-entry hard cap from `BusMonitor`, desktop `I/O Stream Log`, `Activity Log`, abort diagnostics, and Web UI history so full multi-hour sessions remain inspectable and exportable until cleared.
  - Added `O(1)` pure-append and `O(|selected|)` pure-prepend selection remapping for 50k+ live traces, zero-allocation ASCII case-insensitive filtering with cached filtered indices in `I/O Stream Log`, and pre-sized diagnostic export buffers.

### Fixed
- Fixed missing top/left outer selection borders on row `0` and column `0` in `Grid`.
- Fixed `Escape` leaking from grid selection clearing into fullscreen-exit handlers, focus surrender when clicking/resizing column headers, and keyboard interception while another text widget is editing.
- Fixed stale selections and synchronized plot highlights surviving dataset/profile/snapshot switches with reused `0..N` indices.
- Fixed PDF banner title collisions with the right status badge (`232 mm`), adjacent header collisions (`Test Point` / `Cal Range`) via `1.55 mm` inter-column gutters and per-column alignment, and AC Flatness / Linearity X-axis tick labels overflowing past the `287 mm` border.

## [0.6.9] - 2026-12-12

- Added slide-out `Options` drawer and hideable left navigation rail across the desktop suite.
- Fixed swapped `Dark` / `Light` theme toggle labels.
- Added explicit empty-plot placeholders before first sample capture and a collapsible `Recent Readings` table chevron (default 5 rows, configurable) on the `Pandora-3458A` Stacked Monitor.

## [0.6.8] - 2026-12-12

- Rendered `Pandora-3458A` Stacked Monitor graphs and controls immediately on Day-0 and 1-sample baselines.

## [0.6.7] - 2026-12-12

- Added immediate GPIB bus clear recovery and `Fluke 5790A` `1000 V` safety range parking on stop, abort, or timeout.
- Introduced **Pandora Protocol Script (PPS)** v1.0 (`docs/PPS-SPEC.md`) and Draw.io architecture diagrams (`docs/architecture/`).

## [0.6.6] - 2026-12-12

- Expanded full-range calibration protocols, `Fluke 5790A` granular AC suites, `Datron 4808` protocol fixes, password-free dry-run adjustment preview, and full-screen tablet mode (`Escape` / exit button).

## [0.6.5] - 2026-12-11

- Added selectable VFD display themes, redesigned `Connect the Bench` UX with inline simulator profiles and collapsible optional hardware settings, embedded MCP server support, and live plot / results selection fixes.

## [0.6.4] - 2026-12-11

- Enforced hardware state certainty checks on connect/test across `HP 3458A`, `Datron 4708/4808`, and `Fluke 5790A`, and cleared cold `3458A` FIFO replies in the GPIB scanner.

## [0.6.3] - 2026-12-11

- Added macOS Apple Silicon (`macos-arm64`) standalone release builds and deduplicated slot updates in concurrent `CAL? 72` stability tests.

## [0.6.2] - 2026-12-11

- Shipped the 10-section workspace architecture, standalone `Fluke 5790A` operation, 2D `DUT AC Flatness` sweeps, full `*TST? + DIAG` self-diagnostics, and `SunCAL` CLI + PDF certificate unit/range fixes.
- Removed redundant legacy binary aliases from release artifacts (strictly `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`).

## [0.6.1] - 2026-12-11

- Added Datron bench defaults, PAD 16 presets, model persistence, and headless/web SimBench connect support.

## [0.6.0] - 2026-12-11

- Renamed the suite to **Pandora** (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`), added [`PANDORA.md`](PANDORA.md), aligned `5725A` / `5730A` / `Datron` / `SunCAL` protocol compliance, and updated per-model help documentation.

## [0.5.6] - 2026-12-10

- Added `Fluke 5790A` ACV/ACI workflow, `OHM 2W` and `RANGELCK` zero checks, `CAL_RPT` / `CAL_ZERO` service tools, real-sample GUM plots, and `DejaVu Sans Mono` PDF gauges.

## [0.5.5] - 2026-12-09

- Locked modal window widths to prevent horizontal creep on About and dialog windows, backed by a 40-frame modal QA gate.

## [0.5.4] - 2026-12-09

- Fixed top readout deck height feedback loop in `57xx` and `Datron` desktop apps and added multi-frame layout QA verification.

## [0.5.3] - 2026-12-09

- Applied `HP 3458A` and `Fluke 5720A` protocol and HFL tier fixes, host `SunCAL` PDF links, and streamlined INL caps.

## [0.5.2] - 2026-12-09

- Metrology, UI, and protocol updates across `57xx`, `Datron`, and `3458A` applications, including full 253-constant `HP 3458A` `CAL?` viewer support.

## [0.5.1] - 2026-12-08

- Added `xdg-open` and `open` support for opening report directories in OS file managers on Unix systems.

## [0.5.0] - 2026-12-07

- Enabled cross-platform OS service helpers and full Linux/Windows build parity.

## [0.3.0] - 2026-12-06

- Added parallel `HP 3458A` `ACAL`, 2×2 stability & tempco charts, integrated HTML help, and OS service integration.

## [0.2.0] - 2026-12-05

- Initial standalone multi-binary release (`v0.2.0`–`v0.2.4`) with `HP 3458A` input protection notice, Pentahose/Hexahose cabling guides, live in-gate harness selector, and on-demand GitHub update checker.

## [0.1.0] - 2026-12-03

- Initial release with Rust workspace (`cal5700-transport`, `cal5700-instruments`, `cal5700-core`, `cal5700-gui`) and Linux Wayland/X11 + Windows desktop support.

[0.6.10]: https://github.com/Cyclotronic/Pandora/compare/v0.6.9...v0.6.10
[0.6.9]: https://github.com/Cyclotronic/Pandora/compare/v0.6.8...v0.6.9
[0.6.8]: https://github.com/Cyclotronic/Pandora/compare/v0.6.7...v0.6.8
[0.6.7]: https://github.com/Cyclotronic/Pandora/compare/v0.6.6...v0.6.7
[0.6.6]: https://github.com/Cyclotronic/Pandora/compare/v0.6.5...v0.6.6
[0.6.5]: https://github.com/Cyclotronic/Pandora/compare/v0.6.4...v0.6.5
[0.6.4]: https://github.com/Cyclotronic/Pandora/compare/v0.6.3...v0.6.4
[0.6.3]: https://github.com/Cyclotronic/Pandora/compare/v0.6.2...v0.6.3
[0.6.2]: https://github.com/Cyclotronic/Pandora/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/Cyclotronic/Pandora/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/Cyclotronic/Pandora/compare/v0.5.6...v0.6.0
[0.5.6]: https://github.com/Cyclotronic/Pandora/compare/v0.5.5...v0.5.6
[0.5.5]: https://github.com/Cyclotronic/Pandora/compare/v0.5.4...v0.5.5
[0.5.4]: https://github.com/Cyclotronic/Pandora/compare/v0.5.3...v0.5.4
[0.5.3]: https://github.com/Cyclotronic/Pandora/compare/v0.5.2...v0.5.3
[0.5.2]: https://github.com/Cyclotronic/Pandora/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/Cyclotronic/Pandora/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/Cyclotronic/Pandora/compare/v0.3.0...v0.5.0
[0.3.0]: https://github.com/Cyclotronic/Pandora/compare/v0.2.4...v0.3.0
[0.2.0]: https://github.com/Cyclotronic/Pandora/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Cyclotronic/Pandora/releases/tag/v0.1.0
