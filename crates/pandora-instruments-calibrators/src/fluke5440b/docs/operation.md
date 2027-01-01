# Fluke 5440A / 5440B Direct Voltage Calibrator — Operation Summary

- **Function**: DC Voltage only (`-1100 V` to `+1100 V` normal OUTPUT; `-2.2 V` to `+2.2 V` DIVIDED OUTPUT).
- **Normal Ranges**: `0–11 V` (1 µV res, 60 mA on 5440B), `11–22 V` (1 µV res, 60 mA on 5440B), `22–275 V` (10 µV res, 25 mA), `275–1100 V` (100 µV res, 25 mA).
- **Divided Output**: `0–220 mV` (0.01 µV res, 495 Ω), `0.22–2.2 V` (0.1 µV res, 4500 Ω).
- **Safety**: Outputs above `±22 V` trip the calibrator to Standby on `SOUT`; `OPER` must be issued explicitly to engage high voltage. Safe standby is `STBY` followed by `SOUT 0`.
