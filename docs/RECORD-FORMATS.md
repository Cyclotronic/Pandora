# Saved record formats and how older files are upgraded

Pandora saves records that it reads back later: results, journals, stability-monitor logs, backups, settings. These formats change from time to time. Every one of them carries an explicit integer schema version, and one mechanism upgrades older files, the same way for all of them. The code is in `crates/pandora-core/src/record_upgrade.rs`.

## What happens to an older file

- **On read, step by step.** A reader runs the file through a chain of small functions, `vN -> vN+1`, on the raw JSON (or CSV text) before it is turned into the current structure. A file several versions old runs through several steps.
- **Only honest values are filled in.** A step fills a new field only with a value that can be worked out from the data already in the record. For example `point_id` is rebuilt from the function, range, target and frequency with `point_id_for`. A field that cannot be worked out (for example `readback_at`, the time the readings were taken) stays absent and is shown as unknown. Nothing is invented.
- **A newer file is refused.** A file written by a newer Pandora than the one reading it is not loaded. The message says which version the file has and which this program reads, and the file is not changed.
- **The original is never modified.** The upgrade action writes an upgraded copy next to the original, named `<name>.v<N>.<ext>` (`results.json` becomes `results.v2.json`). It never replaces an existing file. If the file is already current, nothing is written. Append-only journals are never rewritten: they are upgraded on read, and the action writes a new copy.
- **Files without a version are version 1.** That is true of every format below. A step only fills a field that is absent or empty, so it is safe on a file that already has the field.

### Upgrade action

- Command line, on every program (`Pandora-57xx`, `Pandora-3458A`, `Pandora-Datron`, `Pandora-PPA`):

  ```text
  <program> --upgrade-records <file-or-folder>
  ```

  A folder is processed one level deep. Files that are not Pandora records, earlier upgraded copies (`*.v<N>.*`) and `.pre-migration` copies are skipped. One line is printed per file, and the exit code is 0 unless a file failed (newer version, unreadable, or the copy already exists).
- Results window: **Upgrade file...** next to **Load Data...** (`4. Results & Plots`). Older results files also open directly with **Load Data...**; the activity log notes that the file was upgraded in memory.

## Inventory

| File | Writer | Reader | Current version | Older versions today |
|---|---|---|---|---|
| Results / session dataset JSON (`Save Data`, `pandora_results.json`). Also the `ExportCsvJson` bundle `.json`, which shares the series, and a bare list of records. | `protocol::save_calibration_results_file_with_plans`, `report::export_results_json_with_plans` | `protocol::load_calibration_results_file` (and `..._upgraded`), `record_upgrade::upgrade_dataset_value` | 3 (`schema_version`) | v1 (no `point_id`, `readback_at`, `failed_attempts`, `resolved_plans`) and v2 (no `resolved_plans`) are upgraded on read. The bundle and bare-list shapes without a version are read as v1. |
| Record journal `pandora_records_<run id>.log` (legacy `.jsonl`; see `RECORD-JOURNAL.md`) | `record_journal::RecordJournal` | Not read by the apps. Scripts and `record_upgrade::upgrade_journal_text` | 4 (`# pandora_schema_version=4` + pipe-delimited `schema|kind|run_id|timestamp_utc|meta|payload_json`; every payload also has `schema: 4`) | v1 (`schema: 1`; no `point_id`, no `resolved_plan`), v2 (`schema: 2`; no `resolved_plan`), and v3 (JSONL) are upgraded on read and migrated automatically on app startup. A cut-off last line (crash) is left out and reported. |
| Stability-monitor slot log `<slot>_cal72.csv` | `cal72_monitor::append_sample_csv`, `write_all_samples_csv` | `cal72_monitor::load_slot_csv` | 3 (first line `# pandora_schema_version=3`, pipe-delimited `|` columns with lossless escaping) | v1 (23 comma-delimited columns, no `temp_imputed`) and v2 (24 comma-delimited columns) are upgraded in memory on read and migrated atomically on app startup or append, preserving a byte-identical `<name>.pre-migration` backup. |
| 3458A 253 Cal Constants DSV (`*_cal_constants_latest.dsv`, `*_cal_constants_history.dsv`) | `hp3458a::save_all_cal_constants_dsv` | `cal72_monitor::merge_slot_253_constants_dsv` | 2 (`# pandora_schema_version=2`, pipe-delimited `|`) | v1 (`;`-delimited) is read seamlessly and migrated atomically on app startup or append with a `.pre-migration` backup. |
| Continuous Activity, Flight, Bus Session & Datalogger Logs (`*_activity_*.log`, `*_flight_*.log`, `datalog_session_*.log`) | `pandora_transport::journal`, `pandora_core::datalogger` | `load_activity_log_lines`, `BusMonitor::load_recorded_events` | 2 (`# pandora_schema_version=2`, pipe-delimited `|`, 100 MiB line-boundary rotation) | v1 (space/bracket activity logs, JSONL flight/bus logs, comma-delimited datalogger logs, including `.partNNNN` rotated segments) are read seamlessly and migrated atomically on app startup with `.pre-migration` backups. |
| Calibrator backup `*.cal5700.json` (vault manifest, SHA-256 sealed) | `vault::capture_calibrator_backup` | `vault::load_calibrator_backup` | 1 (`schema_version`) | None. A newer version is refused before the seal is checked. A future step that changes a field covered by the seal must also recompute `payload_sha256`. |
| Stability-monitor checkpoint `cal72_monitor_checkpoint.json` | `Cal72SessionCheckpoint::save` | `Cal72SessionCheckpoint::load` | 1 (`schema_version`) | None. |
| App settings `Pandora-*.local.json` and portable `*.config.json` bundle | `presets::UserProfilesStore::save_to`, Export configuration | `UserProfilesStore::load_from_for_flavor`, Import configuration | 1 (`schema_version`) | None. A file that cannot be read (corrupt or newer) is copied to `<name>.json.corrupt` before the defaults are used, and the reason is printed. The pre-0.6 file names are still found and read as before. |
| PPA setup `Pandora-PPA.local.json` | `characterization` window | `characterization` window start-up | 1 (`schema_version`) | None. A newer file is not loaded; the defaults are used. |

