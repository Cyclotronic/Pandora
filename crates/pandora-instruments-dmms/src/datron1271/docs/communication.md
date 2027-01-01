# Datron / Wavetek Model 1271 — Communication Reference

## Interface & Addressing
- **Bus**: IEEE-488.2 (GPIB), factory default Primary Address **16**.
- **Termination**: EOI / LF (`\n`).

## Common IEEE-488.2 Commands
- `*IDN?` — Identification (`DATRON,1271,<serial>,<firmware>` or `WAVETEK,1271,...`).
- `*OPT?` — Installed hardware options (`10`, `20`, `30`, `40`).
- `*CLS` — Clear status registers and error queue.
- `*TST?` — Run internal self-test (`0` = pass).
- `ERR?` — Pop oldest error from queue (`0,"No error"` when empty).

## Measurement Configuration Syntax
```text
DCV <range|AUTO>,RESL<4..8>,FAST_<ON|OFF>,FILT_<ON|OFF>,<INT_GRD|EXT_GRD>
ACV <range|AUTO>,RESL<5|6>,FAST_<ON|OFF>,<ACCP|DCCP>,<FILT100|FILT40|FILT10|FILT1>,<INT_GRD|EXT_GRD>
OHMS <range|AUTO>,RESL<4..8>,FAST_<ON|OFF>,FILT_<ON|OFF>,<TWO_WR|FOUR_WR>,<INT_GRD|EXT_GRD>
TRUE_OHMS <range|AUTO>,RESL<4..8>,FAST_<ON|OFF>,FILT_<ON|OFF>,FOUR_WR,<INT_GRD|EXT_GRD>
DCI <range|AUTO>,RESL<4..7>,FAST_<ON|OFF>,FILT_<ON|OFF>,<INT_GRD|EXT_GRD>
ACI <range|AUTO>,RESL<5|6>,FAST_<ON|OFF>,<ACCP|DCCP>,<FILT100|FILT40|FILT10|FILT1>,<INT_GRD|EXT_GRD>
```

## Input Routing & Triggering
- `INPUT FRONT` / `INPUT REAR` / `INPUT OFF` — Select front or rear binding posts (Option 40).
- `INPUT?` — Query active input terminal selection.
- `SELFCORR ON` / `SELFCORR OFF` / `SELFCORR?` — Apply or query internal Selfcal corrections.
- `X?` — Trigger and return a single ASCII reading (`OVLD` or `>= 9.9E37` indicates overload).
