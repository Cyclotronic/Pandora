//! Deterministic behavioral virtual bench (`Sim5720AState` + `Sim3458AState` + `SimSession`)
//! faithfully modeling Fluke 5700A/5720A/5730A Series II behavior, A/B EEPROM constant banks,
//! `TW1`..`TW60` per-range adjustment multipliers, and the HP 3458A HPL reference multimeter.

use crate::gate::{check_gate, parse_datron_r2d2_tokens, DatronR2d2Token};
use crate::journal::BusMonitor;
use crate::{BusDirection, BusEvent, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use chrono::Utc;
use parking_lot::Mutex;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ============================================================================
// 1. Deterministic Xorshift64* PRNG + Box-Muller Gaussian Helper
// ============================================================================

/// Deterministic, dependency-free Xorshift64* PRNG with Box-Muller Gaussian sampling.
#[derive(Debug, Clone)]
pub struct SimRng {
    state: u64,
    spare_normal: Option<f64>,
}

impl SimRng {
    /// Creates a new deterministic PRNG from `seed` (substituting a non-zero golden-ratio seed if `0`).
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
            spare_normal: None,
        }
    }

    /// Generates the next pseudo-random `u64` via Xorshift64*.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Generates a uniform `f64` in `(0.0, 1.0)` strictly bounded away from `0.0`.
    pub fn next_f64_open01(&mut self) -> f64 {
        let bits = (self.next_u64() >> 11) | 1;
        (bits as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Samples from `N(mean, std_dev^2)` using the Box-Muller transform.
    pub fn gauss(&mut self, mean: f64, std_dev: f64) -> f64 {
        if std_dev == 0.0 {
            return mean;
        }
        if let Some(z1) = self.spare_normal.take() {
            return mean + z1 * std_dev;
        }
        let u1 = self.next_f64_open01();
        let u2 = self.next_f64_open01();
        let r = (-2.0 * u1.ln()).sqrt();
        let theta = 2.0 * std::f64::consts::PI * u2;
        let z0 = r * theta.cos();
        let z1 = r * theta.sin();
        self.spare_normal = Some(z1);
        mean + z0 * std_dev
    }
}

/// Formats `val` in C `printf` / IEEE-488 scientific notation (`E+00`, `E+03`, `E-06`).
fn fmt_sci_c(val: f64, prec: usize, force_plus: bool) -> String {
    let normalized = if val == 0.0 { 0.0 } else { val };
    let raw = if force_plus {
        format!("{normalized:+.prec$E}")
    } else {
        format!("{normalized:.prec$E}")
    };
    if let Some((mant, exp_str)) = raw.split_once('E') {
        if let Ok(exp) = exp_str.parse::<i32>() {
            let sign = if exp < 0 { '-' } else { '+' };
            let abs_exp = exp.unsigned_abs();
            return format!("{mant}E{sign}{abs_exp:02}");
        }
    }
    raw
}

// ============================================================================
// 2. Calibrator Range, Unit, Constant, and Fault Tables
// ============================================================================

const DCV_RANGES: &[(&str, f64)] = &[
    ("DC220MV", 0.22),
    ("DC2_2V", 2.2),
    ("DC11V", 11.0),
    ("DC22V", 22.0),
    ("DC220V", 220.0),
    ("DC1100V", 1100.0),
];

const ACV_RANGES: &[(&str, f64)] = &[
    ("AC2_2MV", 0.0022),
    ("AC22MV", 0.022),
    ("AC220MV", 0.22),
    ("AC2_2V", 2.2),
    ("AC22V", 22.0),
    ("AC220V", 220.0),
    ("AC1100V", 1100.0),
];

const DCI_RANGES: &[(&str, f64)] = &[
    ("DC220UA", 220e-6),
    ("DC2_2MA", 2.2e-3),
    ("DC22MA", 22e-3),
    ("DC220MA", 0.22),
    ("DC2_2A", 2.2),
];

const ACI_RANGES: &[(&str, f64)] = &[
    ("AC220UA", 220e-6),
    ("AC2_2MA", 2.2e-3),
    ("AC22MA", 22e-3),
    ("AC220MA", 0.22),
    ("AC2_2A", 2.2),
];

const OHM_RANGES: &[(&str, f64)] = &[
    ("OHM0", 0.0),
    ("OHM1", 1.0),
    ("OHM1_9", 1.9),
    ("OHM10", 10.0),
    ("OHM19", 19.0),
    ("OHM100", 100.0),
    ("OHM190", 190.0),
    ("OHM1K", 1e3),
    ("OHM1_9K", 1.9e3),
    ("OHM10K", 10e3),
    ("OHM19K", 19e3),
    ("OHM100K", 100e3),
    ("OHM190K", 190e3),
    ("OHM1M", 1e6),
    ("OHM1_9M", 1.9e6),
    ("OHM10M", 10e6),
    ("OHM19M", 19e6),
    ("OHM100M", 100e6),
];

/// All 40 calibratable ranges (`TW1`..`TW40`) in canonical order.
pub const CALIBRATABLE_RANGES: &[(&str, &str)] = &[
    // DCV (6 -> TW1..TW6)
    ("DC220MV", "TW1"),
    ("DC2_2V", "TW2"),
    ("DC11V", "TW3"),
    ("DC22V", "TW4"),
    ("DC220V", "TW5"),
    ("DC1100V", "TW6"),
    // ACV (7 -> TW7..TW13)
    ("AC2_2MV", "TW7"),
    ("AC22MV", "TW8"),
    ("AC220MV", "TW9"),
    ("AC2_2V", "TW10"),
    ("AC22V", "TW11"),
    ("AC220V", "TW12"),
    ("AC1100V", "TW13"),
    // OHM (17 -> TW14..TW30)
    ("OHM1", "TW14"),
    ("OHM1_9", "TW15"),
    ("OHM10", "TW16"),
    ("OHM19", "TW17"),
    ("OHM100", "TW18"),
    ("OHM190", "TW19"),
    ("OHM1K", "TW20"),
    ("OHM1_9K", "TW21"),
    ("OHM10K", "TW22"),
    ("OHM19K", "TW23"),
    ("OHM100K", "TW24"),
    ("OHM190K", "TW25"),
    ("OHM1M", "TW26"),
    ("OHM1_9M", "TW27"),
    ("OHM10M", "TW28"),
    ("OHM19M", "TW29"),
    ("OHM100M", "TW30"),
    // DCI (5 -> TW31..TW35)
    ("DC220UA", "TW31"),
    ("DC2_2MA", "TW32"),
    ("DC22MA", "TW33"),
    ("DC220MA", "TW34"),
    ("DC2_2A", "TW35"),
    // ACI (5 -> TW36..TW40)
    ("AC220UA", "TW36"),
    ("AC2_2MA", "TW37"),
    ("AC22MA", "TW38"),
    ("AC220MA", "TW39"),
    ("AC2_2A", "TW40"),
];

/// V1.4 external sense boundary: accepted up to and including `19 MOHM`, refused at `100 MOHM`.
const EXTSENSE_MAX_OHM: f64 = 19.5e6;
/// V1.4 active 2-wire compensation (`RCOMP ON`) boundary: supported on `<= 19 kOhm`, Fault 836 at `>= 100 kOhm`.
const RCOMP_MAX_OHM: f64 = 19.5e3;

fn tw_name_for_range(range_token: &str) -> Option<&'static str> {
    CALIBRATABLE_RANGES
        .iter()
        .find(|(r, _)| r.eq_ignore_ascii_case(range_token))
        .map(|(_, tw)| *tw)
}

fn range_full_scale(range_token: &str) -> Option<(&'static str, f64)> {
    let up = range_token.to_uppercase();
    for &(r, fs) in DCV_RANGES {
        if r == up {
            return Some(("DCV", fs));
        }
    }
    for &(r, fs) in ACV_RANGES {
        if r == up {
            return Some(("ACV", fs));
        }
    }
    for &(r, fs) in DCI_RANGES {
        if r == up {
            return Some(("DCI", fs));
        }
    }
    for &(r, fs) in ACI_RANGES {
        if r == up {
            return Some(("ACI", fs));
        }
    }
    for &(r, fs) in OHM_RANGES {
        if r == up {
            return Some(("OHM", fs));
        }
    }
    None
}

fn explain_fault_code(code: u16) -> &'static str {
    match code {
        0 => "None",
        100 => "Low Air Flow",
        210 => "Output Tripped To Standby",
        700 => "Error Queue Overflow",
        800 => "Wideband Module Needed",
        801 => "Amplifier Not Selected or Connected",
        803 => "Over Limits Of Locked Range",
        804 => "Under Limits Of Locked Range",
        838 => "Can't Set Clock, Rear Switch In NORMAL",
        839 => "Can't Fmt EEPROM, Rear Switch In NORMAL",
        845 => "Can't Store, Rear Switch In NORMAL",
        855 => "Can't Set String, Rear Switch In NORMAL",
        2200 => "Command Not Allowed",
        2201 => "Invalid Number Of Parameters",
        2203 => "Illegal Parameter Value",
        2204 => "Execution Error",
        4600 => "Watchdog Timed Out",
        _ => "Instrument Fault",
    }
}

/// Parses a calibrator quantity token such as `"10 V"`, `"100MV"`, `"1.9MOHM"`, `"1 KHZ"`.
/// Returns `(scaled_si_value, optional_unit_class)` where class is `"V"`, `"A"`, `"OHM"`, `"HZ"`, or `"DBM"`.
fn parse_rom_quantity(text: &str) -> Result<(f64, Option<&'static str>), ()> {
    let s = text.trim();
    if s.is_empty() {
        return Err(());
    }
    // Find split index where trailing ASCII alphabetic unit begins (not part of exponent `e`/`E`).
    let bytes = s.as_bytes();
    let mut split_idx = bytes.len();
    while split_idx > 0 && bytes[split_idx - 1].is_ascii_alphabetic() {
        split_idx -= 1;
    }
    // Guard against eating a bare exponent with no digits (invalid anyway).
    let num_part = s[..split_idx].trim();
    let unit_part = s[split_idx..].trim().to_uppercase();
    let val = num_part.parse::<f64>().map_err(|_| ())?;
    if !val.is_finite() {
        return Err(());
    }
    if unit_part.is_empty() {
        return Ok((val, None));
    }
    let (cls, scale): (&'static str, f64) = match unit_part.as_str() {
        "UV" => ("V", 1e-6),
        "MV" => ("V", 1e-3),
        "V" => ("V", 1.0),
        "KV" => ("V", 1e3),
        "MAV" => ("V", 1e6),
        "UA" => ("A", 1e-6),
        "MA" => ("A", 1e-3),
        "A" => ("A", 1.0),
        "KA" => ("A", 1e3),
        "MAA" => ("A", 1e6),
        "UOHM" => ("OHM", 1e-6),
        "OHM" => ("OHM", 1.0),
        "KOHM" | "MMOHM" => ("OHM", 1e3),
        "MOHM" | "MAOHM" => ("OHM", 1e6),
        "UMOHM" => ("OHM", 1.0),
        "KMOHM" => ("OHM", 1e9),
        "MAMOHM" => ("OHM", 1e12),
        "UHZ" => ("HZ", 1e-6),
        "HZ" | "UMHZ" => ("HZ", 1.0),
        "KHZ" | "MMHZ" => ("HZ", 1e3),
        "MHZ" | "MAHZ" => ("HZ", 1e6),
        "KMHZ" => ("HZ", 1e9),
        "MAMHZ" => ("HZ", 1e12),
        "UDBM" => ("DBM", 1e-6),
        "MDBM" => ("DBM", 1e-3),
        "DBM" => ("DBM", 1.0),
        "KDBM" => ("DBM", 1e3),
        "MADBM" => ("DBM", 1e6),
        _ => return Err(()),
    };
    Ok((val * scale, Some(cls)))
}

// ============================================================================
// 3. Shared SimBench & Sim5720AState
// ============================================================================

/// Shared virtual calibration bench connecting `Sim5720AState` (pad 9), `SimDatronState` (pad 16),
/// primary `Sim3458AState` (pad 22/25), and any number of auxiliary `Sim3458AState` units.
pub struct SimBench {
    pub fast_settle: bool,
    pub inject_linear_drift_ppm_per_read: f64,
    pub inject_outlier_every_n: Option<usize>,
    pub ambient_temp_c: f64,
    pub sense_leads_open: bool,
    pub external_shunt_ohms: Option<f64>,
    pub calibrator: Sim5720AState,
    pub fluke5440b: Sim5440BState,
    pub fluke5450a: Sim5450AState,
    pub datron: SimDatronState,
    pub meter: Sim3458AState,
    pub extra_meters: BTreeMap<String, Sim3458AState>,
    pub fluke5790a: Sim5790AState,
    pub datron1271: SimDatron1271State,
    pub datron1281: SimDatron1281State,
    pub datron4950: SimDatron4950State,
    pub fluke8508a: SimFluke8508aState,
    pub keithley2001: SimKeithley2001State,
    pub keithley2002: SimKeithley2002State,
    pub hp34420a: SimHp34420aState,
    pub keithley182: SimKeithley182State,
    pub keithley2182: SimKeithley2182State,
    pub siglent_sdm3065x: SimSiglentSdm3065xState,
    pub mil6010b: SimMil6010bState,
}

/// Simulated Fluke 5440A/B Direct Voltage Calibrator (IEEE-488.1).
#[derive(Debug, Clone)]
pub struct Sim5440BState {
    pub output_volts: f64,
    pub operate: bool,
    pub divider_on: bool,
    pub internal_sense: bool,
    pub internal_guard: bool,
    pub rear_output: bool,
    pub firmware_version: String,
    pub error_code: u32,
    pub doing_state: u32,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl Sim5440BState {
    pub fn new() -> Self {
        Self {
            output_volts: 0.0,
            operate: false,
            divider_on: false,
            internal_sense: true,
            internal_guard: true,
            rear_output: false,
            firmware_version: "04.01".to_string(),
            error_code: 0,
            doing_state: 0,
            tx_queue: VecDeque::new(),
        }
    }

    pub fn terminal_output(&self) -> Option<f64> {
        if self.operate {
            Some(self.output_volts * (1.0 + 0.4e-6))
        } else {
            None
        }
    }

    pub fn setup_status_byte(&self) -> u8 {
        let mut b: u8 = 1; // Voltage Mode
        if self.divider_on {
            b |= 8;
        }
        if self.internal_sense {
            b |= 16;
        }
        if self.operate {
            b |= 32;
        }
        if self.internal_guard {
            b |= 64;
        }
        if self.rear_output {
            b |= 128;
        }
        b
    }

    pub fn stb_byte(&self) -> u8 {
        let mut b: u8 = 16; // Output settled
        if !self.tx_queue.is_empty() {
            b |= 8; // Message ready
        }
        if self.error_code != 0 {
            b |= 32; // Error condition
        }
        b
    }

    pub fn clear_io(&mut self) {
        self.tx_queue.clear();
    }

    pub fn handle_command_chain(&mut self, full_cmd: &str) {
        for raw_sub in full_cmd.split([',', ';']) {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let uc = sub.to_ascii_uppercase();
            let toks: Vec<&str> = uc.split_whitespace().collect();
            let head = toks.first().copied().unwrap_or("");
            match head {
                "RESET" => {
                    self.output_volts = 0.0;
                    self.operate = false;
                    self.divider_on = false;
                    self.internal_sense = true;
                    self.internal_guard = true;
                    self.error_code = 0;
                    self.doing_state = 0;
                }
                "OPER" => self.operate = true,
                "STBY" => self.operate = false,
                "ISNS" => self.internal_sense = true,
                "ESNS" => self.internal_sense = false,
                "IGRD" => self.internal_guard = true,
                "EGRD" => self.internal_guard = false,
                "DIVY" => self.divider_on = true,
                "DIVN" => self.divider_on = false,
                "BSTO" => {}
                "SOUT" => {
                    if let Some(v_str) = toks.get(1) {
                        if let Ok(v) = v_str.parse::<f64>() {
                            let max_v = if self.divider_on { 2.2 } else { 1100.0 };
                            if v.is_finite() && v.abs() <= max_v + 1e-9 {
                                self.output_volts = v;
                                // Section 4-16: SOUT above ±22 V trips to Standby unless OPER follows.
                                if v.abs() > 22.0 {
                                    self.operate = false;
                                }
                            } else {
                                self.error_code = 1;
                            }
                        } else {
                            self.error_code = 1;
                        }
                    }
                }
                "GVRS" => self
                    .tx_queue
                    .push_back(SimReply::Message(self.firmware_version.clone())),
                "GSTS" => self
                    .tx_queue
                    .push_back(SimReply::Message(self.setup_status_byte().to_string())),
                "GERR" => {
                    let e = self.error_code;
                    self.error_code = 0;
                    self.tx_queue.push_back(SimReply::Message(e.to_string()));
                }
                "GOUT" => self
                    .tx_queue
                    .push_back(SimReply::Message(format!("{:.7}", self.output_volts))),
                "GDNG" => self
                    .tx_queue
                    .push_back(SimReply::Message(self.doing_state.to_string())),
                "GSPB" => self
                    .tx_queue
                    .push_back(SimReply::Message(self.stb_byte().to_string())),
                _ => {
                    self.error_code = 2;
                }
            }
        }
    }
}

impl Default for Sim5440BState {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for SimBench {
    fn default() -> Self {
        Self::new()
    }
}

impl SimBench {
    pub fn new() -> Self {
        Self::with_seed(0x5720_3458_2026_0001)
    }

    pub fn with_seed(seed: u64) -> Self {
        Self {
            fast_settle: true,
            inject_linear_drift_ppm_per_read: 0.0,
            inject_outlier_every_n: None,
            ambient_temp_c: 23.0,
            sense_leads_open: false,
            external_shunt_ohms: None,
            calibrator: Sim5720AState::new(seed ^ 0x5720_AAAA_5555_0009),
            fluke5440b: Sim5440BState::new(),
            fluke5450a: Sim5450AState::new(),
            datron: SimDatronState::new(seed ^ 0x4808_DDDD_7777_0010),
            meter: Sim3458AState::new(seed ^ 0x3458_BBBB_4444_0019),
            extra_meters: BTreeMap::new(),
            fluke5790a: Sim5790AState::new(),
            datron1271: SimDatron1271State::new(seed ^ 0x1271_CCCC_7777_0019),
            datron1281: SimDatron1281State::new(seed ^ 0x1281_DDDD_8888_0029),
            datron4950: SimDatron4950State::new(seed ^ 0x4950_BBBB_3333_0089),
            fluke8508a: SimFluke8508aState::new(seed ^ 0x8508_AAAA_4444_0071),
            keithley2001: SimKeithley2001State::new(seed ^ 0x2001_EEEE_9999_0037),
            keithley2002: SimKeithley2002State::new(seed ^ 0x2002_FFFF_8888_0041),
            hp34420a: SimHp34420aState::new(seed ^ 0x3442_0A0A_7777_0043),
            keithley182: SimKeithley182State::new(seed ^ 0x0182_BBBB_6666_0051),
            keithley2182: SimKeithley2182State::new(seed ^ 0x2182_AAAA_5555_0063),
            siglent_sdm3065x: SimSiglentSdm3065xState::new(seed ^ 0x3065_CCCC_1111_0077),
            mil6010b: SimMil6010bState::new(seed ^ 0x6010_BBBB_2222_0099),
        }
    }

    pub fn ensure_extra_meter(&mut self, key: &str, profile: &str, pad: u8) {
        if !self.extra_meters.contains_key(key) {
            let mut h = 0xCBF2_9CE4_8422_2325u64 ^ (pad as u64);
            for b in key.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01B3);
            }
            self.extra_meters.insert(
                key.to_string(),
                Sim3458AState::from_profile(h, profile, pad),
            );
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum SimReply {
    Message(String),
    MessageWithoutEoi(String),
    SilentTimeout,
}

/// Complete behavioral model of a Fluke 5700A / 5720A / 5730A Series II calibrator.
pub struct Sim5720AState {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub cal_switch_enabled: bool,
    pub cal_secure_5730_unlocked: bool,
    pub cal_secure_5730_passcode: String,

    pub operate: bool,
    pub extsense: bool,
    pub extguard: bool,
    pub rcomp: bool,
    pub rangelck: bool,
    pub locked_range: Option<String>,
    pub cur_post: String,

    pub v_max: f64,
    pub v_min: f64,
    pub a_max: f64,
    pub a_min: f64,

    pub value: f64,
    pub unit: String,
    pub freq_hz: f64,

    pub cal_intv: u32,
    pub cal_conf: String,
    pub datefmt: String,
    pub rpt_str: String,
    pub clock_str: String,
    pub cal_date_cal: String,
    pub cal_date_zero: String,
    pub cal_temp_cal_c: f64,
    pub cal_temp_zero_c: f64,
    pub pending_cal_temp_c: f64,
    pub esr: u8,
    pub ese: u8,

    /// 16-slot FIFO fault queue (`FAULT?` pops oldest first; slot 16 = `700` on overflow).
    pub faults: VecDeque<u16>,

    /// 5 V1.4 constant sets (`RAM`, `EEPROM`, `DEFAULT`, `PREVIOUS`, `CALCHECK`) + setup params.
    pub ram: BTreeMap<String, f64>,
    pub eeprom_active: BTreeMap<String, f64>,
    pub eeprom_prev: BTreeMap<String, f64>,
    pub default_constants: BTreeMap<String, f64>,
    pub calcheck: BTreeMap<String, f64>,
    pub setup_params: BTreeMap<String, String>,

    /// Deterministic initial unadjusted hardware drift per range (~20–45 ppm).
    pub initial_range_bias_ppm: BTreeMap<String, f64>,
    /// Characterized baseline deviation from nominal for each passive resistor artifact (ppm).
    pub resistor_char_ppm: BTreeMap<String, f64>,

    /// Active `CAL_RNG` state (`(range_token, cal_point, pending_tw_candidate)`).
    active_cal_rng: Option<(String, f64, f64)>,
    pending_incr_delta: f64,

    /// Remote self-diagnostics fault response (`HALT`, `ABORT`, or `CONT`) and fault injection hook.
    pub diagflt_mode: String,
    pub diag_inject_fault_at_step: Option<(usize, u16)>,
    diag_steps_queue: VecDeque<(u16, String)>,
    diag_current_step_idx: usize,
    diag_halted_step: Option<String>,
    diag_opc_armed: bool,

    rng: SimRng,
    tx_queue: VecDeque<SimReply>,
}

impl Sim5720AState {
    pub fn new(seed: u64) -> Self {
        let mut rng = SimRng::new(seed);

        let mut default_constants = BTreeMap::new();
        let mut eeprom_active = BTreeMap::new();
        let mut eeprom_prev = BTreeMap::new();

        // Populate synthetic simulator calibration constants (documented artifact refs,
        // internal references, and TW1..TW60 range adjustment multipliers).
        let core_sim_constants: &[(&str, f64, f64, f64)] = &[
            ("A6FJ", -10.0, -10.000018, -10.000011),
            ("A6FK", -10000.0, -10000.042, -10000.035),
            ("A6FL", -1.0, -1.000006, -1.000003),
            ("KV6", 6.75, 6.7500824, 6.7500790),
            ("KV13", 13.5, 13.500194, 13.500188),
            ("D3P", 398.175, 398.17612, 398.17580),
            ("D3M", 398.175, 398.17488, 398.17510),
        ];
        for &(name, def_val, active_val, prev_val) in core_sim_constants {
            default_constants.insert(name.to_string(), def_val);
            eeprom_active.insert(name.to_string(), active_val);
            eeprom_prev.insert(name.to_string(), prev_val);
        }
        for i in 1..=60 {
            let name = format!("TW{i}");
            default_constants.insert(name.clone(), 1.0);
            eeprom_active.insert(name.clone(), 1.0);
            eeprom_prev.insert(name, 1.0);
        }

        let ram = eeprom_active.clone();
        let calcheck = eeprom_active.clone();

        // Deterministic initial ~20–45 ppm drift biases across all 40 calibratable ranges.
        let mut initial_range_bias_ppm = BTreeMap::new();
        for (i, &(range_tok, _)) in CALIBRATABLE_RANGES.iter().enumerate() {
            let mag = 22.0 + ((i * 7) % 23) as f64 + rng.gauss(0.0, 0.8).abs();
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            initial_range_bias_ppm.insert(range_tok.to_string(), sign * mag.clamp(20.0, 45.0));
        }

        // Characterized resistor artifact offsets (~ -60 to +60 ppm from nominal, as on real 5720A).
        let mut resistor_char_ppm = BTreeMap::new();
        for (i, &(r_tok, _)) in OHM_RANGES.iter().enumerate() {
            if r_tok == "OHM0" {
                resistor_char_ppm.insert(r_tok.to_string(), 0.0);
            } else {
                let sign = if i % 2 == 0 { -1.0 } else { 1.0 };
                let offset = sign * (18.0 + ((i * 11) % 37) as f64);
                resistor_char_ppm.insert(r_tok.to_string(), offset);
            }
        }

        let mut setup_params = BTreeMap::new();
        setup_params.insert("BOOT_CHAN".into(), "6".into());
        setup_params.insert("REM_BAUD".into(), "9".into());
        setup_params.insert("REM_CHAN".into(), "4".into());
        setup_params.insert("REM_GPIB".into(), "1".into());
        setup_params.insert("REM_ADDR".into(), "9".into());
        setup_params.insert("UNC_TEMP".into(), "23".into());
        setup_params.insert("UT_DEBUG".into(), "0".into());
        setup_params.insert("CAL_INTERVAL".into(), "365".into());
        setup_params.insert("SPEC_CONF".into(), "CONF99".into());
        setup_params.insert("MFC_STRING".into(), "5720A".into());
        setup_params.insert("5700_SET".into(), "0".into());
        setup_params.insert("WB_GAIN_SET".into(), "0".into());
        setup_params.insert("WB_FLAT_SET".into(), "0".into());
        setup_params.insert("ZERO_DATE".into(), "260930".into());
        setup_params.insert("ALL_DATE".into(), "260929".into());

        Self {
            model: "5720A".to_string(),
            serial: "0".to_string(),
            firmware: "1.4+B+*".to_string(),
            cal_switch_enabled: true,
            cal_secure_5730_unlocked: false,
            cal_secure_5730_passcode: "5730".to_string(),
            operate: false,
            extsense: false,
            extguard: false,
            rcomp: false,
            rangelck: false,
            locked_range: None,
            cur_post: "NORMAL".to_string(),
            v_max: 1100.0,
            v_min: -1100.0,
            a_max: 2.2,
            a_min: -2.2,
            value: 0.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            cal_intv: 365,
            cal_conf: "CONF99".to_string(),
            datefmt: "MDY".to_string(),
            rpt_str: "5720A".to_string(),
            clock_str: "261203,120000".to_string(),
            cal_date_cal: "260929".to_string(),
            cal_date_zero: "260930".to_string(),
            cal_temp_cal_c: 23.0,
            cal_temp_zero_c: 23.0,
            pending_cal_temp_c: 23.0,
            esr: 0,
            ese: 0,
            faults: VecDeque::new(),
            ram,
            eeprom_active,
            eeprom_prev,
            default_constants,
            calcheck,
            setup_params,
            initial_range_bias_ppm,
            resistor_char_ppm,
            active_cal_rng: None,
            pending_incr_delta: 0.0,
            diagflt_mode: "ABORT".to_string(),
            diag_inject_fault_at_step: None,
            diag_steps_queue: VecDeque::new(),
            diag_current_step_idx: 0,
            diag_halted_step: None,
            diag_opc_armed: false,
            rng,
            tx_queue: VecDeque::new(),
        }
    }
    pub fn push_fault(&mut self, code: u16) {
        if self.faults.len() < 15 {
            self.faults.push_back(code);
        } else if self.faults.len() == 15 {
            // 16-slot FIFO overflow: slot 16 records 700 ("Error Queue Overflow").
            self.faults.push_back(700);
        }
        self.esr |= 0x08; // Device Dependent Error bit
    }

