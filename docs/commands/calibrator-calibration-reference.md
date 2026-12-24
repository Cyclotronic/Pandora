# Calibration and verification reference

This is a source map for writing and reviewing Pandora procedures. It records the vendor method, the relevant remote commands, and where model-specific details belong. The [model matrix](calibrator-models.md) identifies the existing selectors and manual gaps. Each procedure will need its own bench validation record.

## Fluke 5700A, 5700A/EP and 5720A

| Work | Vendor source | What the procedure needs to preserve |
| --- | --- | --- |
| Operating conditions and output connections | Series II Operators Manual PN 601622, Chapters 1 and 4, plus the operator supplement | Warm-up applies to the complete source and reference chain. Record the confidence level and interval, the active terminal set, the two- or four-wire mode, guard topology, amplifier and wideband options. |
| Remote operation and status | PN 601622, Chapter 5 and Programming Reference PN 601655 | Program with output inhibited when the test connects or reroutes leads. Treat overlapped commands and measurement settling as distinct events. Read the actual range and output state and collect `FAULT?` where applicable. |
| Artifact adjustment and internal check | PN 601622, Chapter 7, and PN 601630, Chapter 3, including Table 3-1 | Track the assigned 10 V, 1 Ω and 10 kΩ standard values and their uncertainties. Distinguish zeroing, reference acquisition, internal adjustment, internal check and persistent storage. Series II Table 3-1 gives artifact uncertainty limits of 1.5 ppm, 10 ppm and 4 ppm respectively. Use its rules for a standard outside those limits. |
| Range adjustment and verification | PN 601622, Chapter 7, range calibration. PN 601630, Chapter 3, verification and test records | Range adjustment uses range identifiers and magnitudes from the correct model table. Verification uses independent standards and the manufacturer's model-specific test points and conditions. Archive both the as-found and as-returned results after an authorized adjustment. |
| Original 5700A and EP | Series I Service Manual PN 791996, Rev. 9, Chapter 3. Fluke EP upgrade data sheet | Apply Series I service instructions to an original Series I chassis. Use EP limits only with evidence that the upgrade is installed. Keep the two generations and the EP variant distinct in the validation matrix. |

