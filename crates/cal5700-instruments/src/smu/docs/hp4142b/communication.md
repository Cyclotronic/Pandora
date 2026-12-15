# HP / Agilent 4142B — Communication Reference

## Interfaces & Addressing
- **HP-IB (IEEE-488.1)** default primary address: `17` (`GPIB0::17::INSTR`).
- **Dialect**: HP 4142B Native ASCII command set (2-letter mnemonics).

## Core VI-Tracer Native HP-IB Commands
| Operation | HP 4142B Command | Notes |
| :--- | :--- | :--- |
| Identify | `*IDN?` | Mainframe ID & firmware |
| Query Plug-In Modules | `UNT?` | Returns comma-separated module IDs for slots 1..8 |
| Data Format | `FMT 1` | ASCII output with channel & status header |
| Measurement Mode | `MM 1,<ch>` / `MM 2,<ch>` | Mode 1 = spot, Mode 2 = staircase sweep |
| Force DC Voltage | `DV <ch>,<rng>,<V>[,<Icomp>]` | `rng=0` selects auto-range |
| Force DC Current | `DI <ch>,<rng>,<I>[,<Vcomp>]` | `rng=0` selects auto-range |
| Staircase Sweep V | `WV <ch>,<mode>,<rng>,<start>,<stop>,<steps>[,<Icomp>]` | Linear/log sweep setup |
| Connect Channel | `CN <ch>[,<ch>...]` | Closes output switch |
| Execute Measurement | `XE` | Triggers configured measurement |
| Disconnect / Safe Off | `CL` (or `CL <ch>`) | Opens output switches immediately |
| Error Query | `ERR?` | Returns up to 4 error codes (`0` = no error) |
