# Siglent SDM3065X — Communication Reference

The SDM3065X speaks standard IEEE-488.2 / SCPI over:
- **LAN (LXI / VXI-11):** `TCPIP0::<host>::inst0::INSTR`
- **LAN (Raw TCP Socket):** port `5025` (newline-terminated ASCII SCPI)
- **USB (USBTMC / VISA):** `USB0::0xF4EC::0x1203::<serial>::INSTR`

## Core SCPI Sequence
- Identification: `*IDN?` -> `Siglent Technologies,SDM3065X,<serial>,<firmware>`
- Configuration: `CONF:VOLT:DC <range|AUTO>`, `VOLT:DC:NPLC <0.005|0.05|0.5|1|10|100>`
- Auto-Zero: `ZERO:AUTO {ON|OFF|ONCE}`
- Trigger & Read: `TRIG:SOUR IMM`, `SAMP:COUN 1`, `READ?`
- Display Control: `DISP ON` / `DISP OFF`
- Error Queue: `SYST:ERR?`
- Local Release: `SYST:LOC`
