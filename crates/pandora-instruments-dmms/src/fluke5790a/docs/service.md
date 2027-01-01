# Fluke 5790A AC Measurement Standard: service

Diagnostics and stored-report reads. Command syntax is in the Communication tab.

## Diagnostics

- Self-test: `*TST?` (`0` means pass), followed by draining `ERR?`. Per the 5790A/5790B Operators Manuals, any running diagnostic is aborted with `ABORT` (not `DIAG ABORT`).
- Faults are read from the error queue with `ERR?` until it returns `0,"No Error"`. The queue holds 16 entries. Fault codes seen in normal use are listed in the Communication tab.

## Stored calibration report (read-only)

- The application reads the stored calibration report via `CAL_RPT? ACTIVE`, `CAL_RPT? STORED`, or `CAL_RPT? CONSTS` (allowing up to 300 s on hardware) and parses the calibration date directly from the report header.
- It does not change any stored constant by reading.

## Internal DC zero (stored change)

- The application sends `CAL_ZERO; *OPC`. On hardware it polls the status byte every 500 ms, up to 180 s, then reads `*ESR?` and drains the error queue. If 180 s pass without completion, it clears the interface and returns a timeout error. The run can be cancelled.

## Not performed

- The application does not run the periodic or service calibration, verification or wideband tests from the Service Manual. Those are documented in the manual cited in the Communication tab.
