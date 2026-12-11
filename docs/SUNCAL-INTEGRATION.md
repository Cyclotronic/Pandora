# SunCAL integration

Pandora's required interoperability interface is a local measurement-project file. Pandora writes an ordinary SunCAL YAML project. Sandia's separately installed SunCAL opens that file in its GUI or processes it through the upstream command-line tool. Pandora can register the resulting report with the selected measurement. The Pandora application and native uncertainty calculation are MIT licensed. Sandia distributes SunCAL separately under GPLv3. [Sandia documentation](https://sandialabs.github.io/suncal/) · [SunCAL 1.7.1 package and license](https://pypi.org/project/suncal/1.7.1/)

## Integration boundary

- Use the unmodified upstream executable and its public file and command-line interface. Invoke it as a separate process with a file path and standard arguments. A user can open and calculate the same project without Pandora.
- Keep upstream code, imports, source loaders, runtime patches, wheels and executables out of the Pandora repository and release packages. Install SunCAL separately on the workstation. Keep independently written Pandora fixtures and the external command invocation under MIT.
- Run the integration locally. Reports and input files can contain calibration data. Preserve the selected point, stage, units, model and calculation settings in the local run record.

This separation follows the Free Software Foundation's guidance on ordinary communication between independent programs. Its FAQ considers both the communication mechanism and how closely the programs depend on each other's internals. The design is a conservative licensing boundary for this project. [FSF GPL FAQ on separate programs](https://www.gnu.org/licenses/gpl-faq.html#MereAggregation)

## Public interface

Use the Sandia User's Guide dated July 10, 2026. Chapter 6 describes `suncalf` for saved projects and `suncalui` for interactive use. The reporting section describes the dependencies for each format. Pandora verifies the installed version and uses the documented project-file interface for it. Keep the supported-version matrix in this document as releases are checked. [Sandia User's Guide, Chapter 6](https://raw.githubusercontent.com/sandialabs/suncal/1.7.1/doc/SUNCALmanual.pdf)

```text
suncalf --help
suncalf point.yaml -vv -o point.html
suncalf point.yaml -vv -o point.pdf
```

HTML is the portable report path. PDF generation requires SunCAL's external document toolchain, including Pandoc and a compatible LaTeX installation. Record output format, upstream version and exit status. Check that the expected new file exists and matches the requested format before exposing the report. Keep the YAML available on failure. A bounded timeout and clear diagnostic should let the operator retry without losing the measurement. [Sandia User's Guide, reports and command-line usage](https://raw.githubusercontent.com/sandialabs/suncal/1.7.1/doc/SUNCALmanual.pdf)

The guide documents using saved project files. Qualify the YAML fields Cal5700 emits with versioned fixtures and known numerical results. The installed 1.7.1 CLI help exposes `-o`, `-f` and `-v`. Put the sample count and seed in the YAML project.

## Windows interoperability check

On December 10, 2026, the stock SunCAL 1.7.1 wheel ran in an isolated Python 3.14 environment. The tests invoked `suncalf` and used a saved 10 V As-Returned simulation export from Cal5700.

| Check | Result |
| --- | --- |
| Unchanged simulation export | HTML, Markdown and PDF each exited with code 1 while parsing the raw Type A observations. YAML values such as `1.000000072000e1` were read as strings. The current exporter still uses Rust's exponent formatting without a positive exponent sign. |
| Scratch copy with numeric readings | Adding the `+` sign to the positive exponents, as in `1.000000072000e+1`, made the observations numeric. With `PYTHONUTF8=1` in the CLI process environment, HTML and Markdown succeeded. Without UTF-8 mode, the verbose Markdown report hit a Windows code-page error and left a file behind. Check exit status as well as output contents. |
| Analytical comparison | The scratch copy's report showed a GUM estimate of `8.3e-7 V` and standard uncertainty of `0.000027 V`. Independent calculation from the exported observations and the two expanded terms gave `8.26e-7 V` and `2.71445e-5 V`, which agree at the report's precision. This comparison checks the calculation for the exported model. The uncertainty budget itself still needs review. |
| Monte Carlo comparison | The scratch copy reported a standard uncertainty of `0.000034 V`, about 25% above its GUM result. A separate synthetic 10 V identity model with one normal `0.002 V` expanded term at `k=2` gave `0.0010 V` standard uncertainty with both methods. The combined point model still needs Monte Carlo qualification. |
| PDF | The corrected copy reached the renderer, which exited with code 1 and reported that PDF requires Pandoc. Successful PDF generation and the GUI workflow remain open. |

## Measurement contract

| Item | Integration requirement |
| --- | --- |
| Point identity and stage | Range verification exports identify As-Found or As-Returned and use exactly that stage. Preserve the selected point across stage switches and identify the original run separately. A missing As-Returned reading produces no As-Returned model. Sweep exports identify the selected step and whether the measurand is raw step error or fitted INL residual. |
| Measurand and units | Export the signed quantity and its equation in absolute physical units. For the current point model the equation is reference reading minus programmed UUT value. Keep the denominator when displaying ppm of reading or ppm of full scale. Verify volts, amperes, ohms, negative values and zero nominal. |
| Type A | If using raw retained observations, record the sample count, rejected observations and repeatability model. If using a summary, document the mean, uncertainty of the mean and degrees of freedom. Export one representation per component. Check that the imported mean reflects the same retained observations as the Cal5700 result. |
| Type B | Preserve provenance, distribution, units, coverage factor and application of reference uncertainty. Keep the UUT tolerance in the limit or decision-rule record unless a documented measurand model specifically calls for a separate UUT uncertainty component. Treat a missing reference uncertainty as incomplete evidence. |
| Reproducibility | Record the exact YAML, SunCAL version, report format, input units, sample count, Monte Carlo seed, and expected analytic result where available. Compare analytical GUM values with agreed tolerances. Use a separate statistical tolerance or confidence check for Monte Carlo results. |

## Findings and v0.6.0 resolutions in Pandora

| Prior finding | v0.6.0 implementation status |
| --- | --- |
| The host-report path started Python with an embedded script, imported SunCAL modules, and on Python below 3.12 installed a loader that could rewrite upstream source in memory. | Resolved in `v0.6.0`. The embedded Python driver and source-rewriting loader are removed. `run_host_suncal_cli` invokes only the separately installed `suncalf` executable (`PYTHONUTF8=1`, 45 s bounded timeout, stale output cleanup, and `%PDF-` / `<html` header validation, falling back to `.html` when Pandoc/LaTeX are absent), and `About` documents the exact file boundary. [Bridge](../crates/cal5700-core/src/gum_mc.rs) |
| The exporter used `ref_uncert_ppm.unwrap_or(point.spec_ppm)` and also included the UUT spec as a normal expanded uncertainty. | Resolved in `v0.6.0`. `export_suncal_yaml` requires an explicit reference uncertainty (`ref_uncert_ppm`) and rejects missing `u_ref` rather than substituting UUT spec, while recording the UUT conformance limit only in the model description rather than as a random input component. [Point export](../crates/cal5700-core/src/gum_mc.rs) |
| Raw readings written as unsigned positive scientific exponents could become strings in SunCAL. | Resolved in `v0.6.0`. `format_yaml_sci` emits explicit signed scientific exponents (`e+04`, `e-03`, `e+00`) covered by unit tests across positive, negative, and zero magnitudes. [Numeric formatter](../crates/cal5700-core/src/gum_mc.rs) |
| The sweep model exported measured mean minus programmed setpoint and assumed a source quantization contribution. | Updated in `v0.6.0`. Sweep YAML exports label the measurand explicitly as `step_err = x_std - x_setpoint` (`Step Error`) rather than fitted INL residual. [Sweep export](../crates/cal5700-core/src/gum_mc.rs) |
| Rust tests exercised YAML strings and an unavailable host path. | Updated in `v0.6.0` with unit tests covering explicit signed exponents, rejection of missing `ref_uncert_ppm`, absence of UUT spec from random inputs, stale output rejection, and external `suncalf` invocation boundaries. Black-box runs against a workstation `suncalf` install remain part of release qualification below. [Tests](../crates/cal5700-core/src/gum_mc.rs) |

## Release acceptance

1. Use independently authored synthetic fixtures with known analytical outputs. Verify one Rust-exported result for each supported stage and one sweep step against the unmodified upstream CLI.
2. Repeat with raw observations and summary-only input. Confirm units, sign, expected mean, analytical standard uncertainty, effective degrees of freedom where relevant, and Monte Carlo coverage. Exercise zero and negative nominal and absent reference uncertainty.
3. Verify both HTML and PDF with a clean output directory and record the exact SunCAL and rendering versions. Exercise missing CLI, missing PDF tools, cold start, malformed input and cancellation.
4. Drive the rebuilt `Pandora-57xx` and `Pandora-Datron` result actions in Windows simulation. Verify the file and report selected in the GUI match the active point and stage. Use the separately installed SunCAL GUI to reopen the exported project.
5. Inspect shipped artifacts and build configuration to verify Pandora has no SunCAL code or package payload. Retain the independent test evidence with the release review.