    pub fn stb_byte(&mut self) -> u8 {
        if !self.diag_steps_queue.is_empty() && self.diag_halted_step.is_none() {
            if let Some((_gross, sub)) = self.diag_steps_queue.pop_front() {
                let step_idx = self.diag_current_step_idx;
                self.diag_current_step_idx += 1;
                if let Some((inj_idx, fault_code)) = self.diag_inject_fault_at_step {
                    if inj_idx == step_idx {
                        self.push_fault(fault_code);
                        match self.diagflt_mode.as_str() {
                            "HALT" => {
                                self.diag_halted_step = Some(sub);
                            }
                            "ABORT" => {
                                self.diag_steps_queue.clear();
                                self.diag_opc_armed = false;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if self.diag_steps_queue.is_empty()
            && self.diag_halted_step.is_none()
            && self.diag_opc_armed
        {
            self.esr |= 0x01;
            self.diag_opc_armed = false;
        }

        let mut stb = 0;
        if !self.faults.is_empty() {
            stb |= 0x08;
        }
        if !self.tx_queue.is_empty() {
            stb |= 0x10;
        }
        if (self.esr & self.ese) != 0 {
            stb |= 0x20;
        }
        stb
    }

    pub fn isr_word(&self) -> u16 {
        // V1.4 ISR? bit layout (verified against V1.4 hardware = 6149 = 0x1805 in OPER+EXTSENSE):
        // bit 0 (1) = OPERATE, bit 1 (2) = EXTGUARD, bit 2 (4) = EXTSENSE,
        // bit 11 (2048) = internal reference ready, bit 12 (4096) = SETTLED.
        let mut bits: u16 = 4096 | 2048;
        if self.operate {
            bits |= 1;
        }
        if self.extguard {
            bits |= 2;
        }
        if self.extsense {
            bits |= 4;
        }
        if self.rcomp {
            bits |= 0x0010;
        }
        bits
    }

    pub fn active_function(&self) -> &'static str {
        match self.unit.as_str() {
            "V" => {
                if self.freq_hz > 0.0 {
                    "ACV"
                } else {
                    "DCV"
                }
            }
            "A" => {
                if self.freq_hz > 0.0 {
                    "ACI"
                } else {
                    "DCI"
                }
            }
            _ => "OHM",
        }
    }

    pub fn active_range_token(&self) -> String {
        if let Some((ref r_tok, _, _)) = self.active_cal_rng {
            return r_tok.clone();
        }
        let func = self.active_function();
        if func == "OHM" {
            let mut best = "OHM0";
            let mut best_diff = f64::INFINITY;
            for &(name, nom) in OHM_RANGES {
                let d = (nom - self.value.abs()).abs();
                if d < best_diff {
                    best_diff = d;
                    best = name;
                }
            }
            return best.to_string();
        }
        if self.rangelck {
            if let Some(ref locked) = self.locked_range {
                return locked.clone();
            }
        }
        let table = match func {
            "DCV" => DCV_RANGES,
            "ACV" => ACV_RANGES,
            "DCI" => DCI_RANGES,
            "ACI" => ACI_RANGES,
            _ => DCV_RANGES,
        };
        let mag = self.value.abs();
        for &(name, fs) in table {
            if mag <= fs * (1.0 + 1e-9) {
                return name.to_string();
            }
        }
        table
            .last()
            .map(|(n, _)| (*n).to_string())
            .unwrap_or_else(|| "DC11V".to_string())
    }

    fn effective_tw(&self, range_tok: &str) -> f64 {
        if let Some((ref active_r, _, cand_tw)) = self.active_cal_rng {
            if active_r.eq_ignore_ascii_case(range_tok) {
                return cand_tw;
            }
        }
        if let Some(tw_key) = tw_name_for_range(range_tok) {
            self.ram.get(tw_key).copied().unwrap_or(1.0)
        } else {
            1.0
        }
    }

    /// Returns what `OUT?` reports: programmed value for V/A, or characterized standard value for OHM.
    pub fn reported_out_value(&self) -> f64 {
        if self.active_function() == "OHM" {
            let r_tok = self.active_range_token();
            let char_ppm = self.resistor_char_ppm.get(&r_tok).copied().unwrap_or(0.0);
            let tw = self.effective_tw(&r_tok);
            self.value * (1.0 + char_ppm * 1e-6) * tw
        } else {
            self.value
        }
    }

    /// Returns actual physical quantity at the output binding posts (`None` when in `STBY`).
    pub fn terminal_output(&self) -> Option<f64> {
        if !self.operate {
            return None;
        }
        let r_tok = self.active_range_token();
        let bias_ppm = self
            .initial_range_bias_ppm
            .get(&r_tok)
            .copied()
            .unwrap_or(0.0);
        if self.active_function() == "OHM" {
            let char_ppm = self.resistor_char_ppm.get(&r_tok).copied().unwrap_or(0.0);
            Some(self.value * (1.0 + (char_ppm + bias_ppm) * 1e-6))
        } else {
            let tw = self.effective_tw(&r_tok);
            Some(self.value * tw * (1.0 + bias_ppm * 1e-6))
        }
    }

    fn check_cal_store_allowed(&mut self) -> bool {
        if !self.cal_switch_enabled {
            self.push_fault(845); // "Can't Store, Rear Switch In NORMAL"
            return false;
        }
        if self.model.eq_ignore_ascii_case("5730A") && !self.cal_secure_5730_unlocked {
            self.push_fault(845);
            return false;
        }
        true
    }

    fn check_cal_format_allowed(&mut self) -> bool {
        if !self.cal_switch_enabled {
            self.push_fault(839); // "Can't Fmt EEPROM, Rear Switch In NORMAL"
            return false;
        }
        if self.model.eq_ignore_ascii_case("5730A") && !self.cal_secure_5730_unlocked {
            self.push_fault(839);
            return false;
        }
        true
    }

    fn clear_io(&mut self) {
        self.tx_queue.clear();
    }

    fn handle_command_chain(&mut self, full_cmd: &str) {
        for raw_sub in full_cmd.split(';') {
            let sub = raw_sub.trim();
            if !sub.is_empty() {
                self.handle_single_command(sub);
            }
        }
    }

    fn handle_single_command(&mut self, sub: &str) {
        let collapsed = sub.split_whitespace().collect::<Vec<_>>().join(" ");
        let (head_raw, arg_raw) = match collapsed.split_once(' ') {
            Some((h, a)) => (h, a.trim()),
            None => (collapsed.as_str(), ""),
        };
        let head = head_raw.to_uppercase();

        match head.as_str() {
            // --- IEEE-488.2 & Status Queries ---
            "*IDN?" => {
                let reply = format!("FLUKE,{},{},{}", self.model, self.serial, self.firmware);
                self.tx_queue.push_back(SimReply::Message(reply));
            }
            "*OPT?" => {
                let modules = [
                    "\"Switching Matrix\"",
                    "\"DC Volt Module  \"",
                    "\"AC Volt Module  \"",
                    "\"220V Module     \"",
                    "\"1100V/2A Module \"",
                    "\"Current Module  \"",
                    "\"Ohms Module     \"",
                    "\"Wideband Module \"",
                    "\"Hires Osc Module\"",
                    "\"Rear Panel      \"",
                ];
                self.tx_queue
                    .push_back(SimReply::Message(modules.join(",")));
            }
            "ISR?" => {
                let isr = self.isr_word();
                self.tx_queue.push_back(SimReply::Message(isr.to_string()));
            }
            "*STB?" => {
                let stb = self.stb_byte();
                self.tx_queue.push_back(SimReply::Message(stb.to_string()));
            }
            "*ESR?" => {
                let v = self.esr;
                self.esr = 0;
                self.tx_queue.push_back(SimReply::Message(v.to_string()));
            }
            "*ESE?" => {
                self.tx_queue
                    .push_back(SimReply::Message(self.ese.to_string()));
            }
            "*ESE" => {
                if let Ok(v) = arg_raw.parse::<u8>() {
                    self.ese = v;
                } else {
                    self.push_fault(2207);
                }
            }
            "*OPC?" => {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            }
            "*TST?" => {
                self.tx_queue
                    .push_back(SimReply::Message("0\n".to_string()));
            }
            "*WAI" => {}
            "*OPC" => {
                if !self.diag_steps_queue.is_empty() || self.diag_halted_step.is_some() {
                    self.diag_opc_armed = true;
                } else {
                    self.esr |= 0x01;
                }
            }
            "*CLS" => {
                self.faults.clear();
                self.esr = 0;
            }
            "*RST" => {
                self.operate = false;
                self.extsense = false;
                self.extguard = false;
                self.rcomp = false;
                self.rangelck = false;
                self.locked_range = None;
                self.active_cal_rng = None;
                self.pending_incr_delta = 0.0;
                self.diag_steps_queue.clear();
                self.diag_current_step_idx = 0;
                self.diag_halted_step = None;
                self.diag_opc_armed = false;
                self.value = 0.0;
                self.unit = "V".to_string();
                self.freq_hz = 0.0;
                self.cur_post = "NORMAL".to_string();
            }
            "FAULT?" => {
                let code = self.faults.pop_front().unwrap_or(0);
                self.tx_queue.push_back(SimReply::Message(code.to_string()));
            }
            "EXPLAIN?" => {
                if let Ok(code) = arg_raw.parse::<u16>() {
                    let msg = explain_fault_code(code);
                    self.tx_queue
                        .push_back(SimReply::Message(format!("\"{msg}\"")));
                } else {
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            }
            "OUT?" => {
                let val = self.reported_out_value();
                let reply = format!(
                    "{},{},{}",
                    fmt_sci_c(val, 7, true),
                    self.unit,
                    fmt_sci_c(self.freq_hz, 4, false)
                );
                self.tx_queue.push_back(SimReply::Message(reply));
            }
            "RANGE?" => {
                let r = self.active_range_token();
                self.tx_queue.push_back(SimReply::Message(r));
            }
            "STATE?" => {
                if let Some(ref halted_sub) = self.diag_halted_step {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("2,\"{halted_sub}\"")));
                } else if let Some((gross, sub)) = self.diag_steps_queue.pop_front() {
                    let step_idx = self.diag_current_step_idx;
                    self.diag_current_step_idx += 1;
                    if let Some((inj_idx, fault_code)) = self.diag_inject_fault_at_step {
                        if inj_idx == step_idx {
                            self.push_fault(fault_code);
                            match self.diagflt_mode.as_str() {
                                "HALT" => {
                                    self.diag_halted_step = Some(sub.clone());
                                    self.tx_queue
                                        .push_back(SimReply::Message(format!("2,\"{sub}\"")));
                                }
                                "ABORT" => {
                                    self.diag_steps_queue.clear();
                                    self.tx_queue.push_back(SimReply::Message(
                                        "0,\"Operating\"".to_string(),
                                    ));
                                }
                                _ => {
                                    self.tx_queue
                                        .push_back(SimReply::Message(format!("{gross},\"{sub}\"")));
                                }
                            }
                        } else {
                            self.tx_queue
                                .push_back(SimReply::Message(format!("{gross},\"{sub}\"")));
                        }
                    } else {
                        self.tx_queue
                            .push_back(SimReply::Message(format!("{gross},\"{sub}\"")));
                    }
                    if self.diag_steps_queue.is_empty()
                        && self.diag_halted_step.is_none()
                        && self.diag_opc_armed
                    {
                        self.esr |= 0x01;
                        self.diag_opc_armed = false;
                    }
                } else {
                    let desc = match self.active_function() {
                        "DCV" => "DC voltage ",
                        "ACV" => "AC voltage ",
                        "DCI" => "DC current ",
                        "ACI" => "AC current ",
                        _ => "Resistance ",
                    };
                    self.tx_queue
                        .push_back(SimReply::Message(format!("0,\"{desc}\"")));
                }
            }
            "DIAGFLT?" => {
                self.tx_queue
                    .push_back(SimReply::Message(self.diagflt_mode.clone()));
            }
            "DIAGFLT" => {
                let up = arg_raw.trim().to_uppercase();
                if matches!(up.as_str(), "HALT" | "ABORT" | "CONT") {
                    self.diagflt_mode = up;
                } else {
                    self.push_fault(2203);
                }
            }
            "DIAG" => {
                let up = arg_raw.trim().to_uppercase();
                match up.as_str() {
                    "D5700" => {
                        self.operate = false;
                        self.diag_current_step_idx = 0;
                        self.diag_halted_step = None;
                        self.diag_steps_queue = VecDeque::from([
                            (1, "Switching Matrix".to_string()),
                            (1, "DC Volt Module".to_string()),
                            (1, "AC Volt Module".to_string()),
                            (1, "220V & 1100V/2A Modules".to_string()),
                            (1, "Current & Ohms Modules".to_string()),
                        ]);
                    }
                    "ALL" => {
                        self.operate = false;
                        self.diag_current_step_idx = 0;
                        self.diag_halted_step = None;
                        self.diag_steps_queue = VecDeque::from([
                            (1, "Switching Matrix".to_string()),
                            (1, "DC Volt Module".to_string()),
                            (1, "AC Volt Module".to_string()),
                            (1, "220V & 1100V/2A Modules".to_string()),
                            (1, "Current & Ohms Modules".to_string()),
                            (14, "5725A Voltage Diagnostics".to_string()),
                            (15, "5725A Current Diagnostics".to_string()),
                        ]);
                    }
                    "DV5725" => {
                        self.operate = false;
                        self.diag_current_step_idx = 0;
                        self.diag_halted_step = None;
                        self.diag_steps_queue =
                            VecDeque::from([(14, "5725A Voltage Diagnostics".to_string())]);
                    }
                    "DI5725" => {
                        self.operate = false;
                        self.diag_current_step_idx = 0;
                        self.diag_halted_step = None;
                        self.diag_steps_queue =
                            VecDeque::from([(15, "5725A Current Diagnostics".to_string())]);
                    }
                    "CONT" => {
                        self.diag_halted_step = None;
                    }
                    "ABORT" => {
                        self.operate = false;
                        self.diag_steps_queue.clear();
                        self.diag_halted_step = None;
                        self.diag_opc_armed = false;
                    }
                    _ => {
                        self.push_fault(2203);
                    }
                }
            }
            "CUR_POST?" => {
                self.tx_queue
                    .push_back(SimReply::Message(self.cur_post.clone()));
            }
            "CUR_POST" => {
                let up = arg_raw.to_uppercase();
                if up == "NORMAL" || up == "AUX" || up == "IB5725" {
                    self.cur_post = up;
                } else {
                    self.push_fault(2203);
                }
            }
            "CAL_SECURE?" => {
                let locked = if self.model == "5730A" && !self.cal_secure_5730_unlocked {
                    "1"
                } else {
                    "0"
                };
                self.tx_queue
                    .push_back(SimReply::Message(locked.to_string()));
            }
            "CALDONE?" => {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            }
            "FATALITY?" => {
                // V1.4 embeds a raw LF inside quotes, testing EOI framing.
                self.tx_queue
                    .push_back(SimReply::Message("\"\n\"".to_string()));
            }
            "LIMIT?" => {
                self.tx_queue.push_back(SimReply::Message(format!(
                    "{:+E},{:+E},{:+E},{:+E}",
                    self.v_max, self.v_min, self.a_max, self.a_min
                )));
            }
            "LIMIT" => {
                let uc = arg_raw.to_uppercase();
                let tokens: Vec<&str> = uc
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .collect();
                let mut v_args = Vec::new();
                let mut is_amps = false;
                for &tok in tokens.iter() {
                    if tok == "A" || tok == "MA" || tok == "UA" {
                        is_amps = true;
                        continue;
                    }
                    if tok == "V" || tok == "MV" || tok == "UV" {
                        continue;
                    }
                    if let Ok(v) = tok.parse::<f64>() {
                        v_args.push(v);
                    }
                }
                if v_args.len() != 2 {
                    self.push_fault(2201);
                } else if is_amps {
                    self.a_max = v_args[0];
                    self.a_min = v_args[1];
                } else {
                    self.v_max = v_args[0];
                    self.v_min = v_args[1];
                }
            }
            "RESET" => {
                self.operate = false;
                self.extsense = false;
                self.extguard = false;
                self.rcomp = false;
                self.cur_post = "NORMAL".to_string();
                self.rangelck = false;
                self.value = 0.0;
                self.freq_hz = 0.0;
                self.tx_queue.clear();
            }
            "RPT_STR?" => {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.rpt_str)));
            }
            "RPT_STR" => {
                if !self.cal_switch_enabled {
                    self.push_fault(855);
                } else {
                    self.rpt_str = arg_raw.trim_matches('"').trim_matches('\'').to_string();
                }
            }
            "CLOCK" => {
                if !self.cal_switch_enabled {
                    self.push_fault(838);
                } else {
                    self.clock_str = arg_raw.to_string();
                }
            }
            "SP_SET?" => {
                self.tx_queue.push_back(SimReply::Message(
                    "9600,TERM,XON,DBIT8,SBIT1,PNONE,CRLF".to_string(),
                ));
            }
            "UNCERT?" => {
                let reply = self.compute_uncert_reply();
                self.tx_queue.push_back(SimReply::Message(reply));
            }

            // --- Calibration Metadata Queries & Settings ---
            "CAL_INTV?" => {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_intv.to_string()));
            }
            "CAL_INTV" => match arg_raw.parse::<u32>() {
                Ok(d @ (1 | 90 | 180 | 365)) => {
                    self.cal_intv = d;
                    self.setup_params
                        .insert("CAL_INTERVAL".into(), d.to_string());
                }
                _ => self.push_fault(2207),
            },
            "CAL_CONF?" => {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_conf.clone()));
            }
            "CAL_CONF" => {
                let up = arg_raw.to_uppercase();
                if up == "CONF99" || up == "CONF95" {
                    self.cal_conf = up.clone();
                    self.setup_params.insert("SPEC_CONF".into(), up);
                } else {
                    self.push_fault(2203);
                }
            }
            "DATEFMT" => {
                let up = arg_raw.to_uppercase();
                if matches!(up.as_str(), "MDY" | "DMY" | "YMD") {
                    self.datefmt = up;
                } else {
                    self.push_fault(2203);
                }
            }
            "CAL_DATE?" => {
                // Bare `CAL_DATE?` or unknown keyword produces no reply (times out).
                match arg_raw.to_uppercase().as_str() {
                    "CAL" => self
                        .tx_queue
                        .push_back(SimReply::Message(self.cal_date_cal.clone())),
                    "ZERO" => self
                        .tx_queue
                        .push_back(SimReply::Message(self.cal_date_zero.clone())),
                    _ => self.tx_queue.push_back(SimReply::SilentTimeout),
                }
            }
            "CAL_DAYS?" => match arg_raw.to_uppercase().as_str() {
                "CAL" => self.tx_queue.push_back(SimReply::Message("65".to_string())),
                "ZERO" => self.tx_queue.push_back(SimReply::Message("64".to_string())),
                _ => self.tx_queue.push_back(SimReply::SilentTimeout),
            },
            "CAL_TEMP?" => match arg_raw.to_uppercase().as_str() {
                "CAL" => self
                    .tx_queue
                    .push_back(SimReply::Message(format!("{:+.1}", self.cal_temp_cal_c))),
                _ => {
                    // Refuses CAL_TEMP? ZERO (and invalid keywords) with fault 2203 + silence.
                    self.push_fault(2203);
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            },
            "CAL_TEMP" => {
                if let Ok(t) = arg_raw.parse::<f64>() {
                    if (15.0..=35.0).contains(&t) {
                        self.pending_cal_temp_c = t;
                    } else {
                        self.push_fault(2207);
                    }
                } else {
                    self.push_fault(2207);
                }
            }
            "CAL_SECURE" => {
                let up = arg_raw.trim().to_uppercase();
                if let Some(rest) = up.strip_prefix("OFF") {
                    let supplied = rest
                        .trim()
                        .strip_prefix(',')
                        .map(str::trim)
                        .unwrap_or("")
                        .trim_matches('"');
                    if supplied.is_empty()
                        || supplied.eq_ignore_ascii_case(&self.cal_secure_5730_passcode)
                    {
                        self.cal_secure_5730_unlocked = true;
                    } else {
                        self.push_fault(839);
                    }
                } else if up.starts_with("ON") {
                    self.cal_secure_5730_unlocked = false;
                } else {
                    self.push_fault(2203);
                }
            }

            // --- Output & Terminal Control ---
            "OPER" => {
                self.operate = true;
            }
            "STBY" => {
                self.operate = false;
            }
            "EXTSENSE" => {
                let up = arg_raw.to_uppercase();
                if up == "ON" {
                    if self.active_function() == "OHM" && self.value.abs() > EXTSENSE_MAX_OHM {
                        self.push_fault(828);
                    } else {
                        self.extsense = true;
                    }
                } else if up == "OFF" {
                    self.extsense = false;
                } else {
                    self.push_fault(2203);
                }
            }
            "WBAND" | "WIDEBAND" => {
                // Option 03 Wideband AC Voltage output routing (`WBAND ON|OFF`)
                let up = arg_raw.to_uppercase();
                if up != "ON" && up != "OFF" && !up.is_empty() {
                    self.push_fault(2203);
                }
            }
            "WBAND?" | "WIDEBAND?" => {
                self.tx_queue
                    .push_back(SimReply::Message("OFF".to_string()));
            }
            "EXTGUARD" => {
                let up = arg_raw.to_uppercase();
                if up == "ON" {
                    self.extguard = true;
                } else if up == "OFF" {
                    self.extguard = false;
                } else {
                    self.push_fault(2203);
                }
            }
            "RCOMP?" => {
                let msg = if self.rcomp { "ON" } else { "OFF" };
                self.tx_queue.push_back(SimReply::Message(msg.to_string()));
            }
            "RCOMP" => {
                let up = arg_raw.to_uppercase();
                if up == "ON" {
                    if self.active_function() == "OHM" && self.value.abs() > RCOMP_MAX_OHM {
                        self.push_fault(836);
                    } else {
                        self.rcomp = true;
                    }
                } else if up == "OFF" {
                    self.rcomp = false;
                } else {
                    self.push_fault(2203);
                }
            }
            "RANGELCK" => {
                let up = arg_raw.to_uppercase();
                if up == "ON" {
                    self.rangelck = true;
                    self.locked_range = Some(self.active_range_token());
                } else if up == "OFF" {
                    self.rangelck = false;
                    self.locked_range = None;
                } else {
                    self.push_fault(2203);
                }
            }
            "OUT" => {
                self.handle_out(arg_raw);
            }

            // --- Constant Lists & Calibration Reports (`%+13.7E` = 8 sig digits) ---
            "CAL_CLST?" => match arg_raw.to_uppercase().as_str() {
                "CAL" => {
                    let mut buf = String::with_capacity(self.eeprom_active.len() * 24);
                    for (k, &v) in &self.eeprom_active {
                        buf.push_str(&format!("{k},{}\n", fmt_sci_c(v, 7, true)));
                    }
                    self.tx_queue
                        .push_back(SimReply::Message(buf.trim_end().to_string()));
                }
                "PREV" => {
                    let mut buf = String::with_capacity(self.eeprom_active.len() * 24);
                    for (k, &active_v) in &self.eeprom_active {
                        let is_tw = k.strip_prefix("TW").is_some_and(|r| {
                            !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())
                        });
                        let val = if is_tw {
                            active_v
                        } else {
                            self.eeprom_prev.get(k).copied().unwrap_or(1.0)
                        };
                        buf.push_str(&format!("{k},{}\n", fmt_sci_c(val, 7, true)));
                    }
                    self.tx_queue
                        .push_back(SimReply::Message(buf.trim_end().to_string()));
                }
                "CHECK" => {
                    let mut buf = String::with_capacity(self.eeprom_active.len() * 24);
                    for k in self.eeprom_active.keys() {
                        let v = self.calcheck.get(k).copied().unwrap_or(1.0);
                        buf.push_str(&format!("{k},{}\n", fmt_sci_c(v, 7, true)));
                    }
                    self.tx_queue
                        .push_back(SimReply::Message(buf.trim_end().to_string()));
                }
                _ => self.tx_queue.push_back(SimReply::SilentTimeout),
            },
            "CAL_SLST?" => {
                if arg_raw.eq_ignore_ascii_case("CAL") || arg_raw.eq_ignore_ascii_case("PREV") {
                    let mut buf = String::new();
                    for (k, v) in &self.setup_params {
                        buf.push_str(&format!("{k},{v}\n"));
                    }
                    self.tx_queue
                        .push_back(SimReply::Message(buf.trim_end().to_string()));
                } else {
                    self.push_fault(2203);
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            }
            "CAL_RPT?" => {
                let up = arg_raw.trim().to_uppercase();
                if up == "CAL" || up == "CHECK" {
                    let report = self.format_realistic_cal_report(&up);
                    self.tx_queue.push_back(SimReply::Message(report));
                } else {
                    self.push_fault(2203);
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            }
            "CAL_SHIFT?" => {
                // Series II Remote Programming Guide PN 601655 p. 11:
                // `CAL_SHIFT? <CAL|CHECK>, <range_identifier>` requires 2 parameters.
                // Bare `CAL_SHIFT?` or 1-parameter calls raise Fault 2201 ("Invalid Number Of Parameters").
                let parts: Vec<&str> = arg_raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if parts.len() != 2 {
                    self.push_fault(2201);
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                } else {
                    let mode_kw = parts[0].to_uppercase();
                    let target_kw = parts[1].to_uppercase();
                    if mode_kw != "CAL" && mode_kw != "CHECK" {
                        self.push_fault(2203);
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                    } else if let Some(ppm) = self.lookup_cal_shift_ppm(&mode_kw, &target_kw) {
                        self.tx_queue
                            .push_back(SimReply::Message(format!("\"{target_kw},{ppm:+.3},PPM\"")));
                    } else {
                        self.push_fault(2204);
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                    }
                }
            }

            // --- Per-Range Adjustment (`CAL_RNG`, `INCR`, `FORMAT RNG`) ---
            "CAL_RNG" => {
                self.handle_cal_rng(arg_raw);
            }
            "INCR" => {
                if let Ok(delta) = arg_raw
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .parse::<f64>()
                {
                    self.pending_incr_delta += delta;
                } else if let Ok((q, _)) = parse_rom_quantity(arg_raw) {
                    self.pending_incr_delta += q;
                } else {
                    self.push_fault(2207);
                }
            }
            "FORMAT" => {
                if arg_raw.eq_ignore_ascii_case("RNG") {
                    if self.check_cal_format_allowed() {
                        self.active_cal_rng = None;
                        self.pending_incr_delta = 0.0;
                        for k in 1..=60 {
                            let tw = format!("TW{k}");
                            self.ram.insert(tw.clone(), 1.0);
                            self.eeprom_active.insert(tw.clone(), 1.0);
                            self.eeprom_prev.insert(tw.clone(), 1.0);
                            self.calcheck.insert(tw, 1.0);
                        }
                    }
                } else {
                    self.push_fault(2203);
                }
            }

            // --- Zero & External Artifact Calibration (`CAL_ZERO`, `CAL_REF`, `CAL_ADJ`, `CAL_CHK`, `CAL_STORE`) ---
            "CAL_ZERO" => {
                // Series II Operators Manual p. 5-25: CAL_ZERO removes internal zero offsets and
                // does NOT require setting the rear panel CALIBRATION switch.
                self.operate = false;
                self.cal_date_zero = "261203".to_string();
                self.cal_temp_zero_c = self.pending_cal_temp_c;
                self.setup_params
                    .insert("ZERO_DATE".into(), self.cal_date_zero.clone());
                let zero_trim = self.rng.gauss(0.0, 1e-8);
                self.ram.insert("ZA220".into(), zero_trim);
                self.eeprom_active.insert("ZA220".into(), zero_trim);
            }
            "CAL_REF" => {
                if self.check_cal_store_allowed() {
                    let cleaned = arg_raw.replace(',', " ");
                    if let Ok((si_val, unit_opt)) = parse_rom_quantity(&cleaned) {
                        match unit_opt {
                            Some("V") => {
                                if si_val > 0.0 {
                                    // +10 V standard stored negated in A6FJ (id 224)
                                    self.calcheck.insert("A6FJ".into(), -si_val);
                                } else {
                                    // -10 V reversal ref
                                    let d3m = self.calcheck.get("D3M").copied().unwrap_or(398.175);
                                    self.calcheck.insert("D3M".into(), d3m * (1.0 + 1.1e-6));
                                }
                            }
                            Some("OHM") => {
                                if si_val.abs() >= 100.0 {
                                    // 10 kOhm standard stored negated in A6FK (id 225)
                                    self.calcheck.insert("A6FK".into(), -si_val.abs());
                                } else {
                                    // 1 Ohm standard stored negated in A6FL (id 226)
                                    self.calcheck.insert("A6FL".into(), -si_val.abs());
                                }
                            }
                            _ => self.push_fault(813),
                        }
                    } else {
                        self.push_fault(2207);
                    }
                }
            }
            "CAL_ADJ" => {
                if self.check_cal_store_allowed() {
                    self.populate_internal_calcheck_shifts();
                }
            }
            "CAL_CHK" => {
                self.populate_internal_calcheck_subppm_shifts();
            }
            "CAL_STORE" => {
                if self.check_cal_store_allowed() {
                    // 1. Flip A/B bank: non-TW constants in eeprom_active become eeprom_prev,
                    //    and calcheck commits into eeprom_active + ram.
                    let keys: Vec<String> = self.eeprom_active.keys().cloned().collect();
                    for k in keys {
                        if k.starts_with("TW") {
                            continue;
                        }
                        if let Some(&old_act) = self.eeprom_active.get(&k) {
                            self.eeprom_prev.insert(k.clone(), old_act);
                        }
                        if let Some(&new_val) = self.calcheck.get(&k) {
                            self.eeprom_active.insert(k.clone(), new_val);
                            self.ram.insert(k, new_val);
                        }
                    }
                    // 2. Service Manual §3-10 invariant: CAL_STORE resets ALL TW1..TW60 = 1.0!
                    self.active_cal_rng = None;
                    self.pending_incr_delta = 0.0;
                    for k in 1..=60 {
                        let tw = format!("TW{k}");
                        self.ram.insert(tw.clone(), 1.0);
                        self.eeprom_active.insert(tw.clone(), 1.0);
                        self.eeprom_prev.insert(tw.clone(), 1.0);
                        self.calcheck.insert(tw, 1.0);
                    }
                    // 3. Toggle 5700_SET bank flag (0 <-> 85 / 0x55) and stamp CAL_DATE? CAL & temp.
                    let next_bank =
                        if self.setup_params.get("5700_SET").map(String::as_str) == Some("85") {
                            "0"
                        } else {
                            "85"
                        };
                    self.setup_params
                        .insert("5700_SET".into(), next_bank.into());
                    self.cal_date_cal = "261203".to_string();
                    self.cal_temp_cal_c = self.pending_cal_temp_c;
                    self.setup_params
                        .insert("ALL_DATE".into(), self.cal_date_cal.clone());
                }
            }

            _ => {
                if head.ends_with('?') {
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                } else {
                    self.push_fault(2200);
                }
            }
        }
    }

    fn lookup_cal_shift_ppm(&self, mode_kw: &str, target_kw: &str) -> Option<f64> {
        let (src, ref_map) = if mode_kw == "CHECK" {
            (&self.calcheck, &self.eeprom_active)
        } else {
            (&self.eeprom_active, &self.eeprom_prev)
        };
        if let Some(&cur) = src.get(target_kw) {
            let old = ref_map.get(target_kw).copied().unwrap_or(cur);
            let ppm = if old.abs() > 1e-12 {
                ((cur - old) / old.abs()) * 1e6
            } else {
                0.0
            };
            return Some(ppm);
        }
        if let Some(tw) = tw_name_for_range(target_kw) {
            let cur_tw = src.get(tw).copied().unwrap_or(1.0);
            let old_tw = ref_map.get(tw).copied().unwrap_or(1.0);
            let tw_ppm = ((cur_tw - old_tw) / old_tw.abs().max(1e-12)) * 1e6;
            let ref_cur = src.get("KV6").copied().unwrap_or(6.75);
            let ref_old = ref_map.get("KV6").copied().unwrap_or(ref_cur);
            let ref_ppm = ((ref_cur - ref_old) / ref_old.abs().max(1e-12)) * 1e6;
            return Some(tw_ppm + ref_ppm);
        }
        if range_full_scale(target_kw).is_some() {
            return Some(0.0);
        }
        None
    }

    fn format_realistic_cal_report(&self, kind: &str) -> String {
        let sn = if self.serial.trim().is_empty() || self.serial.trim() == "0" {
            "0000100"
        } else {
            self.serial.trim()
        };
        let (src, ref_map) = if kind == "CHECK" {
            (&self.calcheck, &self.eeprom_active)
        } else {
            (&self.eeprom_active, &self.eeprom_prev)
        };
        let const_shift = |key: &str| -> (f64, f64, f64) {
            let cur = src.get(key).copied().unwrap_or(1.0).abs();
            let old = ref_map.get(key).copied().unwrap_or(cur).abs();
            let ppm = if old > 1e-12 {
                ((cur - old) / old) * 1e6
            } else {
                0.0
            };
            (cur, old, ppm)
        };
        let (_, _, kv6_ppm) = const_shift("KV6");
        let (_, _, kv13_ppm) = const_shift("KV13");
        let (_, _, r10k_ppm) = const_shift("A6FK");
        let (_, _, r1_ppm) = const_shift("A6FL");

        let banner_kind = if kind == "CHECK" {
            format!("{} CALIBRATION CHECK", self.model)
        } else {
            format!("{} OUTPUT CALIBRATION", self.model)
        };

        let mut out = String::with_capacity(8192);
        out.push_str("\"\n\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "    FLUKE CORPORATION             S/N {sn:<12}   {banner_kind:>23}\n"
        ));
        out.push_str(&format!(
            "    PRINTED ON 12/11/26 AT 12:00:00 {}\n",
            self.rpt_str
        ));
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                                MODULES PRESENT\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(&format!("    Software Revision {}\n", self.firmware));
        out.push_str("    Switching Matrix\n    DC Volt Module  \n    AC Volt Module  \n    220V Module     \n    1100V/2A Module \n    Current Module  \n    Ohms Module     \n    Hires Osc Module\n    Rear Panel      \n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                   ARTIFACT CALIBRATION DATES AND TEMPERATURES\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "    Specification Interval:    {:>4}day         Confidence:     {}\n\n",
            self.cal_intv, self.cal_conf
        ));
        out.push_str(&format!(
            "    MAIN OUTPUT:   (Most recent)  {},  {:.1} Degrees C\n",
            self.cal_date_cal, self.cal_temp_cal_c
        ));
        out.push_str("           (Days since last cal)  65\n\n");
        out.push_str(&format!(
            "    ZERO:          (Most recent)  {}\n           (Days since last cal)  64\n",
            self.cal_date_zero
        ));

