# Keithley Model 2182 / 2182A — SCPI Communication

## IEEE-488.2 / SCPI Commands
- **Identity & Health**: `*IDN?`, `*TST?`, `:SYST:ERR?`, `:SYST:LFR?`
- **Channel & Function**: `:SENS:FUNC 'VOLT:DC'`, `:SENS:CHAN 1|2`, `:SENS:VOLT:CHAN<n>:RANG <val>`, `:SENS:VOLT:NPLC <0.01..50>`, `:SENS:VOLT:DIG <4..8>`
- **Autozero & Line Sync**: `:SYST:AZER:STAT ON|OFF`, `:SYST:FAZ:STAT ON|OFF`, `:SYST:LSYN:STAT ON|OFF`
- **Filters**: `:SENS:VOLT:CHAN<n>:LPAS ON|OFF`, `:SENS:VOLT:CHAN<n>:DFIL:TCON MOV|REP`, `:SENS:VOLT:CHAN<n>:DFIL:COUN <1..100>`, `:SENS:VOLT:CHAN<n>:DFIL:STAT ON|OFF`
- **Zero-Point Nulling (REL)**: `:SENS:VOLT:CHAN<n>:REF:ACQ`, `:SENS:VOLT:CHAN<n>:REF:STAT ON|OFF`, `:SENS:VOLT:CHAN<n>:REF?`
- **Ratio & 2182A Delta**: `:SENS:VOLT:CHAN1:MEAS:RAT ON|OFF`, `:SENS:VOLT:CHAN1:MEAS:DELT ON|OFF` (2182A only)
- **Trigger & Read**: `:INIT:CONT OFF`, `:ABOR`, `:FORM:ELEM READ`, `:READ?`
- **Front-Panel Display**: `:DISP:WIND1:TEXT:DATA '<1..12 ASCII>'`, `:DISP:WIND1:TEXT:STAT ON|OFF`
- **Overload Sentinel**: Readings with `|value| >= 9.0E37` (`±9.9E37`) indicate input overload.
