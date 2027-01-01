# Fluke 5440A / 5440B — Service & Calibration Notes

- Internal calibration (`CALI`) and external calibration (`CALE`, `CSTD`, `CNUL`, `CSKP`) as well as self-tests (`TSTA`, `TSTD`, `TSTH`) are gated behind calibration-unlocked transport modes and remain dry-run-only until explicitly validated and signed off on bench hardware.
- External calibration uses a Fluke 732A / 732B 10 V DC reference standard and Fluke 752A reference divider.