        if kind == "CAL" {
            let v_std = src.get("A6FJ").copied().unwrap_or(-10.000018).abs();
            let r10k_std = src.get("A6FK").copied().unwrap_or(-10000.042).abs() / 1000.0;
            let r1_std = src.get("A6FL").copied().unwrap_or(-1.000006).abs();
            out.push_str(
                "    ------------------------------------------------------------------------\n",
            );
            out.push_str("                                 STANDARDS USED\n");
            out.push_str(
                "    ------------------------------------------------------------------------\n",
            );
            out.push_str("    STANDARD         NUMBER             CERT. DATE\n\n");
            out.push_str(&format!(
                "    VOLTAGE      ______________       ______________      {v_std:.6} V\n\n"
            ));
            out.push_str(&format!(
                "    10 kOhm      ______________       ______________      {r10k_std:.6} kOhm\n\n"
            ));
            out.push_str(&format!(
                "    1 Ohm        ______________       ______________      {r1_std:.7} Ohm\n\n"
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                    EXTERNALLY CALIBRATED INTERNAL REFERENCES\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        if kind == "CHECK" {
            out.push_str("\n                     USED AS CHECK STANDARDS FOR THIS REPORT\n\n");
        } else {
            let (kv6_c, kv6_p, _) = const_shift("KV6");
            let (kv13_c, kv13_p, _) = const_shift("KV13");
            let rref_c = src.get("A6FK").copied().unwrap_or(-10000.042).abs() / 10000.0;
            let rref_p = ref_map.get("A6FK").copied().unwrap_or(-10000.035).abs() / 10000.0;
            let (r1_c, r1_p, _) = const_shift("A6FL");
            let r19_c = r1_c * 1.8999;
            let r19_p = r1_p * 1.8999;
            out.push_str(
                "        REFERENCE            Most Recent          Previous       Shift (ppm)\n",
            );
            out.push_str(&format!(
                "    6.5 V DC Reference          {kv6_c:8.6}          {kv6_p:8.6}          {kv6_ppm:8.2}\n"
            ));
            out.push_str(&format!(
                "    13 V  DC Reference         {kv13_c:9.6}         {kv13_p:9.6}          {kv13_ppm:8.2}\n"
            ));
            out.push_str(&format!(
                "    Resistance Reference       {rref_c:9.7}         {rref_p:9.7}          {r10k_ppm:8.2}\n"
            ));
            out.push_str(&format!(
                "    1.0 Ohm Resistor           {r1_c:9.7}         {r1_p:9.7}          {r1_ppm:8.2}\n"
            ));
            out.push_str(&format!(
                "    1.9 Ohm Resistor           {r19_c:9.7}         {r19_p:9.7}          {r1_ppm:8.2}\n\n"
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                            DC VOLTAGE OUTPUT SHIFTS\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  \n",
        );
        out.push_str(
            "                                                              (+/-) (% spec)\n\n",
        );
        for &(tok, label, unit, fs_val, spec_ppm) in &[
            ("DC220MV", "220 mV", "mV", 220.0, 7.27),
            ("DC2_2V", "  2.2V", " V", 2.2, 3.86),
            ("DC11V", "   11V", " V", 11.0, 2.77),
            ("DC22V", "   22V", " V", 22.0, 2.73),
            ("DC220V", "  220V", " V", 220.0, 3.73),
            ("DC1100V", " 1100V", " V", 1100.0, 5.45),
        ] {
            let p_ppm = self.lookup_cal_shift_ppm(kind, tok).unwrap_or(kv6_ppm);
            let n_ppm = -p_ppm * 0.92;
            let p_abs = fs_val * p_ppm * 1e-6;
            let n_abs = fs_val * n_ppm * 1e-6;
            let p_pct = (p_ppm / spec_ppm) * 100.0;
            let n_pct = (n_ppm / spec_ppm) * 100.0;
            out.push_str(&format!(
                "    {label} +FS     0.00000 {unit}   {p_abs:10.5} {unit} {p_ppm:6.2}   ppm {spec_ppm:6.2} ppm {p_pct:7.2}\n"
            ));
            out.push_str(&format!(
                "           -FS     0.00000 {unit}   {n_abs:10.5} {unit} {n_ppm:6.2}   ppm {spec_ppm:6.2} ppm {n_pct:7.2}\n\n"
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                            AC VOLTAGE OUTPUT SHIFTS\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "    RANGE        Point            Full Scale Shift            Spec   Shift  \n",
        );
        out.push_str(
            "                                                              (+/-) (% spec)\n\n",
        );
        let ac2m_ppm = self
            .lookup_cal_shift_ppm(kind, "AC2_2MV")
            .unwrap_or(kv6_ppm);
        let ac2m_pct = ac2m_ppm / 10_000.0;
        out.push_str(&format!(
            "    2.2 mV      FS           0.000001 mV   {ac2m_pct:8.4} %       0.24 %    {:6.2}\n",
            (ac2m_pct / 0.24) * 100.0
        ));
        out.push_str(&format!(
            "            1.0000  MHz     -0.000002 mV   {:8.4} %       1.43 %     -0.01\n",
            -ac2m_pct
        ));
        for &(tok, label, unit, spec_ppm) in &[
            ("AC22MV", " 22 mV", "mV", 312.27),
            ("AC220MV", "220 mV", "mV", 121.36),
            ("AC2_2V", "  2.2V", " V", 49.55),
            ("AC22V", "   22V", " V", 48.18),
            ("AC220V", "  220V", " V", 60.18),
            ("AC1100V", " 1100V", " V", 73.64),
        ] {
            let s_ppm = self.lookup_cal_shift_ppm(kind, tok).unwrap_or(kv6_ppm);
            out.push_str(&format!(
                "    {label}      FS            0.00001 {unit}   {s_ppm:6.2}   ppm {spec_ppm:6.2} ppm {:7.2}\n\n",
                (s_ppm / spec_ppm) * 100.0
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                            DC CURRENT OUTPUT SHIFTS\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  \n",
        );
        out.push_str(
            "                                                              (+/-) (% spec)\n\n",
        );
        for &(tok, label, unit, spec_ppm) in &[
            ("DC220UA", "220 uA", "uA", 71.82),
            ("DC2_2MA", "2.2 mA", "mA", 33.64),
            ("DC22MA", " 22 mA", "mA", 32.27),
            ("DC220MA", "220 mA", "mA", 53.32),
            ("DC2_2A", "  2.2A", " A", 115.22),
        ] {
            let p_ppm = self.lookup_cal_shift_ppm(kind, tok).unwrap_or(kv6_ppm);
            let n_ppm = -p_ppm * 0.90;
            out.push_str(&format!(
                "    {label} +FS      0.0000 {unit}      0.0000 {unit} {p_ppm:6.2}   ppm {spec_ppm:6.2} ppm {:7.2}\n",
                (p_ppm / spec_ppm) * 100.0
            ));
            out.push_str(&format!(
                "           -FS      0.0000 {unit}      0.0000 {unit} {n_ppm:6.2}   ppm {spec_ppm:6.2} ppm {:7.2}\n\n",
                (n_ppm / spec_ppm) * 100.0
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                            AC CURRENT OUTPUT SHIFTS\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "    RANGE        Point            Full Scale Shift            Spec   Shift  \n",
        );
        out.push_str(
            "                                                              (+/-) (% spec)\n\n",
        );
        for &(tok, label, unit, spec_ppm) in &[
            ("AC220UA", "220 uA", "uA", 165.45),
            ("AC2_2MA", "2.2 mA", "mA", 138.18),
            ("AC22MA", " 22 mA", "mA", 138.18),
            ("AC220MA", "220 mA", "mA", 133.64),
            ("AC2_2A", "  2.2A", " A", 308.18),
        ] {
            let s_ppm = self.lookup_cal_shift_ppm(kind, tok).unwrap_or(kv6_ppm);
            let hf_pct = s_ppm / 10_000.0;
            out.push_str(&format!(
                "    {label}      FS              0.000 {unit}   {s_ppm:6.2}   ppm {spec_ppm:6.2} ppm {:7.2}\n",
                (s_ppm / spec_ppm) * 100.0
            ));
            out.push_str(&format!(
                "            10.000  kHz         0.000 {unit}   {hf_pct:8.4} %       0.14 %    {:6.2}\n\n",
                (hf_pct / 0.14) * 100.0
            ));
        }

        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str("                            RESISTANCE OUTPUT SHIFTS\n");
        out.push_str(
            "    ------------------------------------------------------------------------\n",
        );
        out.push_str(
            "            Point             Full Scale Shift                Spec   Shift  \n",
        );
        out.push_str(
            "                                                              (+/-) (% spec)\n\n",
        );
        out.push_str(
            "     0.0000000  Ohm      0.0000000  Ohm   0.00   Ohm         0.00 Ohm    0.00\n",
        );
        for &(tok, pt_str, unit, spec_ppm) in &[
            ("OHM1", " 0.9999820", " Ohm", 85.0),
            ("OHM1_9", " 1.8999620", " Ohm", 85.0),
            ("OHM10", " 10.000180", " Ohm", 23.0),
            ("OHM19", " 18.999650", " Ohm", 23.0),
            ("OHM100", "  99.99850", " Ohm", 10.0),
            ("OHM190", " 189.99720", " Ohm", 10.0),
            ("OHM1K", " 0.9999850", "kOhm", 8.0),
            ("OHM1_9K", " 1.8999740", "kOhm", 8.0),
            ("OHM10K", "  9.999960", "kOhm", 8.0),
            ("OHM19K", " 18.999910", "kOhm", 9.0),
            ("OHM100K", "  99.99910", "kOhm", 9.0),
            ("OHM190K", " 190.00120", "kOhm", 9.0),
            ("OHM1M", " 0.9999780", "MOhm", 16.0),
            ("OHM1_9M", " 1.9000120", "MOhm", 17.0),
            ("OHM10M", "  9.999640", "MOhm", 33.0),
            ("OHM19M", " 19.000180", "MOhm", 43.0),
            ("OHM100M", " 100.00150", "MOhm", 100.0),
        ] {
            let s_ppm = self.lookup_cal_shift_ppm(kind, tok).unwrap_or(r10k_ppm);
            out.push_str(&format!(
                "    {pt_str} {unit}      0.0000000 {unit} {s_ppm:6.2}   ppm     {spec_ppm:6.2} ppm {:7.2}\n",
                (s_ppm / spec_ppm) * 100.0
            ));
        }
        out.push_str("\n\"");
        out
    }

    fn populate_internal_calcheck_shifts(&mut self) {
        let a6fj = self.calcheck.get("A6FJ").copied().unwrap_or(-10.0).abs();
        let ref_ratio = if a6fj > 9.0 { a6fj / 10.0 } else { 1.0 };
        for &(key, drift_ppm) in &[
            ("KV6", 1.8),
            ("KV13", 2.1),
            ("D3P", -1.4),
            ("D4P", -1.2),
            ("KDAC", 0.9),
        ] {
            let cur = self.eeprom_active.get(key).copied().unwrap_or(1.0);
            let updated = cur * ref_ratio * (1.0 + drift_ppm * 1e-6);
            self.calcheck.insert(key.to_string(), updated);
        }
    }

    fn populate_internal_calcheck_subppm_shifts(&mut self) {
        for &(key, drift_ppm) in &[
            ("KV6", 0.34),
            ("KV13", 0.42),
            ("D3P", -0.27),
            ("D4P", -0.22),
            ("KDAC", 0.18),
            ("A6FJ", 0.14),
            ("A6FK", -0.19),
            ("A6FL", 0.16),
        ] {
            let cur = self.eeprom_active.get(key).copied().unwrap_or(1.0);
            let updated = cur * (1.0 + drift_ppm * 1e-6);
            self.calcheck.insert(key.to_string(), updated);
        }
    }

    fn handle_out(&mut self, arg: &str) {
        self.active_cal_rng = None;
        self.pending_incr_delta = 0.0;

        let mut next_val = self.value;
        let mut next_unit = self.unit.clone();
        let mut next_freq = self.freq_hz; // V1.4 QUIRK: retains prior frequency if omitted!
        let mut amp_seen = false;
        let mut freq_seen = false;

        let parts: Vec<&str> = arg
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            self.push_fault(2207);
            return;
        }

        for part in parts {
            match parse_rom_quantity(part) {
                Ok((q, Some("HZ"))) => {
                    next_freq = q;
                    freq_seen = true;
                }
                Ok((q, Some(u @ ("V" | "A" | "OHM")))) => {
                    next_val = q;
                    next_unit = u.to_string();
                    amp_seen = true;
                }
                Ok((q, None)) => {
                    next_val = q;
                    amp_seen = true;
                }
                _ => {
                    self.push_fault(2207);
                    return;
                }
            }
        }

        if next_unit == "OHM" {
            if freq_seen && next_freq != 0.0 {
                self.push_fault(812);
                return;
            }
            // V1.4 QUIRK: `OUT 100 MOHM` while `EXTSENSE ON` raises 835 and leaves prior output untouched!
            if amp_seen && self.extsense && next_val.abs() > EXTSENSE_MAX_OHM {
                self.push_fault(835);
                return;
            }
            // V1.4 QUIRK: stepping to `>= 100 kOhm` while `RCOMP ON` raises 836 and leaves prior output untouched!
            if amp_seen && self.rcomp && next_val.abs() > RCOMP_MAX_OHM {
                self.push_fault(836);
                return;
            }
            next_freq = 0.0;
        }

        self.value = next_val;
        self.unit = next_unit;
        self.freq_hz = next_freq;

        // Unlock range lock if new setpoint exceeds locked range full scale or changes function.
        if self.rangelck {
            if let Some(ref locked) = self.locked_range.clone() {
                if let Some((locked_fn, fs)) = range_full_scale(locked) {
                    if locked_fn != self.active_function() || self.value.abs() > fs * (1.0 + 1e-9) {
                        self.rangelck = false;
                        self.locked_range = None;
                    }
                }
            }
        }
    }

    fn handle_cal_rng(&mut self, arg: &str) {
        let up = arg.trim().to_uppercase();
        if up == "NULL" {
            if let Some((r_tok, cal_pt, cur_cand)) = self.active_cal_rng.clone() {
                let delta = self.pending_incr_delta;
                self.pending_incr_delta = 0.0;
                // On V/A: delta = cal_point - measured; positive delta boosts output via TW.
                // On OHM: delta = measured - stored_out; positive delta boosts OUT? characterization via TW.
                let ref_denom = if r_tok.starts_with("OHM") {
                    self.reported_out_value().abs().max(1e-12)
                } else {
                    cal_pt.abs().max(1e-12)
                };
                let rel_adj = delta / ref_denom;
                // Add realistic ~0.12 ppm DAC / characterization quantization floor.
                let residual_ppm = self.rng.gauss(0.0, 0.08).clamp(-0.18, 0.18);
                let new_cand = cur_cand * (1.0 + rel_adj + residual_ppm * 1e-6);
                self.active_cal_rng = Some((r_tok, cal_pt, new_cand));
            } else {
                self.push_fault(2203);
            }
            return;
        }

        if up == "STORE" {
            if !self.check_cal_store_allowed() {
                return;
            }
            if let Some((r_tok, _cal_pt, cand_tw)) = self.active_cal_rng.take() {
                self.pending_incr_delta = 0.0;
                if let Some(tw_name) = tw_name_for_range(&r_tok) {
                    self.ram.insert(tw_name.to_string(), cand_tw);
                    self.eeprom_active.insert(tw_name.to_string(), cand_tw);
                    self.eeprom_prev.insert(tw_name.to_string(), cand_tw);
                    self.calcheck.insert(tw_name.to_string(), cand_tw);
                }
            } else {
                self.push_fault(2203);
            }
            return;
        }

        // Otherwise: `CAL_RNG <range_token>, <cal_value>[unit]`
        let parts: Vec<&str> = arg.split(',').map(str::trim).collect();
        if parts.len() < 2 {
            self.push_fault(2207);
            return;
        }
        let r_tok = parts[0].trim().to_uppercase();
        let Some((func, _fs)) = range_full_scale(&r_tok) else {
            self.push_fault(2203);
            return;
        };
        let Ok((parsed_val, _u)) = parse_rom_quantity(parts[1]) else {
            self.push_fault(2207);
            return;
        };

        if func == "OHM" && self.extsense && parsed_val.abs() > EXTSENSE_MAX_OHM {
            self.push_fault(835);
            return;
        }
        if func == "OHM" && self.rcomp && parsed_val.abs() > RCOMP_MAX_OHM {
            self.push_fault(836);
            return;
        }

        self.unit = match func {
            "DCV" | "ACV" => "V".to_string(),
            "DCI" | "ACI" => "A".to_string(),
            _ => "OHM".to_string(),
        };
        self.freq_hz = match func {
            "ACV" | "ACI" => {
                if self.freq_hz > 0.0 {
                    self.freq_hz
                } else {
                    1000.0
                }
            }
            _ => 0.0,
        };
        self.value = if matches!(func, "OHM" | "ACV" | "ACI") {
            parsed_val.abs()
        } else {
            parsed_val
        };

        let start_tw = tw_name_for_range(&r_tok)
            .and_then(|tw| self.ram.get(tw).copied())
            .unwrap_or(1.0);
        self.pending_incr_delta = 0.0;
        self.active_cal_rng = Some((r_tok, self.value, start_tw));
    }

    fn compute_uncert_reply(&self) -> String {
        let func = self.active_function();
        let r_tok = self.active_range_token();
        let v = self.reported_out_value().abs();
        let out_unit = match func {
            "DCV" | "ACV" => "V",
            "DCI" | "ACI" => "A",
            _ => "OHM",
        };
        // Shape 1: Zero output returns absolute uncertainty in output units.
        if v == 0.0 {
            let floor = if func == "OHM" { 5.0e-6 } else { 5.0e-7 };
            return format!(
                "   {},{},{}",
                fmt_sci_c(floor, 4, true),
                out_unit,
                self.cal_intv
            );
        }
        // Shape 2: AC2_2MV returns PCT on V1.4 (e.g. 0.259 PCT = 2590 ppm).
        if r_tok == "AC2_2MV" {
            let pct = match self.cal_intv {
                1 => 0.2100,
                90 => 0.2400,
                180 => 0.2500,
                _ => 0.2590,
            };
            return format!("   {},PCT,{}", fmt_sci_c(pct, 4, true), self.cal_intv);
        }
        let base_ppm = match func {
            "DCV" => 3.5,
            "ACV" => 55.0,
            "DCI" => 35.0,
            "ACI" => 140.0,
            _ => 12.0,
        };
        let scale = match self.cal_intv {
            1 => 0.55,
            90 => 0.78,
            180 => 0.89,
            _ => 1.0,
        };
        let ppm = base_ppm * scale;
        // Shape 3: Range-locked below 20% of full scale returns absolute output units.
        if self.rangelck {
            if let Some((_, fs)) = range_full_scale(&r_tok) {
                if fs > 0.0 && v < 0.20 * fs {
                    let abs_u = (ppm * 1e-6) * fs * 0.15;
                    return format!(
                        "   {},{},{}",
                        fmt_sci_c(abs_u, 4, true),
                        out_unit,
                        self.cal_intv
                    );
                }
            }
        }
        // Standard PPM shape.
        format!("   {},PPM,{}", fmt_sci_c(ppm, 4, true), self.cal_intv)
    }
}

// ============================================================================
// 3a. Sim5450AState (Fluke 5450A Resistance Calibrator, IEEE-488.1)
// ============================================================================

const FLUKE_5450A_CARDINALS: [f64; 17] = [
    1.0, 1.9, 10.0, 19.0, 100.0, 190.0, 1.0e3, 1.9e3, 10.0e3, 19.0e3, 100.0e3, 190.0e3, 1.0e6,
    1.9e6, 10.0e6, 19.0e6, 100.0e6,
];

/// Rear-panel calibration switch state on a simulated Fluke 5450A.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sim5450ACalSwitch {
    Disabled,
    Cal,
    SpCal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sim5450AOutput {
    Open,
    Short,
    Cardinal(usize),
}

/// Behavioral model of a Fluke 5450A Resistance Calibrator over IEEE-488.1.
#[derive(Debug, Clone)]
pub struct Sim5450AState {
    pub personality: String,
    pub cal_switch: Sim5450ACalSwitch,
    pub two_wire_comp: bool,
    pub ext_guard: bool,
    pub error_units_pct: bool,
    pub error_flag: bool,
    mode: &'static str,
    output: Sim5450AOutput,
    /// EAROM-characterized resistance for each of the 17 cardinal outputs (ohms).
    pub earom_cardinals_ohms: [f64; 17],
    /// 4-wire short residual resistance (ohms).
    pub short_4w_ohms: f64,
    /// Volatile / calibrated 2-wire short offset (ohms).
    pub short_2w_offset_ohms: f64,
    entry_buffer: Option<f64>,
    pending_2w_enhance_ohms: Option<f64>,
    last_error_display: Option<String>,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl Default for Sim5450AState {
    fn default() -> Self {
        Self::new()
    }
}

impl Sim5450AState {
    pub fn new() -> Self {
        // Realistic characterized offsets within nominal tolerance (+12..-45 ppm).
        let offsets_ppm: [f64; 17] = [
            42.0, -35.0, 18.0, -22.0, 9.5, -7.0, 6.2, -5.4, 4.1, -3.8, 5.5, -4.9, 8.2, -9.1, 16.5,
            -19.0, 38.0,
        ];
        let mut earom_cardinals_ohms = [0.0; 17];
        for (i, &nom) in FLUKE_5450A_CARDINALS.iter().enumerate() {
            earom_cardinals_ohms[i] = nom * (1.0 + offsets_ppm[i] * 1.0e-6);
        }
        Self {
            personality: "5450A".to_string(),
            cal_switch: Sim5450ACalSwitch::Disabled,
            two_wire_comp: false,
            ext_guard: false,
            error_units_pct: false,
            error_flag: false,
            mode: "OUTPUT",
            output: Sim5450AOutput::Open,
            earom_cardinals_ohms,
            short_4w_ohms: 0.000_35,
            short_2w_offset_ohms: 0.024_5,
            entry_buffer: None,
            pending_2w_enhance_ohms: None,
            last_error_display: None,
            tx_queue: VecDeque::new(),
        }
    }

    /// Returns the active output resistance in ohms, or `None` when `OPEN`.
    pub fn terminal_output(&self) -> Option<f64> {
        match self.output {
            Sim5450AOutput::Open => None,
            Sim5450AOutput::Short => Some(if self.two_wire_comp {
                self.short_2w_offset_ohms
            } else {
                self.short_4w_ohms
            }),
            Sim5450AOutput::Cardinal(idx) => {
                let r = self.earom_cardinals_ohms[idx];
                if self.two_wire_comp && FLUKE_5450A_CARDINALS[idx] <= 190.0e3 {
                    Some(r + self.short_2w_offset_ohms)
                } else {
                    Some(r)
                }
            }
        }
    }

    pub fn clear_io(&mut self) {
        self.mode = "OUTPUT";
        self.output = Sim5450AOutput::Open;
        self.two_wire_comp = false;
        self.ext_guard = false;
        self.error_units_pct = false;
        self.error_flag = false;
        self.entry_buffer = None;
        self.pending_2w_enhance_ohms = None;
        self.last_error_display = None;
        self.tx_queue.clear();
    }

    pub fn stb_byte(&mut self) -> u8 {
        let mut stb = 0u8;
        if self.error_flag {
            stb |= 0x41; // bit 0 (error) + bit 6 (RSV)
            self.error_flag = false;
        }
        stb
    }

    fn format_stat(&self) -> String {
        let disp = if let Some(ref e) = self.last_error_display {
            e.clone()
        } else {
            match self.output {
                Sim5450AOutput::Open => "OPEN".to_string(),
                Sim5450AOutput::Short => format!("{:.5}", self.terminal_output().unwrap_or(0.0)),
                Sim5450AOutput::Cardinal(idx) => {
                    let v = self.terminal_output().unwrap_or(FLUKE_5450A_CARDINALS[idx]);
                    if v < 1000.0 {
                        format!("{v:.5}")
                    } else {
                        format!("{v:.4E}")
                    }
                }
            }
        };
        let disp10: String = disp.chars().take(10).collect();
        let mode6 = match self.mode {
            "ENTRY" => "ENTRY ",
            "ERROR" => "ERROR ",
            _ => "OUTPUT",
        };
        let mult4 = match self.output {
            Sim5450AOutput::Cardinal(idx) if idx % 2 == 1 => "X1.9",
            _ => "X1  ",
        };
        let units3 = if self.error_units_pct { "%  " } else { "PPM" };
        let cal5 = match self.cal_switch {
            Sim5450ACalSwitch::Disabled => "     ",
            Sim5450ACalSwitch::Cal => "CAL  ",
            Sim5450ACalSwitch::SpCal => "SPCAL",
        };
        let gd3 = if self.ext_guard { "EXT" } else { "   " };
        let comp6 = if self.two_wire_comp {
            "2 WIRE"
        } else {
            "      "
        };
        let pers8: String = self.personality.chars().take(8).collect();
        let err2 = if self.error_flag { "01" } else { "00" };
        format!("{disp10:>10}{mode6}{mult4}{units3}{cal5}{gd3}{comp6}{pers8:<8}{err2}   ")
    }

    pub fn handle_command_chain(&mut self, full_cmd: &str) {
        for raw in full_cmd.split([';', ',']) {
            let sub = raw.trim();
            if sub.is_empty() {
                continue;
            }
            self.handle_single_command(sub);
        }
    }

    fn handle_single_command(&mut self, sub: &str) {
        let uc = sub.trim().to_ascii_uppercase();
        let collapsed: String = uc.split_whitespace().collect::<Vec<_>>().join(" ");
        match collapsed.as_str() {
            "STAT" | "STATUS" => {
                let s = self.format_stat();
                self.tx_queue.push_back(SimReply::Message(s));
            }
            "VALUE" | "?" => {
                let reply = match self.terminal_output() {
                    None => " 1E50".to_string(),
                    Some(v) => format!(" {}", fmt_sci_c(v, 7, false)),
                };
                self.tx_queue.push_back(SimReply::Message(reply));
            }
            "OPEN" => {
                self.output = Sim5450AOutput::Open;
                self.mode = "OUTPUT";
                self.last_error_display = None;
                self.pending_2w_enhance_ohms = None;
            }
            "SHORT" | "0" => {
                self.output = Sim5450AOutput::Short;
                self.mode = "OUTPUT";
                self.last_error_display = None;
            }
            "CLEAR" => {
                self.clear_io();
            }
            "2 WIRE COMP ON" | "2WIRECOMPON" => {
                self.two_wire_comp = true;
            }
            "2 WIRE COMP OFF" | "2WIRECOMPOFF" => {
                self.two_wire_comp = false;
            }
            "2 WIRE COMP" | "2WIRECOMP" => {
                self.two_wire_comp = !self.two_wire_comp;
            }
            "EXT GUARD ON" | "EXTGUARDON" => {
                self.ext_guard = true;
            }
            "EXT GUARD OFF" | "EXTGUARDOFF" => {
                self.ext_guard = false;
            }
            "EXT GUARD" | "EXTGUARD" => {
                self.ext_guard = !self.ext_guard;
            }
            "PPM" => self.error_units_pct = false,
            "%" | "PCT" => self.error_units_pct = true,
            "PPM/%" => self.error_units_pct = !self.error_units_pct,
            "ENTRY MODE" => {
                self.mode = "ENTRY";
                self.last_error_display = None;
            }
            "DELETE" => {
                self.entry_buffer = None;
                self.mode = "OUTPUT";
            }
            "ENTER" => {
                if self.mode != "ENTRY" {
                    // Per Fluke 5450A Table 2-6, ENTER; is active only in ENTRY mode.
                    self.error_flag = true;
                } else if let Some(entered) = self.entry_buffer.take() {
                    self.apply_entered_value(entered);
                } else if self.cal_switch == Sim5450ACalSwitch::Disabled
                    && self.output == Sim5450AOutput::Short
                    && self.two_wire_comp
                {
                    if let Some(new_offset) = self.pending_2w_enhance_ohms.take() {
                        self.short_2w_offset_ohms = new_offset;
                        self.mode = "OUTPUT";
                        self.last_error_display = None;
                    } else {
                        self.error_flag = true;
                    }
                } else {
                    self.error_flag = true;
                }
            }
            _ => {
                if let Some(rest) = collapsed.strip_prefix("OUTPUT ") {
                    if let Ok(v) = rest.trim().parse::<f64>() {
                        if let Some((idx, _)) = FLUKE_5450A_CARDINALS
                            .iter()
                            .enumerate()
                            .find(|(_, &c)| ((v - c).abs() / c) <= 0.01)
                        {
                            self.output = Sim5450AOutput::Cardinal(idx);
                            self.mode = "OUTPUT";
                            self.last_error_display = None;
                            return;
                        }
                    }
                    self.error_flag = true;
                } else if let Some(rest) = collapsed.strip_prefix("ENTRY ") {
                    // Per Fluke 5450A Table 2-7, extended `ENTRY <number>;` immediately enters
                    // `<number>`, computes error (or writes EAROM in SPCAL/CAL), and leaves the
                    // instrument in ERROR mode.
                    if let Ok(v) = rest.trim().parse::<f64>() {
                        if v.is_finite() && v >= 0.0 {
                            self.apply_entered_value(v);
                            return;
                        }
                    }
                    self.error_flag = true;
                } else if let Some(rest) = collapsed.strip_prefix("PERSONALITY ") {
                    // Per Fluke 5450A Table 2-7 & §4-36, CALIBRATION switch must be ENABLED.
                    if self.cal_switch == Sim5450ACalSwitch::Disabled {
                        self.error_flag = true;
                        return;
                    }
                    let s = rest.trim().replace('%', " ");
                    if !s.is_empty() && s.len() <= 8 {
                        self.personality = s;
                    } else {
                        self.error_flag = true;
                    }
                } else {
                    self.error_flag = true;
                }
            }
        }
    }

    fn apply_entered_value(&mut self, entered: f64) {
        if self.output == Sim5450AOutput::Open {
            self.error_flag = true;
            return;
        }
        if self.cal_switch != Sim5450ACalSwitch::Disabled {
            let prev = self.terminal_output().unwrap_or(0.0);
            match self.output {
                Sim5450AOutput::Cardinal(idx) => {
                    self.earom_cardinals_ohms[idx] = entered;
                }
                Sim5450AOutput::Short => {
                    if self.two_wire_comp {
                        self.short_2w_offset_ohms = entered;
                    } else {
                        self.error_flag = true;
                        return;
                    }
                }
                Sim5450AOutput::Open => {
                    self.error_flag = true;
                    return;
                }
            }
            let diff_ppm = if prev.abs() > 1e-12 {
                ((entered - prev) / prev) * 1.0e6
            } else {
                0.0
            };
            self.mode = "ERROR";
            self.last_error_display = Some(format!("{diff_ppm:+.1}"));
        } else {
            if self.output == Sim5450AOutput::Short && self.two_wire_comp {
                self.pending_2w_enhance_ohms = Some(entered);
            }
            let ref_val = self.terminal_output().unwrap_or(1.0);
            let err_ppm = if ref_val.abs() > 1e-12 {
                ((entered - ref_val) / ref_val) * 1.0e6
            } else {
                0.0
            };
            self.mode = "ERROR";
            self.last_error_display = Some(format!("{err_ppm:+.1}"));
        }
    }
}

// ============================================================================
// 3b. SimDatronState (Datron / Wavetek 4708 & 4808 Autocal Multifunction Standard)
// ============================================================================

const DATRON_OHM_DECADES: [f64; 8] = [10.0, 100.0, 1.0e3, 10.0e3, 100.0e3, 1.0e6, 10.0e6, 100.0e6];

/// Behavioral model of a Datron / Wavetek 4708 or 4808 Autocal Multifunction Standard
/// using non-SCPI IEEE-488 ("R2D2") command strings.
#[derive(Debug, Clone)]
pub struct SimDatronState {
    pub is_4808: bool,
    pub is_4200a: bool,
    pub firmware: String,
    pub cal_enable_switch: bool,
    pub opt_acv_installed: bool,
    pub opt_hv_installed: bool,
    pub opt_current_installed: bool,
    pub opt_ohms_installed: bool,
    pub inject_nvm_fail6: bool,
    /// When `false` (default Table 5.4), `10 Ω..100 MΩ` map to `R2..R9`.
    /// When `true`, `10 Ω..100 MΩ` map to `R1..R8`.
    pub resistance_uses_r1_to_r8: bool,

    pub operate: bool,
    pub func: u8,
    pub autorange: bool,
    pub range_code: u8,
    pub programmed_value: f64,
    pub cardinal_zero_a0: bool,
    pub freq_hz: f64,
    pub spot_t: u8,
    pub spot_freqs: [f64; 5],
    pub remote_sense: bool,
    pub remote_guard: bool,
    pub hv_delay_override: bool,
    pub cal_mode_w1: bool,
    pub terminator_k: u8,
    pub notation_l: u8,
    pub srq_mask_q: u8,
    pub cal_message_x8: String,

    pub syntax_error_bit7: bool,
    pub fail_or_overload_code: Option<u8>,

    /// True characterized cardinal resistance deviation from nominal (ppm) for `10 Ω..100 MΩ`.
    pub resistor_true_ppm: [f64; 8],
    /// Residual physical output drift (ppm) per `(func, range_code)` before `C0` autocalibration.
    pub range_drift_ppm: BTreeMap<(u8, u8), f64>,
    /// Residual physical zero offset (SI units) per `(func, range_code)` before `C3` zero precal.
    pub range_zero_offset: BTreeMap<(u8, u8), f64>,
    /// Non-volatile calibration stores `X0..X7` keyed by `(func, range_code, x_idx)`.
    pub x_stores: BTreeMap<(u8, u8, u8), f64>,
    pending_set_value: Option<f64>,
    cal_preselector: Option<u8>,

    rng: SimRng,
    tx_queue: VecDeque<SimReply>,
}

impl SimDatronState {
    pub fn new(seed: u64) -> Self {
        let mut rng = SimRng::new(seed);
        // True calibrated resistance offsets (`10 kΩ` = `+1.8 ppm` -> `" +1.0000018E+04R \r\n"`).
        let resistor_true_ppm = [-4.2, 1.4, -1.1, 1.8, -2.3, 5.6, -11.0, 18.5];

        let mut range_drift_ppm = BTreeMap::new();
        let mut range_zero_offset = BTreeMap::new();
        let mut x_stores = BTreeMap::new();

        for f in 0u8..=4 {
            for r in 1u8..=9 {
                let sign = if (f + r) % 2 == 0 { 1.0 } else { -1.0 };
                let base_ppm = match f {
                    0 => 0.8 + (r as f64) * 0.25,
                    1 => 18.0 + (r as f64) * 2.5,
                    2 => 8.0 + (r as f64) * 1.5,
                    3 => 35.0 + (r as f64) * 4.0,
                    _ => 1.1 + (r as f64) * 0.35,
                };
                let drift = sign * (base_ppm + rng.gauss(0.0, 0.15).abs());
                range_drift_ppm.insert((f, r), drift);
                range_zero_offset.insert((f, r), 0.0);

                x_stores.insert((f, r, 0), sign * 1.2e-7); // X0 Zero Cal
                x_stores.insert((f, r, 1), 1.0 + sign * 14.2e-6); // X1 Gain Cal
                x_stores.insert((f, r, 2), 1.000_001_8); // X2 STD Factor
                x_stores.insert((f, r, 3), 0.0); // X3 Zero Off
                x_stores.insert((f, r, 4), 0.0); // X4 Gain Off
                x_stores.insert((f, r, 5), 0.0); // X5 Linearity
                x_stores.insert((f, r, 6), 1.000_000_5); // X6 Ref Div
                x_stores.insert((f, r, 7), 0.0); // X7 Aux
            }
        }

        Self {
            is_4808: true,
            is_4200a: false,
            firmware: "890088 - 06".to_string(),
            cal_enable_switch: true,
            opt_acv_installed: true,
            opt_hv_installed: true,
            opt_current_installed: true,
            opt_ohms_installed: true,
            inject_nvm_fail6: false,
            resistance_uses_r1_to_r8: false,
            operate: false,
            func: 0,
            autorange: false,
            range_code: 6, // 10 V default power-on range
            programmed_value: 0.0,
            cardinal_zero_a0: false,
            freq_hz: 1000.0,
            spot_t: 0,
            spot_freqs: [100.0, 1000.0, 10_000.0, 100_000.0, 1_000_000.0],
            remote_sense: false,
            remote_guard: false,
            hv_delay_override: false,
            cal_mode_w1: false,
            terminator_k: 0,
            notation_l: 0,
            srq_mask_q: 0,
            cal_message_x8: "2025-10-18 LAB  ".to_string(),
            syntax_error_bit7: false,
            fail_or_overload_code: None,
            resistor_true_ppm,
            range_drift_ppm,
            range_zero_offset,
            x_stores,
            pending_set_value: None,
            cal_preselector: None,
            rng,
            tx_queue: VecDeque::new(),
        }
    }

    pub fn set_model_4808(&mut self) {
        self.is_4808 = true;
        self.is_4200a = false;
        self.opt_ohms_installed = true;
        self.firmware = "890088 - 06".to_string();
    }

    pub fn set_model_4708(&mut self) {
        self.is_4808 = false;
        self.is_4200a = false;
        self.opt_ohms_installed = true;
        self.firmware = "890077 - 04".to_string();
        if (self.func == 2 || self.func == 3) && self.range_code == 6 {
            self.range_code = 5;
        }
    }

    pub fn set_model_4200a(&mut self) {
        self.is_4808 = false;
        self.is_4200a = true;
        self.opt_acv_installed = true;
        self.opt_hv_installed = true;
        self.opt_current_installed = true;
        self.opt_ohms_installed = false;
        self.firmware = "890052 - 03".to_string();
        if self.func != 1 && self.func != 3 {
            self.func = 1;
            self.range_code = 6; // 10 V ACV default
        }
        if self.func == 3 && self.range_code == 6 {
            self.range_code = 5;
        }
    }

    pub fn clear_io(&mut self) {
        self.tx_queue.clear();
        self.syntax_error_bit7 = false;
        self.fail_or_overload_code = None;
    }

    pub fn active_function_code(&self) -> &'static str {
        match self.func {
            0 => "DCV",
            1 => "ACV",
            2 => "DCI",
            3 => "ACI",
            _ => "OHM",
        }
    }

    pub fn is_hv_state(&self) -> bool {
        match self.func {
            0 => self.range_code == 8 || self.programmed_value.abs() > 110.0,
            1 => self.range_code == 8 || self.programmed_value.abs() > 75.0,
            _ => false,
        }
    }

    pub fn stb_byte(&self) -> u8 {
        let mut stb = 0u8;
        if self.syntax_error_bit7 {
            stb |= 0x80;
        }
        if let Some(err_code) = self.fail_or_overload_code {
            stb |= 0x20 | (err_code & 0x1F);
            if self.srq_mask_q != 2 {
                stb |= 0x40;
            }
        } else {
            if self.operate {
                stb |= 0x01;
                if self.is_hv_state() {
                    stb |= 0x08;
                }
            }
            if self.srq_mask_q == 0 && self.syntax_error_bit7 {
                stb |= 0x40;
            }
        }
        stb
    }

    fn ohm_decade_index(&self, r_code: u8) -> Option<usize> {
        if self.resistance_uses_r1_to_r8 {
            if (1..=8).contains(&r_code) {
                Some((r_code - 1) as usize)
            } else {
                None
            }
        } else if (2..=9).contains(&r_code) {
            Some((r_code - 2) as usize)
        } else {
            None
        }
    }

    fn range_full_scale_for(&self, func: u8, r_code: u8) -> Option<f64> {
        match func {
            0 => match r_code {
                1 => Some(100.0e-6),
                2 => Some(1.0e-3),
                3 => Some(10.0e-3),
                4 => Some(100.0e-3),
                5 => Some(1.0),
                6 => Some(10.0),
                7 => Some(100.0),
                8 if self.opt_hv_installed => Some(1000.0),
                _ => None,
            },
            1 => match r_code {
                2 => Some(1.0e-3),
                3 => Some(10.0e-3),
                4 => Some(100.0e-3),
                5 => Some(1.0),
                6 => Some(10.0),
                7 => Some(100.0),
                8 if self.opt_hv_installed => Some(1000.0),
                _ => None,
            },
            2 | 3 => match r_code {
                1 => Some(100.0e-6),
                2 => Some(1.0e-3),
                3 => Some(10.0e-3),
                4 => Some(100.0e-3),
                5 => Some(1.0),
                6 if self.is_4808 => Some(10.0),
                _ => None,
            },
            4 => self
                .ohm_decade_index(r_code)
                .map(|idx| DATRON_OHM_DECADES[idx]),
            _ => None,
        }
    }

    fn autorange_for_value(&self, func: u8, val: f64) -> u8 {
        let mag = val.abs();
        match func {
            0 => {
                for (r, fs) in [
                    (1, 100e-6),
                    (2, 1e-3),
                    (3, 10e-3),
                    (4, 100e-3),
                    (5, 1.0),
                    (6, 10.0),
                    (7, 100.0),
                ] {
                    if mag <= fs * 1.999_999 {
                        return r;
                    }
                }
                8
            }
            1 => {
                for (r, fs) in [
                    (2, 1e-3),
                    (3, 10e-3),
                    (4, 100e-3),
                    (5, 1.0),
                    (6, 10.0),
                    (7, 100.0),
                ] {
                    if mag <= fs * 1.999_999 {
                        return r;
                    }
                }
                8
            }
            2 | 3 => {
                for (r, fs) in [(1, 100e-6), (2, 1e-3), (3, 10e-3), (4, 100e-3), (5, 2.0)] {
                    if mag <= fs {
                        return r;
                    }
                }
                if self.is_4808 {
                    6
                } else {
                    5
                }
            }
            _ => {
                let mut best_idx = 0usize;
                let mut best_diff = f64::INFINITY;
                for (i, &nom) in DATRON_OHM_DECADES.iter().enumerate() {
                    let d = (nom - mag).abs();
                    if d < best_diff {
                        best_diff = d;
                        best_idx = i;
                    }
                }
                if self.resistance_uses_r1_to_r8 {
                    (best_idx as u8) + 1
                } else {
                    (best_idx as u8) + 2
                }
            }
        }
    }

    /// Value reported by `V0=` (programmed value for V/I, or true characterized cardinal resistance for `F4`).
    pub fn reported_v0_value(&self) -> f64 {
        if self.func == 4 {
            if self.cardinal_zero_a0 {
                return 0.0;
            }
            if let Some(idx) = self.ohm_decade_index(self.range_code) {
                let nom = DATRON_OHM_DECADES[idx];
                let ppm = self.resistor_true_ppm[idx];
                return nom * (1.0 + ppm * 1e-6);
            }
            0.0
        } else {
            self.programmed_value
        }
    }

    /// Physical quantity delivered to the output binding posts (`None` when in `O0` standby).
    pub fn terminal_output(&self) -> Option<f64> {
        if !self.operate {
            return None;
        }
        let drift_ppm = self
            .range_drift_ppm
            .get(&(self.func, self.range_code))
            .copied()
            .unwrap_or(0.0);
        let z_off = self
            .range_zero_offset
            .get(&(self.func, self.range_code))
            .copied()
            .unwrap_or(0.0);
        let base = self.reported_v0_value();
        Some(base * (1.0 + drift_ppm * 1e-6) + z_off)
    }

    fn terminator_str(&self) -> &'static str {
        match self.terminator_k {
            0 | 1 => "\r\n",
            2 | 3 => "\r",
            4 | 5 => "\n",
            _ => "",
        }
    }

    fn unit_legend(&self) -> &'static str {
        if matches!(self.notation_l, 1 | 3) {
            return "";
        }
        match self.func {
            0 => "V ",
            1 => "V~",
            2 => "A ",
            3 => "A~",
            _ => "R ",
        }
    }

    fn relative_spec_pu(&self, interval_idx: u8) -> (f64, f64) {
        // Returns `(rel_pu, floor_abs)` for `P0..P2` / `U0..U5` (`0`=24h, `1`=90d, `2`=1y).
        let scale = match interval_idx {
            0 => 0.5,
            1 => 1.0,
            _ => 2.5,
        };
        let model_mult = if self.is_4808 { 1.0 } else { 1.8 };
        match self.func {
            0 => {
                let (ppm90, floor) = match self.range_code {
                    1..=4 => (3.0, 0.4e-6),
                    5 => (2.0, 0.8e-6),
                    6 => (1.0, 3.0e-6),
                    7 => (2.0, 50.0e-6),
                    _ => (3.0, 500.0e-6),
                };
                let ppm = if self.is_4808 && self.range_code == 6 && interval_idx == 2 {
                    3.0
                } else {
                    ppm90 * scale * model_mult
                };
                (ppm * 1e-6, floor)
            }
            4 => {
                let ppm90 = match self.ohm_decade_index(self.range_code).unwrap_or(3) {
                    0 => 10.0,
                    1..=4 => 3.0,
                    5 => 10.0,
                    6 => 25.0,
                    _ => 30.0,
                };
                let ppm = if self.is_4808
                    && (1..=3).contains(&self.ohm_decade_index(self.range_code).unwrap_or(0))
                    && interval_idx == 2
                {
                    9.0
                } else {
                    ppm90 * scale * model_mult
                };
                (ppm * 1e-6, 0.0)
            }
            1 => (65.0e-6 * scale * model_mult, 10.0e-6),
            2 => (25.0e-6 * scale * model_mult, 1.0e-8),
            _ => (120.0e-6 * scale * model_mult, 5.0e-8),
        }
    }

    fn token_priority(tok: &DatronR2d2Token) -> u8 {
        // Hardware internal execution order:
        // K -> L -> Q -> W -> I -> O0 -> G -> D -> F -> R -> M -> A -> S -> H -> T -> O1 -> C -> P -> U -> V -> X
        match tok {
            DatronR2d2Token::B(_) => 1,
            DatronR2d2Token::K(_) => 1,
            DatronR2d2Token::L(_) => 2,
            DatronR2d2Token::Q(_) => 3,
            DatronR2d2Token::W(_) => 4,
            DatronR2d2Token::I(_) => 5,
            DatronR2d2Token::O(0) => 6,
            DatronR2d2Token::G(_) => 7,
            DatronR2d2Token::D(_) => 8,
            DatronR2d2Token::F(_) => 9,
            DatronR2d2Token::R(_) => 10,
            DatronR2d2Token::M(_) => 11,
            DatronR2d2Token::A(_) => 12,
            DatronR2d2Token::S(_) => 13,
            DatronR2d2Token::H(_) => 14,
            DatronR2d2Token::T(_) => 15,
            DatronR2d2Token::O(_) => 16,
            DatronR2d2Token::C(_) => 17,
            DatronR2d2Token::P(_) => 18,
            DatronR2d2Token::U(_) => 19,
            DatronR2d2Token::V(_) => 20,
            DatronR2d2Token::X(_) => 21,
        }
    }

    pub fn handle_command_chain(&mut self, full_cmd: &str) {
        for raw_sub in full_cmd.split(';') {
            let sub = raw_sub.trim();
            if !sub.is_empty() {
                self.handle_single_r2d2_string(sub);
            }
        }
    }

    fn extract_raw_m_literals(sub: &str) -> VecDeque<String> {
        let body = sub.trim().strip_suffix('=').unwrap_or(sub.trim());
        let bytes = body.as_bytes();
        let mut idx = 0usize;
        let mut m_lits = VecDeque::new();
        while idx < bytes.len() {
            if bytes[idx].is_ascii_whitespace() {
                idx += 1;
                continue;
            }
            let code = (bytes[idx] as char).to_ascii_uppercase();
            idx += 1;
            if code == 'I' {
                break;
            }
            if code == 'M' || code == 'H' {
                let start = idx;
                let mut p = start;
                if p < bytes.len() && (bytes[p] == b'+' || bytes[p] == b'-') {
                    p += 1;
                }
                while p < bytes.len() && bytes[p].is_ascii_digit() {
                    p += 1;
                }
                if p < bytes.len() && bytes[p] == b'.' {
                    p += 1;
                    while p < bytes.len() && bytes[p].is_ascii_digit() {
                        p += 1;
                    }
                }
                if p < bytes.len() && (bytes[p] == b'E' || bytes[p] == b'e') {
                    p += 1;
                    if p < bytes.len() && (bytes[p] == b'+' || bytes[p] == b'-') {
                        p += 1;
                    }
                    while p < bytes.len() && bytes[p].is_ascii_digit() {
                        p += 1;
                    }
                }
                if code == 'M' {
                    m_lits.push_back(body[start..p].to_string());
                }
                idx = p;
            } else if idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
        }
        m_lits
    }

    fn is_valid_m_literal_for_range(&self, raw_m: &str) -> bool {
        let s = raw_m.trim();
        let s = s.strip_prefix(['+', '-']).unwrap_or(s);
        let (mant_part, exp_val) = if let Some((m, e)) = s.split_once(['E', 'e']) {
            let Ok(ev) = e.parse::<i32>() else {
                return false;
            };
            (m, ev)
        } else {
            (s, 0i32)
        };
        let (int_d, frac_d) = match mant_part.split_once('.') {
            Some((i, f)) => (i, f),
            None => (mant_part, ""),
        };
        let mut all_digits = String::with_capacity(int_d.len() + frac_d.len());
        all_digits.push_str(int_d);
        all_digits.push_str(frac_d);
        let sig_digits = all_digits.trim_start_matches('0');
        if !sig_digits.is_empty() {
            if sig_digits.len() > 8 {
                return false;
            }
            let Ok(counts) = sig_digits.parse::<u64>() else {
                return false;
            };
            let max_counts: u64 = match self.func {
                0 => match self.range_code {
                    1 => 19_999,
                    2 => 199_999,
                    3 => 1_999_999,
                    _ => 19_999_999,
                },
                _ => 19_999_999,
            };
            if counts > max_counts {
                return false;
            }
        }
        if !self.autorange {
            let min_exp10: Option<i32> = match self.func {
                0 => match self.range_code {
                    1..=4 => Some(-8),
                    5 => Some(-7),
                    6 => Some(-6),
                    7 => Some(-5),
                    8 => Some(-4),
                    _ => None,
                },
                1 => match self.range_code {
                    2 => Some(-7),
                    3 => Some(-7),
                    4 => Some(-7),
                    5 => Some(-6),
                    6 => Some(-5),
                    7 => Some(-4),
                    8 => Some(-3),
                    _ => None,
                },
                2 | 3 => match self.range_code {
                    1 => Some(-10),
                    2 => Some(-9),
                    3 => Some(-8),
                    4 => Some(-7),
                    5 => Some(-6),
                    6 => Some(-5),
                    _ => None,
                },
                _ => None,
            };
            if let Some(lsb_exp) = min_exp10 {
                let last_digit_exp = exp_val - (frac_d.len() as i32);
                if last_digit_exp < lsb_exp {
                    return false;
                }
            }
        }
        true
    }

    fn handle_single_r2d2_string(&mut self, sub: &str) {
        // Non-SCPI hardware: `*IDN?`, `*RST`, `*CLS`, or any unrecognized token sets STB bit 7 (`0x80`)
        // and causes the entire command string to be ignored with no reply queued.
        let Ok(mut tokens) = parse_datron_r2d2_tokens(sub) else {
            self.syntax_error_bit7 = true;
            return;
        };
        let mut raw_m_lits = Self::extract_raw_m_literals(sub);

        let snapshot = self.clone();
        let was_w1_prior = self.cal_mode_w1;
        let has_setup_change = tokens.iter().any(|t| {
            matches!(
                t,
                DatronR2d2Token::F(_)
                    | DatronR2d2Token::R(_)
                    | DatronR2d2Token::M(_)
                    | DatronR2d2Token::A(_)
            )
        });
        let has_explicit_d = tokens.iter().any(|t| matches!(t, DatronR2d2Token::D(_)));
        let has_c1_set = tokens.contains(&DatronR2d2Token::C(1));

        self.syntax_error_bit7 = false;
        tokens.sort_by_key(Self::token_priority);

        let mut new_replies: Vec<SimReply> = Vec::new();
        let mut abort_error = false;
        let mut abort_fail_code: Option<u8> = None;
        let mut hv_o1_inhibited = false;

        for tok in tokens {
            match tok {
                DatronR2d2Token::B(_) => {}
                DatronR2d2Token::K(k) => self.terminator_k = k,
                DatronR2d2Token::L(l) => self.notation_l = l,
                DatronR2d2Token::Q(q) => self.srq_mask_q = q,
                DatronR2d2Token::W(0) => {
                    self.cal_mode_w1 = false;
                    self.pending_set_value = None;
                    self.cal_preselector = None;
                }
                DatronR2d2Token::W(_) => {
                    if self.cal_enable_switch {
                        self.cal_mode_w1 = true;
                    } else {
                        abort_error = true;
                        break;
                    }
                }
                DatronR2d2Token::I(msg) => {
                    // Requires W1 sent in a prior command string and rear cal switch enabled.
                    if !was_w1_prior || !self.cal_enable_switch {
                        abort_error = true;
                        break;
                    }
                    self.cal_message_x8 = format!("{msg:<16}").chars().take(16).collect();
                }
                DatronR2d2Token::O(0) => {
                    self.operate = false;
                    self.fail_or_overload_code = None;
                    self.cal_preselector = None;
                }
                DatronR2d2Token::G(g) => self.remote_guard = g == 1,
                DatronR2d2Token::D(d) => self.hv_delay_override = d == 1,
                DatronR2d2Token::F(f) => {
                    let opt_ok = if self.is_4200a {
                        match f {
                            1 => self.opt_acv_installed,
                            3 => self.opt_current_installed,
                            _ => false,
                        }
                    } else {
                        match f {
                            0 => true,
                            1 | 5 => self.opt_acv_installed,
                            2 | 3 => self.opt_current_installed,
                            4 => self.opt_ohms_installed,
                            _ => false,
                        }
                    };
                    if !opt_ok {
                        abort_error = true;
                        abort_fail_code = Some(3);
                        break;
                    }
                    // Sending F0..F4 drops output to O0 and cancels Spot Frequency (`T0`, `1 kHz`).
                    self.operate = false;
                    self.spot_t = 0;
                    self.freq_hz = 1000.0;
                    self.cardinal_zero_a0 = false;
                    self.cal_preselector = None;
                    if !has_explicit_d {
                        self.hv_delay_override = false;
                    }
                    self.func = f;
                    // Ensure active range_code is valid for the new function; default sensibly if not.
                    if self.range_full_scale_for(f, self.range_code).is_none() {
                        self.range_code = match f {
                            0 | 1 => 6,
                            2 | 3 => 2,
                            _ => {
                                if self.resistance_uses_r1_to_r8 {
                                    4
                                } else {
                                    5
                                }
                            }
                        };
                    }
                    if matches!(f, 2 | 3)
                        || (f == 1 && (self.range_code <= 4 || self.range_code >= 7))
                    {
                        self.remote_sense = false;
                    }
                }
                DatronR2d2Token::R(0) => {
                    self.autorange = true;
                    self.cal_preselector = None;
                    if !has_explicit_d {
                        self.hv_delay_override = false;
                    }
                    self.range_code = self.autorange_for_value(self.func, self.programmed_value);
                }
                DatronR2d2Token::R(r) => {
                    if let Some(fs) = self.range_full_scale_for(self.func, r) {
                        self.autorange = false;
                        self.cal_preselector = None;
                        if self.range_code != r && !has_explicit_d {
                            self.hv_delay_override = false;
                        }
                        self.range_code = r;
                        if self.func == 4 {
                            self.cardinal_zero_a0 = false;
                            self.programmed_value = fs;
                        } else if (self.func == 0 && r <= 4)
                            || (self.func == 1 && (r <= 4 || r >= 7))
                        {
                            self.remote_sense = false;
                        }
                    } else {
                        abort_error = true;
                        if matches!(self.func, 0 | 1) && r == 8 && !self.opt_hv_installed {
                            abort_fail_code = Some(3);
                        }
                        break;
                    }
                }
                DatronR2d2Token::M(val) => {
                    if let Some(raw_m) = raw_m_lits.pop_front() {
                        if !self.is_valid_m_literal_for_range(&raw_m) {
                            abort_error = true;
                            break;
                        }
                    }
                    if self.func == 4 && (has_c1_set || self.cal_mode_w1) && val > 0.0 {
                        self.pending_set_value = Some(val);
                    }
                    if self.func == 4 && has_c1_set {
                        self.pending_set_value = Some(val);
                    } else if self.func == 4 {
                        if val == 0.0 {
                            self.cardinal_zero_a0 = true;
                            self.programmed_value = 0.0;
                        } else {
                            self.cardinal_zero_a0 = false;
                            if self.autorange {
                                self.range_code = self.autorange_for_value(4, val);
                            }
                            if let Some(fs) = self.range_full_scale_for(4, self.range_code) {
                                self.programmed_value = fs;
                            }
                        }
                    } else {
                        if matches!(self.func, 1 | 3) && val < 0.0 {
                            abort_error = true;
                            break;
                        }
                        if self.autorange {
                            self.range_code = self.autorange_for_value(self.func, val);
                        }
                        if let Some(fs) = self.range_full_scale_for(self.func, self.range_code) {
                            let max_allowed = if matches!(self.func, 0 | 1) && self.range_code == 8
                            {
                                1100.0
                            } else {
                                fs * 2.0
                            };
                            if val.abs() > max_allowed * (1.0 + 1e-9) {
                                abort_error = true;
                                break;
                            }
                        }
                        self.programmed_value = val;
                    }
                }
                DatronR2d2Token::A(a) => {
                    if self.autorange {
                        abort_error = true;
                        break;
                    }
                    let Some(fs) = self.range_full_scale_for(self.func, self.range_code) else {
                        abort_error = true;
                        break;
                    };
                    match a {
                        0 => {
                            self.programmed_value = 0.0;
                            if self.func == 4 {
                                self.cardinal_zero_a0 = true;
                            }
                        }
                        1 => {
                            self.programmed_value = fs;
                            if self.func == 4 {
                                self.cardinal_zero_a0 = false;
                            }
                        }
                        _ => {
                            if self.func == 4 {
                                self.programmed_value = fs;
                                self.cardinal_zero_a0 = false;
                            } else if matches!(self.func, 1 | 3) {
                                abort_error = true;
                                break;
                            } else {
                                self.programmed_value = -fs;
                            }
                        }
                    }
                }
                DatronR2d2Token::S(0) => self.remote_sense = false,
                DatronR2d2Token::S(_) => {
                    if self.func == 1 && self.range_code >= 7 {
                        // Real 4808 HV ACV quirk: `S1=` is NOT allowed on R7 (100 V) / R8 (1000 V)
                        // and forces the instrument down to R6 (10 V)!
                        self.range_code = 6;
                        self.remote_sense = true;
                    } else {
                        let s1_ok = match self.func {
                            4 => true,
                            0 => self.range_code >= 5,
                            1 => (5..=6).contains(&self.range_code),
                            _ => false,
                        };
                        if s1_ok {
                            self.remote_sense = true;
                        } else {
                            abort_error = true;
                            break;
                        }
                    }
                }
                DatronR2d2Token::H(freq) => {
                    let (f_min, f_max) = match self.func {
                        1 => match self.range_code {
                            7 => (10.0, 200_000.0),
                            8 => (45.0, 100_000.0),
                            _ => (10.0, 1_000_000.0),
                        },
                        3 => match self.range_code {
                            1 => (10.0, 5_000.0),
                            2..=4 => (10.0, 20_000.0),
                            5 => (10.0, 5_000.0),
                            6 => (45.0, 5_000.0),
                            _ => (10.0, 20_000.0),
                        },
                        _ => (10.0, 1_000_000.0),
                    };
                    if freq != 0.0 && (!(f_min..=f_max).contains(&freq) || !freq.is_finite()) {
                        abort_error = true;
                        abort_fail_code = Some(7);
                        break;
                    }
                    if self.func == 1
                        && freq > 0.0
                        && self.programmed_value.abs() * freq > 2.0e7 * (1.0 + 1e-9)
                    {
                        abort_error = true;
                        abort_fail_code = Some(7);
                        break;
                    }
                    self.spot_t = 0;
                    if freq > 0.0 {
                        self.freq_hz = freq;
                    }
                }
                DatronR2d2Token::T(0) => {
                    self.spot_t = 0;
                    self.freq_hz = 1000.0;
                }
                DatronR2d2Token::T(t) => {
                    self.spot_t = t;
                    self.freq_hz = self.spot_freqs[(t - 1) as usize];
                }
                DatronR2d2Token::O(_) => {
                    // Real Datron two-step HV safety rule:
                    // Entering HV (>110 V DC or >75 V AC, or R8 1000 V) requires `O1=` in a
                    // separate command string AFTER function/range/value setup.
                    if self.is_hv_state() && has_setup_change {
                        self.operate = false;
                        hv_o1_inhibited = true;
                    } else {
                        self.operate = true;
                    }
                }
                DatronR2d2Token::C(c) => {
                    if !self.cal_mode_w1 || !self.cal_enable_switch {
                        abort_error = true;
                        break;
                    }
                    match c {
                        3 => {
                            // `C3` = `±0` Polarity Zero preselector (executed & stored by `C0=`)
                            self.cal_preselector = Some(3);
                        }
                        2 => {
                            // `C2` = `STD` Master Reference preselector (executed & stored by `C0=`)
                            self.cal_preselector = Some(2);
                            if self.pending_set_value.is_none()
                                && (9.0..=11.0).contains(&self.programmed_value.abs())
                            {
                                self.pending_set_value = Some(self.programmed_value.abs());
                            }
                        }
                        1 => {
                            // `C1` = `SET` non-nominal external standard preselector (executed & stored by `C0=`)
                            self.cal_preselector = Some(1);
                            if self.pending_set_value.is_none() {
                                self.pending_set_value = Some(self.programmed_value);
                            }
                        }
                        0 => {
                            // `C0` = `CAL` execute & commit trigger!
                            match self.cal_preselector {
                                Some(2) => {
                                    let ref_v = self
                                        .pending_set_value
                                        .take()
                                        .or_else(|| {
                                            if (9.0..=11.0).contains(&self.programmed_value.abs()) {
                                                Some(self.programmed_value.abs())
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or(10.0);
                                    let std_f = ref_v / 10.0;
                                    for f in 0u8..=4 {
                                        for r in 1u8..=9 {
                                            self.x_stores.insert((f, r, 2), std_f);
                                        }
                                    }
                                    self.cal_preselector = None;
                                }
                                Some(3) => {
                                    self.range_zero_offset
                                        .insert((self.func, self.range_code), 0.0);
                                    self.x_stores.insert((self.func, self.range_code, 0), 0.0);
                                }
                                _ => {
                                    if (self.func == 4 && self.cardinal_zero_a0)
                                        || (self.func != 4 && self.programmed_value == 0.0)
                                    {
                                        self.range_zero_offset
                                            .insert((self.func, self.range_code), 0.0);
                                        self.x_stores.insert((self.func, self.range_code, 0), 0.0);
                                        self.pending_set_value = None;
                                    } else {
                                        let residual = self.rng.gauss(0.0, 0.08).clamp(-0.20, 0.20);
                                        self.range_drift_ppm
                                            .insert((self.func, self.range_code), residual);
                                        if self.func == 4 {
                                            if let (Some(set_v), Some(idx)) = (
                                                self.pending_set_value.take(),
                                                self.ohm_decade_index(self.range_code),
                                            ) {
                                                let nom = DATRON_OHM_DECADES[idx];
                                                if nom > 0.0 && set_v > 0.0 {
                                                    self.resistor_true_ppm[idx] =
                                                        ((set_v - nom) / nom) * 1e6;
                                                }
                                            }
                                        } else {
                                            self.pending_set_value = None;
                                        }
                                        self.x_stores.insert(
                                            (self.func, self.range_code, 1),
                                            1.0 + residual * 1e-6,
                                        );
                                    }
                                    self.cal_preselector = None;
                                }
                            }
                        }
                        4 | 5 => {
                            self.x_stores.insert((self.func, self.range_code, 5), 0.0);
                            self.cal_preselector = None;
                        }
                        _ => {}
                    }
                }
                DatronR2d2Token::P(p) => {
                    let (gain_pu, floor_abs) = self.relative_spec_pu(p);
                    let v = self.reported_v0_value().abs().max(1e-9);
                    let rel_pu = gain_pu + floor_abs / v;
                    let leg = if matches!(self.notation_l, 1 | 3) {
                        ""
                    } else {
                        "  "
                    };
                    let msg = format!(
                        " {}{}{}",
                        fmt_sci_c(rel_pu, 3, true),
                        leg,
                        self.terminator_str()
                    );
                    new_replies.push(SimReply::Message(msg));
                }
                DatronR2d2Token::U(u) => {
                    let interval_idx = u % 3;
                    let is_upper = u >= 3;
                    let (rel_pu, floor_abs) = self.relative_spec_pu(interval_idx);
                    let val = self.reported_v0_value();
                    let span = val.abs() * rel_pu + floor_abs;
                    let lim = if is_upper { val + span } else { val - span };
                    let msg = format!(
                        " {}{}{}",
                        fmt_sci_c(lim, 7, true),
                        self.unit_legend(),
                        self.terminator_str()
                    );
                    new_replies.push(SimReply::Message(msg));
                }
                DatronR2d2Token::V(v) => {
                    let term = self.terminator_str();
                    let msg = match v {
                        0 => format!(
                            " {}{}{}",
                            fmt_sci_c(self.reported_v0_value(), 7, true),
                            self.unit_legend(),
                            term
                        ),
                        1 => {
                            let leg = if matches!(self.notation_l, 1 | 3) {
                                ""
                            } else {
                                "H "
                            };
                            format!(" {}{}{}", fmt_sci_c(self.freq_hz, 3, true), leg, term)
                        }
                        2 => {
                            let r_ch = if self.autorange { 'r' } else { 'R' };
                            format!(
                                " {}{}F{}O{}G{}S{}W{}Q{}D{}L{}K{}{}",
                                r_ch,
                                self.range_code,
                                self.func,
                                u8::from(self.operate),
                                u8::from(self.remote_guard),
                                u8::from(self.remote_sense),
                                u8::from(self.cal_mode_w1),
                                self.srq_mask_q,
                                u8::from(self.hv_delay_override),
                                self.notation_l,
                                self.terminator_k,
                                term
                            )
                        }
                        3 => format!(" {}{}", self.firmware, term),
                        4..=8 => {
                            let sf = self.spot_freqs[(v - 4) as usize];
                            let leg = if matches!(self.notation_l, 1 | 3) {
                                ""
                            } else {
                                "H "
                            };
                            format!(" {}{}{}", fmt_sci_c(sf, 3, true), leg, term)
                        }
                        _ => String::new(),
                    };
                    new_replies.push(SimReply::Message(msg));
                }
                DatronR2d2Token::X(8) => {
                    let msg = format!(" {:<16}{}", self.cal_message_x8, self.terminator_str());
                    new_replies.push(SimReply::Message(msg));
                }
                DatronR2d2Token::X(x) => {
                    if self.inject_nvm_fail6 {
                        self.fail_or_overload_code = Some(6);
                    }
                    let val = self
                        .x_stores
                        .get(&(self.func, self.range_code, x))
                        .copied()
                        .unwrap_or(0.0);
                    let leg = if matches!(self.notation_l, 1 | 3) {
                        ""
                    } else {
                        "  "
                    };
                    let msg = format!(
                        " {}{}{}",
                        fmt_sci_c(val, 7, true),
                        leg,
                        self.terminator_str()
                    );
                    new_replies.push(SimReply::Message(msg));
                }
            }
        }

        if abort_error {
            *self = snapshot;
            self.syntax_error_bit7 = true;
            if let Some(fc) = abort_fail_code {
                self.fail_or_overload_code = Some(fc);
            }
            return;
        }
        if hv_o1_inhibited {
            self.syntax_error_bit7 = true;
        }
        for rep in new_replies {
            self.tx_queue.push_back(rep);
        }
    }
}

// ============================================================================
// 4. Sim3458AState (HP 3458A HPL Reference Multimeter)
// ============================================================================

/// Complete behavioral model of an HP 3458A 8.5-digit multimeter (HPL command set, never SCPI).
pub struct Sim3458AState {
    pub active_function: String,
    pub meter_range: f64,
    pub nplc: f64,
    pub ndig: u8,
    pub tarm_mode: String,
    pub trig_mode: String,
    pub end_mode: String,
    pub oformat: String,
    pub qformat: String,
    pub strict_eoi_framing: bool,
    pub pending_inflight_reading: Option<String>,
    pub ocomp: bool,
    pub lfilter: bool,
    pub calnum: u32,
    pub calstr: String,
    pub firmware_rev: String,
    pub opt_string: String,
    pub internal_temp_base_c: f64,
    pub auxerr_bits: u16,
    pub calram_u132: Option<Vec<u8>>,
    pub calram_staging: Vec<u16>,
    pub calram_code: Vec<u16>,
    pub last_acal_temp_c: Option<f64>,
    pub last_acal_dcv_temp_c: Option<f64>,
    pub last_acal_ohms_temp_c: Option<f64>,
    pub last_acal_ac_temp_c: Option<f64>,
    pub cal_40k_ohm: f64,
    pub cal_7v_ref: f64,
    pub cal72_base: f64,
    pub cal72_active: f64,
    pub u180_drift_ppm_per_day: f64,
    pub tempco_ppm_per_c: f64,
    pub zero_noise_nplc100_ppm: f64,
    pub nplc1_aperture_offset_ppm: f64,
    pub sim_hours_per_acal: f64,
    pub sim_elapsed_hours: f64,
    pub read_count: usize,
    pub front_terminals: bool,
    /// HP 3458A front-panel VFD display control state (`0`=OFF, `1`=ON, `2`=MSG, `3`=CLR).
    pub display_mode: u8,
    /// Last front-panel display text written via `DISP MSG,'<text>'`.
    pub display_text: Option<String>,
    pub errors: VecDeque<(i32, String)>,

    rng: SimRng,
    tx_queue: VecDeque<SimReply>,
}

impl Sim3458AState {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "DCV".to_string(),
            meter_range: 10.0,
            nplc: 10.0,
            ndig: 9,
            tarm_mode: "HOLD".to_string(),
            trig_mode: "AUTO".to_string(),
            end_mode: "ALWAYS".to_string(),
            oformat: "ASCII".to_string(),
            qformat: "NORM".to_string(),
            strict_eoi_framing: false,
            pending_inflight_reading: None,
            ocomp: false,
            lfilter: false,
            calnum: 42,
            calstr: "2025-11-15 LAB STD".to_string(),
            firmware_rev: "9,2".to_string(),
            opt_string: "0,0".to_string(),
            internal_temp_base_c: 31.4,
            auxerr_bits: 0,
            calram_u132: None,
            calram_staging: vec![0u16; 1024],
            calram_code: vec![0u16; 64],
            last_acal_temp_c: Some(31.4),
            last_acal_dcv_temp_c: Some(31.4),
            last_acal_ohms_temp_c: Some(31.4),
            last_acal_ac_temp_c: Some(31.4),
            cal_40k_ohm: 39_999.871_45,
            cal_7v_ref: 7.180_754_38,
            cal72_base: 0.997_711_42,
            cal72_active: 0.997_711_42,
            u180_drift_ppm_per_day: 0.018,
            tempco_ppm_per_c: -0.14,
            zero_noise_nplc100_ppm: 0.008,
            nplc1_aperture_offset_ppm: 0.0,
            sim_hours_per_acal: 0.0,
            sim_elapsed_hours: 0.0,
            read_count: 0,
            front_terminals: true,
            display_mode: 1,
            display_text: None,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    /// Creates a simulated 3458A personality tuned for multi-meter `CAL? 72` / `U180` evaluation:
    /// - `hp3458a_ref` (or pad 22): Opt 002 reference grade (`+0.015 ppm/day`, `-0.11 ppm/°C`)
    /// - `hp3458a_good` (or pad 23): Healthy standard A3 (`-0.042 ppm/day`, `-0.24 ppm/°C`)
    /// - `hp3458a_sn18a` (or pad 24): Service Note 3458A-18A `U180` drift (`+0.68 ppm/day` > `0.43` limit, `+0.42 ppm` NPLC 1/100 charge-injection offset)
    /// - `hp3458a_tempco` (or pad 25): Elevated thermal sensitivity (`-0.16 ppm/day`, `-0.62 ppm/°C`)
    pub fn from_profile(seed: u64, profile: &str, pad: u8) -> Self {
        let mut s = Self::new(seed);
        let p = profile.to_ascii_lowercase();
        s.sim_hours_per_acal = 6.0;
        if p.contains("sn18") || p.contains("u180") || p.contains("drift") || pad == 24 {
            s.calnum = 67;
            s.calstr = "2023-05-19 BENCH C".to_string();
            s.firmware_rev = "8,2".to_string();
            s.internal_temp_base_c = 38.2;
            s.last_acal_temp_c = Some(38.2);
            s.last_acal_dcv_temp_c = Some(38.2);
            s.last_acal_ohms_temp_c = Some(38.2);
            s.last_acal_ac_temp_c = Some(38.2);
            s.cal_40k_ohm = 39_998.912_10;
            s.cal_7v_ref = 7.142_318_90;
            s.cal72_base = 0.996_892_30;
            s.cal72_active = 0.996_892_30;
            s.u180_drift_ppm_per_day = 0.68;
            s.tempco_ppm_per_c = -0.31;
            s.zero_noise_nplc100_ppm = 0.029;
            s.nplc1_aperture_offset_ppm = 0.42;
        } else if p.contains("tempco") || p.contains("warm") || pad == 25 {
            s.calnum = 51;
            s.calstr = "2024-02-10 BENCH D".to_string();
            s.internal_temp_base_c = 40.6;
            s.last_acal_temp_c = Some(40.6);
            s.last_acal_dcv_temp_c = Some(40.6);
            s.last_acal_ohms_temp_c = Some(40.6);
            s.last_acal_ac_temp_c = Some(40.6);
            s.cal_40k_ohm = 40_000.310_40;
            s.cal_7v_ref = 7.195_104_22;
            s.cal72_base = 0.997_340_88;
            s.cal72_active = 0.997_340_88;
            s.u180_drift_ppm_per_day = -0.15;
            s.tempco_ppm_per_c = -0.62;
            s.zero_noise_nplc100_ppm = 0.014;
            s.nplc1_aperture_offset_ppm = 0.09;
        } else if p.contains("good") || p.contains("unit2") || pad == 23 {
            s.calnum = 38;
            s.calstr = "2025-06-04 BENCH B".to_string();
            s.internal_temp_base_c = 36.8;
            s.last_acal_temp_c = Some(36.8);
            s.last_acal_dcv_temp_c = Some(36.8);
            s.last_acal_ohms_temp_c = Some(36.8);
            s.last_acal_ac_temp_c = Some(36.8);
            s.cal_40k_ohm = 40_000.118_50;
            s.cal_7v_ref = 7.163_892_11;
            s.cal72_base = 0.998_104_15;
            s.cal72_active = 0.998_104_15;
            s.u180_drift_ppm_per_day = -0.042;
            s.tempco_ppm_per_c = -0.24;
            s.zero_noise_nplc100_ppm = 0.010;
            s.nplc1_aperture_offset_ppm = -0.04;
        } else {
            s.calnum = 29;
            s.calstr = "2025-11-15 OPT002 REF".to_string();
            // HP 3458A OPT? only detects Option 001 extended memory ("0,0" or "1,0");
            // Option 002 (4 ppm/yr A9 reference) has no digital sense pin and never produces "0,002".
            s.opt_string = if p.contains("opt001") || p.contains("mem") {
                "1,0".to_string()
            } else {
                "0,0".to_string()
            };
            s.internal_temp_base_c = 34.9;
            s.last_acal_temp_c = Some(34.9);
            s.last_acal_dcv_temp_c = Some(34.9);
            s.last_acal_ohms_temp_c = Some(34.9);
            s.last_acal_ac_temp_c = Some(34.9);
            s.u180_drift_ppm_per_day = 0.015;
            s.tempco_ppm_per_c = -0.11;
            s.zero_noise_nplc100_ppm = 0.007;
            s.nplc1_aperture_offset_ppm = 0.02;
        }
        s
    }

    fn current_simulated_temp_c(&mut self, ambient_temp_c: f64) -> f64 {
        let ambient_delta = ambient_temp_c - 23.0;
        let diurnal = if self.sim_hours_per_acal > 0.0 {
            let phase = (self.sim_elapsed_hours / 24.0) * 2.0 * std::f64::consts::PI;
            1.35 * phase.sin() + 0.45 * (phase * 0.37).cos()
        } else {
            0.0
        };
        self.internal_temp_base_c + ambient_delta + diurnal + self.rng.gauss(0.0, 0.02)
    }

    /// Configures the simulated 3458A to match a cold power-on bench instrument (`03458-90014`):
    /// - `END OFF` (`END 0`): replies lack hardware `EOI` until `END ALWAYS` (`END 2` / `END ON`) is sent,
    /// - `OFORMAT ASCII` and `QFORMAT NORM` power-on defaults,
    /// - Free-running `TARM AUTO` + `TRIG AUTO` on `DCV` autorange with unread readings in the output buffer,
    /// - One conversion already mid-integration in the A/D that completes as `TARM HOLD` arrives.
    pub fn emulate_cold_power_on(&mut self) {
        self.active_function = "DCV".to_string();
        self.meter_range = 1000.0;
        self.nplc = 10.0;
        self.ndig = 7;
        self.end_mode = "OFF".to_string();
        self.tarm_mode = "AUTO".to_string();
        self.trig_mode = "AUTO".to_string();
        self.oformat = "ASCII".to_string();
        self.qformat = "NORM".to_string();
        self.strict_eoi_framing = true;
        self.tx_queue.clear();
        self.tx_queue
            .push_back(SimReply::MessageWithoutEoi("+1.000004500E+01".to_string()));
        self.tx_queue
            .push_back(SimReply::MessageWithoutEoi("+1.000004800E+01".to_string()));
        self.pending_inflight_reading = Some("+1.000005100E+01".to_string());
    }

    fn push_meter_reply(&mut self, msg: String) {
        let has_eoi = matches!(self.end_mode.as_str(), "ALWAYS" | "2" | "ON" | "1");
        if self.strict_eoi_framing && !has_eoi {
            self.tx_queue.push_back(SimReply::MessageWithoutEoi(msg));
        } else {
            self.tx_queue.push_back(SimReply::Message(msg));
        }
    }

    fn format_q(&self, prefix: &str, value: String) -> String {
        if self.qformat == "ALPHA" {
            format!("{prefix} {value}")
        } else {
            value
        }
    }

    pub fn stb_byte(&self) -> u8 {
        // HP 3458A Status Byte (`03458-90014`):
        // bit 4 (`0x10` = 16): Ready for Instructions (`1` when idle / ACAL finished)
        // bit 5 (`0x20` = 32): Error in queue (`ERR`)
        // bit 7 (`0x80` = 128): Data Available (`MAV`)
        let mut stb = 0x10u8;
        if !self.errors.is_empty() {
            stb |= 0x20 | 0x04;
        }
        if matches!(
            self.tx_queue.front(),
            Some(SimReply::Message(_) | SimReply::MessageWithoutEoi(_))
        ) {
            stb |= 0x80;
        }
        stb
    }

    fn clear_io(&mut self) {
        self.tx_queue.clear();
    }

    fn push_error(&mut self, code: i32, msg: &str) {
        self.errors.push_back((code, msg.to_string()));
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_command_chain(
        &mut self,
        full_cmd: &str,
        calibrator: &Sim5720AState,
        datron: &SimDatronState,
        fluke5440b: &Sim5440BState,
        fluke5450a: &Sim5450AState,
        ambient_temp_c: f64,
        drift_ppm_per_read: f64,
        outlier_every_n: Option<usize>,
        sense_leads_open: bool,
        external_shunt_ohms: Option<f64>,
    ) {
        for raw_sub in full_cmd.split(';') {
            let sub = raw_sub.trim();
            if !sub.is_empty() {
                self.handle_single_command(
                    sub,
                    calibrator,
                    datron,
                    fluke5440b,
                    fluke5450a,
                    ambient_temp_c,
                    drift_ppm_per_read,
                    outlier_every_n,
                    sense_leads_open,
                    external_shunt_ohms,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_single_command(
        &mut self,
        sub: &str,
        calibrator: &Sim5720AState,
        datron: &SimDatronState,
        fluke5440b: &Sim5440BState,
        fluke5450a: &Sim5450AState,
        ambient_temp_c: f64,
        drift_ppm_per_read: f64,
        outlier_every_n: Option<usize>,
        sense_leads_open: bool,
        external_shunt_ohms: Option<f64>,
    ) {
        let collapsed = sub.split_whitespace().collect::<Vec<_>>().join(" ");
        let (head_raw, arg_raw) = match collapsed.split_once(' ') {
            Some((h, a)) => (h, a.trim()),
            None => (collapsed.as_str(), ""),
        };
        let head = head_raw.to_uppercase();

        match head.as_str() {
            // --- HPL Trap: `*IDN?` is SCPI syntax error 103 + silent read timeout! ---
            "*IDN?" => {
                self.push_error(103, "SYNTAX -- *IDN?");
                self.tx_queue.push_back(SimReply::SilentTimeout);
            }
            "ID?" => {
                self.push_meter_reply("HP3458A".to_string());
            }
            "REV?" => {
                let s = self.format_q("REV", self.firmware_rev.clone());
                self.push_meter_reply(s);
            }
            "OPT?" => {
                let s = self.format_q("OPT", self.opt_string.clone());
                self.push_meter_reply(s);
            }
            "TEMP?" => {
                let t = self.current_simulated_temp_c(ambient_temp_c);
                let s = self.format_q("TEMP", format!("{t:.2}"));
                self.push_meter_reply(s);
            }
            "CALNUM?" => {
                let s = self.format_q("CALNUM", self.calnum.to_string());
                self.push_meter_reply(s);
            }
            "CALSTR?" => {
                let s = self.format_q("CALSTR", format!("\"{}\"", self.calstr));
                self.push_meter_reply(s);
            }
            "TERM?" => {
                let s = if self.front_terminals {
                    self.format_q("TERM", "1".to_string())
                } else {
                    self.format_q("TERM", "2".to_string())
                };
                self.push_meter_reply(s);
            }
            "ERR?" => {
                // HP 3458A ERR? (`03458-90014` p. 177) returns the decimal weighted sum of all set bits
                // in the 15-bit error register (bit 0 = hardware/AUXERR, bits 1..=14 = codes 101..=114)
                // and clears the error register.
                let mut mask: u16 = 0;
                for &(code, _) in &self.errors {
                    if (101..=114).contains(&code) {
                        mask |= 1u16 << (code - 100);
                    } else if code != 0 {
                        mask |= 1u16;
                    }
                }
                self.errors.retain(|(c, _)| *c >= 200);
                let s = self.format_q("ERR", mask.to_string());
                self.push_meter_reply(s);
            }
            "ERRSTR?" => {
                let (code, msg) = self
                    .errors
                    .pop_front()
                    .unwrap_or_else(|| (0, "NO ERROR".to_string()));
                let s = self.format_q("ERRSTR", format!("{code},\"{msg}\""));
                self.push_meter_reply(s);
            }
            "AUXERR?" => {
                let bits = self.auxerr_bits;
                self.auxerr_bits = 0;
                let s = self.format_q("AUXERR", bits.to_string());
                self.push_meter_reply(s);
            }
            "TEST" => {
                // Simulated HP 3458A full self-test completes cleanly with zero faults
            }
            "CAL?" => {
                let mut parts = arg_raw.split(',').map(str::trim);
                let first = parts.next().unwrap_or("");
                let sub_sel = parts.next().and_then(|s| s.parse::<u8>().ok()).unwrap_or(1);
                if let Ok(idx) = first.parse::<u16>() {
                    if idx == 2941 {
                        let s = self.format_q("CAL", "0".to_string());
                        self.push_meter_reply(s);
                    } else if (1..=253).contains(&idx) {
                        let val = match (idx, sub_sel) {
                            (1, 0) => 40_000.0,
                            (1, _) => self.cal_40k_ohm,
                            (2, 0) => 7.200_000_0,
                            (2, _) => self.cal_7v_ref,
                            (70, _) => self.cal72_active * 0.999_538_5,
                            (71, _) => self.cal72_active * 1.001_558_3,
                            (72, 0) => 1.0,
                            (72, _) => self.cal72_active,
                            (73, _) => self.cal72_active * 1.000_142_3,
                            (78, _) => {
                                let days = self.sim_elapsed_hours / 24.0;
                                1.003_348_0 * (1.0 + (0.008 * days) * 1e-6)
                            }
                            (79, _) => {
                                let days = self.sim_elapsed_hours / 24.0;
                                1.002_449_0 * (1.0 + (0.011 * days) * 1e-6)
                            }
                            (87, _) => {
                                let days = self.sim_elapsed_hours / 24.0;
                                1.003_349_2 * (1.0 + (0.007 * days) * 1e-6)
                            }
                            (97, _) => {
                                let days = self.sim_elapsed_hours / 24.0;
                                0.999_042_0 * (1.0 - (0.014 * days) * 1e-6)
                            }
                            (59, _) => self.internal_temp_base_c,
                            (175, _) => self
                                .last_acal_dcv_temp_c
                                .or(self.last_acal_temp_c)
                                .unwrap_or(self.internal_temp_base_c),
                            (176, _) => self
                                .last_acal_ohms_temp_c
                                .or(self.last_acal_temp_c)
                                .unwrap_or(self.internal_temp_base_c),
                            (177, _) => self
                                .last_acal_ac_temp_c
                                .or(self.last_acal_temp_c)
                                .unwrap_or(self.internal_temp_base_c),
                            (178..=180, _) => {
                                self.last_acal_temp_c.unwrap_or(self.internal_temp_base_c)
                            }
                            _ => {
                                let days = self.sim_elapsed_hours / 24.0;
                                let dt_c = self
                                    .last_acal_dcv_temp_c
                                    .or(self.last_acal_temp_c)
                                    .unwrap_or(self.internal_temp_base_c)
                                    - self.internal_temp_base_c;
                                let base = match idx {
                                    3..=58 => ((idx as f64) - 30.0) * 1.25e-7,
                                    60..=69 => ((idx as f64) - 64.0) * 2.10e-7,
                                    74..=96 => 1.0 + (((idx as f64) - 80.0) * 4.5e-5),
                                    98..=174 => 1.0 + (((idx as f64) - 120.0) * 2.2e-5),
                                    _ => 1.0 + ((idx as f64) * 1.37e-6),
                                };
                                let drift_factor = 1.0
                                    + ((0.004 * ((idx % 11) as f64 - 5.0)) * days - 0.03 * dt_c)
                                        * 1e-6;
                                if base.abs() < 1e-3 {
                                    base + (dt_c * 1.5e-9)
                                } else {
                                    base * drift_factor
                                }
                            }
                        };
                        let s = self.format_q("CAL", format!("{val:+.8E}"));
                        self.push_meter_reply(s);
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                        self.push_meter_reply("0".to_string());
                    }
                } else {
                    self.push_error(103, "SYNTAX -- CAL?");
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            }
            "MREAD" => {
                let addr_res = if let Some(hex) = arg_raw
                    .strip_prefix("0X")
                    .or_else(|| arg_raw.strip_prefix("0x"))
                    .or_else(|| arg_raw.strip_prefix('$'))
                {
                    u32::from_str_radix(hex.trim(), 16)
                } else {
                    arg_raw.parse::<u32>()
                };
                match addr_res {
                    Ok(addr) if (0x60000..=0x60FFF).contains(&addr) => {
                        // On 3458A 68000 hardware, U132 (DS1220Y) sits on the upper data bus (D8..D15),
                        // so the NVRAM byte is the high byte of each 16-bit word at even addresses.
                        let byte_idx = (((addr - 0x60000) / 2) & 0x7FF) as usize;
                        let nvram_byte: u16 = if let Some(ref img) = self.calram_u132 {
                            u16::from(img[byte_idx])
                        } else if byte_idx % 2 == 0 {
                            0x80u16
                                | (((byte_idx.wrapping_mul(73).wrapping_add(0x25)) & 0x7F) as u16)
                        } else {
                            ((byte_idx.wrapping_mul(73).wrapping_add(0x25)) & 0x7F) as u16
                        };
                        let signed_word = ((nvram_byte << 8) | 0x00FF) as i16;
                        self.push_meter_reply(signed_word.to_string());
                    }
                    Ok(_) => {
                        self.push_meter_reply("0".to_string());
                    }
                    Err(_) => {
                        self.push_error(103, "SYNTAX -- MREAD");
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                    }
                }
            }
            "MWRITE" => {
                if let Some((a_str, v_str)) = arg_raw.split_once(',') {
                    if let (Ok(addr), Ok(val_i32)) =
                        (a_str.trim().parse::<u32>(), v_str.trim().parse::<i32>())
                    {
                        let word = val_i32 as u16;
                        if (0x127200..0x127A00).contains(&addr) {
                            let idx = ((addr - 0x127200) / 2) as usize;
                            if idx < self.calram_staging.len() {
                                self.calram_staging[idx] = word;
                            }
                        } else if (0x12A000..0x12A080).contains(&addr) {
                            let idx = ((addr - 0x12A000) / 2) as usize;
                            if idx < self.calram_code.len() {
                                self.calram_code[idx] = word;
                            }
                        }
                    } else {
                        self.push_error(103, "SYNTAX -- MWRITE");
                    }
                } else {
                    self.push_error(103, "SYNTAX -- MWRITE");
                }
            }
            "JSR" => {
                // Emulate the 68000 CalRAM write routines installed at 0x12A000:
                // - Single-word write: TRAP #5 (0x4E45), MOVE.W #word,D2 (0x343C, word),
                //   MOVEA.L #physAddr,A0 (0x207C, hi, lo)
                // - Block write: TRAP #5 (0x4E45), MOVEA.L #staging,A3 (0x267C, hi, lo),
                //   MOVEA.L #calAddr,A0 (0x207C, hi, lo), ... MOVE.W #(count-1),D0 (0x303C, count-1)
                let img = self.calram_u132.get_or_insert_with(|| {
                    (0..2048usize)
                        .map(|byte_idx| {
                            if byte_idx % 2 == 0 {
                                0x80u8
                                    | (((byte_idx.wrapping_mul(73).wrapping_add(0x25)) & 0x7F)
                                        as u8)
                            } else {
                                ((byte_idx.wrapping_mul(73).wrapping_add(0x25)) & 0x7F) as u8
                            }
                        })
                        .collect()
                });
                if self.calram_code.len() >= 19 && self.calram_code[0] == 0x4E45 {
                    if self.calram_code[1] == 0x343C && self.calram_code[3] == 0x207C {
                        // Single-word write
                        let w = self.calram_code[2];
                        let phys = ((u32::from(self.calram_code[4])) << 16)
                            | u32::from(self.calram_code[5]);
                        if (0x60000..=0x60FFC).contains(&phys) {
                            let off = ((phys - 0x60000) / 2) as usize;
                            if off + 1 < img.len() {
                                img[off] = (w >> 8) as u8;
                                img[off + 1] = (w & 0xFF) as u8;
                            }
                        }
                    } else if self.calram_code[1] == 0x267C && self.calram_code[4] == 0x207C {
                        // Block write from Settings RAM staging area
                        let staging_addr = ((u32::from(self.calram_code[2])) << 16)
                            | u32::from(self.calram_code[3]);
                        let cal_addr = ((u32::from(self.calram_code[5])) << 16)
                            | u32::from(self.calram_code[6]);
                        // Locate MOVE.W #(count-1),D0 (0x303C)
                        if let Some(pos) = self.calram_code.iter().position(|&op| op == 0x303C) {
                            let count = usize::from(self.calram_code[pos + 1]) + 1;
                            if staging_addr >= 0x127200 && cal_addr >= 0x60000 {
                                let st_start = ((staging_addr - 0x127200) / 2) as usize;
                                let cal_start_byte = ((cal_addr - 0x60000) / 2) as usize;
                                for k in 0..count {
                                    if let Some(&w) = self.calram_staging.get(st_start + k) {
                                        let off = cal_start_byte + k * 2;
                                        if off + 1 < img.len() {
                                            img[off] = (w >> 8) as u8;
                                            img[off + 1] = (w & 0xFF) as u8;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "ACAL" => {
                let mut parts = arg_raw.splitn(2, ',');
                let kind_up = parts.next().unwrap_or("").trim().to_uppercase();
                let sec_opt = parts.next().map(str::trim).filter(|s| !s.is_empty());
                if let Some(code) = sec_opt {
                    if !code.chars().all(|c| c.is_ascii_alphanumeric()) {
                        self.push_error(106, "INVALID SECURITY CODE");
                        return;
                    }
                }
                if matches!(
                    kind_up.as_str(),
                    "" | "ALL" | "DCV" | "OHMS" | "AC" | "1" | "2" | "3" | "0" | "4"
                ) {
                    if self.sim_hours_per_acal > 0.0 {
                        self.sim_elapsed_hours += self.sim_hours_per_acal;
                    }
                    let acal_temp = self.current_simulated_temp_c(ambient_temp_c);
                    self.last_acal_temp_c = Some(acal_temp);
                    match kind_up.as_str() {
                        "" | "ALL" | "0" => {
                            self.last_acal_dcv_temp_c = Some(acal_temp);
                            self.last_acal_ohms_temp_c = Some(acal_temp);
                            self.last_acal_ac_temp_c = Some(acal_temp);
                        }
                        "DCV" | "1" => {
                            self.last_acal_dcv_temp_c = Some(acal_temp);
                        }
                        "OHMS" | "4" => {
                            self.last_acal_ohms_temp_c = Some(acal_temp);
                        }
                        "AC" | "2" | "3" => {
                            self.last_acal_ac_temp_c = Some(acal_temp);
                        }
                        _ => {}
                    }
                    // On real 3458A hardware, `CAL? 72` updates in CalRAM only when `ACAL DCV`
                    // (`1`) or `ACAL ALL` (`0` / bare `ACAL`) executes.
                    if matches!(kind_up.as_str(), "" | "ALL" | "DCV" | "0" | "1") {
                        let days = self.sim_elapsed_hours / 24.0;
                        let dt_c = acal_temp - self.internal_temp_base_c;
                        let acal_noise_ppm = self.rng.gauss(0.0, 0.025);
                        let total_ppm = self.u180_drift_ppm_per_day * days
                            + self.tempco_ppm_per_c * dt_c
                            + acal_noise_ppm;
                        self.cal72_active = self.cal72_base * (1.0 + total_ppm * 1e-6);
                    }
                } else {
                    self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                }
            }
            "DCV" | "ACV" | "DCI" | "ACI" | "OHM" | "OHMF" => {
                self.configure_mode_and_range(&head, arg_raw);
            }
            "FUNC?" => {
                let code = match self.active_function.as_str() {
                    "DCV" => 1,
                    "ACV" => 2,
                    "ACDCV" => 3,
                    "OHM" => 4,
                    "OHMF" => 5,
                    "DCI" => 6,
                    "ACI" => 7,
                    "ACDCI" => 8,
                    _ => 1,
                };
                let body = if self.qformat == "ALPHA" {
                    format!("{},{:.8E}", self.active_function, self.meter_range)
                } else {
                    format!("{code},{:.8E}", self.meter_range)
                };
                let s = self.format_q("FUNC", body);
                self.push_meter_reply(s);
            }
            "RANGE?" => {
                let s = self.format_q("RANGE", format!("{:.8E}", self.meter_range));
                self.push_meter_reply(s);
            }
            "FUNC" => {
                // Supports both `FUNC OHMF, 10000` and `FUNC OHMF OHM, 10000`.
                let (mode_part, rng_part) = match arg_raw.split_once(',') {
                    Some((m, r)) => (m.trim(), r.trim()),
                    None => (arg_raw.trim(), ""),
                };
                let mode_tok = mode_part
                    .split_whitespace()
                    .next()
                    .unwrap_or("DCV")
                    .to_uppercase();
                let mapped = match mode_tok.as_str() {
                    "DCV" | "ACV" | "DCI" | "ACI" | "OHM" | "OHMF" => mode_tok,
                    _ => {
                        self.push_error(103, "SYNTAX -- FUNC");
                        return;
                    }
                };
                self.configure_mode_and_range(&mapped, rng_part);
            }
            "NPLC" => {
                if let Ok(v) = arg_raw.parse::<f64>() {
                    if (0.0..=1000.0).contains(&v) {
                        self.nplc = v;
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                    }
                } else {
                    self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                }
            }
            "NPLC?" => {
                let s = self.format_q("NPLC", format!("{:.8E}", self.nplc));
                self.push_meter_reply(s);
            }
            "APER" => {
                if let Ok(v) = arg_raw.parse::<f64>() {
                    if (5.0e-7..=1.0).contains(&v) {
                        self.nplc = (v * 60.0).clamp(0.0001, 1000.0);
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                    }
                } else {
                    self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                }
            }
            "APER?" => {
                let aper_s = (self.nplc / 60.0).clamp(5.0e-7, 1.0);
                let s = self.format_q("APER", format!("{aper_s:.8E}"));
                self.push_meter_reply(s);
            }
            "NDIG" => {
                if let Ok(d) = arg_raw.parse::<i32>() {
                    if (3..=8).contains(&d) || d == 9 {
                        self.ndig = (d as u8).clamp(4, 9);
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                    }
                } else {
                    self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                }
            }
            "TARM" => {
                let mode = arg_raw
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .next()
                    .unwrap_or("")
                    .to_uppercase();
                match mode.as_str() {
                    "HOLD" | "AUTO" | "EXT" => {
                        if mode == "HOLD" {
                            if let Some(inflight) = self.pending_inflight_reading.take() {
                                self.push_meter_reply(inflight);
                            }
                        }
                        self.tarm_mode = mode;
                    }
                    "SGL" => {
                        self.tarm_mode = "HOLD".to_string();
                        let rdg = self.sample_terminal_reading(
                            calibrator,
                            datron,
                            fluke5440b,
                            fluke5450a,
                            drift_ppm_per_read,
                            outlier_every_n,
                            sense_leads_open,
                            external_shunt_ohms,
                        );
                        self.push_meter_reply(rdg);
                    }
                    _ => self.push_error(103, "SYNTAX -- TARM"),
                }
            }
            "TRIG" => {
                let mode = arg_raw.to_uppercase();
                if mode == "SGL" && self.tarm_mode != "HOLD" {
                    let rdg = self.sample_terminal_reading(
                        calibrator,
                        datron,
                        fluke5440b,
                        fluke5450a,
                        drift_ppm_per_read,
                        outlier_every_n,
                        sense_leads_open,
                        external_shunt_ohms,
                    );
                    self.push_meter_reply(rdg);
                } else {
                    self.trig_mode = mode;
                }
            }
            "OCOMP" => {
                let up = arg_raw.trim().to_uppercase();
                if matches!(up.as_str(), "ON" | "1") {
                    if self.meter_range > 105_000.0 {
                        self.ocomp = false;
                        self.push_error(106, "PARAMETER OUT OF RANGE -- OCOMP ON > 100 KOHM");
                    } else {
                        self.ocomp = true;
                    }
                } else if matches!(up.as_str(), "OFF" | "0") {
                    self.ocomp = false;
                } else {
                    self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                }
            }
            "OCOMP?" => {
                let v = if self.ocomp { "1" } else { "0" };
                let s = self.format_q("OCOMP", v.to_string());
                self.push_meter_reply(s);
            }
            "LFILTER" => {
                self.lfilter = matches!(arg_raw.to_uppercase().as_str(), "ON" | "1");
            }
            "END" => {
                let mode = arg_raw.trim().to_uppercase();
                self.end_mode = match mode.as_str() {
                    "ALWAYS" | "2" => "ALWAYS".to_string(),
                    "ON" | "1" | "GP-IB" => "ON".to_string(),
                    "OFF" | "0" | "" => "OFF".to_string(),
                    _ => {
                        self.push_error(105, "UNDEFINED PARAMETER RECEIVED");
                        self.end_mode.clone()
                    }
                };
            }
            "OFORMAT" => {
                let fmt = arg_raw.trim().to_uppercase();
                if !fmt.is_empty() {
                    self.oformat = fmt;
                }
            }
            "QFORMAT" => {
                let fmt = arg_raw.trim().to_uppercase();
                self.qformat = match fmt.as_str() {
                    "ALPHA" | "1" => "ALPHA".to_string(),
                    _ => "NORM".to_string(),
                };
            }
            "PRESET" => {
                self.active_function = "DCV".to_string();
                self.meter_range = 10.0;
                self.nplc = 1.0;
                self.ndig = 6;
                self.tarm_mode = "AUTO".to_string();
                self.trig_mode = "SYN".to_string();
                self.end_mode = "OFF".to_string();
                self.oformat = "ASCII".to_string();
                self.qformat = "NORM".to_string();
            }
            "RESET" => {
                self.active_function = "DCV".to_string();
                self.meter_range = 1000.0;
                self.nplc = 10.0;
                self.ndig = 7;
                self.tarm_mode = "AUTO".to_string();
                self.trig_mode = "AUTO".to_string();
                self.end_mode = "OFF".to_string();
                self.oformat = "ASCII".to_string();
                self.qformat = "NORM".to_string();
            }
            "CALSTR" => {
                let trimmed = arg_raw.trim();
                let msg = if let Some(rest) = trimmed.strip_prefix('\'') {
                    rest.split('\'').next().unwrap_or(rest)
                } else if let Some(rest) = trimmed.strip_prefix('"') {
                    rest.split('"').next().unwrap_or(rest)
                } else {
                    trimmed.split(',').next().unwrap_or(trimmed)
                };
                self.calstr = msg.chars().take(75).collect();
            }
            "SCAL" => {
                // HP 3458A high-frequency AC service calibration (`03458-90017` p. 32/76):
                // valid values: `1E5`, `10`, `1`, `.1` / `0.1`
                let first_tok = arg_raw.split(',').next().unwrap_or("").trim();
                if let Ok(v) = first_tok.parse::<f64>() {
                    let ok = v.is_finite()
                        && ((v - 1.0e5).abs() < 1e-6
                            || (v - 10.0).abs() < 1e-9
                            || (v - 1.0).abs() < 1e-9
                            || (v - 0.1).abs() < 1e-9);
                    if ok {
                        self.calnum = self.calnum.saturating_add(1);
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                    }
                } else {
                    self.push_error(103, "SYNTAX -- SCAL");
                }
            }
            "CAL" => {
                // HP 3458A external artifact adjustment (`CAL 0[,code]`, `CAL 10.0000[,code]`, `CAL 10E3[,code]`)
                let first_tok = arg_raw.split(',').next().unwrap_or("").trim();
                if let Ok(v) = first_tok.parse::<f64>() {
                    if v == 0.0 {
                        self.calnum = self.calnum.saturating_add(1);
                    } else if (9.5..=10.5).contains(&v) {
                        let ratio = v / 10.0;
                        self.cal_7v_ref *= ratio;
                        self.cal72_active = self.cal72_base;
                        self.calnum = self.calnum.saturating_add(1);
                    } else if (9_500.0..=10_500.0).contains(&v) {
                        let ratio = v / 10_000.0;
                        self.cal_40k_ohm *= ratio;
                        self.calnum = self.calnum.saturating_add(1);
                    } else {
                        self.push_error(106, "PARAMETER OUT OF RANGE");
                    }
                } else {
                    self.push_error(103, "SYNTAX -- CAL");
                }
            }
            "DISP" => {
                let first = arg_raw
                    .split([',', ' ', '\t'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                match first.as_str() {
                    "OFF" | "0" => {
                        self.display_mode = 0;
                        self.display_text = None;
                    }
                    "ON" | "1" | "" => {
                        self.display_mode = 1;
                        self.display_text = None;
                    }
                    "MSG" | "2" => {
                        self.display_mode = 2;
                        let msg = arg_raw
                            .split_once(',')
                            .map(|(_, rest)| {
                                rest.trim()
                                    .trim_matches('\'')
                                    .trim_matches('"')
                                    .chars()
                                    .take(16)
                                    .collect::<String>()
                            })
                            .filter(|s| !s.is_empty());
                        self.display_text = msg;
                    }
                    "CLR" | "3" => {
                        self.display_mode = 3;
                        self.display_text = None;
                    }
                    _ => {}
                }
            }
            "DISP?" => {
                self.push_meter_reply(self.display_mode.to_string());
            }
            "INBUF" | "MEM" | "NRDGS" | "ACBAND" | "SETACV" | "AZERO" | "FIXEDZ" | "DELAY"
            | "MATH" | "CSB" => {}
            _ => {
                self.push_error(103, &format!("SYNTAX -- {sub}"));
                if head.ends_with('?') {
                    self.tx_queue.push_back(SimReply::SilentTimeout);
                }
            }
        }
    }

    fn configure_mode_and_range(&mut self, mode: &str, range_arg: &str) {
        self.active_function = mode.to_string();
        let first_tok = range_arg.split(',').next().unwrap_or("").trim();
        if first_tok.is_empty() || first_tok.eq_ignore_ascii_case("AUTO") {
            self.meter_range = match mode {
                "OHM" | "OHMF" => 1.0e8,
                "DCI" | "ACI" => 1.0,
                _ => 1000.0,
            };
        } else if let Ok(v) = first_tok.parse::<f64>() {
            let v = v.abs();
            // Snap upward to standard 3458A full-scale decade ranges (0.1, 1, 10, 100, 1000, ...).
            let decades: &[f64] = match mode {
                "DCV" => &[0.1, 1.0, 10.0, 100.0, 1000.0],
                "ACV" => &[0.01, 0.1, 1.0, 10.0, 100.0, 1000.0],
                "DCI" => &[1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 0.1, 1.0],
                "ACI" => &[1e-4, 1e-3, 1e-2, 0.1, 1.0],
                _ => &[10.0, 100.0, 1e3, 10e3, 100e3, 1e6, 10e6, 100e3 * 1e3, 1e9],
            };
            let snapped = decades
                .iter()
                .copied()
                .find(|&fs| v <= fs * 1.05)
                .unwrap_or(v.max(1e-9));
            self.meter_range = snapped;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sample_terminal_reading(
        &mut self,
        calibrator: &Sim5720AState,
        datron: &SimDatronState,
        fluke5440b: &Sim5440BState,
        fluke5450a: &Sim5450AState,
        drift_ppm_per_read: f64,
        outlier_every_n: Option<usize>,
        sense_leads_open: bool,
        external_shunt_ohms: Option<f64>,
    ) -> String {
        const POS_OVERLOAD_STR: &str = "+1.00000000E+38";
        const NEG_OVERLOAD_STR: &str = "-1.00000000E+38";

        let f = self.active_function.as_str();

        if f == "OHMF" && sense_leads_open {
            return POS_OVERLOAD_STR.to_string();
        }

        // Couple active Fluke 5450A, Fluke 5440A/B, Datron 4708/4808 (`O1`), or Fluke 57xx (`OPER`) output into the 3458A.
        let active_source: Option<(f64, &'static str)> =
            if let Some(rv) = fluke5450a.terminal_output() {
                Some((rv, "OHM"))
            } else if let Some(v5440) = fluke5440b.terminal_output() {
                Some((v5440, "DCV"))
            } else if let Some(dv) = datron.terminal_output() {
                Some((dv, datron.active_function_code()))
            } else {
                calibrator
                    .terminal_output()
                    .map(|cv| (cv, calibrator.active_function()))
            };

        let Some((term_val, src_fn)) = active_source else {
            // Calibrator in STBY / O0 (open output relays / shorted DMM zero check): Ohms sees overload!
            if f == "OHM" || f == "OHMF" {
                return POS_OVERLOAD_STR.to_string();
            }
            let nplc_scale = (100.0 / self.nplc.max(0.01)).sqrt();
            let sigma_v = self.meter_range * (self.zero_noise_nplc100_ppm * 1e-6) * nplc_scale;
            let aperture_bias_v = if self.nplc <= 2.0 {
                self.meter_range * (self.nplc1_aperture_offset_ppm * 1e-6)
            } else if self.nplc <= 15.0 {
                self.meter_range * (self.nplc1_aperture_offset_ppm * 0.18 * 1e-6)
            } else {
                0.0
            };
            let open_noise = self.rng.gauss(aperture_bias_v, sigma_v.max(1.5e-8));
            return fmt_sci_c(open_noise, 9, true);
        };
        let raw_sig = match f {
            "DCV" => {
                if src_fn == "DCV" {
                    term_val
                } else if src_fn == "DCI" {
                    external_shunt_ohms.map_or(0.0, |r| term_val * r)
                } else {
                    0.0
                }
            }
            "ACV" => {
                if src_fn == "ACV" {
                    term_val.abs()
                } else if src_fn == "ACI" {
                    external_shunt_ohms.map_or(0.0, |r| term_val.abs() * r)
                } else {
                    0.0
                }
            }
            "DCI" => {
                if src_fn == "DCI" {
                    if term_val.abs() > 1.05 {
                        return if term_val < 0.0 {
                            NEG_OVERLOAD_STR.to_string()
                        } else {
                            POS_OVERLOAD_STR.to_string()
                        };
                    }
                    term_val
                } else {
                    0.0
                }
            }
            "ACI" => {
                if src_fn == "ACI" {
                    if term_val.abs() > 1.05 {
                        return POS_OVERLOAD_STR.to_string();
                    }
                    term_val.abs()
                } else {
                    0.0
                }
            }
            "OHM" | "OHMF" => {
                if src_fn == "OHM" {
                    term_val
                } else {
                    return POS_OVERLOAD_STR.to_string();
                }
            }
            _ => 0.0,
        };

        if raw_sig.abs() > 1.2 * self.meter_range {
            return if raw_sig < 0.0 {
                NEG_OVERLOAD_STR.to_string()
            } else {
                POS_OVERLOAD_STR.to_string()
            };
        }

        let read_idx = self.read_count;
        self.read_count += 1;

        let base_nplc100_ppm = match f {
            "DCV" => self.zero_noise_nplc100_ppm * 1.25,
            "OHM" | "OHMF" => self.zero_noise_nplc100_ppm * 2.0,
            "DCI" => self.zero_noise_nplc100_ppm * 3.0,
            "ACV" | "ACI" => 0.8,
            _ => self.zero_noise_nplc100_ppm * 1.5,
        };
        let sigma_ppm = if matches!(f, "ACV" | "ACI") {
            base_nplc100_ppm
        } else {
            base_nplc100_ppm * (100.0 / self.nplc.max(0.01)).sqrt()
        };
        let noise_ppm = self.rng.gauss(0.0, sigma_ppm);
        let drift_ppm = drift_ppm_per_read * (read_idx as f64);
        let outlier_ppm = match outlier_every_n {
            Some(n) if n > 0 && (read_idx + 1) % n == 0 => 25.0,
            _ => 0.0,
        };

        let total_ppm = noise_ppm + drift_ppm + outlier_ppm;
        let measured = if raw_sig.abs() > 0.0 {
            raw_sig * (1.0 + total_ppm * 1e-6)
        } else {
            self.rng.gauss(0.0, 1.0e-8)
        };

        fmt_sci_c(measured, 9, true)
    }
}

// ============================================================================
// 5. SimSession Implementing GpibSession
// ============================================================================

/// In-process `GpibSession` backed by `Arc<Mutex<SimBench>>` with `WriteGate` enforcement,
/// timeout/desync tracking, and live `BusMonitor` event streaming.
pub struct SimSession {
    target_name: String,
    endpoint: EndpointConfig,
    gate_mode: WriteGateMode,
    bench: Arc<Mutex<SimBench>>,
    pad: u8,
    monitor: Option<BusMonitor>,
    desync_suspected: bool,
}

impl SimSession {
    /// Constructs a simulated GPIB session (compatible with the 5-argument call in `hub.rs`).
    pub fn new(
        target_name: &str,
        endpoint: EndpointConfig,
        gate_mode: WriteGateMode,
        bench: Arc<Mutex<SimBench>>,
        pad: u8,
    ) -> Self {
        Self::with_monitor(target_name, endpoint, gate_mode, bench, pad, None)
    }

    /// Alias for an unmonitored simulated session.
    pub fn new_unmonitored(
        target_name: &str,
        endpoint: EndpointConfig,
        gate_mode: WriteGateMode,
        bench: Arc<Mutex<SimBench>>,
        pad: u8,
    ) -> Self {
        Self::with_monitor(target_name, endpoint, gate_mode, bench, pad, None)
    }

    /// Constructs a simulated GPIB session wired to a live `BusMonitor` (accepts `BusMonitor` or `Option<BusMonitor>`).
    pub fn with_monitor(
        target_name: &str,
        endpoint: EndpointConfig,
        gate_mode: WriteGateMode,
        bench: Arc<Mutex<SimBench>>,
        pad: u8,
        monitor: impl Into<Option<BusMonitor>>,
    ) -> Self {
        let sess = Self {
            target_name: target_name.to_string(),
            endpoint,
            gate_mode,
            bench,
            pad,
            monitor: monitor.into(),
            desync_suspected: false,
        };
        if sess.is_datron1271()
            || sess.is_datron1281()
            || sess.is_datron4950()
            || sess.is_fluke8508a()
        {
            // Datron 1271 / 1281 / 4950 / Fluke 8508A reference DMM simulator — no calibrator model override needed.
        } else if sess.is_keithley2001() {
            if let EndpointConfig::Simulated { ref profile, .. } = sess.endpoint {
                let up = profile.to_ascii_uppercase();
                let mut b = sess.bench.lock();
                if up.contains("AFW") || up.contains("_A") {
                    b.keithley2001.set_a_firmware();
                } else {
                    b.keithley2001.set_b_firmware_with_1801();
                }
            }
        } else if sess.is_keithley2002() {
            // Keithley Model 2002 8½-digit reference DMM simulator — no calibrator override needed.
        } else if sess.is_fluke5440b() {
            // Fluke 5440A/B Direct Voltage Calibrator simulator — no 57xx model override needed.
        } else if sess.is_fluke5450a() {
            // Fluke 5450A Resistance Calibrator simulator — no 57xx model override needed.
        } else if sess.is_datron() {
            if let EndpointConfig::Simulated { ref profile, .. } = sess.endpoint {
                let up = profile.to_uppercase();
                if up.contains("4200") {
                    sess.bench.lock().datron.set_model_4200a();
                } else if up.contains("4708") {
                    sess.bench.lock().datron.set_model_4708();
                } else {
                    sess.bench.lock().datron.set_model_4808();
                }
            }
        } else if !sess.is_meter() && !sess.is_5790a() {
            if let EndpointConfig::Simulated { ref profile, .. } = sess.endpoint {
                let up = profile.to_uppercase();
                if up.contains("5730") {
                    sess.bench.lock().calibrator.model = "5730A".to_string();
                } else if up.contains("5700") {
                    sess.bench.lock().calibrator.model = "5700A".to_string();
                } else if up.contains("5720") {
                    sess.bench.lock().calibrator.model = "5720A".to_string();
                }
            }
        }
        sess
    }

    /// Attaches or replaces the `BusMonitor` on an existing `SimSession`.
    pub fn set_monitor(&mut self, monitor: Option<BusMonitor>) {
        self.monitor = monitor;
    }

    fn is_fluke5440b(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("5440") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("5440")
    }

    fn is_fluke5450a(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("5450") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("5450")
    }

    fn is_datron1271(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("1271") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("1271")
    }

    fn is_datron1281(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("1281") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("1281")
    }

    fn is_datron4950(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("4950") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("4950")
    }

    fn is_fluke8508a(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("8508") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("8508")
    }

    fn is_keithley2001(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("2001") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("2001")
    }

    fn is_keithley2002(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("2002") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("2002")
    }

    fn is_hp34420a(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("34420") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("34420")
    }

    fn is_keithley182(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            let p = profile.to_ascii_uppercase();
            if p.contains("182") && !p.contains("2182") {
                return true;
            }
        }
        let t = self.target_name.to_ascii_uppercase();
        t.contains("182") && !t.contains("2182")
    }

    fn is_keithley2182(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_uppercase().contains("2182") {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("2182")
    }

    fn is_siglent_sdm3065x(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            let p = profile.to_ascii_uppercase();
            if p.contains("SDM3065") || p.contains("3065X") {
                return true;
            }
        }
        let t = self.target_name.to_ascii_uppercase();
        t.contains("SDM3065") || t.contains("3065X")
    }

    fn is_mil6010b(&self) -> bool {
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            let p = profile.to_ascii_uppercase();
            if p.contains("6010") || p.contains("DCC") {
                return true;
            }
        }
        let t = self.target_name.to_ascii_uppercase();
        t.contains("6010") || t.contains("DCC")
    }

    fn is_datron(&self) -> bool {
        if self.is_datron1271()
            || self.is_datron1281()
            || self.is_datron4950()
            || self.is_fluke8508a()
            || self.is_keithley2001()
            || self.is_keithley2002()
            || self.is_hp34420a()
            || self.is_keithley182()
            || self.is_keithley2182()
            || self.is_siglent_sdm3065x()
            || self.is_mil6010b()
        {
            return false;
        }
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            let p = profile.to_ascii_uppercase();
            if p.contains("4808")
                || p.contains("4708")
                || p.contains("4200")
                || p.contains("DATRON")
            {
                return true;
            }
        }
        self.target_name.to_ascii_uppercase().contains("4808")
            || self.target_name.to_ascii_uppercase().contains("4708")
            || self.target_name.to_ascii_uppercase().contains("4200")
            || self.target_name.to_ascii_uppercase().contains("DATRON")
    }

    fn is_5790a(&self) -> bool {
        if self.pad == 6 {
            return true;
        }
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            if profile.to_ascii_lowercase().contains("5790") {
                return true;
            }
        }
        false
    }

    fn is_meter(&self) -> bool {
        if self.is_datron()
            || self.is_datron1271()
            || self.is_datron1281()
            || self.is_datron4950()
            || self.is_fluke8508a()
            || self.is_keithley2001()
            || self.is_keithley2002()
            || self.is_hp34420a()
            || self.is_keithley182()
            || self.is_keithley2182()
            || self.is_siglent_sdm3065x()
            || self.is_mil6010b()
            || self.is_fluke5440b()
            || self.is_fluke5450a()
            || self.is_5790a()
        {
            return false;
        }
        if let EndpointConfig::Simulated { ref profile, .. } = self.endpoint {
            let p = profile.to_ascii_uppercase();
            if p.contains("3458") {
                return true;
            }
            if p.contains("5700") || p.contains("5720") || p.contains("5730") {
                return false;
            }
        }
        self.pad == 22
            || self.pad == 25
            || (self.pad != 4
                && self.pad != 9
                && self.pad != 16
                && self.target_name.to_uppercase().contains("3458"))
    }

    fn extra_meter_key(&self) -> Option<(String, String, u8)> {
        if !self.is_meter() {
            return None;
        }
        if let EndpointConfig::Simulated { ref profile, pad } = self.endpoint {
            let p = profile.trim();
            let pl = p.to_ascii_lowercase();
            let is_default_single = (pl == "3458a" || pl == "hp3458a") && (pad == 22 || pad == 25);
            if !is_default_single {
                return Some((format!("{pl}@{pad}"), p.to_string(), pad));
            }
        }
        None
    }

    fn emit(
        &self,
        direction: BusDirection,
        payload: String,
        eoi: bool,
        stb: Option<u8>,
        elapsed: Duration,
    ) {
        if let Some(ref mon) = self.monitor {
            mon.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: self.target_name.clone(),
                direction,
                payload,
                eoi,
                stb,
                elapsed_us: elapsed.as_micros() as u64,
            });
        }
    }
}

impl GpibSession for SimSession {
    fn target_name(&self) -> &str {
        &self.target_name
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        self.gate_mode
    }

    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.gate_mode = mode;
    }

    fn is_desync_suspected(&self) -> bool {
        self.desync_suspected
    }

    fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
        let start = Instant::now();
        if let Err(err) = check_gate(cmd, self.gate_mode) {
            self.emit(
                BusDirection::GateRefused,
                cmd.to_string(),
                false,
                None,
                start.elapsed(),
            );
            return Err(err);
        }

        {
            let mut b = self.bench.lock();
            if !b.fast_settle {
                std::thread::sleep(Duration::from_millis(2));
            }
            if self.is_meter() {
                if let Some((key, profile, pad)) = self.extra_meter_key() {
                    b.ensure_extra_meter(&key, &profile, pad);
                    let SimBench {
                        ambient_temp_c,
                        inject_linear_drift_ppm_per_read,
                        inject_outlier_every_n,
                        sense_leads_open,
                        external_shunt_ohms,
                        ref calibrator,
                        ref datron,
                        ref fluke5440b,
                        ref fluke5450a,
                        ref mut extra_meters,
                        ..
                    } = *b;
                    if let Some(m) = extra_meters.get_mut(&key) {
                        m.handle_command_chain(
                            cmd,
                            calibrator,
                            datron,
                            fluke5440b,
                            fluke5450a,
                            ambient_temp_c,
                            inject_linear_drift_ppm_per_read,
                            inject_outlier_every_n,
                            sense_leads_open,
                            external_shunt_ohms,
                        );
                    }
                } else {
                    let SimBench {
                        ambient_temp_c,
                        inject_linear_drift_ppm_per_read,
                        inject_outlier_every_n,
                        sense_leads_open,
                        external_shunt_ohms,
                        ref calibrator,
                        ref datron,
                        ref fluke5440b,
                        ref fluke5450a,
                        ref mut meter,
                        ..
                    } = *b;
                    meter.handle_command_chain(
                        cmd,
                        calibrator,
                        datron,
                        fluke5440b,
                        fluke5450a,
                        ambient_temp_c,
                        inject_linear_drift_ppm_per_read,
                        inject_outlier_every_n,
                        sense_leads_open,
                        external_shunt_ohms,
                    );
                }
            } else if self.is_datron1271() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.datron1271.process_commands(cmd, src_val, src_freq);
            } else if self.is_datron1281() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.datron1281.process_commands(cmd, src_val, src_freq);
            } else if self.is_datron4950() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.datron4950.process_commands(cmd, src_val, src_freq);
            } else if self.is_fluke8508a() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.fluke8508a.process_commands(cmd, src_val, src_freq);
            } else if self.is_keithley2001() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.keithley2001.process_commands(cmd, src_val, src_freq);
            } else if self.is_keithley2002() {
                let (src_val, src_freq) = if let Some(rv) = b.fluke5450a.terminal_output() {
                    (Some(rv), 0.0)
                } else if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.keithley2002.process_commands(cmd, src_val, src_freq);
            } else if self.is_hp34420a() {
                let src_val = b
                    .fluke5450a
                    .terminal_output()
                    .or_else(|| b.fluke5440b.terminal_output())
                    .or_else(|| b.calibrator.terminal_output())
                    .or_else(|| b.datron.terminal_output());
                b.hp34420a.process_commands(cmd, src_val);
            } else if self.is_keithley182() {
                let src_val = b
                    .fluke5440b
                    .terminal_output()
                    .or_else(|| b.calibrator.terminal_output())
                    .or_else(|| b.datron.terminal_output());
                b.keithley182.process_commands(cmd, src_val);
            } else if self.is_keithley2182() {
                let src_val = b
                    .fluke5440b
                    .terminal_output()
                    .or_else(|| b.calibrator.terminal_output())
                    .or_else(|| b.datron.terminal_output());
                b.keithley2182.process_commands(cmd, src_val);
            } else if self.is_siglent_sdm3065x() {
                let (src_val, src_freq) = if let Some(v5440) = b.fluke5440b.terminal_output() {
                    (Some(v5440), 0.0)
                } else if let Some(cv) = b.calibrator.terminal_output() {
                    (Some(cv), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    (Some(dv), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.siglent_sdm3065x.process_commands(cmd, src_val, src_freq);
            } else if self.is_mil6010b() {
                b.mil6010b.process_command(cmd);
            } else if self.is_fluke5440b() {
                b.fluke5440b.handle_command_chain(cmd);
            } else if self.is_fluke5450a() {
                b.fluke5450a.handle_command_chain(cmd);
            } else if self.is_datron() {
                b.datron.handle_command_chain(cmd);
            } else if self.is_5790a() {
                let (cal_out, cal_freq) = if let Some(cv) = b.calibrator.terminal_output() {
                    let is_dc = b.calibrator.freq_hz == 0.0;
                    let signed_cv = if is_dc { cv } else { cv.abs() };
                    let v = if b.calibrator.unit.eq_ignore_ascii_case("A") {
                        b.external_shunt_ohms.unwrap_or(0.5) * signed_cv
                    } else {
                        signed_cv
                    };
                    (Some(v), b.calibrator.freq_hz)
                } else if let Some(dv) = b.datron.terminal_output() {
                    let v = if b.datron.freq_hz == 0.0 {
                        dv
                    } else {
                        dv.abs()
                    };
                    (Some(v), b.datron.freq_hz)
                } else {
                    (None, 0.0)
                };
                b.fluke5790a.process_commands(cmd, cal_out, cal_freq);
            } else {
                b.calibrator.handle_command_chain(cmd);
            }
        }

        self.emit(
            BusDirection::Tx,
            cmd.to_string(),
            true,
            None,
            start.elapsed(),
        );
        Ok(())
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }

        let start = Instant::now();
        let next_reply = {
            let mut b = self.bench.lock();
            if self.is_meter() {
                if let Some((key, profile, pad)) = self.extra_meter_key() {
                    b.ensure_extra_meter(&key, &profile, pad);
                    b.extra_meters
                        .get_mut(&key)
                        .and_then(|m| m.tx_queue.pop_front())
                } else {
                    b.meter.tx_queue.pop_front()
                }
            } else if self.is_datron1271() {
                b.datron1271.tx_queue.pop_front()
            } else if self.is_datron1281() {
                b.datron1281.tx_queue.pop_front()
            } else if self.is_datron4950() {
                b.datron4950.tx_queue.pop_front()
            } else if self.is_fluke8508a() {
                b.fluke8508a.tx_queue.pop_front()
            } else if self.is_keithley2001() {
                b.keithley2001.tx_queue.pop_front()
            } else if self.is_keithley2002() {
                b.keithley2002.tx_queue.pop_front()
            } else if self.is_hp34420a() {
                b.hp34420a.tx_queue.pop_front()
            } else if self.is_keithley182() {
                b.keithley182.tx_queue.pop_front()
            } else if self.is_keithley2182() {
                b.keithley2182.tx_queue.pop_front()
            } else if self.is_siglent_sdm3065x() {
                b.siglent_sdm3065x.tx_queue.pop_front()
            } else if self.is_mil6010b() {
                b.mil6010b.next_reply()
            } else if self.is_fluke5440b() {
                b.fluke5440b.tx_queue.pop_front()
            } else if self.is_fluke5450a() {
                b.fluke5450a.tx_queue.pop_front()
            } else if self.is_datron() {
                b.datron.tx_queue.pop_front()
            } else if self.is_5790a() {
                b.fluke5790a.tx_queue.pop_front()
            } else {
                b.calibrator.tx_queue.pop_front()
            }
        };

        match next_reply {
            Some(SimReply::Message(msg)) => {
                self.emit(BusDirection::Rx, msg.clone(), true, None, start.elapsed());
                Ok(msg)
            }
            Some(SimReply::MessageWithoutEoi(raw)) => {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    format!("TIMEOUT (END OFF; no EOI on `{raw}`)"),
                    false,
                    None,
                    start.elapsed(),
                );
                Err(TransportError::Timeout(timeout))
            }
            Some(SimReply::SilentTimeout) | None => {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    "TIMEOUT".to_string(),
                    false,
                    None,
                    start.elapsed(),
                );
                Err(TransportError::Timeout(timeout))
            }
        }
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        let start = Instant::now();
        let stb = {
            let mut b = self.bench.lock();
            if self.is_meter() {
                if let Some((key, profile, pad)) = self.extra_meter_key() {
                    b.ensure_extra_meter(&key, &profile, pad);
                    b.extra_meters.get(&key).map(|m| m.stb_byte()).unwrap_or(0)
                } else {
                    b.meter.stb_byte()
                }
            } else if self.is_datron1271() {
                if b.datron1271.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_datron1281() {
                if b.datron1281.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_datron4950() {
                if b.datron4950.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_fluke8508a() {
                if b.fluke8508a.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_keithley2001() {
                if b.keithley2001.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_keithley2002() {
                if b.keithley2002.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_hp34420a() {
                if b.hp34420a.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_keithley182() {
                if b.keithley182.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_keithley2182() {
                if b.keithley2182.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_siglent_sdm3065x() {
                if b.siglent_sdm3065x.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else if self.is_mil6010b() {
                b.mil6010b.stb_byte()
            } else if self.is_fluke5440b() {
                b.fluke5440b.stb_byte()
            } else if self.is_fluke5450a() {
                b.fluke5450a.stb_byte()
            } else if self.is_datron() {
                b.datron.stb_byte()
            } else if self.is_5790a() {
                if b.fluke5790a.tx_queue.is_empty() {
                    0x80
                } else {
                    0x90
                }
            } else {
                b.calibrator.stb_byte()
            }
        };
        self.emit(
            BusDirection::Spoll,
            format!("0x{stb:02X}"),
            false,
            Some(stb),
            start.elapsed(),
        );
        Ok(stb)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        {
            let mut b = self.bench.lock();
            if self.is_meter() {
                if let Some((key, profile, pad)) = self.extra_meter_key() {
                    b.ensure_extra_meter(&key, &profile, pad);
                    if let Some(m) = b.extra_meters.get_mut(&key) {
                        m.clear_io();
                    }
                } else {
                    b.meter.clear_io();
                }
            } else if self.is_datron1271() {
                b.datron1271.tx_queue.clear();
            } else if self.is_datron1281() {
                b.datron1281.tx_queue.clear();
            } else if self.is_datron4950() {
                b.datron4950.tx_queue.clear();
            } else if self.is_fluke8508a() {
                b.fluke8508a.tx_queue.clear();
            } else if self.is_keithley2001() {
                b.keithley2001.tx_queue.clear();
            } else if self.is_keithley2002() {
                b.keithley2002.tx_queue.clear();
            } else if self.is_hp34420a() {
                b.hp34420a.tx_queue.clear();
            } else if self.is_keithley182() {
                b.keithley182.tx_queue.clear();
            } else if self.is_keithley2182() {
                b.keithley2182.tx_queue.clear();
            } else if self.is_siglent_sdm3065x() {
                b.siglent_sdm3065x.tx_queue.clear();
            } else if self.is_mil6010b() {
                b.mil6010b.tx_queue.clear();
                b.mil6010b.measuring = false;
                b.mil6010b.sample_counter = 0;
                b.mil6010b.pending_ratio = None;
            } else if self.is_fluke5440b() {
                b.fluke5440b.clear_io();
            } else if self.is_fluke5450a() {
                b.fluke5450a.clear_io();
            } else if self.is_datron() {
                b.datron.clear_io();
            } else if self.is_5790a() {
                b.fluke5790a.tx_queue.clear();
            } else {
                b.calibrator.clear_io();
            }
        }
        self.desync_suspected = false;
        self.emit(
            BusDirection::Clear,
            String::new(),
            false,
            None,
            start.elapsed(),
        );
        Ok(())
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        self.emit(
            BusDirection::Local,
            "GTL".to_string(),
            false,
            None,
            Duration::ZERO,
        );
        Ok(())
    }
}

pub struct SimKeithley2182State {
    pub channel: u8,
    pub range_ch1: f64,
    pub range_ch2: f64,
    pub rel_enabled_ch1: bool,
    pub rel_enabled_ch2: bool,
    pub rel_offset_ch1: f64,
    pub rel_offset_ch2: f64,
    pub last_raw_v: f64,
    pub cal_unlocked: bool,
    pub cal_count: u32,
    pub cal_date: String,
    pub cal_due_date: String,
    pub cal_data: String,
    pub(crate) tx_queue: VecDeque<SimReply>,
    pub rng: SimRng,
}

impl SimKeithley2182State {
    pub fn new(seed: u64) -> Self {
        Self {
            channel: 1,
            range_ch1: 10.0,
            range_ch2: 10.0,
            rel_enabled_ch1: false,
            rel_enabled_ch2: false,
            rel_offset_ch1: 0.0,
            rel_offset_ch2: 0.0,
            last_raw_v: 0.0,
            cal_unlocked: false,
            cal_count: 1,
            cal_date: "2026,01,15".to_string(),
            cal_due_date: "2027,01,15".to_string(),
            cal_data: "+1.000000E+00,+0.000000E+00,+1.000000E+00,+0.000000E+00".to_string(),
            tx_queue: VecDeque::new(),
            rng: SimRng::new(seed),
        }
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>) {
        for sub in cmd.split(';') {
            let s = sub.trim();
            if s.is_empty() {
                continue;
            }
            let up = s.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(
                    "KEITHLEY INSTRUMENTS INC.,MODEL 2182A,0000001,C05 /A02".to_string(),
                ));
            } else if up == "*TST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == ":SYST:ERR?" || up == "SYST:ERR?" {
                self.tx_queue
                    .push_back(SimReply::Message("0,\"No error\"".to_string()));
            } else if up == ":SENS:CHAN?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.channel.to_string()));
            } else if up.starts_with(":SENS:CHAN ") {
                if up.ends_with('2') {
                    self.channel = 2;
                } else {
                    self.channel = 1;
                }
            } else if up == ":SENS:VOLT:CHAN1:REF:ACQ" {
                self.rel_offset_ch1 = self.last_raw_v;
            } else if up == ":SENS:VOLT:CHAN2:REF:ACQ" {
                self.rel_offset_ch2 = self.last_raw_v;
            } else if up == ":SENS:VOLT:CHAN1:REF:STAT ON" {
                self.rel_enabled_ch1 = true;
            } else if up == ":SENS:VOLT:CHAN1:REF:STAT OFF" {
                self.rel_enabled_ch1 = false;
            } else if up == ":SENS:VOLT:CHAN2:REF:STAT ON" {
                self.rel_enabled_ch2 = true;
            } else if up == ":SENS:VOLT:CHAN2:REF:STAT OFF" {
                self.rel_enabled_ch2 = false;
            } else if up == ":SENS:VOLT:CHAN1:REF?" {
                self.tx_queue.push_back(SimReply::Message(fmt_sci_c(
                    self.rel_offset_ch1,
                    8,
                    false,
                )));
            } else if up == ":SENS:VOLT:CHAN2:REF?" {
                self.tx_queue.push_back(SimReply::Message(fmt_sci_c(
                    self.rel_offset_ch2,
                    8,
                    false,
                )));
            } else if up == ":READ?" || up == "READ?" || up == ":FETC?" || up == "FETC?" {
                let raw = source_val.unwrap_or(0.0) + self.rng.gauss(0.0, 2.0e-9);
                self.last_raw_v = raw;
                let val = if self.channel == 2 {
                    if self.rel_enabled_ch2 {
                        raw - self.rel_offset_ch2
                    } else {
                        raw
                    }
                } else if self.rel_enabled_ch1 {
                    raw - self.rel_offset_ch1
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, false)));
            } else if up == ":CAL:PROT:SWIT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.cal_unlocked { "1" } else { "0" }.to_string(),
                ));
            } else if up == ":CAL:PROT:COUNT?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_count.to_string()));
            } else if up == ":CAL:PROT:DATE?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_date.clone()));
            } else if up == ":CAL:PROT:NDUE?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_due_date.clone()));
            } else if up == ":CAL:PROT:DATA?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.cal_data.clone()));
            } else if up.starts_with(":CAL:PROT:INIT") {
                self.cal_unlocked = true;
            } else if let Some(rest) = s.strip_prefix(":CAL:PROT:DATE ") {
                self.cal_date = rest.trim().to_string();
            } else if let Some(rest) = s.strip_prefix(":CAL:PROT:NDUE ") {
                self.cal_due_date = rest.trim().to_string();
            } else if up == ":CAL:PROT:SAVE" {
                self.cal_count = self.cal_count.saturating_add(1);
            } else if up == ":CAL:PROT:LOCK" {
                self.cal_unlocked = false;
            }
        }
    }
}

pub struct SimKeithley182State {
    pub range_v: f64,
    pub rel_enabled: bool,
    pub rel_offset_v: f64,
    pub last_raw_v: f64,
    pub cal_constants: String,
    pub stored_message: String,
    pub error_word: String,
    pub(crate) tx_queue: VecDeque<SimReply>,
    pub rng: SimRng,
}

impl SimKeithley182State {
    pub fn new(seed: u64) -> Self {
        Self {
            range_v: 30.0,
            rel_enabled: false,
            rel_offset_v: 0.0,
            last_raw_v: 0.0,
            cal_constants: "CAL:R1=+1.000000,R2=+1.000000,R3=+1.000000,R4=+1.000000,R5=+1.000000"
                .to_string(),
            stored_message: "2026-01-15 SIM CAL".to_string(),
            error_word: "000000000000".to_string(),
            tx_queue: VecDeque::new(),
            rng: SimRng::new(seed),
        }
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>) {
        let trimmed = cmd.trim();
        let up = trimmed.to_ascii_uppercase();
        if up == "U0X" {
            self.tx_queue
                .push_back(SimReply::Message("182A020000000000000".to_string()));
        } else if up == "U1X" {
            let err = self.error_word.clone();
            self.error_word = "000000000000".to_string();
            self.tx_queue.push_back(SimReply::Message(err));
        } else if up == "U2X" {
            self.tx_queue
                .push_back(SimReply::Message("A02".to_string()));
        } else if up == "U11X" {
            self.tx_queue
                .push_back(SimReply::Message(self.cal_constants.clone()));
        } else if up == "U14X" {
            self.tx_queue
                .push_back(SimReply::Message(self.stored_message.clone()));
        } else if up == "X" {
            let raw = source_val.unwrap_or(0.0) + self.rng.gauss(0.0, 1.5e-9);
            self.last_raw_v = raw;
            let val = if self.rel_enabled {
                raw - self.rel_offset_v
            } else {
                raw
            };
            self.tx_queue.push_back(SimReply::Message(format!(
                "NDCV{}",
                fmt_sci_c(val, 6, true)
            )));
        } else {
            if up.contains("R1") {
                self.range_v = 3e-3;
            } else if up.contains("R2") {
                self.range_v = 30e-3;
            } else if up.contains("R3") {
                self.range_v = 300e-3;
            } else if up.contains("R4") {
                self.range_v = 3.0;
            } else if up.contains("R5") {
                self.range_v = 30.0;
            }
            if up.contains("Z1") {
                self.rel_enabled = true;
                self.rel_offset_v = self.last_raw_v;
            } else if up.contains("Z0") {
                self.rel_enabled = false;
                self.rel_offset_v = 0.0;
            }
        }
    }
}

pub struct SimHp34420aState {
    pub active_function: String,
    pub active_channel: String,
    pub null_enabled: bool,
    pub null_offset_si: f64,
    pub adjustment_secured: bool,
    pub adjustment_count: u32,
    pub adjustment_string: String,
    pub errors: VecDeque<(i32, String)>,
    pub(crate) tx_queue: VecDeque<SimReply>,
    pub rng: SimRng,
}

impl SimHp34420aState {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "VOLT:DC".to_string(),
            active_channel: "FRON1".to_string(),
            null_enabled: false,
            null_offset_si: 0.0,
            adjustment_secured: true,
            adjustment_count: 12,
            adjustment_string: "SIM FACTORY CAL".to_string(),
            errors: VecDeque::new(),
            tx_queue: VecDeque::new(),
            rng: SimRng::new(seed),
        }
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>) {
        for raw_sub in cmd.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(
                    "HEWLETT-PACKARD,34420A,US00034420,10-5-2".to_string(),
                ));
            } else if up == "*TST?" {
                self.tx_queue.push_back(SimReply::Message("+0".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "SYST:ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("+0,\"No error\"".to_string()));
                }
            } else if up == "SYST:VERS?" {
                self.tx_queue
                    .push_back(SimReply::Message("1994.0".to_string()));
            } else if up == "ROUT:TERM?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.active_channel.clone()));
            } else if let Some(ch) = up.strip_prefix("ROUT:TERM ") {
                self.active_channel = ch.trim().to_string();
            } else if up.starts_with("CONF:VOLT:DC:RAT") {
                self.active_function = "VOLT:DC:RAT".to_string();
            } else if up.starts_with("CONF:VOLT:DC:DIFF") {
                self.active_function = "VOLT:DC:DIFF".to_string();
            } else if up.starts_with("CONF:VOLT:DC") {
                self.active_function = "VOLT:DC".to_string();
                if up.contains("FRON2") {
                    self.active_channel = "FRON2".to_string();
                } else if up.contains("FRON1") {
                    self.active_channel = "FRON1".to_string();
                }
            } else if up.starts_with("CONF:FRES") {
                self.active_function = "FRES".to_string();
            } else if up.starts_with("CONF:RES") {
                self.active_function = "RES".to_string();
            } else if up == "CALC:STAT ON" || up == "CALC:STAT 1" {
                self.null_enabled = true;
            } else if up == "CALC:STAT OFF" || up == "CALC:STAT 0" {
                self.null_enabled = false;
            } else if up == "CALC:NULL:OFFS?" {
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(self.null_offset_si, 8, true)));
            } else if let Some(rest) = up.strip_prefix("CALC:NULL:OFFS ") {
                if let Ok(v) = rest.trim().parse::<f64>() {
                    self.null_offset_si = v;
                }
            } else if up == "CAL:SEC:STAT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.adjustment_secured { "1" } else { "0" }.to_string(),
                ));
            } else if up.starts_with("CAL:SEC:STAT OFF") {
                self.adjustment_secured = false;
            } else if up.starts_with("CAL:SEC:STAT ON") {
                self.adjustment_secured = true;
            } else if up == "CAL:COUN?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.adjustment_count.to_string()));
            } else if up == "CAL:STR?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.adjustment_string)));
            } else if let Some(rest) = sub.strip_prefix("CAL:STR ") {
                self.adjustment_string = rest.trim().trim_matches('"').to_string();
            } else if up == ":CAL?" || up == "CAL?" {
                if self.adjustment_secured {
                    self.errors
                        .push_back((705, "Cal aborted: instrument is secured".to_string()));
                    self.tx_queue.push_back(SimReply::Message("+1".to_string()));
                } else {
                    self.adjustment_count += 1;
                    self.tx_queue.push_back(SimReply::Message("+0".to_string()));
                }
            } else if up == "READ?" || up == "FETC?" {
                let raw = source_val.unwrap_or(0.0) + self.rng.gauss(0.0, 2.5e-9);
                let val = if self.null_enabled {
                    raw - self.null_offset_si
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            }
        }
    }
}

pub struct SimSiglentSdm3065xState {
    pub active_function: String,
    pub range_val: f64,
    pub nplc: f64,
    pub autozero: String,
    pub display_enabled: bool,
    pub null_enabled: bool,
    pub null_offset: f64,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimSiglentSdm3065xState {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "VOLT:DC".to_string(),
            range_val: 20.0,
            nplc: 10.0,
            autozero: "ON".to_string(),
            display_enabled: true,
            null_enabled: false,
            null_offset: 0.0,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>, source_freq_hz: f64) {
        for raw_sub in cmd.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(
                    "Siglent Technologies,SDM3065X,SDM36SIM000001,3.01.01.12R1".to_string(),
                ));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "*RST" {
                self.active_function = "VOLT:DC".to_string();
                self.range_val = 20.0;
                self.nplc = 10.0;
                self.autozero = "ON".to_string();
                self.display_enabled = true;
            } else if up == "SYST:ERR?" || up == ":SYST:ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("+0,\"No error\"".to_string()));
                }
            } else if up.starts_with("CONF:") {
                let rest = up.trim_start_matches("CONF:").trim();
                let mut parts = rest.split_whitespace();
                if let Some(func) = parts.next() {
                    self.active_function = func.to_string();
                }
                if let Some(r_tok) = parts.next() {
                    if let Ok(r) = r_tok.parse::<f64>() {
                        if r.is_finite() && r > 0.0 {
                            self.range_val = r;
                        }
                    }
                }
            } else if up.contains(":NPLC ") {
                if let Some(v) = up
                    .split_whitespace()
                    .last()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    self.nplc = v;
                }
            } else if up.starts_with("ZERO:AUTO ") {
                if let Some(tok) = up.split_whitespace().last() {
                    self.autozero = tok.to_string();
                }
            } else if up == "DISP OFF" || up == "DISP 0" {
                self.display_enabled = false;
            } else if up == "DISP ON" || up == "DISP 1" {
                self.display_enabled = true;
            } else if up.contains(":NULL:STAT ") {
                self.null_enabled = up.ends_with("ON") || up.ends_with('1');
            } else if up.ends_with(":NULL:STAT?") {
                self.tx_queue.push_back(SimReply::Message(
                    if self.null_enabled { "1" } else { "0" }.to_string(),
                ));
            } else if up.contains(":NULL:VAL ") {
                if let Some(v) = up
                    .split_whitespace()
                    .last()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    self.null_offset = v;
                }
            } else if up.ends_with(":NULL:VAL?") {
                self.tx_queue
                    .push_back(SimReply::Message(format!("{:+.8E}", self.null_offset)));
            } else if up == "READ?" || up == "FETC?" || up == "FETCH?" {
                let base = source_val.unwrap_or(0.0);
                let raw = if self.active_function.starts_with("VOLT:AC")
                    || self.active_function.starts_with("CURR:AC")
                {
                    let mag = if source_freq_hz > 0.0 {
                        base.abs()
                    } else {
                        0.0
                    };
                    mag * (1.0 + self.rng.gauss(0.0, 5e-5))
                } else {
                    let sigma = (self.range_val * 2e-6).max(base.abs() * 3e-6).max(1e-7);
                    base + self.rng.gauss(0.0, sigma)
                };
                let val = if self.null_enabled {
                    raw - self.null_offset
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(format!("{val:+.8E}")));
            }
        }
    }
}

