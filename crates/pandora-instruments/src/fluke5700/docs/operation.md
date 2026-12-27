# Fluke 5700A / 5720A / 5730A (+ 5725A): operation

How the application uses the calibrator as a source. Command syntax is in the Communication tab; calibration, diagnostics and protected writes are in the Service tab.

## Connecting

- The application identifies the unit (`*IDN?`, `*OPT?`) and records the model and the installed options. On a 5730A, check the unit's emulation mode before relying on the reported model.

## Sourcing

- An output value is checked three times: before it is programmed, against the value read back from the unit, and again just before `OPER`. A value over the limit is refused.
- The limit depends on the mode. Normally the output is checked against the HP 3458A input ratings (voltage, AC voltage and frequency, and a current ceiling that is the calibrator mainframe limit). In extended standards mode only `1100 V` and `11 A` are checked.
- DC outputs are programmed with an explicit `0 HZ` so a previous frequency does not carry over.
- The calibrator is put in standby first and the new output is programmed there. The application then reads `OUT?` and checks its value, unit and frequency, and reads `ISR?` to check the external-sense state. `RANGE?` is read and stored but not checked. Before `OPER; *WAI` it reads `OUT?` again, and after `OPER` it reads `ISR?` to confirm the unit is operating; if not, it returns to standby.
- `EXTSENSE` is switched off before the `100 MΩ` range; `EXTGUARD` and `CUR_POST` (including `IB5725` for a 5725A) are set and verified when a step needs them.
- High-voltage outputs (above `100 V`) need the "Unlock High-Voltage Output" option to be switched on.
- Output, relay and range changes can take 3 to 6 seconds. The application waits with `*WAI`. The ordinary command timeout is at least 6 seconds, and the timeout after output, relay or range changes is at least 15 seconds.

## Wiring

- Cable configurations and per-phase wiring are in the Help & Wiring guide. The application pauses in verified standby before steps that need the operator to change leads.

## Returning the calibrator

- Standby: `STBY; *WAI` is sent and the state register (`ISR?`) is read until it shows standby. If standby cannot be confirmed, the application marks the instrument state unknown rather than assuming it is safe.
- Safe idle state: standby, then `RANGELCK OFF`, `RCOMP OFF` (only when on a resistance range of `19 kΩ` or less), `EXTSENSE OFF`, `EXTGUARD OFF`, `CUR_POST NORMAL` and `OUT 0 V, 0 HZ`, then the fault queue is drained.
- Release to local control: the application runs the safe idle state first, then sends `STBY; *WAI`, `RCOMP OFF` (only when on a resistance range of `19 kΩ` or less) and the bus Go-To-Local command. It then treats the front-panel state as unknown until it reads it again.
- If the driver is dropped while the output is on or armed by the session, it sends standby.
- After a fault the application sends `STBY; *WAI`, `*CLS`, `RANGELCK OFF`, `RCOMP OFF` (only when on a resistance range of `19 kΩ` or less), `EXTSENSE OFF`, `EXTGUARD OFF`, `CUR_POST NORMAL` and `OUT 0 V, 0 HZ`, drains the fault queue, and confirms standby again.
- Emergency reset sends standby, clears the interface, sends `*RST` and `*CLS`, then standby again.

## Faults

- The 16-slot fault queue is drained with `FAULT?` until it returns `0`. Faults that trip the output to standby are listed in the Communication tab.
