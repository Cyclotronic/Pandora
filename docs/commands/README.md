# Instrument Command & Interface Reference

Command-level protocol reference for all instruments, environmental sensors, and transfer standards supported across the `Pandora` metrology suite (`Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`).

For calibrator selection, manual coverage and open source gaps, see the [model matrix](calibrator-models.md). For manufacturer verification and adjustment methods, see the [calibration reference](calibrator-calibration-reference.md).

## Supported Instruments & Tools

| Instrument / Standard | Protocol | Used By | Reference |
| :--- | :--- | :--- | :--- |
| Fluke 5700A / 5720A / 5730A (+ 5725A) | IEEE-488.2 (SCPI-like) | `Pandora-57xx` | [fluke-5700a-5720a-5730a.md](../../crates/pandora-instruments/src/fluke5700/docs/communication.md) |
| Datron / Wavetek 4708 & 4808 | R2D2 IEEE-488 (`=` / EOI) | `Pandora-Datron` | [datron-4708-4808.md](../../crates/pandora-instruments/src/datron4708/docs/communication.md) |
| HP / Agilent / Keysight 3458A (Std / Opt 002 / HFL) | HPL (HP-IB) | `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A` | [hp-3458a-hpl.md](../../crates/pandora-instruments/src/hp3458a/docs/communication.md) |
| Fluke 1620A DewK / LAN BME280 THP Server | TCP ASCII (`READ?1` / `READ?3`) | `Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A` | [environment-and-transfer-standards.md](environment-and-transfer-standards.md) |
| Fluke 5790A AC Measurement Standard | IEEE-488 + Coaxial Guard | `Pandora-57xx` (Extended) | [fluke-5790a.md](../../crates/pandora-instruments/src/fluke5790a/docs/communication.md) |
| Fluke 752A Reference Divider | Passive `10:1` / `100:1` | `Pandora-57xx` (Extended) | [environment-and-transfer-standards.md](environment-and-transfer-standards.md) |

---

## Transport Backends (`EndpointConfig`)

All GPIB drivers in `pandora-transport` share a unified `GpibSession` trait with four physical backends plus an in-process simulator:

| Backend | Address Example | Framing & Multiplexing Notes |
| :--- | :--- | :--- |
| Host VISA (default) | `GPIB0::4::INSTR`, `GPIB0::22::INSTR`, `TCPIP0::192.0.2.10::gpib0,4::INSTR` | Dynamically loads `visa64.dll` (Windows) or `libvisa.so` (Linux/macOS) at runtime. |
| VXI-11 LAN | `192.0.2.10` (`gpib0`, PAD `4` / `16` / `22`) | Pure-Rust ONC-RPC (`PORTMAP` + `VXI-11 CORE`). Use `>= 15 s` read timeouts around calibrator relay transitions (`OPER; *WAI`). |
| Prologix Ethernet | `192.0.2.10:1234` (PAD `4` / `16` / `22`) | Shared TCP socket (`SharedPrologixPool`) multiplexed across instruments via `++addr <pad> [sad]`. |
| Prologix USB / AR488 | `COM3` or `/dev/ttyUSB0` (`115200` baud) | Shared serial handle multiplexed across instruments via `++addr <pad> [sad]`. |
| Simulated (`SimBench`) | `Sim5720A` / `SimDatron` + `Sim3458A` | Deterministic in-process virtual bench for offline validation. |

### Mandatory Prologix Initialization (`++auto 0`)

Every Prologix Ethernet and USB link is initialized with:

```text
++mode 1
++auto 0
++eoi 1
++eos 3
++eot_enable 1
++eot_char 4
++read_tmo_ms 2500
```

- `++auto 0` is mandatory (never `++auto 1`). Auto-read leaves a failed read behind after any write-only command, corrupting instrument error queues and shifting subsequent replies onto the wrong query.
- `++eot_enable 1` + `++eot_char 4` appends `0x04` (`EOT`) when hardware `EOI` is detected, allowing multi-line responses (such as 435-line `CAL_CLST? CAL` dumps) to be read deterministically without fixed-delay polling.
- Outbound payload bytes `\r`, `\n`, `0x1B` (`ESC`), and `+` are escaped with `0x1B` before transmission.