pub struct SimKeithley2001State {
    pub firmware_main: String,
    pub firmware_disp: String,
    pub opt_string: String,
    pub active_function: String,
    pub range_val: f64,
    pub nplc: f64,
    pub preamp_1801_enabled: bool,
    pub preamp_1801_filter: String,
    pub rel_enabled: bool,
    pub rel_offset: f64,
    pub last_raw_val: f64,
    pub cal_unlocked: bool,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimKeithley2001State {
    pub fn new(seed: u64) -> Self {
        Self {
            firmware_main: "B17".to_string(),
            firmware_disp: "A02".to_string(),
            opt_string: "MEM2, 1801".to_string(),
            active_function: "VOLT:DC".to_string(),
            range_val: 20.0,
            nplc: 10.0,
            preamp_1801_enabled: false,
            preamp_1801_filter: "SLOW".to_string(),
            rel_enabled: false,
            rel_offset: 0.0,
            last_raw_val: 0.0,
            cal_unlocked: true,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn set_b_firmware_with_1801(&mut self) {
        self.firmware_main = "B17".to_string();
        self.opt_string = "MEM2, 1801".to_string();
    }

    pub fn set_a_firmware(&mut self) {
        self.firmware_main = "A10".to_string();
        self.opt_string = "MEM1, 0".to_string();
        self.preamp_1801_enabled = false;
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>, source_freq_hz: f64) {
        for raw_sub in cmd.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(format!(
                    "KEITHLEY INSTRUMENTS INC., MODEL 2001, SIM002001, {}/{}",
                    self.firmware_main, self.firmware_disp
                )));
            } else if up == "*OPT?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.opt_string.clone()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == ":SYST:ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if up == ":SYST:FRSW?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == ":SYST:LFR?" {
                self.tx_queue.push_back(SimReply::Message("60".to_string()));
            } else if up == ":SENS:FUNC?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.active_function)));
            } else if up == ":SENS:VOLT:DC:PRE:STAT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.preamp_1801_enabled { "1" } else { "0" }.to_string(),
                ));
            } else if up == ":CAL:PROT:SWIT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.cal_unlocked { "1" } else { "0" }.to_string(),
                ));
            } else if up == ":CAL:PROT:DATE?" {
                self.tx_queue
                    .push_back(SimReply::Message("2026,12,01".to_string()));
            } else if up == ":CAL:PROT:NDUE?" {
                self.tx_queue
                    .push_back(SimReply::Message("2027,12,01".to_string()));
            } else if up == ":CAL:PROT:COUN?" || up == ":CAL:PROT:COUNT?" {
                self.tx_queue.push_back(SimReply::Message("12".to_string()));
            } else if up == ":CAL:PROT:DATA?" {
                self.tx_queue.push_back(SimReply::Message(
                    "1.000000E+00,0.000000E+00,1.000000E+00".to_string(),
                ));
            } else if up == ":CAL:PROT:LOCK" {
                self.cal_unlocked = false;
            } else if up.starts_with(":SENS:FUNC ") {
                if let Some(arg) = up.strip_prefix(":SENS:FUNC ") {
                    self.active_function =
                        arg.trim().trim_matches('\'').trim_matches('"').to_string();
                }
            } else if up.contains(":PRE:STAT ") {
                if up.ends_with("ON") || up.ends_with('1') {
                    if self.firmware_main.starts_with('B') {
                        self.preamp_1801_enabled = true;
                    } else {
                        self.errors
                            .push_back((-113, "Undefined header (A-fw)".to_string()));
                    }
                } else {
                    self.preamp_1801_enabled = false;
                }
            } else if up.contains(":PRE:FILT ") {
                if let Some(tok) = up.split_whitespace().last() {
                    self.preamp_1801_filter = tok.to_string();
                }
            } else if up.ends_with(":REF:ACQ") {
                self.rel_offset = source_val.unwrap_or(self.last_raw_val);
            } else if up.contains(":REF:STAT ") {
                self.rel_enabled = up.ends_with("ON") || up.ends_with('1');
            } else if up.ends_with(":REF?") {
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(self.rel_offset, 8, true)));
            } else if up == ":READ?" || up == ":SENS:DATA:LAT?" || up == ":SENS:DATA:FRES?" {
                let base = source_val.unwrap_or(0.0);
                let raw = if self.active_function == "VOLT:AC" || self.active_function == "CURR:AC"
                {
                    let mag = if source_freq_hz > 0.0 {
                        base.abs()
                    } else {
                        0.0
                    };
                    mag * (1.0 + self.rng.gauss(0.0, 2e-5))
                } else if self.preamp_1801_enabled {
                    base + self.rng.gauss(0.0, 6e-10)
                } else {
                    base + self.rng.gauss(0.0, (base.abs() * 2e-6).max(5e-8))
                };
                self.last_raw_val = raw;
                let val = if self.rel_enabled {
                    raw - self.rel_offset
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            }
        }
    }
}

