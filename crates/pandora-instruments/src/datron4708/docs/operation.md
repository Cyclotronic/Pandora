# Datron / Wavetek 4708 and 4808: operation

How the application uses the calibrator as a source. Command codes are in the Communication tab; backups, diagnostics and adjustment are in the service notes.

## Connecting

- The application clears the interface, then sets framing one code at a time: `K0=` (CR+LF+EOI terminator), `L0=` (scientific notation with unit legend) and `Q2=` (service requests off). It checks the status byte after the framing step.
- It identifies the unit with `V3=` (firmware part and issue), `V2=` (status word) and `X8=` (the 16-character calibration stamp).
- It never sends `*IDN?`, `*RST`, `*OPC?` or `*CLS`; the instrument ignores the whole string and flags a syntax error. Codes are sent as separate single writes, not chained.
- The model is taken from the `V3=` reply. If the reply is not recognized the model is treated as unverified. The installed options are not reported by `V3=`, so confirm them against the front-panel and option record.

## Sourcing

- Function, range, sense and value are programmed with the output off (`O0=`), then verified by reading back `V0=` and `V2=`.
- The two-step high-voltage sequence applies to DC volts when the range is `R8` or the value is above `110 V`, and to AC volts when the range is `R8`, the value is above `75 V`, or the range is `R7` or higher with a cardinal (`A1` or `A2`) set. The application programs everything in `O0=`, checks the status byte, then sends `O1=` as a separate transaction.
- Remote sense (`S1=`) is used only where the handbook allows it; local sense (`S0=`) is required on current, on the low DCV ranges, and on high-voltage ACV. The application sends the function and range command first, then reads `V2=`; if the function did not change (for example when an option is not fitted) it returns to `O0=` and reports a clear error naming the likely option.
- Resistance ranges are detected once while the output is off, because `F4` maps to different range codes on different units.
- Values are formatted to the number of digits each range accepts, to avoid a status-byte error.
- Cable configurations and the 2x3 terminal block connections are in the Help & Wiring guide (tab "2. 2×3 Wiring Diagrams (RS1 / RS2 / RS3)") and the Communication tab.

## Returning the calibrator

- Standby: `O0=` is sent and `V2=` is read to confirm the output is off. A standby that does not confirm is reported as an error.
- Safe idle state after a run: `O0=`, `S0=`, `F0R5=`, `G0=`, `M+0.0=` (each as a single write), then standby is confirmed.
- Emergency reset: `O0=`, clear the interface, `O0=` again. It never sends `*RST`.
- On release at the end of a run the application restores the safe idle state and then sends the bus Go-To-Local command. The Go-To-Local is sent by the application's engine, not by the Datron driver itself.
