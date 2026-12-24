# Pandora design principles

These principles guide engineering decisions across Pandora. They include planned
work. See the [release notes](../../CHANGELOG.md) for shipped features and the
[architecture map](README.md) for the current implementation.

## Independent applications

A bench is usually wired for one job. Each application owns its execution,
instrument connections, settings and records. Ship each tool in a self-contained
folder with its executable, procedures, resources and offline help. A suite
download can contain the same builds. No central engine, manager, database
service or internet connection is required. Document any drivers required by
the selected hardware interface.

| Functional area | Applications | Shared work |
|---|---|---|
| Calibration | Pandora-57xx and Pandora-Datron | Test points, reference selection, capture stages, calibration analysis and reports |
| Stability | Pandora-3458A | Scheduled acquisition, baselines, drift and environmental analysis |

Each application's optional web interface is its remote operator interface.
Keep the listener off by default. Opening help must work offline. Desktop and
browser actions use the same local validation, permissions and run state.
Measurement timing stays on the bench computer. A browser reconnect must never
repeat a command or answer an old operator prompt.

## Shared libraries

Build shared Rust libraries into the executables. Use the `pandora-` prefix for
first-party Cargo packages and matching directories. Rust imports use underscores.
The planned names for the current four packages are `pandora-core`, `pandora-gui`,
`pandora-instruments` and `pandora-transport`. Preserve executable names, settings
and saved records through the rename.

Group code by responsibility. Extract additional crates when the boundary helps
reuse or independent testing. Keep mathematics and measurement rules usable
without a GUI, instrument connection or running service.

| Responsibility | Proposed libraries |
|---|---|
| Common types, calculations, uncertainty and verdicts | `pandora-core`, `pandora-math`, `pandora-metrology` |
| Physical communication, device behavior and simulation | `pandora-transport`, `pandora-instruments`, `pandora-simulation` |
| Procedure execution and functional workflows | `pandora-procedures`, `pandora-calibration`, `pandora-stability` |
| Operator shell, interactive data views and browser access | `pandora-ui`, `pandora-datavisualization`, `pandora-web` |
| Persistent records and reports | `pandora-data`, `pandora-reporting` |

## Instrument knowledge and procedures

Keep one implementation per instrument family. Place original operator,
communication and service documentation beside the driver. Make the reference
and capability descriptions available to every tool without opening a device.

| Instrument reference | Contents |
|---|---|
| Operation | Setup, options, ranges, normal use, expected indications and limitations |
| Communication | Supported interfaces, SCPI or native syntax, replies, units, timing, completion, errors and corresponding driver calls |
| Service | Required equipment, preconditions, diagnostics, service steps, state changes, recovery and verification |

Identify the model, firmware applicability and evidence behind each operation.
Distinguish published specifications, bench observations and simulation assumptions.
Keep restricted source material and private bench records out of distributed packages.

The driver owns command sequencing, device constraints and readback. A functional
family shares workflows. Each binary supplies its procedures, tuning profiles,
settings and operator panels. For example, a 3458A can serve as a calibration
reference or the subject of a stability study. Both use the same driver. Each
application can change its sampling defaults independently.

## Execution and instrument ownership

Connect only to instruments selected for the operation. Saving a 5790A connection
must not make a 4808 and 3458A run depend on it. Allow normal and alternate
reference routes in the same plan. Show the resolved devices, settings, wiring
and operator confirmations before Start. Apply the same checks to the editor,
[PPS](../PPS-SPEC.md) imports and automation.

An instrument is set up for one application at a time; Pandora does not detect
or arbitrate shared use of a device or controller. Independent tools sharing one
GPIB controller is normal, so a busy controller is not treated as a special case.
Never take over a resource automatically.

Distinguish observation, disruptive diagnostics, adjustment and persistent writes.
Apply authorization and interlocks at execution. Keep emergency controls accessible.
Define stop, fault and disconnect behavior for each operation. Distinguish loss of
a browser from loss of instrument communication. When state cannot be verified,
show it as unknown. Never automatically replay a write of uncertain outcome.

## Measurement integrity

Preserve the resolved procedure revision, settings, instrument roles, programmed
values, actual readback, timestamps, raw samples, rejection flags, environmental
conditions, units and uncertainty inputs. Keep attempts, corrections, as-found
and as-returned records distinct. A rerun preserves the earlier observations.

The chart, table, uncertainty calculation and report use the same measurement
record. Show dimensional errors where relative error is undefined. Label units,
missing values and simulated data explicitly.

Keep complete measurement and I/O history accessible and exportable. Do not impose
arbitrary record or sample cutoffs. Page large datasets and bound working memory.
Document genuine device limits. Report storage failures promptly and suspend work
that cannot be recorded reliably.

## Operator workspace

Keep run status, Start and Stop visible at the top. Reserve space for these
controls before optional commands. Give each action one visible home. Use one
Panels toggle and collapsible setup sections with summaries. A guided view can
hide advanced controls while preserving the plan, warnings and interlocks.

Give most of the window to calibration operations, graphs and tables. Keep
instrument displays available independently of the selected view. Distinguish
requested, confirmed, stale and historical values. Reviewing an old point must
leave the live output indication intact.

`pandora-datavisualization` owns common interaction rules for tables and graphs.
Use stable measurement identities across selection, sorting, filtering and live
updates. Link chart points and table rows. Support keyboard navigation, cell
ranges, disjoint selections, copying displayed or raw values, resizable panes
and explicit return to live data. Sorting a view never changes execution order.
Apply the same interaction tests to desktop and web where the feature is offered.

## Portability and verification

| Platform | Engineering direction |
|---|---|
| Windows x64, Linux x64 and macOS Apple Silicon | Retain existing release targets |
| Linux ARM64 | Prioritize Raspberry Pi OS 64-bit desktop and headless Lite |
| Windows ARM64 and Intel macOS | Add native builds and qualify required drivers |
| 32-bit systems | Required — support legacy 32-bit-only Raspberry Pi and older PC hosts |

Report build, simulation, desktop, headless web and physical interface results
separately. Test fresh installations and writable data paths. A missing optional
runtime must leave unrelated interfaces usable. Replay common datasets on x64
and ARM64 with defined numerical tolerances. Investigate any change in a verdict.

For each change, test the affected behavior with repeatable data. Include narrow
windows, enlarged text, interrupted operations, large histories and recovery
where applicable. Qualify model-specific behavior on hardware before claiming
that combination has been verified.