pub struct SimFluke8508aState {
    pub active_function: String,
    pub range_val: f64,
    pub resolution: u8,
    pub acv_hires: bool,
    pub acv_coupling: String,
    pub acv_filter: String,
    pub input_terminal: String,
    pub rear_ratio_ref: f64,
    pub guard_external: bool,
    pub sub_c_enabled: bool,
    pub sub_c_val: f64,
    pub last_raw_val: f64,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimFluke8508aState {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "DCV".to_string(),
            range_val: 20.0,
            resolution: 8,
            acv_hires: true,
            acv_coupling: "ACCP".to_string(),
            acv_filter: "FILT40".to_string(),
            input_terminal: "FRONT".to_string(),
            rear_ratio_ref: 10.0,
            guard_external: false,
            sub_c_enabled: false,
            sub_c_val: 0.0,
            last_raw_val: 0.0,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(
        &mut self,
        cmd_chain: &str,
        source_val: Option<f64>,
        source_freq_hz: f64,
    ) {
        for raw_sub in cmd_chain.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue
                    .push_back(SimReply::Message("FLUKE,8508A,SIM008508,2.04".to_string()));
            } else if up == "*OPT?" {
                self.tx_queue.push_back(SimReply::Message("01".to_string()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if up == "INPUT?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.input_terminal.clone()));
            } else if let Some(arg) = up.strip_prefix("INPUT ") {
                self.input_terminal = arg.trim().to_string();
            } else if up == "SUB_C ON" {
                self.sub_c_enabled = true;
            } else if up == "SUB_C OFF" {
                self.sub_c_enabled = false;
            } else if up == "C LAST_RDG" {
                self.sub_c_val = self.last_raw_val;
            } else if let Some(arg) = up.strip_prefix("C ") {
                if let Ok(v) = arg.trim().parse::<f64>() {
                    self.sub_c_val = v;
                }
            } else if up == "C?" {
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(self.sub_c_val, 8, true)));
            } else if up == "RDG?" || up == "X?" {
                let base = source_val.unwrap_or(0.0);
                let raw = if self.input_terminal == "OFF" {
                    0.0
                } else if self.input_terminal == "RATIO" {
                    let denom = if self.rear_ratio_ref.abs() > 1e-12 {
                        self.rear_ratio_ref
                    } else {
                        1.0
                    };
                    (base / denom) + self.rng.gauss(0.0, 2e-7)
                } else if self.active_function == "ACV" || self.active_function == "ACI" {
                    let mag = if source_freq_hz > 0.0 || self.acv_coupling == "DCCP" {
                        base.abs()
                    } else {
                        0.0
                    };
                    let noise = if self.acv_hires { 3e-6 } else { 1.5e-5 };
                    mag * (1.0 + self.rng.gauss(0.0, noise))
                } else {
                    let noise = match self.resolution {
                        8 => 3e-7,
                        7 => 1.0e-6,
                        _ => 4e-6,
                    };
                    base + self.rng.gauss(0.0, (base.abs() * noise).max(1e-8))
                };
                self.last_raw_val = raw;
                let val = if self.sub_c_enabled {
                    raw - self.sub_c_val
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            } else if up.starts_with("DCV")
                || up.starts_with("ACV")
                || up.starts_with("OHMS")
                || up.starts_with("TRUE_OHMS")
                || up.starts_with("HI_OHMS")
                || up.starts_with("LOI_OHMS")
                || up.starts_with("HV_OHMS")
                || up.starts_with("DCI")
                || up.starts_with("ACI")
                || up.starts_with("PRT")
            {
                let mut tokens = up
                    .split(|c: char| c == ',' || c.is_ascii_whitespace())
                    .filter(|s| !s.is_empty());
                if let Some(root) = tokens.next() {
                    self.active_function = root.to_string();
                }
                for tok in tokens {
                    if let Ok(r) = tok.parse::<f64>() {
                        if r > 0.0 {
                            self.range_val = r;
                        }
                    } else if let Some(d) =
                        tok.strip_prefix("RESL").and_then(|s| s.parse::<u8>().ok())
                    {
                        self.resolution = d;
                    } else if tok == "ACCP" || tok == "DCCP" {
                        self.acv_coupling = tok.to_string();
                    } else if tok.starts_with("FILT") && tok != "FILT_ON" && tok != "FILT_OFF" {
                        self.acv_filter = tok.to_string();
                    } else if tok == "EXT_GRD" {
                        self.guard_external = true;
                    } else if tok == "INT_GRD" {
                        self.guard_external = false;
                    }
                }
                self.acv_hires = self.active_function == "ACV" && self.resolution >= 6;
            }
        }
    }
}

