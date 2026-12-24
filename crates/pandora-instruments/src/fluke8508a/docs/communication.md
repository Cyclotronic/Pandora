# Fluke 8508A — IEEE-488.2 Communication Summary

- **Interface**: IEEE-488.2 (GPIB), factory default primary address `22`.
- **Identity & Options**:
  - `*IDN?` -> `FLUKE,8508A,<serial>,<firmware>` (or `8508A-01`).
  - `*OPT?` -> reports installed hardware options (`01` = Rear Input Terminals & Ratio).
- **Input Routing**:
  - `INPUT FRONT` / `INPUT REAR` / `INPUT RATIO` / `INPUT OFF`
  - `INPUT?` queries active terminal routing.
- **Function & Modifier Syntax**:
  - `DCV 20,RESL8,FAST_OFF,FILT_ON,INT_GRD`
  - `ACV 20,RESL6,FAST_OFF,ACCP,FILT40,INT_GRD`
  - `TRUE_OHMS 2000,RESL8,FAST_OFF,FILT_ON,FOUR_WR,INT_GRD`
  - `DCI 0.2,RESL7,FAST_OFF,FILT_ON,INT_GRD`
- **Reading & Error Queue**:
  - `RDG?` (or `X?`) triggers and returns an ASCII floating-point reading (`>= 9.89E37` or `OVLD` indicates overload).
  - `*CLS` clears status registers; `ERR?` drains queued errors (`0,"No error"` when empty).
