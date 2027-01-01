# Datron / Wavetek 4950 — GPIB / IEEE-488.2 Communication

- **Interface**: IEEE-488.1 / IEEE-488.2 GPIB (factory default primary address `16`).
- **Common Commands**: `*IDN?`, `*OPT?`, `*TST?`, `*CLS`, `*RST`, `*STB?`, `ERR?`.
- **Function Configuration**:
  - `DCV <range|AUTO>,RESL<4..8>,FAST_ON|FAST_OFF,FILT_ON|FILT_OFF,INT_GRD|EXT_GRD`
  - `ACV <range|AUTO>,RESL6,FAST_OFF,ACCP|DCCP,FILT100|FILT40|FILT10|FILT1,INT_GRD|EXT_GRD`
  - `OHMS` / `TRUE_OHMS` / `LOI_OHMS` / `HV_OHMS` with `TWO_WR` or `FOUR_WR`
  - `DCI` / `ACI` with fixed range or `AUTO`
- **Input Switching**: `INPUT FRONT`, `INPUT REAR`, `INPUT OFF`, `INPUT?`.
- **Trigger & Read**: `X?` triggers a single measurement and returns the ASCII scientific reading.
- **Selfcal Corrections**: `SELFCORR ON`, `SELFCORR OFF`, `SELFCORR?`.
