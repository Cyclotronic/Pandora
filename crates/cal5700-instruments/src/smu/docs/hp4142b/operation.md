# HP / Agilent 4142B Modular DC Source/Monitor — Operation Reference

## Mainframe & Plug-In Module Architecture
The HP 4142B is an 8-slot modular mainframe with a dedicated mainframe Ground Unit (`GNDU`, 0 V common return up to 1.6 A) and plug-in modules queried via `UNT?`:

| Module | Slots | Max Voltage | Max Current | Power / Notes |
| :--- | :---: | :---: | :---: | :--- |
| **41420A HPSMU** | 2 | `±200 V` | `±1 A` | `14 W`, 20 fA resolution, DC & pulsed |
| **41421B MPSMU** | 1 | `±100 V` | `±100 mA` | `2 W`, 20 fA resolution, triax guarded |
| **41422A HCU** | 2 | `±10 V` | `±10 A` | Pulsed high-current (100 µs min width) |
| **41423A HVU** | 2 | `±1000 V` | `±10 mA` | High-voltage breakdown testing |
| **41424A VS/VMU** | 1 | `±40 V` | `±100 mA` | Auxiliary voltage source & high-Z voltmeter |
| **41425A AFU** | 1 | — | — | Analog Feedback Unit |

## Safety & Interlock
- The 4142B rear-panel **Hardware Interlock** must be closed to source above `±40 V` on HPSMU/MPSMU/HVU modules.
- Pandora enforces explicit `> 100 V` high-voltage unlock in the transport gate before allowing `DV` / `WV` commands above `100 V`.
- On Stop, Abort, or drop, Pandora issues `CL` (all channels open/disconnected).
