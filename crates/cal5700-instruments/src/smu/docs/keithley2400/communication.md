# Keithley 2400 SourceMeter — Communication Reference

## Interfaces & Addressing
- **GPIB (IEEE-488.2)** default primary address: `24` (`GPIB0::24::INSTR`).
- **RS-232** optional rear serial port (default 9600-8-N-1, CR/LF terminator).
- **Dialect**: Standard SCPI (`*IDN?`, `:SOUR:*`, `:SENS:*`, `:OUTP*`, `:READ?`).

## Core VI-Tracer SCPI Sequences
| Operation | SCPI Command | Driver Call |
| :--- | :--- | :--- |
| Identify | `*IDN?` | `SmuProtocol::idn_command` |
| 4-Wire Kelvin | `:SYST:RSEN ON` / `OFF` | `SmuProtocol::configure_channel_commands` |
| Force V / I-Limit | `:SOUR:FUNC VOLT`, `:SOUR:VOLT:LEV <V>`, `:SENS:CURR:PROT <I>` | `SmuProtocol::configure_channel_commands` |
| Force I / V-Limit | `:SOUR:FUNC CURR`, `:SOUR:CURR:LEV <I>`, `:SENS:VOLT:PROT <V>` | `SmuProtocol::configure_channel_commands` |
| Integration Time | `:SENS:CURR:NPLC <n>` / `:SENS:VOLT:NPLC <n>` | `SmuProtocol::configure_channel_commands` |
| Output Enable | `:OUTP ON` | `SmuProtocol::output_on_command` |
| Spot V/I Read | `:READ?` -> `V,I,R,T,STAT` (bit 3 `0x08` = compliance) | `SmuProtocol::parse_keithley2400_read` |
| Emergency Off | `:ABOR`, `:OUTP OFF` | `SmuProtocol::emergency_off_commands` |

## Error Handling
- Query `:SYST:ERR?` after configuration faults (`0,"No error"` indicates clean queue).
- Status word bit 3 (`0x08`) in `:READ?` confirms real hardware compliance limiting.