---

## Transport-Level Safety Gate (`WriteGateMode`)

Before any byte is transmitted to a physical or simulated GPIB bus, `pandora-transport::gate::check_gate` parses every semicolon-delimited subcommand against the active `WriteGateMode`:

| Mode | Permitted Operations |
| :--- | :--- |
| `ReadOnly` | Identification, status, fault/error queue, `CAL? <idx>`, `CAL_CLST?`, `CAL_SLST?`, `MREAD`, and passive bus-framing queries (`END ALWAYS`, `TARM HOLD/AUTO`, `OFORMAT ASCII`, `QFORMAT NORM`, `MEM OFF`). |
| `VerificationOutput { allow_hv_above_100v }` | Adds `OUT`, `OPER`, `STBY`, `EXTSENSE`, `EXTGUARD`, `CUR_POST`, `RANGELCK`, `LIMIT`, `*WAI`, `*CLS`, and 3458A measurement/trigger configuration (`DCV`, `ACV`, `OHM`, `OHMF`, `DCI`, `ACI`, `NPLC`, `NDIG`, `OCOMP`, `DELAY`, `ACAL`, etc.). |
| `ExtendedStandardOutput { allow_hv_above_100v }` | Same command set as `VerificationOutput`, with current ceiling raised from `2.2 A` to `11.0 A` for external shunt / `5725A` + `5790A` / `752A` workflows. |
| `Meter3458AArtifactCalUnlocked` | Permits 3458A `CAL 0`, `CAL <9.5..10.5>`, `CAL <9500..10500>`, and `CALSTR` alongside 3458A measurement setup. |
| `CalibrationUnlocked { allow_hv_above_100v, allow_wizard_cco }` | Adds calibrator adjustment verbs (`CAL_ZERO`, `CAL_REF`, `CAL_ADJ`, `CAL_CHK`, `CAL_STORE`, `CAL_RNG`, `CAL_TEMP`, `CAL_INTV`, `CAL_CONF`, `CAL_SECURE`, `INCR`, `FORMAT RNG`, `CLOCK`, `DATEFMT`). Wizard/CCO commands (`WIZARD`, `GETCCO`, `SETCCO`, `SETCALD`, `GRECV`) require `allow_wizard_cco = true`. |

### Unconditional Invariants (Enforced in Every Mode)

1. Emergency `STBY` / `O0=` bypass: Pure `STBY` (Fluke) and `O0=` (Datron) are always permitted in every mode, even after timeouts or desync.
2. Prohibited commands: `FORMAT ALL`, `FORMAT EVERYTHING`, `SERNUM`, `SETRP`, `SETMEM`, and `TRAP` are unconditionally blocked.
3. Unindexed `CAL` / `CAL?` guard: Bare `CAL`, `CAL?`, `CAL:ALL`, and `CALIBRATION` are blocked (except validated `0`, `10 V`, and `10 kΩ` artifact steps in `Meter3458AArtifactCalUnlocked`).
4. Silent-scaling guard: `MULT`, `DIV`, `OFFSET`, `SCALE`, and `BOOST` are blocked so output levels cannot silently exceed connected DMM ratings.
5. HP 3458A input-protection envelope:
   - DCV: `±1,000 V` max (`> 100 V` requires `allow_hv_above_100v`).
   - ACV: `700 V` RMS max, `1,000 V` peak max, `1.0 × 10^8 V·Hz` max, and `100 kHz` max above `120 V`.
   - Current: `2.2 A` mainframe ceiling (`1.05 A` direct 3458A `AMPS` input; `11.0 A` only in `ExtendedStandardOutput`).
   - `INCR` trim step: bounded to `<= 0.5%` of active range nominal (and `<= 0.5 V` at `1,000 V` DC).
