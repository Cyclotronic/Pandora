# Fluke 5790A AC Measurement Standard: service

Diagnostics and stored-report reads. Command syntax is in the Communication tab.

## Diagnostics

- Self-test: `*TST?` (`0` means pass). The application can also run the analog and digital diagnostics: `DIAGFLT CONT`, then `DIAG ALL; *OPC`. On hardware it then polls the status byte every 500 ms until the run reports completion, reads `*ESR?`, and drains the error queue. A cancelled run sends `DIAG ABORT`. A run that does not finish within 180 s sends `DIAG ABORT`, clears the interface and returns a timeout error.
- Faults are read from the error queue with `ERR?` until it returns `0,"No Error"`. The queue holds 16 entries. Fault codes seen in normal use are listed in the Communication tab.

## Stored calibration report (read-only)

- The application reads the calibration date (`CAL_DATE?`) and the stored report (`CAL_RPT?`). The report is long, so the read allows up to 120 s on hardware.
- It does not change any stored constant by reading.

## Internal DC zero (stored change)

- The application sends `CAL_ZERO; *OPC`. On hardware it polls the status byte every 500 ms, up to 180 s, then reads `*ESR?` and drains the error queue. If 180 s pass without completion, it clears the interface and returns a timeout error. The run can be cancelled.

## Not performed

- The application does not run the periodic or service calibration, verification or wideband tests from the Service Manual. Those are documented in the manual cited in the Communication tab.
