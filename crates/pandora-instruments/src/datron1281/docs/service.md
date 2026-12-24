# Datron / Wavetek 1281 Service & Selfcal Reference

Calibration and service safety notes for the Datron / Wavetek Model 1281.

---

## 1. Warm-Up & Selfcal

- Allow a **4-hour warm-up** at `23 °C ± 1 °C` before precision standards-lab verification.
- Query internal Selfcal correction state via `SELFCORR?` and toggle via `SELFCORR ON` / `SELFCORR OFF`.
- Executing `*CAL?` requires the rear-panel calibration lock to be set to `ENABLE` and `ENBCAL SELF,<passnumber>` unlocked. Pandora never writes calibration NVM without explicit operator authorization and `WriteGateMode::CalibrationAdjust`.

---

## 2. Safe Parking

Between automated calibration sweeps or after any fault, Pandora parks the Datron 1281 onto the fixed `1000 V` DCV range (`DCV 1000,RESL6,FAST_OFF,FILT_OFF`) to protect the front-end attenuator and relays.