pub struct SimDatron4950State {
    pub active_function: String,
    pub range_val: f64,
    pub resolution: u8,
    pub acv_hires: bool,
    pub acv_coupling: String,
    pub acv_filter: String,
    pub input_terminal: String,
    pub guard_external: bool,
    pub selfcorr_enabled: bool,
    pub cal_certified_enabled: bool,
    pub correction_mode: String,
    pub cert_ambient_c: u8,
    pub cert_date: String,
    pub base_date: String,
    pub clock_date: String,
    pub lead_serial: String,
    pub shunt_serial: String,
    pub lead_chse_count: u32,
    pub freq_cal_count: u32,
    pub cal_point_count: u32,
    pub nominal_target: Option<f64>,
    pub nominal_freq_hz: f64,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimDatron4950State {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "DCV".to_string(),
            range_val: 10.0,
            resolution: 8,
            acv_hires: true,
            acv_coupling: "ACCP".to_string(),
            acv_filter: "FILT40".to_string(),
            input_terminal: "FRONT".to_string(),
            guard_external: false,
            selfcorr_enabled: true,
            cal_certified_enabled: false,
            correction_mode: "CERTIFIED".to_string(),
            cert_ambient_c: 23,
            cert_date: "2026-DEC-15".to_string(),
            base_date: "1994-MAR-10".to_string(),
            clock_date: "2027-JAN-02".to_string(),
            lead_serial: "LEAD-001".to_string(),
            shunt_serial: "4953-001".to_string(),
            lead_chse_count: 0,
            freq_cal_count: 0,
            cal_point_count: 0,
            nominal_target: None,
            nominal_freq_hz: 300.0,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(
        &mut self,
        cmd_chain: &str,
        source_val: Option<f64>,
        source_freq_hz: f64,
    ) {
        for raw_sub in cmd_chain.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(
                    "WAVETEK,4950,SIM004950,V1.06".to_string(),
                ));
            } else if up == "*OPT?" {
                self.tx_queue
                    .push_back(SimReply::Message("10,20,30,40".to_string()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "ERR?" || up == "EXQ?" || up == "DDQ?" || up == "CMQ?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if up == "INPUT?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.input_terminal.clone()));
            } else if let Some(arg) = up.strip_prefix("INPUT ") {
                self.input_terminal = arg.trim().to_string();
            } else if up == "SELFCORR?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.selfcorr_enabled { "ON" } else { "OFF" }.to_string(),
                ));
            } else if up == "SELFCORR ON" {
                self.selfcorr_enabled = true;
            } else if up == "SELFCORR OFF" {
                self.selfcorr_enabled = false;
            } else if up == "ENBCAL CERTIFIED" {
                self.cal_certified_enabled = true;
                self.correction_mode = "CERTIFIED".to_string();
            } else if up.starts_with("ENBCAL ") {
                self.errors
                    .push_back((1009, "Passnumber entry error / BASE blocked".to_string()));
            } else if up == "EXIT" || up == "EXIT DATE" {
                if self.cal_certified_enabled {
                    if up == "EXIT DATE" {
                        self.cert_date = self.clock_date.clone();
                    }
                    self.cal_certified_enabled = false;
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                }
            } else if up == "CORRECTN CERTIFIED" {
                if self.cal_certified_enabled {
                    self.errors
                        .push_back((1035, "Cert selection invalid in cal mode".to_string()));
                } else {
                    self.correction_mode = "CERTIFIED".to_string();
                }
            } else if up == "CORRECTN BASE" {
                if self.cal_certified_enabled {
                    self.errors
                        .push_back((1034, "Base selection invalid in cal mode".to_string()));
                } else {
                    self.correction_mode = "BASE".to_string();
                }
            } else if up == "CERT_AMB?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("{}", self.cert_ambient_c)));
            } else if up == "CERT_AMB DEG20C" {
                if self.cal_certified_enabled {
                    self.cert_ambient_c = 20;
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                }
            } else if up == "CERT_AMB DEG23C" {
                if self.cal_certified_enabled {
                    self.cert_ambient_c = 23;
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                }
            } else if up == "DATE?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.clock_date)));
            } else if up == "DATE? CERTIFIED" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.cert_date)));
            } else if up == "DATE? BASE" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.base_date)));
            } else if let Some(arg) = sub
                .strip_prefix("DATE ")
                .or_else(|| sub.strip_prefix("date "))
            {
                if self.cal_certified_enabled {
                    let clean = arg.trim().trim_matches('"');
                    let date_part = clean.split_whitespace().next().unwrap_or(clean);
                    if !date_part.is_empty() {
                        self.clock_date = date_part.to_ascii_uppercase();
                    }
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                }
            } else if up == "TEMP?" {
                self.tx_queue
                    .push_back(SimReply::Message("+2.310E+01".to_string()));
            } else if up == "TEMP? CERTIFIED" {
                self.tx_queue
                    .push_back(SimReply::Message("+1.000E-01".to_string()));
            } else if up == "TEMP? BASE" {
                self.tx_queue
                    .push_back(SimReply::Message("-4.000E-01".to_string()));
            } else if up == "LEAD_NO?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.lead_serial)));
            } else if let Some(arg) = sub
                .strip_prefix("LEAD_NO ")
                .or_else(|| sub.strip_prefix("lead_no "))
            {
                self.lead_serial = arg.trim().trim_matches('"').to_string();
            } else if up == "SHUNT_NO?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.shunt_serial)));
            } else if let Some(arg) = sub
                .strip_prefix("SHUNT_NO ")
                .or_else(|| sub.strip_prefix("shunt_no "))
            {
                self.shunt_serial = arg.trim().trim_matches('"').to_string();
            } else if up == "CHSE? LEAD" {
                if self.cal_certified_enabled {
                    self.lead_chse_count += 1;
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors
                        .push_back((1020, "Lead cal needs CERT cal enabled".to_string()));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "NOMINAL?" {
                let v = self.nominal_target.unwrap_or(self.range_val);
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(v, 7, true)));
            } else if let Some(arg) = up.strip_prefix("NOMINAL ") {
                if let Ok(v) = arg.trim().parse::<f64>() {
                    self.nominal_target = Some(v);
                } else {
                    self.errors
                        .push_back((1007, "Invalid numeric data".to_string()));
                }
            } else if up == "NOM_FREQ?" {
                self.tx_queue.push_back(SimReply::Message(fmt_sci_c(
                    self.nominal_freq_hz,
                    7,
                    true,
                )));
            } else if let Some(arg) = up.strip_prefix("NOM_FREQ ") {
                if let Ok(hz) = arg.trim().parse::<f64>() {
                    self.nominal_freq_hz = hz;
                } else {
                    self.errors
                        .push_back((1007, "Invalid numeric data".to_string()));
                }
            } else if up == "CAL_FREQ?" || up.starts_with("CAL_FREQ? ") {
                if self.cal_certified_enabled {
                    let arg = up.strip_prefix("CAL_FREQ?").unwrap_or("").trim();
                    if arg.is_empty() {
                        self.freq_cal_count += 1;
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else if let Ok(hz) = arg.parse::<f64>() {
                        if (270.0..=330.0).contains(&hz) {
                            self.nominal_freq_hz = hz;
                            self.freq_cal_count += 1;
                            self.tx_queue.push_back(SimReply::Message("0".to_string()));
                        } else {
                            self.errors
                                .push_back((1013, "Data out of limit".to_string()));
                            self.tx_queue.push_back(SimReply::Message("1".to_string()));
                        }
                    } else {
                        self.errors
                            .push_back((1007, "Invalid numeric data".to_string()));
                        self.tx_queue.push_back(SimReply::Message("1".to_string()));
                    }
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "CAL?" || up.starts_with("CAL? ") {
                if self.cal_certified_enabled {
                    let arg = up.strip_prefix("CAL?").unwrap_or("").trim();
                    if arg.is_empty() {
                        self.cal_point_count += 1;
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else if let Ok(v) = arg.parse::<f64>() {
                        self.nominal_target = Some(v);
                        self.cal_point_count += 1;
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else {
                        self.errors
                            .push_back((1007, "Invalid numeric data".to_string()));
                        self.tx_queue.push_back(SimReply::Message("1".to_string()));
                    }
                } else {
                    self.errors
                        .push_back((1002, "Calibration disabled".to_string()));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "RDG?" || up == "X?" {
                let base = source_val.unwrap_or(0.0);
                let val = if self.input_terminal == "OFF" {
                    0.0
                } else if self.active_function == "ACV" || self.active_function == "ACI" {
                    let mag = if source_freq_hz > 0.0 || self.acv_coupling == "DCCP" {
                        base.abs()
                    } else {
                        0.0
                    };
                    let noise = if self.acv_hires { 3e-6 } else { 1.5e-5 };
                    mag * (1.0 + self.rng.gauss(0.0, noise))
                } else {
                    let noise = match self.resolution {
                        8 => 3e-7,
                        7 => 1.0e-6,
                        _ => 4e-6,
                    };
                    base + self.rng.gauss(0.0, (base.abs() * noise).max(1e-8))
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            } else if up.starts_with("DCV")
                || up.starts_with("ACV")
                || up.starts_with("OHMS")
                || up.starts_with("TRUE_OHMS")
                || up.starts_with("HI_OHMS")
                || up.starts_with("LOI_OHMS")
                || up.starts_with("HV_OHMS")
                || up.starts_with("DCI")
                || up.starts_with("ACI")
            {
                let mut tokens = up
                    .split(|c: char| c == ',' || c.is_ascii_whitespace())
                    .filter(|s| !s.is_empty());
                if let Some(root) = tokens.next() {
                    self.active_function = root.to_string();
                }
                for tok in tokens {
                    if let Ok(r) = tok.parse::<f64>() {
                        if r > 0.0 {
                            self.range_val = r;
                        }
                    } else if let Some(d) =
                        tok.strip_prefix("RESL").and_then(|s| s.parse::<u8>().ok())
                    {
                        self.resolution = d;
                    } else if tok == "ACCP" || tok == "DCCP" {
                        self.acv_coupling = tok.to_string();
                    } else if tok.starts_with("FILT") && tok != "FILT_ON" && tok != "FILT_OFF" {
                        self.acv_filter = tok.to_string();
                    } else if tok == "EXT_GRD" {
                        self.guard_external = true;
                    } else if tok == "INT_GRD" {
                        self.guard_external = false;
                    }
                }
                self.acv_hires = self.active_function == "ACV" && self.resolution >= 6;
            }
        }
    }
}

pub struct SimDatron1271State {
    pub active_function: String,
    pub range_val: f64,
    pub resolution: u8,
    pub acv_hires: bool,
    pub acv_coupling: String,
    pub acv_filter: String,
    pub input_terminal: String,
    pub guard_external: bool,
    pub selfcorr: bool,
    pub sub_c_enabled: bool,
    pub sub_c_val: f64,
    pub last_raw_val: f64,
    pub cal_enabled_scope: Option<String>,
    pub last_cal_value: Option<f64>,
    pub selfcal_count: u32,
    pub zero_count: u32,
    pub line_freq_hz: u8,
    pub special_chse_adc_count: u32,
    pub special_chse_dac_count: u32,
    pub special_chse_freq_count: u32,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimDatron1271State {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "DCV".to_string(),
            range_val: 10.0,
            resolution: 8,
            acv_hires: true,
            acv_coupling: "ACCP".to_string(),
            acv_filter: "FILT40".to_string(),
            input_terminal: "FRONT".to_string(),
            guard_external: false,
            selfcorr: true,
            sub_c_enabled: false,
            sub_c_val: 0.0,
            last_raw_val: 0.0,
            cal_enabled_scope: None,
            last_cal_value: None,
            selfcal_count: 0,
            zero_count: 0,
            line_freq_hz: 60,
            special_chse_adc_count: 0,
            special_chse_dac_count: 0,
            special_chse_freq_count: 0,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(
        &mut self,
        cmd_chain: &str,
        source_val: Option<f64>,
        source_freq_hz: f64,
    ) {
        for raw_sub in cmd_chain.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue
                    .push_back(SimReply::Message("DATRON,1271,SIM001271,V3.12".to_string()));
            } else if up == "*OPT?" {
                self.tx_queue
                    .push_back(SimReply::Message("1,1,1,1,0,0,0".to_string()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "EXQ?" || up == "DDQ?" || up == "ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if let Some(arg) = up.strip_prefix("INPUT ") {
                self.input_terminal = arg.trim().to_string();
            } else if let Some(arg) = up.strip_prefix("GUARD ") {
                self.guard_external = arg.trim() == "REM";
            } else if up == "SELFCORR?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.selfcorr { "ON" } else { "OFF" }.to_string(),
                ));
            } else if let Some(arg) = up.strip_prefix("SELFCORR ") {
                self.selfcorr = arg.trim() == "ON" || arg.trim() == "1";
            } else if up == "EXT_DUE?" {
                self.tx_queue
                    .push_back(SimReply::Message("\"12/28/27\"".to_string()));
            } else if let Some(arg) = up.strip_prefix("ENBCAL ") {
                let scope = arg.split(',').next().unwrap_or("").trim();
                if matches!(scope, "SELF" | "EXTNL" | "SPECIAL") {
                    self.cal_enabled_scope = Some(scope.to_string());
                } else {
                    self.errors
                        .push_back((102, format!("Invalid ENBCAL scope: {scope}")));
                }
            } else if up == "EXITCAL" || up.starts_with("EXITCAL ") {
                self.cal_enabled_scope = None;
            } else if up == "CLRMEM SELF" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    self.selfcal_count = 0;
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                }
            } else if up == "CHSE? ADC" || up == "CHSE? DAC" || up == "CHSE? FREQ" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    match up.as_str() {
                        "CHSE? ADC" => self.special_chse_adc_count += 1,
                        "CHSE? DAC" => self.special_chse_dac_count += 1,
                        _ => self.special_chse_freq_count += 1,
                    }
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "LINEF?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("{}", self.line_freq_hz)));
            } else if up == "LINEF 50" || up == "LINEF 60" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    self.line_freq_hz = if up == "LINEF 50" { 50 } else { 60 };
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                }
            } else if up == "SRCE_CAL?" {
                if self.cal_enabled_scope.as_deref() == Some("EXTNL") {
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        502,
                        "External cal not enabled (ENBCAL EXTNL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "*CAL?" {
                if self.cal_enabled_scope.as_deref() == Some("SELF") {
                    self.selfcal_count += 1;
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        501,
                        "Selfcal not enabled (ENBCAL SELF required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "CAL?" || up.starts_with("CAL? ") {
                if self.cal_enabled_scope.as_deref() == Some("EXTNL") {
                    let arg = up.strip_prefix("CAL?").unwrap_or("").trim();
                    if arg.is_empty() {
                        self.zero_count += 1;
                        self.last_cal_value = Some(0.0);
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else if let Ok(v) = arg.parse::<f64>() {
                        self.last_cal_value = Some(v);
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else {
                        self.errors
                            .push_back((104, format!("Invalid CAL? value: {arg}")));
                        self.tx_queue.push_back(SimReply::Message("1".to_string()));
                    }
                } else {
                    self.errors.push_back((
                        502,
                        "External cal not enabled (ENBCAL EXTNL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "SUB_C ON" {
                self.sub_c_enabled = true;
            } else if up == "SUB_C OFF" {
                self.sub_c_enabled = false;
            } else if up == "C LAST_RDG" {
                self.sub_c_val = self.last_raw_val;
            } else if let Some(arg) = up.strip_prefix("C ") {
                if let Ok(v) = arg.trim().parse::<f64>() {
                    self.sub_c_val = v;
                }
            } else if up == "C?" {
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(self.sub_c_val, 8, true)));
            } else if up == "X?" || up == "RDG?" {
                let base = source_val.unwrap_or(0.0);
                let raw = if self.input_terminal == "OFF" {
                    0.0
                } else if self.active_function == "ACV" || self.active_function == "ACI" {
                    let mag = if source_freq_hz > 0.0 || self.acv_coupling == "DCCP" {
                        base.abs()
                    } else {
                        0.0
                    };
                    let noise = if self.acv_hires { 4e-6 } else { 2.0e-5 };
                    mag * (1.0 + self.rng.gauss(0.0, noise))
                } else {
                    let noise = match self.resolution {
                        8 => 5e-7,
                        7 => 1.5e-6,
                        _ => 6e-6,
                    };
                    base + self.rng.gauss(0.0, (base.abs() * noise).max(1e-8))
                };
                self.last_raw_val = raw;
                let val = if self.sub_c_enabled {
                    raw - self.sub_c_val
                } else {
                    raw
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            } else if up.starts_with("DCV")
                || up.starts_with("ACV")
                || up.starts_with("OHMS")
                || up.starts_with("TRUE_OHMS")
                || up.starts_with("HI_OHMS")
                || up.starts_with("LOI_OHMS")
                || up.starts_with("HV_OHMS")
                || up.starts_with("DCI")
                || up.starts_with("ACI")
            {
                let mut tokens = up
                    .split(|c: char| c == ',' || c.is_ascii_whitespace())
                    .filter(|s| !s.is_empty());
                if let Some(root) = tokens.next() {
                    self.active_function = root.to_string();
                }
                for tok in tokens {
                    if let Ok(r) = tok.parse::<f64>() {
                        if r > 0.0 {
                            self.range_val = r;
                        }
                    } else if let Some(d) =
                        tok.strip_prefix("RESL").and_then(|s| s.parse::<u8>().ok())
                    {
                        self.resolution = d;
                    } else if tok == "ACCP" || tok == "DCCP" {
                        self.acv_coupling = tok.to_string();
                    } else if tok.starts_with("FILT") && tok != "FILT_ON" && tok != "FILT_OFF" {
                        self.acv_filter = tok.to_string();
                    } else if tok == "EXT_GRD" {
                        self.guard_external = true;
                    } else if tok == "INT_GRD" {
                        self.guard_external = false;
                    }
                }
                self.acv_hires = self.active_function == "ACV" && self.resolution >= 6;
            }
        }
    }
}

pub struct SimKeithley2002State {
    pub firmware_main: String,
    pub firmware_disp: String,
    pub opt_string: String,
    pub active_function: String,
    pub range_val: f64,
    pub nplc: f64,
    pub cal_unlocked: bool,
    pub low_level_cal_unlocked: bool,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimKeithley2002State {
    pub fn new(seed: u64) -> Self {
        Self {
            firmware_main: "A09".to_string(),
            firmware_disp: "A02".to_string(),
            opt_string: "MEM2, 0".to_string(),
            active_function: "VOLT:DC".to_string(),
            range_val: 20.0,
            nplc: 10.0,
            cal_unlocked: false,
            low_level_cal_unlocked: false,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(&mut self, cmd: &str, source_val: Option<f64>, source_freq_hz: f64) {
        for raw_sub in cmd.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue.push_back(SimReply::Message(format!(
                    "KEITHLEY INSTRUMENTS INC., MODEL 2002, SIM002002, {}/{}",
                    self.firmware_main, self.firmware_disp
                )));
            } else if up == "*OPT?" {
                self.tx_queue
                    .push_back(SimReply::Message(self.opt_string.clone()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == ":SYST:ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if up == ":SYST:FRSW?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == ":SYST:LFR?" {
                self.tx_queue.push_back(SimReply::Message("60".to_string()));
            } else if up == ":SENS:FUNC?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("\"{}\"", self.active_function)));
            } else if up == ":CAL:PROT:SWIT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.cal_unlocked { "1" } else { "0" }.to_string(),
                ));
            } else if up == ":CAL:PROT:LLEV:SWIT?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.low_level_cal_unlocked {
                        "1"
                    } else {
                        "0"
                    }
                    .to_string(),
                ));
            } else if up == ":CAL:PROT:DATE?" {
                self.tx_queue
                    .push_back(SimReply::Message("2026,12,01".to_string()));
            } else if up == ":CAL:PROT:NDUE?" {
                self.tx_queue
                    .push_back(SimReply::Message("2027,12,01".to_string()));
            } else if up == ":CAL:PROT:COUN?" || up == ":CAL:PROT:COUNT?" {
                self.tx_queue.push_back(SimReply::Message("12".to_string()));
            } else if up == ":CAL:PROT:DATA?" {
                self.tx_queue.push_back(SimReply::Message(
                    "1.00000000E+00,0.00000000E+00,1.00000000E+00".to_string(),
                ));
            } else if up == ":CAL:PROT:LOCK" {
                self.cal_unlocked = false;
            } else if up.starts_with(":SENS:FUNC ") {
                if let Some(arg) = up.strip_prefix(":SENS:FUNC ") {
                    self.active_function =
                        arg.trim().trim_matches('\'').trim_matches('"').to_string();
                }
            } else if up == ":READ?" || up == ":SENS:DATA:LAT?" || up == ":SENS:DATA:FRES?" {
                let base = source_val.unwrap_or(0.0);
                let val = if self.active_function == "VOLT:AC" || self.active_function == "CURR:AC"
                {
                    let mag = if source_freq_hz > 0.0 {
                        base.abs()
                    } else {
                        0.0
                    };
                    mag * (1.0 + self.rng.gauss(0.0, 1.5e-5))
                } else {
                    base + self.rng.gauss(0.0, (base.abs() * 3e-7).max(2e-8))
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 9, true)));
            }
        }
    }
}

