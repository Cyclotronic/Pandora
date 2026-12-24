# Keithley Model 2182 / 2182A Nanovoltmeter — Operation

## Overview & Measurement Ranges
The Keithley Model 2182 and Model 2182A are dual-channel 7½-digit nanovoltmeters designed for low-voltage and thermoelectric metrology.

- **Channel 1 (`CH1`)**: `10 mV`, `100 mV`, `1 V`, `10 V`, `100 V` (`±120 V` max continuous peak HI-LO; `> 10 GΩ` input resistance on `10 mV`–`10 V`, `10 MΩ` on `100 V`).
- **Channel 2 (`CH2`)**: `100 mV`, `1 V`, `10 V` (`±12 V` max continuous peak HI-LO). `10 mV` and `100 V` are not available on Channel 2.
- **Model 2182A Enhancements**: Lower `10 mV` peak-to-peak noise floor (`15 nV p-p` vs `35 nV p-p` on Model 2182 at 5 PLC) and native Delta Mode (`:SENS:VOLT:CHAN1:MEAS:DELT`).

## Low-Thermal Metrology & External Divider (`< 100 mV`)
- Warm up for at least 2.5 hours in a draft-free `23 °C ± 1 °C` environment using low-thermal copper-to-copper leads.
- Acquire a zero-point REL null (`:SENS:VOLT:CHAN<n>:REF:ACQ`) with a low-thermal short before verifying `10 mV` / `100 mV` points.
- For sub-100 mV verification in Extended Calibration Mode, pair with a **Keithley Model 262** or characterized **Custom / DIY Precision Divider** using polarity-reversed measurements (`V_corr = (+V − (−V)) / 2`, `V_emf = (+V + (−V)) / 2`).

## Technical Reference Articles
- Keithley 2182 / 2182A Manuals & Metrology Notes: https://xdevs.com/fix/kei2182/#manual
- Keithley 262 Precision Low-Voltage Divider Reference: https://xdevs.com/fix/kei262/
