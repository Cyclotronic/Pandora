# HP / Agilent / Keysight 3458A: operation

How the application uses the 3458A as the reference meter in normal work. Command syntax is in the Communication tab; backups and protected writes are in the Service tab.

## On connect

- The application clears the interface, identifies the meter with `ID?` and `REV?` (never `*IDN?`) and refuses an instrument that does not identify as a 3458A. Identifying also sends `END ALWAYS`, `TARM HOLD`, `OFORMAT ASCII` and `QFORMAT NORM`.
- It then drains the error queue and takes a read-only snapshot (`FUNC?`, `NPLC?`, `OCOMP?`, `TEMP?`, `CAL? 175`).
- It ends by releasing the meter to free run: `DISP ON`, then `TARM AUTO`.

## At the start of a run

- The application initializes the meter for metrology: `PRESET NORM`, then `END ALWAYS`, `TARM HOLD`, `OFORMAT ASCII`, `QFORMAT NORM`, `MEM OFF`, `AZERO ON`, `FIXEDZ OFF`, `TRIG AUTO` and `NRDGS 1,AUTO`. It selects `DCV 10` with the chosen `NPLC` and `NDIG 8`.
- Triggers are held (`TARM HOLD`) while it configures measurements, so no conversion starts by itself.

## Measuring

- Before a measurement the application reads back the function and range (`FUNC?`) and checks them against the requested point.
- Setpoints beyond the meter's input limits are refused before anything is sent: DC and AC voltage, current, and resistance above 1.2 GΩ. The voltage and current limits are also listed in the Help & Wiring guide of the calibrator applications.
- Offset-compensated ohms (`OCOMP`) with `DELAY 0.2` is applied only up to the `100 kΩ` range and is switched off again, with `DELAY -1` restored, when it is not wanted.
- Readings are taken one at a time with `TARM SGL`, or as a streamed burst. A burst can be cancelled.

## Terminals and cabling

- The application can query which terminal block is active (`TERM?`). The `FRONT / REAR` switch must be set to `FRONT` for the standard cable configurations.
- Cable configurations and per-phase wiring are described in the Help & Wiring guide of the calibrator applications.

## Display

- The front-panel display can be blanked (`DISP OFF,' '`) during unattended work and is restored with `DISP ON`.

## Returning the meter

- At the end of a run the application sends `DISP ON` and `TARM AUTO`, so the meter free-runs. It does not send Go-To-Local at that point.
- Go-To-Local is sent only when the application disconnects (after `DISP ON` and `TARM AUTO`), so the front panel is usable again.
- Between unattended monitoring cycles the meter can be left free-running with the display state unchanged.
- If the link is suspected to be out of step, these restore writes are skipped rather than sent into a confused bus.
- After a fault the application sends one write: `INBUF OFF; END ALWAYS; DISP ON; TARM HOLD; TRIG HOLD; OCOMP OFF; DELAY -1; DCV 1000`. It then reads `ERRSTR?` up to 32 times, stopping at code 0.
- The emergency reset clears the interface and sends `RESET` (never `*RST`).

## Autocalibration

- `ACAL` (all, DCV, ohms or AC) can be run from the application. Typical durations and timeouts are in the Communication tab. Make sure no external voltage source is connected to the meter terminals first.