pub struct SimDatron1281State {
    pub active_function: String,
    pub range_val: f64,
    pub resolution: u8,
    pub acv_hires: bool,
    pub acv_coupling: String,
    pub acv_filter: String,
    pub input_terminal: String,
    pub guard_external: bool,
    pub selfcorr: bool,
    pub cal_enabled_scope: Option<String>,
    pub last_cal_value: Option<f64>,
    pub selfcal_count: u32,
    pub zero_count: u32,
    pub line_freq_hz: u8,
    pub special_chse_adc_count: u32,
    pub special_chse_dac_count: u32,
    pub special_chse_freq_count: u32,
    pub errors: VecDeque<(i32, String)>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimDatron1281State {
    pub fn new(seed: u64) -> Self {
        Self {
            active_function: "DCV".to_string(),
            range_val: 10.0,
            resolution: 8,
            acv_hires: true,
            acv_coupling: "ACCP".to_string(),
            acv_filter: "FILT40".to_string(),
            input_terminal: "FRONT".to_string(),
            guard_external: false,
            selfcorr: true,
            cal_enabled_scope: None,
            last_cal_value: None,
            selfcal_count: 0,
            zero_count: 0,
            line_freq_hz: 60,
            special_chse_adc_count: 0,
            special_chse_dac_count: 0,
            special_chse_freq_count: 0,
            errors: VecDeque::new(),
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn process_commands(
        &mut self,
        cmd_chain: &str,
        source_val: Option<f64>,
        source_freq_hz: f64,
    ) {
        for raw_sub in cmd_chain.split(';') {
            let sub = raw_sub.trim();
            if sub.is_empty() {
                continue;
            }
            let up = sub.to_ascii_uppercase();
            if up == "*IDN?" {
                self.tx_queue
                    .push_back(SimReply::Message("DATRON,1281,SIM001281,V3.12".to_string()));
            } else if up == "*OPT?" {
                self.tx_queue
                    .push_back(SimReply::Message("1,1,1,1,0,0,0".to_string()));
            } else if up == "*TST?" || up == "CNFTST?" {
                self.tx_queue.push_back(SimReply::Message("0".to_string()));
            } else if up == "*OPC?" {
                self.tx_queue.push_back(SimReply::Message("1".to_string()));
            } else if up == "*CLS" {
                self.errors.clear();
            } else if up == "EXQ?" || up == "DDQ?" || up == "ERR?" {
                if let Some((code, msg)) = self.errors.pop_front() {
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                } else {
                    self.tx_queue
                        .push_back(SimReply::Message("0,\"No error\"".to_string()));
                }
            } else if let Some(arg) = up.strip_prefix("INPUT ") {
                self.input_terminal = arg.trim().to_string();
            } else if let Some(arg) = up.strip_prefix("GUARD ") {
                self.guard_external = arg.trim() == "REM";
            } else if up == "SELFCORR?" {
                self.tx_queue.push_back(SimReply::Message(
                    if self.selfcorr { "ON" } else { "OFF" }.to_string(),
                ));
            } else if let Some(arg) = up.strip_prefix("SELFCORR ") {
                self.selfcorr = arg.trim() == "ON" || arg.trim() == "1";
            } else if up == "EXT_DUE?" {
                self.tx_queue
                    .push_back(SimReply::Message("\"12/28/27\"".to_string()));
            } else if let Some(arg) = up.strip_prefix("ENBCAL ") {
                let scope = arg.split(',').next().unwrap_or("").trim();
                if matches!(scope, "SELF" | "EXTNL" | "SPECIAL") {
                    self.cal_enabled_scope = Some(scope.to_string());
                } else {
                    self.errors
                        .push_back((102, format!("Invalid ENBCAL scope: {scope}")));
                }
            } else if up == "EXITCAL" || up.starts_with("EXITCAL ") {
                self.cal_enabled_scope = None;
            } else if up == "CLRMEM SELF" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    self.selfcal_count = 0;
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                }
            } else if up == "CHSE? ADC" || up == "CHSE? DAC" || up == "CHSE? FREQ" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    match up.as_str() {
                        "CHSE? ADC" => self.special_chse_adc_count += 1,
                        "CHSE? DAC" => self.special_chse_dac_count += 1,
                        _ => self.special_chse_freq_count += 1,
                    }
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "LINEF?" {
                self.tx_queue
                    .push_back(SimReply::Message(format!("{}", self.line_freq_hz)));
            } else if up == "LINEF 50" || up == "LINEF 60" {
                if self.cal_enabled_scope.as_deref() == Some("SPECIAL") {
                    self.line_freq_hz = if up == "LINEF 50" { 50 } else { 60 };
                } else {
                    self.errors.push_back((
                        503,
                        "Special cal not enabled (ENBCAL SPECIAL required)".to_string(),
                    ));
                }
            } else if up == "SRCE_CAL?" {
                if self.cal_enabled_scope.as_deref() == Some("EXTNL") {
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        502,
                        "External cal not enabled (ENBCAL EXTNL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "*CAL?" {
                if self.cal_enabled_scope.as_deref() == Some("SELF") {
                    self.selfcal_count += 1;
                    self.tx_queue.push_back(SimReply::Message("0".to_string()));
                } else {
                    self.errors.push_back((
                        501,
                        "Selfcal not enabled (ENBCAL SELF required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "CAL?" || up.starts_with("CAL? ") {
                if self.cal_enabled_scope.as_deref() == Some("EXTNL") {
                    let arg = up.strip_prefix("CAL?").unwrap_or("").trim();
                    if arg.is_empty() {
                        self.zero_count += 1;
                        self.last_cal_value = Some(0.0);
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else if let Ok(v) = arg.parse::<f64>() {
                        self.last_cal_value = Some(v);
                        self.tx_queue.push_back(SimReply::Message("0".to_string()));
                    } else {
                        self.errors
                            .push_back((104, format!("Invalid CAL? value: {arg}")));
                        self.tx_queue.push_back(SimReply::Message("1".to_string()));
                    }
                } else {
                    self.errors.push_back((
                        502,
                        "External cal not enabled (ENBCAL EXTNL required)".to_string(),
                    ));
                    self.tx_queue.push_back(SimReply::Message("1".to_string()));
                }
            } else if up == "X?" || up == "RDG?" {
                let base = source_val.unwrap_or(0.0);
                let val = if self.input_terminal == "OFF" {
                    0.0
                } else if self.input_terminal == "DIV_B" {
                    // Simulated rear Ch A / Ch B ratio near 1.000000
                    1.0 + self.rng.gauss(0.0, 2e-7)
                } else if self.input_terminal == "SUB_B" {
                    self.rng.gauss(0.0, 2e-6)
                } else if self.input_terminal == "DEVTN" {
                    self.rng.gauss(0.0, 2e-7)
                } else if self.active_function == "ACV" || self.active_function == "ACI" {
                    let mag = if source_freq_hz > 0.0 || self.acv_coupling == "DCCP" {
                        base.abs()
                    } else {
                        0.0
                    };
                    let noise = if self.acv_hires { 3e-6 } else { 1.5e-5 };
                    mag * (1.0 + self.rng.gauss(0.0, noise))
                } else {
                    let noise = match self.resolution {
                        8 => 3e-7,
                        7 => 1e-6,
                        _ => 5e-6,
                    };
                    base + self.rng.gauss(0.0, (base.abs() * noise).max(1e-8))
                };
                self.tx_queue
                    .push_back(SimReply::Message(fmt_sci_c(val, 8, true)));
            } else if up.starts_with("DCV")
                || up.starts_with("ACV")
                || up.starts_with("OHMS")
                || up.starts_with("TRUE_OHMS")
                || up.starts_with("HI_OHMS")
                || up.starts_with("LOI_OHMS")
                || up.starts_with("HV_OHMS")
                || up.starts_with("DCI")
                || up.starts_with("ACI")
            {
                let mut tokens = up
                    .split(|c: char| c == ',' || c.is_ascii_whitespace())
                    .filter(|s| !s.is_empty());
                if let Some(root) = tokens.next() {
                    self.active_function = root.to_string();
                }
                for tok in tokens {
                    if let Ok(r) = tok.parse::<f64>() {
                        if r > 0.0 {
                            self.range_val = r;
                        }
                    } else if let Some(d) =
                        tok.strip_prefix("RESL").and_then(|s| s.parse::<u8>().ok())
                    {
                        self.resolution = d;
                    } else if tok == "ACCP" || tok == "DCCP" {
                        self.acv_coupling = tok.to_string();
                    } else if tok.starts_with("FILT") && tok != "FILT_ON" && tok != "FILT_OFF" {
                        self.acv_filter = tok.to_string();
                    } else if tok == "EXT_GRD" {
                        self.guard_external = true;
                    } else if tok == "INT_GRD" {
                        self.guard_external = false;
                    }
                }
                self.acv_hires = self.active_function == "ACV" && self.resolution >= 6;
            }
        }
    }
}

pub struct Sim5790AState {
    pub operate: bool,
    pub input: String,
    pub range_val: f64,
    pub locked: bool,
    pub extguard: bool,
    pub guard_needs_off_on_refresh: bool,
    pub dfilt: String,
    pub dfilt_restart: String,
    pub hires: bool,
    pub extrig: bool,
    pub ref_val: Option<f64>,
    pub dunit: String,
    pub errors: VecDeque<(u16, String)>,
    /// Number of upcoming measurement reads (`MEAS?` / `VAL?`) that fail with a transport timeout.
    pub inject_read_failures: usize,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl Default for Sim5790AState {
    fn default() -> Self {
        Self::new()
    }
}

impl Sim5790AState {
    pub fn new() -> Self {
        Self {
            operate: false,
            input: "INPUT2".to_string(),
            range_val: 1000.0,
            locked: false,
            extguard: false,
            guard_needs_off_on_refresh: false,
            dfilt: "MEDIUM".to_string(),
            dfilt_restart: "MEDIUM".to_string(),
            hires: false,
            extrig: false,
            ref_val: None,
            dunit: "PPM".to_string(),
            errors: VecDeque::new(),
            inject_read_failures: 0,
            tx_queue: VecDeque::new(),
        }
    }

    pub fn push_error(&mut self, code: u16, msg: impl Into<String>) {
        if self.errors.len() < 16 {
            self.errors.push_back((code, msg.into()));
        }
    }

    pub fn process_commands(&mut self, cmd: &str, cal_out: Option<f64>, cal_freq: f64) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        for sub in trimmed.split(';') {
            let part = sub.trim();
            if part.is_empty() {
                continue;
            }
            let uc = part.to_uppercase();
            let tokens: Vec<&str> = uc
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .collect();
            let base = tokens.first().copied().unwrap_or("");
            match base {
                "*IDN?" => self
                    .tx_queue
                    .push_back(SimReply::Message("FLUKE,5790A,7649820,1.7,1.2".to_string())),
                "*OPT?" => self
                    .tx_queue
                    .push_back(SimReply::Message("WBND".to_string())),
                "ISR?" => self.tx_queue.push_back(SimReply::Message("2".to_string())),
                "ERR?" => {
                    if let Some((code, msg)) = self.errors.pop_front() {
                        self.tx_queue
                            .push_back(SimReply::Message(format!("{code},\"{msg}\"")));
                    } else {
                        self.tx_queue
                            .push_back(SimReply::Message("0,\"No Error\"".to_string()));
                    }
                }
                "FAULT?" => self.tx_queue.push_back(SimReply::Message("0".to_string())),
                "EXPLAIN?" => self
                    .tx_queue
                    .push_back(SimReply::Message("\"No Error\"".to_string())),
                "INPUT" => {
                    if tokens.len() > 1 {
                        self.input = tokens[1].to_string();
                    }
                }
                "INPUT?" => self
                    .tx_queue
                    .push_back(SimReply::Message(self.input.clone())),
                "RANGE" => {
                    if tokens.len() > 1 {
                        if tokens[1] == "AUTO" {
                            self.locked = false;
                        } else if tokens[1] == "LOCK" {
                            self.locked = true;
                        } else {
                            let val_str = tokens[1];
                            let parsed_v = if let Some(s) = val_str.strip_suffix("MV") {
                                s.parse::<f64>().ok().map(|x| x * 1e-3)
                            } else if let Some(s) = val_str.strip_suffix("UV") {
                                s.parse::<f64>().ok().map(|x| x * 1e-6)
                            } else if let Some(s) = val_str.strip_suffix("KV") {
                                s.parse::<f64>().ok().map(|x| x * 1e3)
                            } else {
                                val_str.trim_end_matches('V').parse::<f64>().ok().map(|x| {
                                    match tokens.get(2).copied() {
                                        Some("MV") => x * 1e-3,
                                        Some("UV") => x * 1e-6,
                                        Some("KV") => x * 1e3,
                                        _ => x,
                                    }
                                })
                            };
                            if let Some(v) = parsed_v.filter(|v| v.is_finite() && *v > 0.0) {
                                const RANGES_5790: [f64; 13] = [
                                    0.0022, 0.007, 0.022, 0.07, 0.22, 0.7, 2.2, 7.0, 22.0, 70.0,
                                    220.0, 700.0, 1000.0,
                                ];
                                let snapped = RANGES_5790
                                    .iter()
                                    .copied()
                                    .find(|&r| v.abs() <= r * 1.01)
                                    .unwrap_or(1000.0);
                                let prev_range = self.range_val;
                                self.range_val = snapped;
                                self.locked = true;
                                // Operators Manual p. 4-11: transitioning from <= 220 V up into
                                // 700 V or 1000 V drops external guard until refreshed via
                                // `EXTGUARD OFF` followed by `EXTGUARD ON`.
                                if self.extguard
                                    && prev_range <= 220.0 * 1.02
                                    && snapped >= 700.0 * 0.98
                                {
                                    self.extguard = false;
                                    self.guard_needs_off_on_refresh = true;
                                }
                            }
                        }
                    }
                }
                "RANGE?" => {
                    let r = if self.locked { 0 } else { 1 };
                    self.tx_queue.push_back(SimReply::Message(format!(
                        "{:.6E},0.0,0.0,{r}",
                        self.range_val
                    )));
                }
                "WBAND" | "WIDEBAND" => {
                    // Option 03 Wideband AC Voltage output routing (`WBAND ON|OFF`)
                }
                "WBAND?" | "WIDEBAND?" => {
                    self.tx_queue
                        .push_back(SimReply::Message("OFF".to_string()));
                }
                "EXTGUARD" => {
                    if tokens.len() > 1 {
                        if tokens[1] == "OFF" || tokens[1] == "0" {
                            self.extguard = false;
                            self.guard_needs_off_on_refresh = false;
                        } else if (tokens[1] == "ON" || tokens[1] == "1")
                            && !self.guard_needs_off_on_refresh
                        {
                            self.extguard = true;
                        }
                    }
                }
                "EXTGUARD?" => self.tx_queue.push_back(SimReply::Message(
                    if self.extguard { "ON" } else { "OFF" }.to_string(),
                )),
                "DFILT" => {
                    if let Some(&mode) = tokens.get(1) {
                        if matches!(mode, "OFF" | "FAST" | "MEDIUM" | "SLOW") {
                            self.dfilt = mode.to_string();
                        } else {
                            self.push_error(1203, "Invalid DFILT Mode");
                        }
                    } else {
                        self.push_error(1201, "Invalid Number Of Parameters");
                    }
                    if let Some(&restart) = tokens.get(2) {
                        if matches!(restart, "FINE" | "MEDIUM" | "COARSE") {
                            self.dfilt_restart = restart.to_string();
                        } else {
                            self.push_error(1203, "Invalid DFILT Restart Threshold");
                        }
                    }
                    if tokens.len() > 3 {
                        self.push_error(1201, "Invalid Number Of Parameters");
                    }
                }
                "DFILT?" => self.tx_queue.push_back(SimReply::Message(format!(
                    "{},{}",
                    self.dfilt, self.dfilt_restart
                ))),
                "HIRES" => {
                    if tokens.len() > 1 {
                        self.hires = tokens[1] == "ON" || tokens[1] == "1";
                    }
                }
                "HIRES?" => self.tx_queue.push_back(SimReply::Message(
                    if self.hires { "ON" } else { "OFF" }.to_string(),
                )),
                "EXTRIG" => {
                    if tokens.len() > 1 {
                        self.extrig = tokens[1] == "ON" || tokens[1] == "1";
                    }
                }
                "EXTRIG?" => self.tx_queue.push_back(SimReply::Message(
                    if self.extrig { "ON" } else { "OFF" }.to_string(),
                )),
                "*OPC?" => self.tx_queue.push_back(SimReply::Message("1".to_string())),
                "MEAS?" | "VAL?" => {
                    if self.inject_read_failures > 0 {
                        self.inject_read_failures -= 1;
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                        continue;
                    }
                    const MIN_MEASURABLE_V: f64 = 600e-6;
                    let (v, f, st) = match cal_out {
                        None => (0.0, 0.0, 7u8),
                        Some(v_in) => {
                            let abs_v = v_in.abs();
                            if self.input.eq_ignore_ascii_case("WBND") && cal_freq == 0.0 {
                                // Wideband input is AC-only (10 Hz..30 MHz): DC triggers status 1 (freq underrange)
                                (0.0, 0.0, 1)
                            } else if abs_v < MIN_MEASURABLE_V {
                                // Inputs below the 600 µV thermal RMS floor return status 5 (Value Underrange)
                                (v_in, cal_freq, 5)
                            } else if self.locked && abs_v > self.range_val * 1.05 {
                                (v_in, cal_freq, 6)
                            } else {
                                let v_meas = if cal_freq == 0.0 { v_in } else { abs_v };
                                (v_meas, cal_freq, 0)
                            }
                        }
                    };
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{v:+.6E},{f:+.6E},{st}")));
                }
                "TRIG" | "*TRG" => {}
                "UNCERT?" => {
                    // Per Fluke 5790A Remote Programmer's Guide PN 893375: UNCERT? returns 0 on DC (0 Hz)
                    // and on SHUNT; callers query CAL_SPEC? <input>,<val>,<freq> as fallback.
                    let uncert_ppm = if cal_freq == 0.0
                        || self.input.eq_ignore_ascii_case("SHUNT")
                        || cal_out.map(|v| v.abs() < 600e-6).unwrap_or(true)
                    {
                        0.0
                    } else {
                        24.0
                    };
                    let msg = if uncert_ppm == 0.0 {
                        "0,PPM,365".to_string()
                    } else {
                        format!("{uncert_ppm:.4E},PPM,365")
                    };
                    self.tx_queue.push_back(SimReply::Message(msg));
                }
                "CAL_SPEC?" => {
                    let inp = tokens.get(1).copied().unwrap_or("INPUT2");
                    let val_abs = tokens
                        .get(2)
                        .and_then(|s| s.parse::<f64>().ok())
                        .unwrap_or(10.0)
                        .abs();
                    let freq = tokens
                        .get(3)
                        .and_then(|s| s.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    let spec_ppm = if inp == "SHUNT" || val_abs < 600e-6 {
                        0.0
                    } else if (0.6..=22.5).contains(&val_abs) && freq <= 20_000.0 {
                        18.0
                    } else {
                        24.0
                    };
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{spec_ppm:.4E}")));
                }
                "REFSET" => self.ref_val = cal_out,
                "REFCLR" => self.ref_val = None,
                "DUNIT" => {
                    if tokens.len() > 1 {
                        self.dunit = tokens[1].to_string();
                    }
                }
                "DELTA?" => {
                    let v = cal_out.unwrap_or(0.0);
                    let ref_v = self.ref_val.unwrap_or(0.0);
                    let d = if ref_v != 0.0 {
                        (v - ref_v) / ref_v * 1e6
                    } else {
                        0.0
                    };
                    self.tx_queue
                        .push_back(SimReply::Message(format!("{d:+.6E},{0}", self.dunit)));
                }
                "*TST?" => self.tx_queue.push_back(SimReply::Message("0".to_string())),
                "ABORT" => {}
                "DIAG" => {}
                "DIAGFLT" => {}
                "DIAGFLT?" => self
                    .tx_queue
                    .push_back(SimReply::Message("CONT".to_string())),
                "CAL_DATE?" => {
                    // 5790A p. 6-16 / 5790B p. 6-29: requires two parameters (<type>, <set>).
                    if tokens.len() < 3 {
                        self.push_error(1201, "Invalid Number Of Parameters");
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                    } else {
                        self.tx_queue
                            .push_back(SimReply::Message("011526".to_string()));
                    }
                }
                "CAL_RPT?" => {
                    let arg = tokens.get(1).copied().unwrap_or("");
                    if !matches!(arg, "ACTIVE" | "STORED" | "CONSTS") {
                        self.push_error(1201, "Invalid Number Of Parameters");
                        self.tx_queue.push_back(SimReply::SilentTimeout);
                        continue;
                    }
                    let body = match arg {
                        "CONSTS" => concat!(
                            "    JOHN FLUKE MFG. CO., INC.                    5790 CALIBRATION REPORT\n\n",
                            "    Calibration Constant List\n\n",
                            "    Printed on 1/15/26 at 12:00:00\n",
                            "    Serial Number:      0000001\n",
                            "    Report String:      5790A\n",
                            "    Software Versions:  Main: 1.7       Inguard: 1.2\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                      CALIBRATION DATES AND TEMPERATURES\n\n",
                            "    CAL TYPE          ACTIVE DATE AND TEMPERATURE   STORED DATE OLD DATE\n",
                            "    Zero          :  12/14/26 10:00:00 @ 23.0 degC     12/14/26  1/15/26\n",
                            "    Main Periodic :   1/15/26 09:00:00 @ 23.0 degC      1/15/26  1/15/25\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                     CALIBRATION CONSTANT NAMES AND VALUES\n\n",
                            "    CONSTANT   NAME             ACTIVE        STORED        OLD\n",
                            "    DAC gain   DAC_G        =   3.000000e+03  3.000000e+03  3.000000e+03\n",
                            "                           2.2 mV RANGE\n",
                            "    CONSTANT   NAME             ACTIVE        STORED        OLD\n",
                            "   True Gain   DI_2_2MV     =   5.000000e+03  5.000000e+03  4.999500e+03\n",
                            "---------------------------- END OF REPORT -----------------------------"
                        ),
                        "STORED" => concat!(
                            "    JOHN FLUKE MFG. CO., INC.                    5790 CALIBRATION REPORT\n\n",
                            "    Calibration Shifts -- STORED vs. OLD Constants\n\n",
                            "    Printed on 1/15/26 at 12:00:00\n",
                            "    Serial Number:      0000001\n",
                            "    Report String:      5790A\n",
                            "    Software Versions:  Main: 1.7       Inguard: 1.2\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                      CALIBRATION DATES AND TEMPERATURES\n\n",
                            "    CAL TYPE          ACTIVE DATE AND TEMPERATURE   STORED DATE OLD DATE\n",
                            "    Zero          :  12/14/26 10:00:00 @ 23.0 degC     12/14/26  1/15/26\n",
                            "    Main Periodic :   1/15/26 09:00:00 @ 23.0 degC      1/15/26  1/15/25\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                             MEASUREMENT SHIFTS\n\n",
                            "                                  2.2 mV RANGE\n",
                            "                         DC Cal: INPUT1  AC Cal: INPUT1\n\n",
                            "            FREQUENCY     STORED vs OLD     90 DAY ABS SPEC  % OF SPEC\n",
                            "   ***           + DC         +12.0 ppm              (No Spec)\n",
                            "              1.0 kHz         +10.5 ppm          1010.9 ppm     +1.0 %\n",
                            "   ***        1.0 MHz         +25.0 ppm          5927.3 ppm     +0.4 %\n",
                            "---------------------------- END OF REPORT -----------------------------"
                        ),
                        _ => concat!(
                            "    JOHN FLUKE MFG. CO., INC.                    5790 CALIBRATION REPORT\n\n",
                            "    Calibration Shifts -- ACTIVE vs. STORED Constants\n\n",
                            "    Printed on 1/15/26 at 12:00:00\n",
                            "    Serial Number:      0000001\n",
                            "    Report String:      5790A\n",
                            "    Software Versions:  Main: 1.7       Inguard: 1.2\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                      CALIBRATION DATES AND TEMPERATURES\n\n",
                            "    CAL TYPE          ACTIVE DATE AND TEMPERATURE   STORED DATE OLD DATE\n",
                            "    Zero          :  12/14/26 10:00:00 @ 23.0 degC     12/14/26  1/15/26\n",
                            "    Main Periodic :   1/15/26 09:00:00 @ 23.0 degC      1/15/26  1/15/25\n\n",
                            "------------------------------------------------------------------------\n\n",
                            "                             MEASUREMENT SHIFTS\n\n",
                            "                                  2.2 mV RANGE\n",
                            "                         DC Cal: INPUT1  AC Cal: INPUT1\n\n",
                            "            FREQUENCY  ACTIVE vs STORED     90 DAY ABS SPEC  % OF SPEC\n",
                            "   ***           + DC          +0.0 ppm              (No Spec)\n",
                            "              1.0 kHz          +0.0 ppm          1010.9 ppm     +0.0 %\n",
                            "---------------------------- END OF REPORT -----------------------------"
                        ),
                    };
                    self.tx_queue.push_back(SimReply::Message(body.to_string()));
                }
                "CAL_ZERO" => {}
                "*CLS" | "*WAI" | "*OPC" => {}
                "*RST" => {
                    self.input = "INPUT2".to_string();
                    self.range_val = 1000.0;
                    self.locked = false;
                    self.extguard = false;
                    self.guard_needs_off_on_refresh = false;
                    self.dfilt = "MEDIUM".to_string();
                    self.dfilt_restart = "MEDIUM".to_string();
                    self.hires = false;
                    self.extrig = false;
                    self.ref_val = None;
                    self.errors.clear();
                }
                _ => {}
            }
        }
    }
}

// ============================================================================
// 6. Comprehensive Behavioral Simulation Unit Tests
// ============================================================================

/// Simulated Measurements International Model 6010B DCC Resistance Bridge.
pub struct SimMil6010bState {
    pub standby: bool,
    pub measuring: bool,
    pub ix_ma: f64,
    pub reversal_secs: u32,
    pub rs_ohms: f64,
    pub rx_ohms: f64,
    pub meas_count: u32,
    pub stat_count: u32,
    pub sample_counter: usize,
    pub pending_ratio: Option<f64>,
    pub rng: SimRng,
    pub(crate) tx_queue: VecDeque<SimReply>,
}

impl SimMil6010bState {
    pub fn new(seed: u64) -> Self {
        Self {
            standby: true,
            measuring: false,
            ix_ma: 10.0,
            reversal_secs: 8,
            rs_ohms: 100.0,
            rx_ohms: 100.0,
            meas_count: 10,
            stat_count: 10,
            sample_counter: 0,
            pending_ratio: None,
            rng: SimRng::new(seed),
            tx_queue: VecDeque::new(),
        }
    }

    pub fn stb_byte(&self) -> u8 {
        if !self.tx_queue.is_empty() {
            return 65; // Header / queued reply ready
        }
        if self.measuring {
            if self.pending_ratio.is_some() {
                68 // `&<ratio>` ready
            } else {
                67 // `#<sample_num>` ready
            }
        } else {
            0
        }
    }

    pub fn process_command(&mut self, cmd: &str) {
        let up = cmd.trim().to_ascii_uppercase();
        if up.is_empty() {
            return;
        }
        if up == "S" {
            self.standby = true;
            self.measuring = false;
            self.sample_counter = 0;
            self.pending_ratio = None;
            self.tx_queue.clear();
        } else if up == "L" {
            self.measuring = false;
        } else if up == "Q" {
            let status = if self.standby { "RSq" } else { "Rsq" };
            self.tx_queue
                .push_back(SimReply::Message(status.to_string()));
        } else if let Some(rest) = up.strip_prefix('I') {
            if let Ok(v) = rest.parse::<f64>() {
                self.ix_ma = v;
            }
        } else if let Some(rest) = up.strip_prefix('T') {
            if let Ok(v) = rest.parse::<u32>() {
                self.reversal_secs = v;
            }
        } else if let Some(rest) = up.strip_prefix('A') {
            if let Ok(v) = rest.parse::<f64>() {
                self.rs_ohms = v.max(1e-6);
            }
        } else if let Some(rest) = up.strip_prefix('B') {
            if let Ok(v) = rest.parse::<f64>() {
                self.rx_ohms = v.max(1e-6);
            }
        } else if let Some(rest) = up.strip_prefix('M') {
            if let Ok(v) = rest.parse::<u32>() {
                self.meas_count = v.max(1);
            }
        } else if let Some(rest) = up.strip_prefix('J') {
            if let Ok(v) = rest.parse::<u32>() {
                self.stat_count = v.max(1);
            }
            self.standby = false;
            self.measuring = true;
            self.sample_counter = 0;
            self.pending_ratio = None;
            let nominal_ratio = (self.rx_ohms / self.rs_ohms).max(1e-9);
            self.tx_queue.push_back(SimReply::Message(format!(
                "D{} Measurements:",
                self.meas_count
            )));
            self.tx_queue
                .push_back(SimReply::Message(format!("R{nominal_ratio:.12e}")));
            self.tx_queue
                .push_back(SimReply::Message("S9.997865894118e-001".to_string()));
        }
    }

    pub(crate) fn next_reply(&mut self) -> Option<SimReply> {
        if let Some(r) = self.tx_queue.pop_front() {
            return Some(r);
        }
        if self.measuring {
            if let Some(ratio) = self.pending_ratio.take() {
                return Some(SimReply::Message(format!("&{ratio:.12e}")));
            }
            self.sample_counter += 1;
            let nominal_ratio = (self.rx_ohms / self.rs_ohms).max(1e-9);
            // Simulate realistic ~0.15 ppm bridge repeatability + +1.2 ppm offset
            let ratio = nominal_ratio * (1.0 + 1.2e-6 + self.rng.gauss(0.0, 1.5e-7));
            self.pending_ratio = Some(ratio);
            return Some(SimReply::Message(format!("#{}", self.sample_counter)));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pair(
        gate_cal: WriteGateMode,
        gate_dmm: WriteGateMode,
    ) -> (Arc<Mutex<SimBench>>, SimSession, SimSession, BusMonitor) {
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let cal = SimSession::with_monitor(
            "fluke5720a",
            EndpointConfig::Simulated {
                profile: "5720A".into(),
                pad: 9,
            },
            gate_cal,
            bench.clone(),
            9,
            monitor.clone(),
        );
        let dmm = SimSession::with_monitor(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".into(),
                pad: 25,
            },
            gate_dmm,
            bench.clone(),
            25,
            monitor.clone(),
        );
        (bench, cal, dmm, monitor)
    }

    #[test]
    fn prng_is_deterministic_and_gaussian_stats_are_sane() {
        let mut r1 = SimRng::new(123456789);
        let mut r2 = SimRng::new(123456789);
        for _ in 0..100 {
            assert_eq!(r1.next_u64(), r2.next_u64());
        }
        let samples: Vec<f64> = (0..2000).map(|_| r1.gauss(10.0, 0.5)).collect();
        let mean = samples.iter().sum::<f64>() / (samples.len() as f64);
        let var =
            samples.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ((samples.len() - 1) as f64);
        assert!((mean - 10.0).abs() < 0.05);
        assert!((var.sqrt() - 0.5).abs() < 0.05);
    }

    #[test]
    fn range_adjustment_drops_dcv_and_ohms_error_and_format_rng_resets() {
        let t = Duration::from_secs(1);
        let unlock = WriteGateMode::CalibrationUnlocked;
        let verify = WriteGateMode::VerificationOutput;
        let (bench, mut cal, mut dmm, _mon) = make_pair(unlock, verify);

        // 1. DCV 11V range (`TW3`) at 10 V
        dmm.write("DCV 10; NPLC 10; TARM HOLD", t).unwrap();
        cal.write("CAL_RNG DC11V, 10V; OPER; *WAI", t).unwrap();
        assert_eq!(cal.query("RANGE?", t).unwrap(), "DC11V");

        dmm.write("TARM SGL", t).unwrap();
        let pre_dcv: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        let pre_err_ppm = ((pre_dcv - 10.0) / 10.0) * 1e6;
        assert!(
            pre_err_ppm.abs() >= 18.0 && pre_err_ppm.abs() <= 50.0,
            "expected ~20-45 ppm pre-adjustment bias, got {pre_err_ppm} ppm"
        );

        let delta_v = 10.0 - pre_dcv;
        cal.write(&format!("INCR {delta_v:.8e}"), t).unwrap();
        cal.write("CAL_RNG NULL; *WAI", t).unwrap();
        cal.write("CAL_RNG STORE; *WAI", t).unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");

        let tw3 = bench.lock().calibrator.eeprom_active["TW3"];
        assert!((tw3 - 1.0).abs() > 15e-6);

        cal.write("OUT 10 V, 0 HZ; OPER; *WAI", t).unwrap();
        dmm.write("TARM SGL", t).unwrap();
        let post_dcv: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        let post_err_ppm = ((post_dcv - 10.0) / 10.0).abs() * 1e6;
        assert!(
            post_err_ppm < 0.8,
            "expected sub-ppm residual after CAL_RNG STORE, got {post_err_ppm} ppm"
        );

        // 2. OHM 10K range (`TW22`) using 4W OHMF and opposite INCR sign convention
        dmm.write("FUNC OHMF, 10000; NPLC 10; TARM HOLD", t)
            .unwrap();
        cal.write("STBY; EXTSENSE ON; CAL_RNG OHM10K, 10000; OPER; *WAI", t)
            .unwrap();
        let out_str = cal.query("OUT?", t).unwrap();
        let stored_before: f64 = out_str.split(',').next().unwrap().parse().unwrap();

        dmm.write("TARM SGL", t).unwrap();
        let pre_ohm: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        let pre_ohm_ppm = ((pre_ohm - stored_before) / stored_before).abs() * 1e6;
        assert!(pre_ohm_ppm >= 18.0);

        let delta_r = pre_ohm - stored_before;
        cal.write(
            &format!("INCR {delta_r:.8e}; CAL_RNG NULL; CAL_RNG STORE; *WAI"),
            t,
        )
        .unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");

        cal.write("OUT 10 KOHM; OPER; *WAI", t).unwrap();
        let stored_after: f64 = cal
            .query("OUT?", t)
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        dmm.write("TARM SGL", t).unwrap();
        let post_ohm: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        let post_ohm_ppm = ((post_ohm - stored_after) / stored_after).abs() * 1e6;
        assert!(
            post_ohm_ppm < 0.8,
            "expected sub-ppm ohms residual after CAL_RNG STORE, got {post_ohm_ppm} ppm"
        );

        // 3. FORMAT RNG resets TW1..TW60 back to 1.0 and restores unadjusted drift
        cal.write("STBY; FORMAT RNG; *WAI", t).unwrap();
        assert_eq!(bench.lock().calibrator.eeprom_active["TW3"], 1.0);
        assert_eq!(bench.lock().calibrator.eeprom_active["TW22"], 1.0);
    }

    #[test]
    fn cal_switch_disabled_and_5730a_cal_secure_raise_fault_845_and_839() {
        let t = Duration::from_secs(1);
        let unlock = WriteGateMode::CalibrationUnlocked;
        let (bench, mut cal, _dmm, _mon) = make_pair(unlock, WriteGateMode::ReadOnly);

        // Rear calibration switch in NORMAL -> store raises 845 ("Can't Store, Rear Switch In NORMAL"),
        // FORMAT RNG raises 839 ("Can't Fmt EEPROM, Rear Switch In NORMAL"), and CLOCK raises 838.
        bench.lock().calibrator.cal_switch_enabled = false;
        cal.write(
            "CAL_RNG DC11V, 10V; INCR -0.0003; CAL_RNG NULL; CAL_RNG STORE; FORMAT RNG",
            t,
        )
        .unwrap();
        assert_eq!(cal.read_stb().unwrap(), 8);
        assert_eq!(cal.query("*STB?", t).unwrap(), "8");
        // FIFO order: 845 popped first, then 839!
        assert_eq!(cal.query("FAULT?", t).unwrap(), "845");
        assert_eq!(
            cal.query("EXPLAIN? 845", t).unwrap(),
            "\"Can't Store, Rear Switch In NORMAL\""
        );
        assert_eq!(cal.query("FAULT?", t).unwrap(), "839");
        assert_eq!(
            cal.query("EXPLAIN? 839", t).unwrap(),
            "\"Can't Fmt EEPROM, Rear Switch In NORMAL\""
        );
        assert_eq!(
            cal.query("EXPLAIN? 838", t).unwrap(),
            "\"Can't Set Clock, Rear Switch In NORMAL\""
        );
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");
        assert_eq!(cal.read_stb().unwrap(), 0);
        assert_eq!(bench.lock().calibrator.eeprom_active["TW3"], 1.0);

        // 5730A requires CAL_SECURE OFF even when switch is enabled
        {
            let mut b = bench.lock();
            b.calibrator.cal_switch_enabled = true;
            b.calibrator.model = "5730A".into();
            b.calibrator.cal_secure_5730_unlocked = false;
        }
        cal.write(
            "CAL_RNG DC11V, 10V; INCR -0.0003; CAL_RNG NULL; CAL_RNG STORE",
            t,
        )
        .unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "845");

        cal.write("CAL_SECURE OFF, \"5730\"", t).unwrap();
        cal.write(
            "CAL_RNG DC11V, 10V; INCR -0.0003; CAL_RNG NULL; CAL_RNG STORE",
            t,
        )
        .unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");
        assert!((bench.lock().calibrator.eeprom_active["TW3"] - 1.0).abs() > 1e-5);
    }

    #[test]
    fn external_artifact_cal_store_swaps_ab_banks_and_resets_all_tw_multipliers() {
        let t = Duration::from_secs(1);
        let unlock = WriteGateMode::CalibrationUnlocked;
        let (bench, mut cal, _dmm, _mon) = make_pair(unlock, WriteGateMode::ReadOnly);

        // Pre-trim TW1 so we can prove CAL_STORE resets all TW1..TW60 to 1.0
        cal.write(
            "CAL_RNG DC220MV, 0.1V; INCR -3e-6; CAL_RNG NULL; CAL_RNG STORE",
            t,
        )
        .unwrap();
        assert_ne!(bench.lock().calibrator.eeprom_active["TW1"], 1.0);

        let old_active_a6fj = bench.lock().calibrator.eeprom_active["A6FJ"];
        let old_active_kv6 = bench.lock().calibrator.eeprom_active["KV6"];

        cal.write("STBY; CAL_TEMP 23.4; CAL_ZERO", t).unwrap();
        assert_eq!(cal.query("CAL_DATE? ZERO", t).unwrap(), "261203");

        cal.write("CAL_REF 10.000025 V", t).unwrap();
        cal.write("CAL_REF -10.000025 V", t).unwrap();
        cal.write("CAL_REF 10000.055 OHM", t).unwrap();
        cal.write("CAL_REF 1.000009 OHM", t).unwrap();
        cal.write("CAL_ADJ; *WAI", t).unwrap();
        assert_eq!(cal.query("*OPC?", t).unwrap(), "1");

        let rpt = cal.query("CAL_RPT? CHECK", t).unwrap();
        assert!(rpt.contains("FLUKE CORPORATION") && rpt.contains("DC VOLTAGE OUTPUT SHIFTS"));
        let shift = cal.query("CAL_SHIFT? CHECK, DC11V", t).unwrap();
        assert!(shift.contains("DC11V,") && shift.contains(",PPM"));

        cal.write("CAL_STORE; *WAI", t).unwrap();
        let rpt_cal = cal.query("CAL_RPT? CAL", t).unwrap();
        assert!(
            rpt_cal.contains("EXTERNALLY CALIBRATED INTERNAL REFERENCES")
                && rpt_cal.contains("6.5 V DC Reference")
                && rpt_cal.contains("STANDARDS USED")
        );
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");
        assert_eq!(cal.query("CAL_DATE? CAL", t).unwrap(), "261203");
        assert_eq!(cal.query("CAL_TEMP? CAL", t).unwrap(), "+23.4");

        // Verify A/B bank swap and negated artifact references
        let clst_cal = cal.query("CAL_CLST? CAL", t).unwrap();
        let clst_prev = cal.query("CAL_CLST? PREV", t).unwrap();
        assert!(clst_cal.lines().count() >= 67);
        assert_eq!(clst_prev.lines().count(), clst_cal.lines().count());

        let b = bench.lock();
        assert!((b.calibrator.eeprom_active["A6FJ"] - (-10.000025)).abs() < 1e-9);
        assert!((b.calibrator.eeprom_active["A6FK"] - (-10000.055)).abs() < 1e-9);
        assert!((b.calibrator.eeprom_active["A6FL"] - (-1.000009)).abs() < 1e-9);
        assert!((b.calibrator.eeprom_prev["A6FJ"] - old_active_a6fj).abs() < 1e-9);
        assert!((b.calibrator.eeprom_prev["KV6"] - old_active_kv6).abs() < 1e-9);
        for k in 1..=60 {
            assert_eq!(b.calibrator.eeprom_active[&format!("TW{k}")], 1.0);
            assert_eq!(b.calibrator.ram[&format!("TW{k}")], 1.0);
        }
    }

    #[test]
    fn v14_100_mohm_extsense_traps_828_and_835_preserve_prior_output() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (_bench, mut cal, _dmm, _mon) = make_pair(verify, WriteGateMode::ReadOnly);

        // V1.4 accepts EXTSENSE ON at 19 MOHM
        cal.write("OUT 19 MOHM; EXTSENSE ON", t).unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");
        assert_eq!(cal.query("RANGE?", t).unwrap(), "OHM19M");
        let isr_stby: u16 = cal.query("ISR?", t).unwrap().parse().unwrap();
        assert_eq!(isr_stby & 0x04, 0x04); // extsense bit 2 set
        assert_eq!(isr_stby & (4096 | 2048), 4096 | 2048); // stby bits

        // Sending OUT 100 MOHM while EXTSENSE ON raises 835 and leaves 19 MOHM armed!
        cal.write("OUT 100 MOHM", t).unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "835");
        assert_eq!(cal.query("RANGE?", t).unwrap(), "OHM19M");

        // Switching EXTSENSE OFF first allows 100 MOHM, and EXTSENSE ON at 100 MOHM raises 828!
        cal.write("EXTSENSE OFF; OUT 100 MOHM", t).unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");
        assert_eq!(cal.query("RANGE?", t).unwrap(), "OHM100M");

        cal.write("EXTSENSE ON", t).unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "828");
        let isr_after: u16 = cal.query("ISR?", t).unwrap().parse().unwrap();
        assert_eq!(isr_after & 0x04, 0);
    }

    #[test]
    fn v14_out_retains_prior_ac_frequency_until_explicit_zero_hz() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (_bench, mut cal, _dmm, _mon) = make_pair(verify, WriteGateMode::ReadOnly);

        cal.write("OUT 1 V, 1000 HZ", t).unwrap();
        assert_eq!(cal.query("RANGE?", t).unwrap(), "AC2_2V");
        assert!(cal.query("OUT?", t).unwrap().ends_with(",V,1.0000E+03"));

        // Omitting frequency retains 1000 Hz -> 1 mA AC!
        cal.write("OUT 1.00000000E-03 A", t).unwrap();
        assert_eq!(cal.query("RANGE?", t).unwrap(), "AC2_2MA");
        assert!(cal.query("OUT?", t).unwrap().ends_with(",A,1.0000E+03"));

        // Explicit 0 HZ returns cleanly to DC current
        cal.write("OUT 1.00000000E-03 A, 0 HZ", t).unwrap();
        assert_eq!(cal.query("RANGE?", t).unwrap(), "DC2_2MA");
        assert!(cal.query("OUT?", t).unwrap().ends_with(",A,0.0000E+00"));
    }

    #[test]
    fn bare_cal_date_times_out_and_marks_desync_while_fatality_preserves_lf() {
        let t = Duration::from_millis(50);
        let (_bench, mut cal, _dmm, _mon) =
            make_pair(WriteGateMode::ReadOnly, WriteGateMode::ReadOnly);

        // *OPT? lists all 10 V1.4 modules; FATALITY? contains embedded raw LF
        let opt = cal.query("*OPT?", t).unwrap();
        assert_eq!(opt.split(',').count(), 10);
        assert_eq!(cal.query("FATALITY?", t).unwrap(), "\"\n\"");

        assert_eq!(cal.query("CAL_DATE? CAL", t).unwrap(), "260929");
        assert_eq!(cal.query("CAL_DATE? ZERO", t).unwrap(), "260930");

        // Both ReadOnly and VerificationOutput positive allowlists refuse bare CAL_DATE? upfront
        // so V1.4 firmware can never be hung on a live bus; an unimplemented query ("ID?") exercises
        // V1.4 SilentTimeout + DesyncSuspected recovery!
        assert!(matches!(
            cal.query("CAL_DATE?", t),
            Err(TransportError::GateRefused { .. })
        ));
        cal.set_gate_mode(WriteGateMode::VerificationOutput);
        assert!(matches!(
            cal.query("CAL_DATE?", t),
            Err(TransportError::GateRefused { .. })
        ));
        assert!(matches!(
            cal.query("ID?", t),
            Err(TransportError::Timeout(_))
        ));
        assert!(cal.is_desync_suspected());
        assert!(matches!(
            cal.read_to_eoi(t),
            Err(TransportError::DesyncSuspected)
        ));

        cal.clear().unwrap();
        assert!(!cal.is_desync_suspected());
        assert_eq!(cal.query("*IDN?", t).unwrap(), "FLUKE,5720A,0,1.4+B+*");
    }

    #[test]
    fn uncert_returns_all_three_v14_shapes_ppm_pct_and_abs_units() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (_bench, mut cal, _dmm, _mon) = make_pair(verify, WriteGateMode::ReadOnly);

        // Shape 1: Zero output -> absolute unit
        cal.write("OUT 0 V, 0 HZ", t).unwrap();
        let u_zero = cal.query("UNCERT?", t).unwrap();
        assert!(u_zero.contains(",V,365"), "got {u_zero}");

        // Shape 2: AC2_2MV -> PCT
        cal.write("OUT 2.00000000E-03 V, 1.000000E+03 HZ", t)
            .unwrap();
        let u_pct = cal.query("UNCERT?", t).unwrap();
        assert!(u_pct.contains(",PCT,365"), "got {u_pct}");

        // Shape 3: Standard -> PPM, and range-locked <20% FS -> absolute unit
        cal.write("OUT 10 V, 0 HZ", t).unwrap();
        let u_ppm = cal.query("UNCERT?", t).unwrap();
        assert!(u_ppm.contains(",PPM,365"), "got {u_ppm}");

        cal.write("RANGELCK ON; OUT 1 V, 0 HZ", t).unwrap();
        assert_eq!(cal.query("RANGE?", t).unwrap(), "DC11V");
        let u_locked = cal.query("UNCERT?", t).unwrap();
        assert!(u_locked.contains(",V,365"), "got {u_locked}");
    }

    #[test]
    fn hp3458a_id_vs_scpi_idn_trap_and_overload_conditions() {
        let t = Duration::from_millis(50);
        let verify = WriteGateMode::VerificationOutput;
        let (_bench, mut cal, mut dmm, _mon) = make_pair(verify, verify);

        assert_eq!(dmm.query("ID?", t).unwrap(), "HP3458A");
        assert_eq!(dmm.query("REV?", t).unwrap(), "9,2");
        assert_eq!(dmm.query("OPT?", t).unwrap(), "0,0");
        assert_eq!(dmm.query("CALNUM?", t).unwrap(), "42");
        assert!(dmm.query("CALSTR?", t).unwrap().contains("2025-11-15"));

        // SCPI *IDN? on 3458A pushes syntax error 103 and times out on read!
        assert!(matches!(
            dmm.query("*IDN?", t),
            Err(TransportError::Timeout(_))
        ));
        dmm.clear().unwrap();
        let errstr = dmm.query("ERRSTR?", t).unwrap();
        assert!(errstr.starts_with("103,") && errstr.contains("*IDN?"));
        assert_eq!(dmm.query("ERR?", t).unwrap(), "0");

        // Overload 1: Calibrator in STBY while 3458A on OHMF -> +1.00000000E+38
        cal.write("STBY; OUT 10 KOHM", t).unwrap();
        dmm.write("OHMF 10000; TARM SGL", t).unwrap();
        assert_eq!(dmm.read_to_eoi(t).unwrap(), "+1.00000000E+38");

        // Overload 2: Current > 1.05 A on 3458A direct input
        cal.write("OUT 2 A, 0 HZ; OPER", t).unwrap();
        dmm.write("DCI 1; TARM SGL", t).unwrap();
        assert_eq!(dmm.read_to_eoi(t).unwrap(), "+1.00000000E+38");

        // Overload 3: Negative input < -1.2 * meter_range -> -1.00000000E+38
        cal.write("OUT -10 V, 0 HZ; OPER", t).unwrap();
        dmm.write("DCV 1; TARM SGL", t).unwrap();
        assert_eq!(dmm.read_to_eoi(t).unwrap(), "-1.00000000E+38");
    }

    #[test]
    fn hp3458a_nplc_noise_drift_outliers_acal_and_signed_mread() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (bench, mut cal, mut dmm, _mon) = make_pair(verify, verify);

        cal.write("OUT 10 V, 0 HZ; OPER", t).unwrap();
        dmm.write("DCV 10; NPLC 100; TARM HOLD", t).unwrap();

        bench.lock().inject_linear_drift_ppm_per_read = 2.0;
        bench.lock().inject_outlier_every_n = Some(4);

        let mut samples = Vec::new();
        for _ in 0..4 {
            dmm.write("TARM SGL", t).unwrap();
            let v: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
            samples.push(v);
        }
        // Sample[2] has +4 ppm drift over Sample[0]; Sample[3] (4th read) has +25 ppm outlier spike!
        let diff_2_0_ppm = ((samples[2] - samples[0]) / 10.0) * 1e6;
        let spike_3_2_ppm = ((samples[3] - samples[2]) / 10.0) * 1e6;
        assert!((diff_2_0_ppm - 4.0).abs() < 0.5, "got {diff_2_0_ppm}");
        assert!(spike_3_2_ppm > 20.0, "got {spike_3_2_ppm}");

        // CAL? 1 (40 kOhm ref), CAL? 2 (7.2V LTZ1000 ref), CAL? 72 (DCV 10V A3 gain), and signed 16-bit MREAD
        let c1: f64 = dmm.query("CAL? 1,1", t).unwrap().parse().unwrap();
        let c2: f64 = dmm.query("CAL? 2,1", t).unwrap().parse().unwrap();
        let c72: f64 = dmm.query("CAL? 72", t).unwrap().parse().unwrap();
        assert!((c1 - 39_999.871_45).abs() < 1e-3);
        assert!((c2 - 7.180_754_38).abs() < 1e-6);
        assert!((c72 - 0.997_711_42).abs() < 1e-6);

        let w0: i32 = dmm
            .query(&format!("MREAD {}", 0x60000), t)
            .unwrap()
            .parse()
            .unwrap();
        let w1: i32 = dmm
            .query(&format!("MREAD {}", 0x60002), t)
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            w0 < 0,
            "even word should test negative signed 16-bit HPL formatting"
        );
        assert!(w1 >= 0);

        // ACAL ALL updates CAL? 175, 176, and 177; subsequent ACAL DCV updates CAL? 175 while CAL? 176 stays at the OHMS temp!
        bench.lock().ambient_temp_c = 24.5;
        dmm.write("ACAL ALL", t).unwrap();
        let temp_now: f64 = dmm.query("TEMP?", t).unwrap().parse().unwrap();
        assert!((temp_now - 32.9).abs() < 0.2);
        let t175_all: f64 = dmm.query("CAL? 175", t).unwrap().parse().unwrap();
        let t176_all: f64 = dmm.query("CAL? 176", t).unwrap().parse().unwrap();
        assert!((t175_all - t176_all).abs() < 1e-9);

        bench.lock().ambient_temp_c = 27.0;
        dmm.write("ACAL DCV", t).unwrap();
        let t175_dcv: f64 = dmm.query("CAL? 175", t).unwrap().parse().unwrap();
        let t176_after_dcv: f64 = dmm.query("CAL? 176", t).unwrap().parse().unwrap();
        assert!(
            t175_dcv - t176_after_dcv > 2.0,
            "CAL? 175 must reflect new ACAL DCV temp ({t175_dcv}) while CAL? 176 retains ACAL OHMS temp ({t176_after_dcv})"
        );
    }

