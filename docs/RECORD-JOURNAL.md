# Record journal

Every calibration run writes a small safety copy of its results while it runs. It is called the record journal. If the program or the computer stops in the middle of a run, or a later run replaces a row in the results table, the measurements that were already taken are still in the journal.

The journal is extra. Nothing in the program reads it back, the tables, plots, reports and CSV files do not depend on it, and it is safe to delete at any time.

## Where it is

The journal is written to the output folder of the run (the report output directory setting, `reports` by default, the same folder the calibrator backups go to), in a file named

```text
pandora_records_<run id>.log
```

(Earlier releases wrote `pandora_records_<run id>.jsonl`, which is still read by `record_upgrade` and automatically migrated to pipe-delimited schema v4 on application startup.)

The run id is the same text that is stored in the `run_id` of every point record of that run, for example `20261216T153000.123Z-9f3a0007`. Every run has its own file, so a rerun never overwrites or appends to an earlier run.

If the run has no output folder, no journal is written for that run.

A journal that cannot be written is a storage error, and a result that cannot be recorded is not allowed to pile up unnoticed. When the folder cannot be created, the file cannot be opened, or a line cannot be written:

- the activity log gets an Error entry that names the file and the reason the system gave;
- the header shows a `STORAGE ERROR` message that stays until a write works again;
- the campaign is **paused** before it takes another point. The points taken so far are kept in memory and are not lost.

Fix the folder or the disk, then press Resume. The program retries the write, oldest point first, and the run only carries on once everything taken so far is in the file. If the write still fails, the Error entry appears again and the run stays paused. If the run ends (for example it is aborted) while the journal still cannot be written, the activity log says how many points are not in the journal; they are still in the results table and in the saved results files.

There is no limit on the number of lines, and the readings stored with each point are the same ones that appear in the saved results. When a journal grows past `100 MiB` (`100 * 1024 * 1024` bytes), it rolls over cleanly on a line boundary to sequential sibling segments (`pandora_records_<run id>.part0002.log`, `pandora_records_<run id>.part0003.log`, ...) with **no file-count cap and no deletion** of earlier segments; a single record line is never split across segments, and every segment starts with the `# pandora_schema_version=4` and pipe-delimited column header.

## What is in it

Schema v4 journals use pipe-delimited (`|`) lines with an explicit `# pandora_schema_version=4` comment header and column header `schema|kind|run_id|timestamp_utc|meta|payload_json` (using lossless escaping `\\`, `\|`, `\r`, `\n`). Each line is written and flushed as soon as it is complete, so the file is always readable up to the last full line, even after a crash. The `payload_json` column holds the complete canonical JSON object with `"schema": 4` and `"kind"` (`run_start` also has `"schema_version": 4` and `resolved_plan`, the complete immutable resolved test plan per `DESIGN.md` Section 5.2). Journals written by earlier releases (v1, v2, v3 JSONL) are upgraded on read and migrated automatically on startup. See [RECORD-FORMATS.md](RECORD-FORMATS.md) for how older journals are upgraded. There are three kinds.

### `run_start`

The first line. It names the run, the instrument roles (as model and family labels only), and the complete immutable `resolved_plan` (resolved points, range summaries, effective metrology settings, active safety/parameter limits, and canonical `plan_sha256` digest). It holds no serial numbers, no addresses, no passcodes, and no host or user names.

```json
{"schema":3,"schema_version":3,"kind":"run_start","run_id":"20261216T153000.123Z-9f3a0007","started_at":"2026-12-16T15:30:00.123Z","app_version":"0.0.0","capture_stage":"as_found","instrument_roles":{"source":"Fluke 5720A","reference_meter":"HP 3458A","ac_transfer_standard":null,"environment_sensor":null},"resolved_plan":{"run_id":"20261216T153000.123Z-9f3a0007","points":["..."],"ranges":["..."],"settings":{"...":"..."},"limits":{"...":"..."},"plan_sha256":"..."}}
```

### `point`

One line for every point record the run produces, written when the record is produced. The `record` is the complete point result, exactly as the program sends it to the results table: the same members as in a saved results file, including the stored readings and the run id. Points that were skipped or that failed are journaled too.

```json
{"schema":2,"kind":"point","record":{"index":0,"run_id":"20261216T153000.123Z-9f3a0007","point_label":"10 V","function":"DCV","nominal":10.0,"...":"every other member of the point result"}}
```

### `run_end`

The last line, written when the run ends for any reason. `aborted` is `true` when the run was stopped, by the operator, by Reset All, or by an error. If the program stopped abruptly this line is missing, which tells you the run did not finish.

```json
{"schema":2,"kind":"run_end","run_id":"20261216T153000.123Z-9f3a0007","ended_at":"2026-12-16T15:41:07.456Z","aborted":false,"points_written":12}
```

## Reading it

Any JSON Lines reader works. If a long run rotated into multiple segments (`.part0002.jsonl`, `.part0003.jsonl`, ...), read the base file followed by its `.partNNNN.jsonl` segments in ascending numeric order (Pandora's `record_upgrade::upgrade_journal_path` and `--upgrade-records` do this automatically). Read the version from the `run_start` line (`schema_version`, or `schema` in a version 1 file); a script that handles version 3 should refuse a file with a higher version rather than guess at it. To list the points of a run, read the file line by line and keep the lines whose `kind` is `point`. Reruns of the same point in one session each have their own journal file, and the `run_id` tells them apart.