### Files that are written but not read back

These are exports for people, other programs or printing. Nothing in Pandora loads them, so they have no upgrade chain. If one of them is ever read back, give it a version and a chain first.

- Results CSV (`report::export_results_csv`) and the linearity / AC-flatness CSV exports. The header is pinned by a test.
- Datalogger CSV, PDF and SUNCAL YAML exports.
- PDF certificates and VI-curve PDF / XLSX / CSV exports.
- Diagnostic bundles and logs, the bus journal, the flight log and session recordings (`pandora-transport`).
- 3458A backup (`CAL?` text and the 2 KB `U132` image) and the 32 KB `U13` raw EEPROM image. These are instrument dumps and have their own byte layouts.

### Input files that are authored by hand

- Test-point CSV (`Import points`). Written by `export_editable_points_csv`, edited by the operator and imported again, but it is an input template, not a record of what happened. It is read by column position with a header line, and extra columns are ignored.
- PPS spell files and external stability logs (the slot reader's `ingest_external_log`). These are other tools' formats.

## Pipe-delimited (`|`) log format & automatic startup migration

All continuous and session logs across `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA` use the pipe bar (`|`) as their field delimiter with an explicit `# pandora_schema_version=<N>` comment header and lossless single-line escaping (`pandora_transport::pipe_log`):

- `\` -> `\\`
- `|` -> `\|`
- `\r` -> `\r`
- `\n` -> `\n`

All other characters (including quotes `"`, commas `,`, semicolons `;`, and formula prefixes like `=`) are written verbatim without quoting so every record stays on a single physical line across 100 MiB line-boundary rotation segments.

On startup of all four applications, `pandora_core::log_migration::migrate_legacy_logs_in_dirs` scans the active `diagnostics`, `reports`, and `cal72_logs` directories (including rotated `.partNNNN` segments) and safely converts legacy pre-pipe logs to the current pipe-delimited schema:
- Original bytes are preserved once in `<filename>.pre-migration` (`create_new`, flushed and `sync_all`'d; never overwritten).
- Converted output is written to `<filename>.migrating.tmp`, flushed, `sync_all`'d, and atomically renamed into place.
- Files already at the current schema version are skipped (idempotent). Any failure is reported via the standing storage-fault indicator and Activity Log without crashing or blocking startup.

## Procedure for a schema change

A future change to a record format is a small, tested step:

1. **Bump the constant** of that format in `record_upgrade.rs` (for example `DATASET_SCHEMA_VERSION` from 2 to 3).
2. **Add one step function** `vN_to_vN+1` and append it to the format's `*_STEPS` list. The step takes the raw value of version N and returns it as N+1, including its version marker. It fills only fields that can be derived from the data already in the record, only when they are absent or empty, and leaves the rest absent. A format that has no steps yet (backup, checkpoint, settings) gets its first one the same way.
3. **Add one fixture**: a small real-shaped sample file of the version being left behind, named `<format>.v<N>.<ext>`, in `crates/pandora-core/tests/fixtures/records/` (journal samples end in `.jsonl.txt`, because release checks refuse `.jsonl` files in the repository). Take it from a build that still writes that version.
4. **Extend the test** in `crates/pandora-core/tests/record_upgrade.rs` for that format with the fields the new step derives. Two tests fail until steps 1 to 3 are all done: one checks that the number of steps matches the version, the other that every old version has a fixture. The golden tests load every fixture through the whole chain to the current version and check that the original file is byte-identical afterwards.
5. Make the writer write the new version, and update the row in the table above.

Do not change the meaning of an existing field in place. Add a new field and let the step derive it, so a file is never silently read as something it is not.
