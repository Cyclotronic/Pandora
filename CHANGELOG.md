# Changelog

All notable changes to the **Pandora** metrology suite (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`) are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and release tags follow [Semantic Versioning](https://semver.org/).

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

- Applied `HP 3458A` and `Fluke 5720A` ROM-verified protocol and HFL tier fixes, host `SunCAL` PDF links, and streamlined INL caps.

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
