# Fluke 5790A AC Measurement Standard: operation

How the application uses the 5790A as an alternate AC measuring standard (Extended Calibration). Command syntax is in the Communication tab; diagnostics and the stored-report reads are in the Service tab.

## Connecting

- The application clears the interface, then sends `*IDN?` and `*OPT?`, each as the only query in its message because both return indefinite-length replies.
- It sends `*CLS; EXTRIG ON` and reads `INPUT?`.
- To protect the thermal sensor, if the active input is not `INPUT1` or `INPUT2` (for example `SHUNT`, `WBND`, or `AUX` on 5790B) it sends `INPUT INPUT2; RANGE 1000`; otherwise it sends `RANGE 1000`. Errors from this write are ignored. This happens before any source is energized.
- It then reads `ISR?`, `RANGE?`, `EXTGUARD?`, `DFILT?` and `HIRES?`.

## Measuring

- Requested values above the input's software ceiling are refused: `1200 V rms` for `INPUT1` and `INPUT2`, `0.70 V` for `SHUNT`, and `7 V` for `WBND`. Per the Fluke 5790A/5790B OEM manuals, the top nominal range is `1000 V` (`1050 V rms` upper range limit) and the **Maximum Non-destructive Input** rating is `1200 V rms` (`1 × 10⁸ V·Hz` volt-hertz product), which is why Pandora sets the software ceiling at `1200 V rms` (matching `WriteGateMode::ExtendedStandardOutput`) while locking the hardware `1000 V` range. `WBND` is AC only, so a DC request on it is refused.
- A range override smaller than 0.99 times the nominal value is raised to the covering range, so the sensor cannot be overloaded.
- When `EXTGUARD ON` is in use and the range moves from `220 V` or lower up to `700 V` or `1000 V`, the guard is refreshed with `EXTGUARD OFF; EXTGUARD ON`.
- A reading is accepted when its status is `0` (valid and settled). Status `3` (filter not full) is also accepted once more than 4 seconds have passed. Status codes are in the Communication tab.
- The 5790A has no command that returns amperes. Current work with an A40-series shunt reads the voltage across the shunt (Communication tab).

## Returning the standard

- Park state: the interface is cleared, `*CLS; EXTRIG ON` is sent, then `INPUT <INPUT1 or INPUT2>; RANGE 1000; EXTGUARD OFF`. The input is never `SHUNT` or `WBND`. The application then drains the error queue and reads `RANGE?` where it can.
- The same park runs after a fault and at disconnect.
- Release to local control: park on `1000 V` first, then send the bus Go-To-Local command. The application treats the front-panel state as unknown until it reads it again.
- Emergency reset: clear the interface, `*RST`, `*CLS`, then park on `1000 V`.