The remote command families are `CAL_ZERO`, `CAL_REF`, `CAL_ADJ`, `CAL_CHK`, `CAL_RPT?`, `CAL_SHIFT?`, `CAL_STORE`, and `CAL_RNG` with the applicable `INCR`, `NULL` and `STORE` operations. Confirm legal parameters, triggers, timeouts and write effects in the manual for the unit. Record the selected bank, any existing range corrections and the recovery method before storing. [Series II command reference](../../crates/pandora-instruments/src/fluke5700/docs/communication.md) · [Series II verification source](https://assets.fluke.com/manuals/5700a___smeng0000.pdf) · [Series I Service Manual](https://xdevs.com/doc/Fluke/5700a/Fluke--5700A--service--ID10104.pdf)

## Fluke 5730A

| Work | Vendor source | What the procedure needs to preserve |
| --- | --- | --- |
| Remote operation | Operators Manual Chapters 5 and 6, especially Table 6-5 | Use the 5730A ranges and response definitions. Record interface, firmware, model emulation and `CAL_SECURE?` state. Check the configured security policy before any persistent operation. |
| Adjustment | Operators Manual Chapter 7 and Service Manual calibration section | Keep zeroing, artifact transfer, characterization and storage separate. Apply the manual revision and supplement for the installed wideband module and amplifier. |
| Independent verification | Service Manual, Warmup Procedure and the resistance, DCV, DCI, ACV and ACI verification sections | Use the qualifications and setup specified for each measurement. The service equipment list identifies an AC measurement standard, voltage divider and null detector, DC reference, resistance standards, shunts and DMM by role. Document uncertainty and setup differences when substituting the suite's 3458A or 5790A. |

The Fluke 5730A support page links the Operators Manual, Service Manual and supplements. [5730A source documents](https://www.fluke.com/en-us/product/calibration-tools/electrical-calibration/electrical-calibrators/5730a) · [Service Manual](https://media.fluke.com/89f5e52d-93a4-4520-805f-b1090020e50c_original%20file.pdf) · [Service supplement](https://media.fluke.com/22b143d2-a061-4304-be21-b1090020dd49_original%20file.pdf)

## Datron / Wavetek 4708 and 4808

| Work | Vendor source | What the procedure needs to preserve |
| --- | --- | --- |
| Operating setup | Respective User's Handbook Section 4, limits and load connections | Document the installed options and voltage, resistance, current or wideband topology. The 4708's physical option numbering differs from the 4808's. Treat function selection, range change, high-voltage interlock and the operator lead gate as separate events. |
| IEEE-488 | Respective User's Handbook Section 5, Table 5.4 | Preserve message framing and the model's execution order. Test status by serial poll and state recall. Record `V3=` firmware evidence and decode condition-dependent status bits. Use `O0=` for standby and verify the state before a lead change. |
| As-found verification | Section 7, after using Section 6 or 6.3 for the relevant limits | Preserve functions, ranges, measurement equipment, intervals and the reference uncertainty basis. The 4808 specification separates relative-to-standards performance from calibration-standard uncertainty. |
| Routine adjustment | Section 8 and the applicable service handbook | Distinguish master reference, zero and range adjustments and their prerequisites. Confirm the applicable calibration store, keyswitch and actual write boundary. Keep the operator-visible write state and independent as-returned verification in the run record. |
| Service pre-calibration and recovery | 4708 Calibration & Servicing Handbook, Part 1, Sections 1–2. 4808 Maintenance Handbook, Section 1, including remote and pre-calibration guidance | Pre-calibration and component service have dedicated procedures. Capture the model and all applicable stores before attempting changes. Verify how an interrupted sequence leaves the output and writes. The Reference Handbook supplies board and diagnostic context. |

Use the 347-page Wavetek User's Handbook PN 850267 with its Issue 4.3 amendment for the 4808. The earlier 196-page scan ends after Section 6.3. Section 7 of PN 850267 includes the 4808 verification record sheets and wideband checks. Section 8 describes LATEST and SHADOW stores and gives routine calibration by function. Use Maintenance Handbook §1.2 (printed pages 1-7 and 1-8) for the remote adjustment semantics and §1.3–1.5 for service pre-calibration and follow-up. [PN 850267](https://xdevs.com/docs/Wavetek/4800/4800_OM_64.pdf)

`P0`–`P2` and `U0`–`U5` provide interval-specific data. `V0`, `V1` and `V2` describe operating state. `X` reads depend on function and store selection. `W`, `C` and the `I` user stamp belong to the adjustment or persistent-write context. [Datron commands](../../crates/pandora-instruments/src/datron4708/docs/communication.md) · [4708 servicing sources](https://docs.ampnuts.ru/eevblog.docs/Datron/4708/) · [4808 user handbook](https://xdevs.com/doc/Datron/4808/WAV_4800_4805_4808_User.pdf) · [4808 maintenance handbook](https://docs.ampnuts.ru/eevblog.docs/Wavetek/4808/Datron%20Wavetek%204808%20Multifunction%20Calibrator%20Maintenance%20Handbook.pdf)

## Amplifiers and transfer artifacts

| Equipment | Relevant method and source |
| --- | --- |
| 5725A | Installation and output routing in Instruction Manual Sections 2–3. Calibration and verification in Section 5. The mainframe's `BTYPE`, `BOOST` and `CUR_POST` functions have separate roles. Use `IB5725` where the model's `CUR_POST` documentation calls for the amplifier's current posts. [Fluke manuals](https://www.fluke.com/en-us/product/calibration-tools/electrical-calibration/electrical-calibrators/5700a-5720a) |
| Datron 4600 | The User's Handbook supplies current generation, loading, connections and specifications. The service scan distinguishes local solo calibration and slave calibration. The host calibrator supplies IEEE-488 in slave mode. Match the host and installed amplifier option to the relevant documentation. [4600 Service Manual, Section 5](https://xdevs.com/docs/Datron/4600/Wavetek_4600_Transconductance_Amplifier_Service_Manual-datron4600.pdf) |
| 5790A / 5790B | Establish the model, active input, range, filter, mode, trigger and measurement-valid status. Use the service manual's Chapter 3 on the 5790A for periodic calibration and verification. Use the 5790B operator and service manuals when validating that model. [5790A service manual](https://media.fluke.com/60b57407-0b29-4486-a733-b10800c20480_original%20file.pdf) · [5790B service manual](https://media.fluke.com/11929b8b-ba92-43b3-96d4-b2dc00f2c2fb_original%20file.pdf) |
| 752A | Use the ratio divider instructions for bridge balance, null method and applied voltage. Retain actual ratio and null-detector contribution. [752A Instruction Manual, Sections 2 and 4](https://media.fluke.com/9a9c92e8-1a61-4d6e-b3ff-b10800c274d5_original%20file.pdf) |
| 742A and 732B | Use each artifact's assigned value at the relevant operating condition, certificate uncertainty, drift and temperature or loading correction. Use the four-terminal connections and excitation requirements for resistance. [742A Instruction Manual](https://media.fluke.com/58f3d3d6-5a97-4898-a071-b10800c2709f_original%20file.pdf) · [732B/734A Instruction Manual](https://media.fluke.com/866a158b-e666-43b7-b4d1-b30801620572_original%20file.pdf) |
| A40B | Choose the specific shunt from current and frequency, then record its calibrated resistance or AC/DC difference, power and stabilization limits, adapter and measurement-input loading. [A40B Instruction Manual](https://media.fluke.com/6884e345-6542-4f7a-a3b1-b10800bfb213_original%20file.pdf) |

## Implementation compliance updates (`v0.6.0`) and hardware bench checks

| Item | Code status (`v0.6.0`) and required hardware validation |
| --- | --- |
| 5725A current route | Updated in `v0.6.0`: `CurrentPostSelection::Boost5725A` emits `CUR_POST IB5725` per Series II PN 601655 and 5730A Table 6-5, and `set_current_post()` verifies `CUR_POST?` readback before any energized current step. Confirm against physical mainframe + 5725A firmware during bench qualification. [Driver](../../crates/pandora-instruments/src/fluke5700/capabilities.rs) |
| 5730A security | Updated in `v0.6.0`: removed hardcoded passcode; `unlock_5730a_if_needed()` queries `CAL_SECURE?`, uses the operator-supplied passcode from `RunConfiguration::cal_secure_5730a_passcode`, verifies `CAL_SECURE?` after unlock, and relocks via `relock_5730a_if_needed()`. Validate unlock, rejected passcode, and relock on physical 5730A hardware. [Driver](../../crates/pandora-instruments/src/fluke5700/service.rs) |
| Datron identity and options | Updated in `v0.6.0`: `DatronModel::try_from_firmware_v3()` distinguishes recognized `4708` (`890077`) and `4808` (`890088`/`890198`) `V3=` strings from unverified responses (`DatronIdentity::model_verified`), `Pandora-Datron` exposes installed-option checkboxes (`Opt 20..70`), and Section 8 adjustment refuses to run unless `V3=` matches the selected model. [Driver](../../crates/pandora-instruments/src/datron4708/mod.rs) |

For each future procedure, retain the source edition and table or section, UUT model, firmware and options, conditions and physical setup, reference traceability, as-found data, applicable limit and uncertainty, the decision rule, any authorized adjustments and as-returned data. Validate the generated points and state transitions in simulation before an independent bench run.