    #[test]
    fn rom_fidelity_5720a_fifo_overflow_isr_bit12_clst_names_and_3458a_err_bits_106_opt_poweron() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (bench, mut cal, mut dmm, _mon) = make_pair(verify, verify);

        // 1. 5720A ISR? in OPER + EXTSENSE equals 6149 (bit 12 SETTLED + bit 11 + bit 2 EXTSENSE + bit 0 OPER)
        cal.write("OUT 10 V, 0 HZ; EXTSENSE ON; OPER", t).unwrap();
        assert_eq!(cal.query("ISR?", t).unwrap(), "6149");

        // 2. 5720A CAL_CLST? returns formatted constants in %+13.7E (8 sig digits, 14 chars)
        let clst = cal.query("CAL_CLST? CAL", t).unwrap();
        assert!(clst.lines().count() >= 67);
        assert!(!clst.contains("C6F"));
        for line in clst.lines() {
            let (name, val_s) = line.split_once(',').unwrap();
            assert!(!name.is_empty());
            assert_eq!(
                val_s.len(),
                14,
                "expected %+13.7E (8 sig digits, 14 chars), got {val_s}"
            );
        }

        // 3. 5720A 16-slot FIFO fault queue with fault 700 ("Error Queue Overflow") at slot 16
        {
            let mut b = bench.lock();
            b.calibrator.faults.clear();
            for i in 0..20u16 {
                b.calibrator.push_fault(800 + i);
            }
        }
        for i in 0..15u16 {
            assert_eq!(cal.query("FAULT?", t).unwrap(), (800 + i).to_string());
        }
        assert_eq!(cal.query("FAULT?", t).unwrap(), "700");
        assert_eq!(
            cal.query("EXPLAIN? 700", t).unwrap(),
            "\"Error Queue Overflow\""
        );
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");

        // 4. 3458A cold power-on defaults to OFORMAT ASCII and QFORMAT NORM
        {
            let mut b = bench.lock();
            b.meter.emulate_cold_power_on();
            assert_eq!(b.meter.oformat, "ASCII");
            assert_eq!(b.meter.qformat, "NORM");
            assert_eq!(b.meter.end_mode, "OFF");
        }
        dmm.clear().unwrap();
        dmm.write("END ALWAYS; TARM HOLD", t).unwrap();
        let _ = dmm.read_to_eoi(t); // drain in-flight

        // 5. 3458A OPT? on default/Opt002 profile never returns zero-padded "0,002"
        let ref_state = Sim3458AState::from_profile(1, "hp3458a_ref", 22);
        assert_eq!(ref_state.opt_string, "0,0");

        // 6. 3458A out-of-range CAL? 254 pushes 106 (bit 6 = 64), undefined END keyword pushes 105 (bit 5 = 32),
        //    and ERR? returns bit sum 96 (= 64 + 32) and clears the error register!
        assert_eq!(dmm.query("CAL? 254", t).unwrap(), "0");
        dmm.write("END FOOBAR", t).unwrap();
        assert_eq!(dmm.query("ERR?", t).unwrap(), "96");
        assert_eq!(dmm.query("ERR?", t).unwrap(), "0");

        // 7. 3458A DCV 10V NPLC 100 active noise is realistic (~0.01 ppm RMS, well below 0.03 ppm)
        bench.lock().inject_linear_drift_ppm_per_read = 0.0;
        bench.lock().inject_outlier_every_n = None;
        dmm.write("DCV 10; NPLC 100; TARM HOLD", t).unwrap();
        let mut rdgs = Vec::new();
        for _ in 0..20 {
            dmm.write("TARM SGL", t).unwrap();
            rdgs.push(dmm.read_to_eoi(t).unwrap().parse::<f64>().unwrap());
        }
        let mean = rdgs.iter().sum::<f64>() / (rdgs.len() as f64);
        let var = rdgs.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ((rdgs.len() - 1) as f64);
        let rms_ppm = (var.sqrt() / 10.0) * 1e6;
        assert!(
            rms_ppm < 0.025,
            "expected realistic NPLC 100 DCV noise < 0.025 ppm, got {rms_ppm} ppm"
        );
    }

    #[test]
    fn write_gate_and_bus_monitor_events_stream_across_sim_sessions() {
        let t = Duration::from_secs(1);
        let (_bench, mut cal, _dmm, mon) =
            make_pair(WriteGateMode::ReadOnly, WriteGateMode::ReadOnly);
        let rx = mon.subscribe();

        assert!(matches!(
            cal.write("OUT 10 V, 0 HZ", t),
            Err(TransportError::GateRefused { .. })
        ));
        let _ = cal.query("*IDN?", t).unwrap();
        let _ = cal.read_stb().unwrap();
        cal.clear().unwrap();

        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert_eq!(
            dirs,
            vec![
                BusDirection::GateRefused,
                BusDirection::Tx,
                BusDirection::Rx,
                BusDirection::Spoll,
                BusDirection::Clear,
            ]
        );
    }

    #[test]
    fn cold_power_on_3458a_times_out_without_end_always_and_succeeds_after_handshake() {
        let t = Duration::from_secs(1);
        let (bench, _cal, mut dmm, _mon) =
            make_pair(WriteGateMode::ReadOnly, WriteGateMode::ReadOnly);

        // Cold power-on: END OFF, TARM AUTO, QFORMAT ALPHA, 2 unread readings + 1 in-flight reading
        bench.lock().meter.emulate_cold_power_on();

        // Raw ID? without clear() + END ALWAYS times out because EOI is OFF!
        dmm.write("ID?", t).unwrap();
        let err = dmm.read_to_eoi(t).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(dmm.is_desync_suspected());

        // Proper handshake: clear() -> END ALWAYS -> TARM HOLD -> OFORMAT ASCII -> QFORMAT NORM
        bench.lock().meter.emulate_cold_power_on();
        dmm.clear().unwrap();
        dmm.write("END ALWAYS", t).unwrap();
        dmm.write("TARM HOLD", t).unwrap();
        dmm.write("OFORMAT ASCII", t).unwrap();
        dmm.write("QFORMAT NORM", t).unwrap();

        // One in-flight reading completed as TARM HOLD arrived, followed by HP3458A
        dmm.write("ID?", t).unwrap();
        let inflight = dmm.read_to_eoi(t).unwrap();
        assert!(inflight.parse::<f64>().is_ok());
        let id = dmm.read_to_eoi(t).unwrap();
        assert_eq!(id, "HP3458A");
        assert_eq!(dmm.query("REV?", t).unwrap(), "9,2");
    }

    #[test]
    fn fluke5720a_tst_and_cal_chk_populate_subppm_shifts() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (_bench, mut cal, _dmm, _mon) = make_pair(verify, WriteGateMode::ReadOnly);

        assert_eq!(cal.query("*TST?", t).unwrap(), "0\n");
        cal.write("CAL_CHK; *WAI", t).unwrap();

        // Bare CAL_SHIFT? without 2 parameters queues Fault 2201 ("Invalid Number Of Parameters")
        cal.write("CAL_SHIFT?", t).unwrap();
        assert!(matches!(
            cal.read_to_eoi(Duration::from_millis(20)),
            Err(TransportError::Timeout(_))
        ));
        cal.clear().unwrap();
        assert_eq!(cal.query("FAULT?", t).unwrap(), "2201");
        assert_eq!(
            cal.query("EXPLAIN? 2201", t).unwrap(),
            "\"Invalid Number Of Parameters\""
        );
        assert_eq!(cal.query("FAULT?", t).unwrap(), "0");

        // Valid 2-parameter CAL_SHIFT? CHECK, <range_or_const> succeeds cleanly
        let shift = cal.query("CAL_SHIFT? CHECK, KV6", t).unwrap();
        assert!(shift.contains("KV6,+0.340,PPM"), "got {shift}");
        let rpt = cal.query("CAL_RPT? CHECK", t).unwrap();
        assert!(
            rpt.contains("S/N 0000100")
                && rpt.contains("DC VOLTAGE OUTPUT SHIFTS")
                && rpt.contains("AC VOLTAGE OUTPUT SHIFTS")
                && rpt.contains("RESISTANCE OUTPUT SHIFTS")
        );
    }

    #[test]
    fn fluke5720a_diag_state_machine_and_5790a_dc_and_underrange() {
        let t = Duration::from_secs(1);
        let verify = WriteGateMode::VerificationOutput;
        let (bench, mut cal, _dmm, _mon) = make_pair(verify, WriteGateMode::ReadOnly);

        // 1. Clean DIAG D5700 steps STATE? through 1,"..." -> 0,"..."
        assert_eq!(cal.query("DIAGFLT?", t).unwrap(), "ABORT");
        cal.write("DIAGFLT HALT", t).unwrap();
        assert_eq!(cal.query("DIAGFLT?", t).unwrap(), "HALT");
        cal.write("DIAG D5700", t).unwrap();
        let mut seen_steps = Vec::new();
        for _ in 0..10 {
            let st = cal.query("STATE?", t).unwrap();
            if st.starts_with("0,") {
                break;
            }
            seen_steps.push(st);
        }
        assert_eq!(seen_steps.len(), 5);
        assert!(seen_steps[0].starts_with("1,\"Switching Matrix\""));

        // 2. Fault injection halts at STATE? = 2,"..." until DIAG CONT or DIAG ABORT
        bench.lock().calibrator.diag_inject_fault_at_step = Some((1, 201));
        cal.write("DIAG ALL", t).unwrap();
        assert!(cal.query("STATE?", t).unwrap().starts_with("1,"));
        let halted = cal.query("STATE?", t).unwrap();
        assert!(halted.starts_with("2,\"DC Volt Module\""), "got {halted}");
        // Stays halted at 2 until DIAG CONT or DIAG ABORT
        assert!(cal.query("STATE?", t).unwrap().starts_with("2,"));
        assert_eq!(cal.query("FAULT?", t).unwrap(), "201");
        cal.write("DIAG CONT", t).unwrap();
        let mut saw_5725 = false;
        for _ in 0..10 {
            let st = cal.query("STATE?", t).unwrap();
            if st.starts_with("14,") || st.starts_with("15,") {
                saw_5725 = true;
            }
            if st.starts_with("0,") {
                break;
            }
        }
        assert!(saw_5725, "DIAG ALL must include 5725A states 14/15");
        bench.lock().calibrator.diag_inject_fault_at_step = None;

        // 3. Simulated 5790A handles signed DC (0 Hz), <600 uV status=5, UNCERT?=0 on DC, and CAL_SPEC?
        let mut m5790 = SimSession::new(
            "fluke5790a",
            EndpointConfig::Simulated {
                profile: "5790A".into(),
                pad: 6,
            },
            verify,
            bench.clone(),
            6,
        );
        cal.write("OUT -10 V, 0 HZ; OPER", t).unwrap();
        m5790
            .write("INPUT INPUT2; RANGE 22 V; EXTRIG ON", t)
            .unwrap();
        let meas_dc = m5790.query("MEAS?", t).unwrap();
        let parts: Vec<&str> = meas_dc.split(',').collect();
        let v_dc: f64 = parts[0].parse().unwrap();
        let f_dc: f64 = parts[1].parse().unwrap();
        assert!(
            (v_dc - (-10.0)).abs() < 1e-2,
            "expected -10V DC, got {v_dc}"
        );
        assert_eq!(f_dc, 0.0);
        assert_eq!(parts[2], "0");
        assert_eq!(m5790.query("UNCERT?", t).unwrap(), "0,PPM,365");
        let spec_dc: f64 = m5790
            .query("CAL_SPEC? INPUT2,10.0,0.0", t)
            .unwrap()
            .parse()
            .unwrap();
        assert!(spec_dc > 0.0);

        // Near-zero 0 V DC (< 600 uV floor) returns status 5 (Value Underrange)
        cal.write("OUT 0 V, 0 HZ; OPER", t).unwrap();
        m5790.write("INPUT INPUT2; RANGE 2.2 MV", t).unwrap();
        let meas_zero = m5790.query("MEAS?", t).unwrap();
        assert!(
            meas_zero.ends_with(",5"),
            "expected status 5, got {meas_zero}"
        );
    }

    #[test]
    fn sim_5790a_inject_read_failures_fails_next_n_reads_with_timeout() {
        let t = Duration::from_millis(100);
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let verify = WriteGateMode::VerificationOutput;
        let mut cal = SimSession::new(
            "fluke5720a",
            EndpointConfig::Simulated {
                profile: "5720A".into(),
                pad: 4,
            },
            verify,
            bench.clone(),
            4,
        );
        let mut m5790 = SimSession::new(
            "fluke5790a",
            EndpointConfig::Simulated {
                profile: "5790A".into(),
                pad: 6,
            },
            verify,
            bench.clone(),
            6,
        );
        cal.write("OUT 10 V, 1000 HZ; OPER; *WAI", t).unwrap();
        m5790
            .write("INPUT INPUT2; RANGE 22 V; EXTRIG ON", t)
            .unwrap();

        bench.lock().fluke5790a.inject_read_failures = 2;
        assert_eq!(
            m5790.query("*IDN?", t).unwrap(),
            "FLUKE,5790A,7649820,1.7,1.2"
        );
        assert_eq!(bench.lock().fluke5790a.inject_read_failures, 2);

        assert!(matches!(
            m5790.query("MEAS?", t),
            Err(TransportError::Timeout(_))
        ));
        assert!(m5790.is_desync_suspected());
        m5790.clear().unwrap();
        assert!(!m5790.is_desync_suspected());

        assert!(matches!(
            m5790.query("TRIG; *WAI; VAL?", t),
            Err(TransportError::Timeout(_))
        ));
        m5790.clear().unwrap();
        assert_eq!(bench.lock().fluke5790a.inject_read_failures, 0);

        let recovered = m5790.query("MEAS?", t).unwrap();
        assert!(
            recovered.ends_with(",0"),
            "expected settled reading after injected failures drained, got {recovered}"
        );
    }

    #[test]
    fn datron_4808_4708_r2d2_state_machine_hv_two_step_and_3458a_coupling() {
        let t = Duration::from_millis(100);
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let verify_hv = WriteGateMode::VerificationOutput;
        let mut dat = SimSession::new(
            "datron4808",
            EndpointConfig::Simulated {
                profile: "4808".into(),
                pad: 16,
            },
            verify_hv,
            bench.clone(),
            16,
        );
        let mut dmm = SimSession::new(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".into(),
                pad: 22,
            },
            verify_hv,
            bench.clone(),
            22,
        );

        // 1. `*IDN?` is rejected on real Datron hardware: sets STB bit 7 (`0x80`) and times out
        dat.write("*IDN?", t).unwrap();
        assert_eq!(dat.read_stb().unwrap() & 0x80, 0x80);
        assert!(matches!(
            dat.read_to_eoi(t),
            Err(TransportError::Timeout(_))
        ));
        dat.clear().unwrap();
        assert_eq!(dat.read_stb().unwrap() & 0x80, 0);

        // 2. Safe identity & status queries (`V3=`, `V2=`, `X8=`)
        dat.write("K0L0Q2=", t).unwrap();
        assert_eq!(dat.query("V3=", t).unwrap(), " 890088 - 06\r\n");
        assert_eq!(dat.query("V2=", t).unwrap(), " R6F0O0G0S0W0Q2D0L0K0\r\n");
        assert_eq!(dat.query("X8=", t).unwrap(), " 2025-10-18 LAB  \r\n");

        // Switch profile to 4708 and verify `890077 - 04`
        let mut dat4708 = SimSession::new(
            "datron4708",
            EndpointConfig::Simulated {
                profile: "4708".into(),
                pad: 16,
            },
            verify_hv,
            bench.clone(),
            16,
        );
        assert_eq!(dat4708.query("V3=", t).unwrap(), " 890077 - 04\r\n");

        // Switch profile to 4200A, verify `890052 - 03`, confirm F0/F2/F4 rejected and F1/F3 accepted
        let mut dat4200 = SimSession::new(
            "datron4200a",
            EndpointConfig::Simulated {
                profile: "4200A".into(),
                pad: 16,
            },
            verify_hv,
            bench.clone(),
            16,
        );
        assert_eq!(dat4200.query("V3=", t).unwrap(), " 890052 - 03\r\n");
        dat4200.write("F0R6=", t).unwrap();
        assert_eq!(dat4200.read_stb().unwrap() & 0x80, 0x80);
        dat4200.clear().unwrap();
        dat4200.write("O0F1R6M+10.0H1000.0O1=", t).unwrap();
        assert_eq!(dat4200.read_stb().unwrap() & 0x80, 0);
        assert!(dat4200.query("V0=", t).unwrap().contains("1.0000000E+01"));
        dat4200.write("O0F3R3M+0.01H1000.0O1=", t).unwrap();
        assert_eq!(dat4200.read_stb().unwrap() & 0x80, 0);
        bench.lock().datron.set_model_4808();

        // 3. Program 10 V DCV (`O1`), verify `V0=` & `P1=`/`U1=`/`U4=`, and read with Sim3458A
        dat.write("O0F0R6M+10.000000S1O1=", t).unwrap();
        assert_eq!(dat.query("V0=", t).unwrap(), " +1.0000000E+01V \r\n");
        assert!(dat.query("P1=", t).unwrap().contains("+1.300E-06"));
        assert!(dat.query("U1=", t).unwrap().contains("+9.9999870E+00V "));
        assert!(dat.query("U4=", t).unwrap().contains("+1.0000013E+01V "));

        dmm.write("DCV 10; NPLC 10; TARM HOLD; TARM SGL", t)
            .unwrap();
        let rdg_10v: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        assert!((rdg_10v - 10.0).abs() < 1e-3, "got {rdg_10v}");

        // 4. Function change `F4` automatically drops output to `O0`; cardinal 10 kOhm reports `+1.0000018E+04R `
        assert_eq!(
            dat.query("F4R5S1V2=", t).unwrap(),
            " R5F4O0G0S1W0Q2D0L0K0\r\n"
        );
        assert_eq!(dat.query("V0=", t).unwrap(), " +1.0000018E+04R \r\n");
        dat.write("O1=", t).unwrap();
        dmm.write("OHMF 10000; TARM SGL", t).unwrap();
        let rdg_10k: f64 = dmm.read_to_eoi(t).unwrap().parse().unwrap();
        assert!((rdg_10k - 10_000.018).abs() < 0.2, "got {rdg_10k}");

        // 5. Two-step HV rule: single-step `O0F0R8M+1000.0S1O1=` stays in `O0` and sets STB bit 7!
        dat.write("O0F0R8M+1000.0000S1O1=", t).unwrap();
        assert_eq!(dat.read_stb().unwrap() & 0x80, 0x80);
        assert!(dat.query("V2=", t).unwrap().contains("O0"));
        // Separate `O1=` engages HV (`O1`, STB bit 0 + bit 3 = `0x09`)!
        dat.write("O1=", t).unwrap();
        let stb_hv = dat.read_stb().unwrap();
        assert_eq!(stb_hv & 0x89, 0x09);
        assert!(dat.query("V2=", t).unwrap().contains("O1"));

        // 6. Internal execution order: `V2O0=` executes `O0` BEFORE `V2`!
        assert!(dat.query("V2O0=", t).unwrap().contains("O0"));
        assert_eq!(dat.query("V1=", t).unwrap(), " +1.000E+03H \r\n");
    }
}
