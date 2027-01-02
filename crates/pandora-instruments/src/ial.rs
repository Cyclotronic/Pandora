//! 4-axis Instrument Abstraction Layer (IAL) and persistent Footprint Inventory for Pandora 0.8.x.
//!
//! Separates persistent physical laboratory assets ([`InstrumentFootprint`]) from per-setup
//! functional roles ([`InstrumentType`]) so the same physical instrument can serve as a
//! `MeasurementReference` in one campaign and a `Dut` in another, across setups ranging from
//! a single-instrument self-test to 8+ coordinated instruments.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Unique persistent identifier for a physical instrument or interconnect in the lab inventory
/// (e.g. `FP_CAL_4808_A`, `FP_DMM_1281_A`, `FP_LEAD_LO1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FootprintId(String);

impl FootprintId {
    /// Creates a validated [`FootprintId`], trimming surrounding whitespace.
    pub fn new(raw: impl Into<String>) -> Result<Self, String> {
        let trimmed = raw.into().trim().to_string();
        if trimmed.is_empty() {
            return Err("FootprintId cannot be empty".to_string());
        }
        if trimmed.chars().any(|c| c.is_whitespace() || c == ':') {
            return Err(format!(
                "FootprintId `{trimmed}` cannot contain whitespace or ':'"
            ));
        }
        Ok(Self(trimmed))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FootprintId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Per-setup purpose/role of an instrument instance within a calibration bench configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentType {
    /// Device Under Test — the unknown artifact being calibrated or verified.
    Dut,
    /// Immediate calibrated standard used directly to measure or stimulate the DUT.
    MeasurementReference,
    /// Higher-level or secondary calibrated standard used for uncertainty & traceability chains.
    Standard,
    /// Auxiliary device providing supporting data or passive interconnects (e.g. thermometer, airbath, leads).
    Auxiliary,
}

impl InstrumentType {
    pub const ALL: [Self; 4] = [
        Self::Dut,
        Self::MeasurementReference,
        Self::Standard,
        Self::Auxiliary,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dut => "DUT",
            Self::MeasurementReference => "Measurement Reference",
            Self::Standard => "Standard",
            Self::Auxiliary => "Auxiliary",
        }
    }

    pub const fn pps_code(self) -> &'static str {
        match self {
            Self::Dut => "dut",
            Self::MeasurementReference => "ref",
            Self::Standard => "std",
            Self::Auxiliary => "aux",
        }
    }

    pub fn from_pps_code(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dut" | "uut" => Ok(Self::Dut),
            "ref" | "reference" | "measurement_reference" => Ok(Self::MeasurementReference),
            "std" | "standard" => Ok(Self::Standard),
            "aux" | "auxiliary" => Ok(Self::Auxiliary),
            other => Err(format!("Unknown instrument type `{other}`")),
        }
    }
}

/// Functional family of an instrument or passive bench component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentFamily {
    /// Multifunction remotely programmable calibrator (e.g. Fluke 5720A, Datron 4808).
    Calibrator,
    /// Simplified or single-function programmable source (e.g. Arroyo 5300 TECSource).
    Source,
    /// Source-Measure Unit (e.g. Keithley 2450, 236/237/238, 2510).
    Smu,
    /// High-impedance electrometer / picoammeter (e.g. Keithley 6517A/B).
    Electrometer,
    /// Multifunction remotely controlled multimeter (e.g. HP 3458A, Datron 1281, Fluke 8508A).
    Multimeter,
    /// Single-function voltmeter or nanovoltmeter (e.g. Keithley 182, Keithley 2182A).
    Voltmeter,
    /// Single-point fixed standard, programmable or manual (e.g. Fluke 732B, 742A, SR104).
    FixedPointStandard,
    /// Offline user-controlled device requiring step-by-step operator guidance (e.g. 752A, 262 divider).
    ManualDevice,
    /// Passive cable, lead set, harness, or adapter connecting terminals on the Block Diagram.
    Interconnect,
    /// Communications transport backend instance (VXI-11, Prologix LAN/USB, NI-VISA/GPIB, Serial, Sim).
    Interface,
}

impl InstrumentFamily {
    pub const ALL: [Self; 10] = [
        Self::Calibrator,
        Self::Source,
        Self::Smu,
        Self::Electrometer,
        Self::Multimeter,
        Self::Voltmeter,
        Self::FixedPointStandard,
        Self::ManualDevice,
        Self::Interconnect,
        Self::Interface,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Calibrator => "Calibrator",
            Self::Source => "Source",
            Self::Smu => "SMU",
            Self::Electrometer => "Electrometer",
            Self::Multimeter => "Multimeter",
            Self::Voltmeter => "Voltmeter",
            Self::FixedPointStandard => "Fixed Point Standard",
            Self::ManualDevice => "Manual Device",
            Self::Interconnect => "Interconnect",
            Self::Interface => "Interface",
        }
    }

    pub const fn pps_code(self) -> &'static str {
        match self {
            Self::Calibrator => "calibrator",
            Self::Source => "source",
            Self::Smu => "smu",
            Self::Electrometer => "electrometer",
            Self::Multimeter => "multimeter",
            Self::Voltmeter => "voltmeter",
            Self::FixedPointStandard => "fixed_point_standard",
            Self::ManualDevice => "manual_device",
            Self::Interconnect => "interconnect",
            Self::Interface => "interface",
        }
    }

    pub fn from_pps_code(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "calibrator" | "cal" => Ok(Self::Calibrator),
            "source" | "src" => Ok(Self::Source),
            "smu" => Ok(Self::Smu),
            "electrometer" | "elec" => Ok(Self::Electrometer),
            "multimeter" | "dmm" => Ok(Self::Multimeter),
            "voltmeter" | "nvm" => Ok(Self::Voltmeter),
            "fixed_point_standard" | "fixed_standard" | "artifact" => Ok(Self::FixedPointStandard),
            "manual_device" | "manual" => Ok(Self::ManualDevice),
            "interconnect" | "cable" | "lead" | "harness" => Ok(Self::Interconnect),
            "interface" | "transport" | "gateway" | "bus" => Ok(Self::Interface),
            other => Err(format!("Unknown instrument family `{other}`")),
        }
    }
}

/// How Pandora interacts with a driver during measurement campaigns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    /// Fully controlled over GPIB / VXI-11 / LXI / Serial / VISA.
    Remote,
    /// Offline manual instrument; Pandora guides the operator through each setting change.
    Manual,
    /// Supports remote telemetry/control plus mandatory manual switches or range jumpers.
    Hybrid,
    /// Passive component (e.g. interconnect cable/harness) with no active control loop.
    Passive,
}

/// Electrical or environmental capability exposed by an instrument driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverFunction {
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Resistance2W,
    Resistance4W,
    WidebandAc,
    Frequency,
    Ratio,
    Temperature,
    Humidity,
    Pressure,
    BridgeResistance,
}

/// Physical terminal descriptor exposed on an instrument block for netlist & Block Diagram wiring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSpec {
    pub id: String,
    pub label: String,
    pub max_voltage_peak_v: Option<u32>,
}

impl TerminalSpec {
    pub fn new(id: &str, label: &str, max_voltage_peak_v: Option<u32>) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            max_voltage_peak_v,
        }
    }
}

/// Published or certificate-derived specification interval offered by an instrument driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverSpecInterval {
    pub code: String,
    pub label: String,
}

impl DriverSpecInterval {
    pub fn new(code: &str, label: &str) -> Self {
        Self {
            code: code.to_string(),
            label: label.to_string(),
        }
    }
}

/// Hardware input protection ratings for a single instrument driver or an intersection of
/// downstream connected instruments.
///
/// Any `None` ceiling means that instrument does not impose an additional bound on that quantity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct InputProtectionEnvelope {
    pub max_dc_volts: Option<f64>,
    pub max_ac_volts_rms: Option<f64>,
    pub max_ac_volt_hz: Option<f64>,
    pub max_dc_amps: Option<f64>,
    pub max_ac_amps_rms: Option<f64>,
    pub max_sense_peak_volts: Option<f64>,
}

fn min_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

impl InputProtectionEnvelope {
    /// Returns the strict intersection (most protective lower bound on every axis) of two envelopes.
    pub fn intersect(&self, other: &Self) -> Self {
        Self {
            max_dc_volts: min_opt(self.max_dc_volts, other.max_dc_volts),
            max_ac_volts_rms: min_opt(self.max_ac_volts_rms, other.max_ac_volts_rms),
            max_ac_volt_hz: min_opt(self.max_ac_volt_hz, other.max_ac_volt_hz),
            max_dc_amps: min_opt(self.max_dc_amps, other.max_dc_amps),
            max_ac_amps_rms: min_opt(self.max_ac_amps_rms, other.max_ac_amps_rms),
            max_sense_peak_volts: min_opt(self.max_sense_peak_volts, other.max_sense_peak_volts),
        }
    }

    /// Converts this IAL envelope to the transport-layer [`pandora_transport::ProtectionEnvelope`].
    pub fn to_transport_envelope(&self) -> pandora_transport::ProtectionEnvelope {
        pandora_transport::ProtectionEnvelope {
            max_dc_volts: self.max_dc_volts,
            max_ac_volts_rms: self.max_ac_volts_rms,
            max_ac_volt_hz: self.max_ac_volt_hz,
            max_dc_amps: self.max_dc_amps,
            max_ac_amps_rms: self.max_ac_amps_rms,
            label: "IAL Active Downstream Protection Envelope".to_string(),
        }
    }
}

/// Complete declarative metadata for an instrument driver registered in the IAL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstrumentDriverMeta {
    pub driver_id: String,
    pub manufacturer: String,
    pub model: String,
    pub family: InstrumentFamily,
    pub control_mode: ControlMode,
    pub supported_functions: Vec<DriverFunction>,
    pub terminals: Vec<TerminalSpec>,
    pub spec_intervals: Vec<DriverSpecInterval>,
    pub protection_envelope: InputProtectionEnvelope,
    pub default_gpib_pad: Option<u8>,
}

/// Trait implemented by Pandora 0.8.x IAL instrument driver descriptors.
pub trait InstrumentDriver: Send + Sync {
    fn metadata(&self) -> &InstrumentDriverMeta;

    fn driver_id(&self) -> &str {
        &self.metadata().driver_id
    }

    fn display_name(&self) -> String {
        let m = self.metadata();
        format!("{} {}", m.manufacturer, m.model)
    }

    fn requires_manual_guidance(&self) -> bool {
        matches!(
            self.metadata().control_mode,
            ControlMode::Manual | ControlMode::Hybrid
        )
    }
}

/// Concrete descriptor-backed driver entry used by [`DriverRegistry`].
#[derive(Debug, Clone)]
pub struct StaticDriverDescriptor {
    meta: InstrumentDriverMeta,
}

impl StaticDriverDescriptor {
    pub fn new(meta: InstrumentDriverMeta) -> Self {
        Self { meta }
    }
}

impl InstrumentDriver for StaticDriverDescriptor {
    fn metadata(&self) -> &InstrumentDriverMeta {
        &self.meta
    }
}

/// Registry of all built-in and custom IAL instrument drivers.
#[derive(Debug, Clone, Default)]
pub struct DriverRegistry {
    drivers: BTreeMap<String, StaticDriverDescriptor>,
}

impl DriverRegistry {
    /// Constructs a registry populated with all standard Pandora 0.8.x drivers.
    pub fn with_builtin_drivers() -> Self {
        let mut reg = Self::default();
        for meta in builtin_driver_catalog() {
            reg.register(StaticDriverDescriptor::new(meta));
        }
        reg
    }

    pub fn register(&mut self, driver: StaticDriverDescriptor) {
        self.drivers
            .insert(driver.metadata().driver_id.clone(), driver);
    }

    /// Normalizes legacy/alias driver IDs (such as `"interconnect_generic"` from early 0.8.x
    /// saved setups) to their canonical registered IAL driver ID.
    pub fn normalize_driver_id(driver_id: &str) -> &str {
        match driver_id {
            "interconnect_generic" => "generic_interconnect",
            other => other,
        }
    }

    pub fn get(&self, driver_id: &str) -> Option<&StaticDriverDescriptor> {
        let canonical = Self::normalize_driver_id(driver_id);
        self.drivers.get(canonical)
    }

    pub fn all(&self) -> impl Iterator<Item = &StaticDriverDescriptor> {
        self.drivers.values()
    }

    pub fn by_family(&self, family: InstrumentFamily) -> Vec<&StaticDriverDescriptor> {
        self.drivers
            .values()
            .filter(|d| d.metadata().family == family)
            .collect()
    }
}

/// Passive metadata stored on `InstrumentFamily::Interconnect` footprints.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InterconnectMetadata {
    #[serde(default)]
    pub wire_type: String,
    #[serde(default)]
    pub length_m: Option<f64>,
    #[serde(default)]
    pub connector_type: String,
    #[serde(default)]
    pub thermal_emf_uv: Option<f64>,
    #[serde(default)]
    pub lead_resistance_ohm: Option<f64>,
}

fn default_fixed_std_function() -> String {
    "OHM".to_string()
}

fn default_fixed_std_ref_temp_c() -> f64 {
    23.0
}

/// Metadata stored on `InstrumentFamily::FixedPointStandard` footprints (e.g. manual precision
/// resistance standards such as Fluke 742A, ESI SR104, Guildline 9330, or DC voltage standards).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedPointStandardMetadata {
    /// Function/quantity of this fixed standard (e.g. `"OHM"`, `"OHM2W"`, `"DCV"`).
    #[serde(default = "default_fixed_std_function")]
    pub function: String,
    /// Nominal cardinal source point in SI units (e.g. `10_000.0` for a 10 kOhm standard).
    #[serde(default)]
    pub nominal_value_si: f64,
    /// Exact calibrated value at `ref_temp_c` in SI units (defaults to `nominal_value_si` if unset).
    #[serde(default)]
    pub calibrated_value_si: f64,
    /// Expanded ($k=2$, 95%) calibration uncertainty in ppm.
    #[serde(default)]
    pub uncertainty_ppm: f64,
    /// First-order temperature coefficient alpha in ppm/°C around `ref_temp_c`.
    #[serde(default)]
    pub tc_alpha_ppm_per_c: f64,
    /// Second-order temperature coefficient beta in ppm/°C² around `ref_temp_c`.
    #[serde(default)]
    pub tc_beta_ppm_per_c2: f64,
    /// Reference temperature T_ref in °C (default 23.0 °C).
    #[serde(default = "default_fixed_std_ref_temp_c")]
    pub ref_temp_c: f64,
    /// Calibration date string (ISO-8601 `YYYY-MM-DD`).
    #[serde(default)]
    pub calibration_date: String,
    /// Maximum permissible dissipation power in Watts (e.g. `0.1` W).
    #[serde(default)]
    pub max_power_w: Option<f64>,
}

impl Default for FixedPointStandardMetadata {
    fn default() -> Self {
        Self {
            function: default_fixed_std_function(),
            nominal_value_si: 10_000.0,
            calibrated_value_si: 10_000.0,
            uncertainty_ppm: 1.0,
            tc_alpha_ppm_per_c: 0.0,
            tc_beta_ppm_per_c2: 0.0,
            ref_temp_c: default_fixed_std_ref_temp_c(),
            calibration_date: String::new(),
            max_power_w: Some(0.1),
        }
    }
}

impl FixedPointStandardMetadata {
    /// Evaluates the temperature-corrected reference value
    /// `R(T) = R_cal * (1 + alpha*(T - T_ref) + beta*(T - T_ref)^2)` where alpha/beta are in ppm.
    pub fn value_at_temp(&self, temp_c: f64) -> f64 {
        let base = if self.calibrated_value_si.is_finite() && self.calibrated_value_si.abs() > 0.0 {
            self.calibrated_value_si
        } else {
            self.nominal_value_si
        };
        let dt = temp_c - self.ref_temp_c;
        let corr_ppm = self.tc_alpha_ppm_per_c * dt + self.tc_beta_ppm_per_c2 * dt * dt;
        base * (1.0 + corr_ppm * 1e-6)
    }

    /// Evaluates effective expanded ($k=2$) uncertainty in ppm at `temp_c`, propagating ambient
    /// temperature uncertainty `temp_uncert_c` ($k=2$) through `|dR/dT|`.
    pub fn uncertainty_at_temp_ppm(&self, temp_c: f64, temp_uncert_c: f64) -> f64 {
        let dt = temp_c - self.ref_temp_c;
        let local_tc_ppm_per_c =
            (self.tc_alpha_ppm_per_c + 2.0 * self.tc_beta_ppm_per_c2 * dt).abs();
        let u_temp_ppm = if temp_uncert_c.is_finite() && temp_uncert_c > 0.0 {
            local_tc_ppm_per_c * temp_uncert_c
        } else {
            0.0
        };
        self.uncertainty_ppm.abs().hypot(u_temp_ppm)
    }

    /// Checks whether a DMM test current exceeds `max_power_w` (`I^2 * R > P_max`).
    pub fn exceeds_max_power(&self, test_current_a: f64) -> Option<(f64, f64)> {
        let p_max = self.max_power_w.filter(|p| p.is_finite() && *p > 0.0)?;
        let r = self.nominal_value_si.abs();
        let p_diss = test_current_a * test_current_a * r;
        (p_diss > p_max).then_some((p_diss, p_max))
    }

    /// Returns true if this fixed standard matches a test point's function and nominal value
    /// (within 2% nominal tolerance, handling both `"OHM"` / `"OHM4W"` / `"OHM2W"`).
    pub fn matches_point(&self, function: &str, nominal_si: f64) -> bool {
        let std_fn = self.function.trim().to_ascii_uppercase();
        let pt_fn = function.trim().to_ascii_uppercase();
        let fn_match = if std_fn == "OHM" || std_fn == "OHM4W" || std_fn == "OHM2W" {
            matches!(pt_fn.as_str(), "OHM" | "OHM4W" | "OHM2W" | "RES" | "FRES")
        } else {
            std_fn == pt_fn
        };
        if !fn_match || self.nominal_value_si.abs() <= 0.0 {
            return false;
        }
        ((nominal_si.abs() - self.nominal_value_si.abs()).abs() / self.nominal_value_si.abs())
            <= 0.02
    }
}

/// Persistent physical asset record stored in the lab [`FootprintInventory`].
///
/// Independent of setup role ([`InstrumentType`]), allowing the same physical unit to be
/// assigned as DUT in one run and Measurement Reference in another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstrumentFootprint {
    pub footprint_id: FootprintId,
    pub display_tag: String,
    #[serde(default)]
    pub serial_number: String,
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub model: String,
    pub family: InstrumentFamily,
    pub driver_id: String,
    #[serde(default)]
    pub user_notes: String,
    #[serde(default)]
    pub pdf_report_path: Option<String>,
    #[serde(default)]
    pub pdf_report_sha256: Option<String>,
    #[serde(default)]
    pub cal_report_id: Option<String>,
    #[serde(default)]
    pub interconnect: Option<InterconnectMetadata>,
    #[serde(default)]
    pub fixed_point_standard: Option<FixedPointStandardMetadata>,
}

/// Persistent collection of all known laboratory instrument and interconnect footprints.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FootprintInventory {
    pub footprints: BTreeMap<FootprintId, InstrumentFootprint>,
}

impl FootprintInventory {
    pub fn upsert(&mut self, footprint: InstrumentFootprint) {
        self.footprints
            .insert(footprint.footprint_id.clone(), footprint);
    }

    pub fn get(&self, id: &FootprintId) -> Option<&InstrumentFootprint> {
        self.footprints.get(id)
    }

    pub fn remove(&mut self, id: &FootprintId) -> Option<InstrumentFootprint> {
        self.footprints.remove(id)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

/// Binding of one persistent [`InstrumentFootprint`] into a specific calibration [`BenchSetup`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstrumentInstance {
    pub footprint_id: FootprintId,
    pub instrument_type: InstrumentType,
    pub enabled: bool,
    #[serde(default)]
    pub selected_spec_interval: Option<String>,
    #[serde(default)]
    pub pre_commands: Option<String>,
    #[serde(default)]
    pub endpoint_override: Option<String>,
}

/// Dynamic 1-to-8+ instrument bench configuration referencing persistent footprints.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BenchSetup {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub instances: Vec<InstrumentInstance>,
}

impl BenchSetup {
    /// Returns all currently enabled instrument instances in this bench setup.
    pub fn active_instances(&self) -> Vec<&InstrumentInstance> {
        self.instances.iter().filter(|i| i.enabled).collect()
    }

    /// Returns all currently enabled instrument instances paired with their persistent
    /// [`InstrumentFootprint`] metadata from `inventory`.
    pub fn active_instances_with_footprint<'a>(
        &'a self,
        inventory: &'a FootprintInventory,
    ) -> Vec<(&'a InstrumentInstance, &'a InstrumentFootprint)> {
        self.instances
            .iter()
            .filter(|i| i.enabled)
            .filter_map(|i| inventory.get(&i.footprint_id).map(|fp| (i, fp)))
            .collect()
    }

    /// Returns all currently enabled instrument instances assigned to a specific functional role.
    pub fn active_instances_by_role(&self, role: InstrumentType) -> Vec<&InstrumentInstance> {
        self.instances
            .iter()
            .filter(|i| i.enabled && i.instrument_type == role)
            .collect()
    }

    /// Returns all currently enabled instrument instances whose registered driver supports `func`.
    /// Supports multiple instances of the same instrument model on distinct addresses.
    pub fn active_instances_with_capability<'a>(
        &'a self,
        inventory: &'a FootprintInventory,
        registry: &DriverRegistry,
        func: DriverFunction,
    ) -> Vec<(&'a InstrumentInstance, &'a InstrumentFootprint)> {
        self.active_instances_with_footprint(inventory)
            .into_iter()
            .filter(|(_, fp)| {
                registry
                    .get(&fp.driver_id)
                    .is_some_and(|drv| drv.metadata().supported_functions.contains(&func))
            })
            .collect()
    }

    /// Returns all currently enabled instrument instances matching `driver_id` (case-insensitive).
    /// Supports multiple copies of the same physical model on distinct addresses.
    pub fn active_instances_for_driver<'a>(
        &'a self,
        inventory: &'a FootprintInventory,
        driver_id: &str,
    ) -> Vec<(&'a InstrumentInstance, &'a InstrumentFootprint)> {
        self.active_instances_with_footprint(inventory)
            .into_iter()
            .filter(|(_, fp)| fp.driver_id.eq_ignore_ascii_case(driver_id))
            .collect()
    }

    /// Returns `true` if at least one active instance in this bench setup supports `func`.
    pub fn has_active_capability(
        &self,
        inventory: &FootprintInventory,
        registry: &DriverRegistry,
        func: DriverFunction,
    ) -> bool {
        !self
            .active_instances_with_capability(inventory, registry, func)
            .is_empty()
    }

    /// Returns `true` if at least one active non-source AC transfer / wideband measurement standard
    /// (e.g. Fluke 5790A/5790B) is enabled in this bench setup.
    pub fn has_active_ac_transfer_standard(
        &self,
        inventory: &FootprintInventory,
        registry: &DriverRegistry,
    ) -> bool {
        self.active_instances_with_footprint(inventory)
            .into_iter()
            .any(|(_, fp)| {
                if matches!(
                    fp.family,
                    InstrumentFamily::Calibrator
                        | InstrumentFamily::Source
                        | InstrumentFamily::Interconnect
                        | InstrumentFamily::Interface
                ) {
                    return false;
                }
                registry.get(&fp.driver_id).is_some_and(|drv| {
                    drv.metadata()
                        .supported_functions
                        .contains(&DriverFunction::WidebandAc)
                })
            })
    }

    /// Returns `true` if at least one active resistance bridge (capability
    /// [`DriverFunction::BridgeResistance`]) is enabled in this bench setup.
    pub fn has_active_dcc_bridge(
        &self,
        inventory: &FootprintInventory,
        registry: &DriverRegistry,
    ) -> bool {
        self.has_active_capability(inventory, registry, DriverFunction::BridgeResistance)
    }

    /// Returns `true` if at least one active primary reference DMM or voltmeter/nanovoltmeter
    /// (excluding AC transfer standards and DCC resistance bridges) is enabled in this bench setup.
    pub fn has_active_reference_dmm(
        &self,
        inventory: &FootprintInventory,
        registry: &DriverRegistry,
    ) -> bool {
        self.active_instances_with_footprint(inventory)
            .into_iter()
            .any(|(_, fp)| {
                if !matches!(
                    fp.family,
                    InstrumentFamily::Multimeter | InstrumentFamily::Voltmeter
                ) {
                    return false;
                }
                let Some(drv) = registry.get(&fp.driver_id) else {
                    return true;
                };
                let funcs = &drv.metadata().supported_functions;
                !funcs.contains(&DriverFunction::WidebandAc)
                    && !funcs.contains(&DriverFunction::BridgeResistance)
            })
    }

    /// Detects duplicate non-empty `endpoint_override` addresses across active instances so
    /// multiple instances of the same instrument model are permitted on distinct addresses
    /// while accidental address collisions are rejected.
    pub fn duplicate_endpoint_overrides(&self) -> Vec<(String, Vec<FootprintId>)> {
        let mut by_ep: BTreeMap<String, Vec<FootprintId>> = BTreeMap::new();
        for inst in self.active_instances() {
            if let Some(raw) = inst.endpoint_override.as_deref() {
                let norm = raw.trim().to_ascii_lowercase();
                if !norm.is_empty() && norm != "sim" && norm != "simulated" {
                    by_ep
                        .entry(norm)
                        .or_default()
                        .push(inst.footprint_id.clone());
                }
            }
        }
        by_ep.into_iter().filter(|(_, ids)| ids.len() > 1).collect()
    }

    /// Formats the canonical 0.8.x Calibration Specifications row label:
    /// `"<Tag/ID> — <Type> — <Family> — <Model>"` with zero hardcoded instrument bleed.
    pub fn spec_selector_label(
        instance: &InstrumentInstance,
        inventory: &FootprintInventory,
    ) -> String {
        if let Some(fp) = inventory.get(&instance.footprint_id) {
            let tag = if fp.display_tag.trim().is_empty() {
                fp.footprint_id.as_str()
            } else {
                fp.display_tag.as_str()
            };
            let model = if fp.manufacturer.is_empty() {
                fp.model.clone()
            } else {
                format!("{} {}", fp.manufacturer, fp.model)
            };
            format!(
                "{tag} — {} — {} — {}",
                instance.instrument_type.label(),
                fp.family.label(),
                model.trim()
            )
        } else {
            format!(
                "{} — {} — Unknown",
                instance.footprint_id,
                instance.instrument_type.label()
            )
        }
    }

    /// Computes the intersected hardware input protection envelope across all enabled downstream
    /// measurement/reference/standard instruments present in this bench setup.
    pub fn active_protection_envelope(
        &self,
        inventory: &FootprintInventory,
        registry: &DriverRegistry,
    ) -> InputProtectionEnvelope {
        let mut combined = InputProtectionEnvelope::default();
        for inst in self.active_instances() {
            let Some(fp) = inventory.get(&inst.footprint_id) else {
                continue;
            };
            let Some(drv) = registry.get(&fp.driver_id) else {
                continue;
            };
            combined = combined.intersect(&drv.metadata().protection_envelope);
        }
        combined
    }
}

fn standard_calibrator_terminals(has_rs232: bool) -> Vec<TerminalSpec> {
    let mut terms = vec![
        TerminalSpec::new("HI", "OUTPUT HI", Some(1100)),
        TerminalSpec::new("LO", "OUTPUT LO", Some(1100)),
        TerminalSpec::new("SENSE_HI", "SENSE HI", Some(250)),
        TerminalSpec::new("SENSE_LO", "SENSE LO", Some(250)),
        TerminalSpec::new("GUARD", "GUARD", Some(250)),
        TerminalSpec::new("AUX_I", "AUX CURRENT", Some(250)),
        TerminalSpec::new("IEEE-488", "IEEE-488", None),
    ];
    if has_rs232 {
        terms.push(TerminalSpec::new("RS232", "RS-232", None));
    }
    terms.push(TerminalSpec::new("EARTH", "EARTH", None));
    terms
}

fn datron_calibrator_terminals() -> Vec<TerminalSpec> {
    vec![
        TerminalSpec::new("HI", "OUTPUT HI", Some(1100)),
        TerminalSpec::new("LO", "OUTPUT LO", Some(1100)),
        TerminalSpec::new("SENSE_HI", "SENSE HI", Some(250)),
        TerminalSpec::new("SENSE_LO", "SENSE LO", Some(250)),
        TerminalSpec::new("I_PLUS", "I+ (CURRENT HI)", Some(250)),
        TerminalSpec::new("I_MINUS", "I- (CURRENT LO)", Some(250)),
        TerminalSpec::new("GUARD", "GUARD", Some(250)),
        TerminalSpec::new("IEEE-488", "IEEE-488", None),
        TerminalSpec::new("EARTH", "EARTH", None),
    ]
}

fn fluke_5440b_terminals() -> Vec<TerminalSpec> {
    vec![
        TerminalSpec::new("HI", "OUTPUT HI", Some(1100)),
        TerminalSpec::new("LO", "OUTPUT LO", Some(1100)),
        TerminalSpec::new("SENSE_HI", "SENSE HI", Some(250)),
        TerminalSpec::new("SENSE_LO", "SENSE LO", Some(250)),
        TerminalSpec::new("GUARD", "GUARD", Some(250)),
        TerminalSpec::new("DIV_HI", "DIVIDED HI", Some(3)),
        TerminalSpec::new("DIV_LO", "DIVIDED LO", Some(3)),
        TerminalSpec::new("IEEE-488", "IEEE-488", None),
        TerminalSpec::new("EARTH", "EARTH", None),
    ]
}

fn standard_dmm_terminals(max_v: u32, multi_input: bool, has_20a: bool) -> Vec<TerminalSpec> {
    let mut terms = vec![
        TerminalSpec::new("HI", "INPUT HI", Some(max_v)),
        TerminalSpec::new("LO", "INPUT LO / I-", Some(max_v)),
        TerminalSpec::new("SENSE_HI", "SENSE HI", Some(200)),
        TerminalSpec::new("SENSE_LO", "SENSE LO", Some(200)),
        TerminalSpec::new("GUARD", "GUARD", Some(200)),
        TerminalSpec::new("AMPS_I", "AMPS (I HI)", Some(250)),
    ];
    if has_20a {
        terms.push(TerminalSpec::new("AMPS_20A", "AMPS 20A", Some(250)));
    }
    if multi_input {
        terms.push(TerminalSpec::new("REAR_HI", "REAR INPUT HI", Some(max_v)));
        terms.push(TerminalSpec::new("REAR_LO", "REAR INPUT LO", Some(max_v)));
        terms.push(TerminalSpec::new(
            "REAR_SENSE_HI",
            "REAR SENSE HI",
            Some(200),
        ));
        terms.push(TerminalSpec::new(
            "REAR_SENSE_LO",
            "REAR SENSE LO",
            Some(200),
        ));
        terms.push(TerminalSpec::new("REAR_GUARD", "REAR GUARD", Some(200)));
        terms.push(TerminalSpec::new("REAR_AMPS_I", "REAR AMPS (I)", Some(250)));
    }
    terms.push(TerminalSpec::new("IEEE-488", "IEEE-488", None));
    terms.push(TerminalSpec::new("EARTH", "EARTH", None));
    terms
}

/// Datron 1281 front and Option-30 dual rear panel terminals (`INPUT FRONT`, `INPUT CH_A`, `INPUT CH_B`).
fn datron_1281_terminals() -> Vec<TerminalSpec> {
    vec![
        // Front panel binding posts
        TerminalSpec::new("HI", "FRONT INPUT HI", Some(1000)),
        TerminalSpec::new("LO", "FRONT INPUT LO", Some(1000)),
        TerminalSpec::new("SENSE_HI", "FRONT SENSE HI", Some(250)),
        TerminalSpec::new("SENSE_LO", "FRONT SENSE LO", Some(250)),
        TerminalSpec::new("AMPS_I", "FRONT AMPS (I)", Some(250)),
        // Rear panel Input Channel A (Option 30)
        TerminalSpec::new("REAR_A_HI", "REAR CH A HI", Some(1000)),
        TerminalSpec::new("REAR_A_LO", "REAR CH A LO", Some(1000)),
        TerminalSpec::new("REAR_A_SENSE_HI", "REAR CH A SENSE HI", Some(250)),
        TerminalSpec::new("REAR_A_SENSE_LO", "REAR CH A SENSE LO", Some(250)),
        TerminalSpec::new("REAR_A_GUARD", "REAR CH A GUARD", Some(250)),
        TerminalSpec::new("REAR_A_AMPS_I", "REAR CH A AMPS (I)", Some(250)),
        // Rear panel Input Channel B (Option 30 dual-channel ratio/diff)
        TerminalSpec::new("REAR_B_HI", "REAR CH B HI", Some(1000)),
        TerminalSpec::new("REAR_B_LO", "REAR CH B LO", Some(1000)),
        TerminalSpec::new("REAR_B_SENSE_HI", "REAR CH B SENSE HI", Some(250)),
        TerminalSpec::new("REAR_B_SENSE_LO", "REAR CH B SENSE LO", Some(250)),
        TerminalSpec::new("REAR_B_GUARD", "REAR CH B GUARD", Some(250)),
        // Common guard, remote interface, and chassis earth
        TerminalSpec::new("GUARD", "GUARD", Some(250)),
        TerminalSpec::new("IEEE-488", "IEEE-488", None),
        TerminalSpec::new("EARTH", "EARTH", None),
    ]
}

fn two_end_terminals(pairs: &[(&str, &str)], max_v: Option<u32>) -> Vec<TerminalSpec> {
    let mut out = Vec::with_capacity(pairs.len() * 2);
    for (id, label) in pairs {
        out.push(TerminalSpec::new(
            &format!("A_{id}"),
            &format!("END A {label}"),
            max_v,
        ));
    }
    for (id, label) in pairs {
        out.push(TerminalSpec::new(
            &format!("B_{id}"),
            &format!("END B {label}"),
            max_v,
        ));
    }
    out
}

fn standard_cal_intervals() -> Vec<DriverSpecInterval> {
    vec![
        DriverSpecInterval::new("24h", "24 Hours"),
        DriverSpecInterval::new("90d", "90 Days"),
        DriverSpecInterval::new("1y", "1 Year"),
    ]
}

fn builtin_driver_catalog() -> Vec<InstrumentDriverMeta> {
    use DriverFunction::*;
    let mfc_funcs = vec![
        DcVolts,
        AcVolts,
        DcCurrent,
        AcCurrent,
        Resistance2W,
        Resistance4W,
        WidebandAc,
    ];
    let dmm_funcs = vec![
        DcVolts,
        AcVolts,
        DcCurrent,
        AcCurrent,
        Resistance2W,
        Resistance4W,
        Frequency,
    ];

    vec![
        // Multifunction Calibrators
        InstrumentDriverMeta {
            driver_id: "fluke_5700a".into(),
            manufacturer: "Fluke".into(),
            model: "5700A".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: mfc_funcs.clone(),
            terminals: standard_calibrator_terminals(true),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(1),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5700aep".into(),
            manufacturer: "Fluke".into(),
            model: "5700A/EP".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: mfc_funcs.clone(),
            terminals: standard_calibrator_terminals(true),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(1),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5720a".into(),
            manufacturer: "Fluke".into(),
            model: "5720A".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: mfc_funcs.clone(),
            terminals: standard_calibrator_terminals(true),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(1),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5730a".into(),
            manufacturer: "Fluke".into(),
            model: "5730A".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: mfc_funcs.clone(),
            terminals: standard_calibrator_terminals(true),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(1),
        },
        InstrumentDriverMeta {
            driver_id: "datron_4708".into(),
            manufacturer: "Datron".into(),
            model: "4708".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, AcVolts, DcCurrent, AcCurrent, Resistance4W],
            terminals: datron_calibrator_terminals(),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "datron_4808".into(),
            manufacturer: "Datron".into(),
            model: "4808".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: mfc_funcs,
            terminals: datron_calibrator_terminals(),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "datron_4200a".into(),
            manufacturer: "Datron".into(),
            model: "4200A".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: vec![AcVolts, AcCurrent],
            terminals: datron_calibrator_terminals(),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("180d", "180 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5440b".into(),
            manufacturer: "Fluke".into(),
            model: "5440A/B".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts],
            terminals: fluke_5440b_terminals(),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("180d", "180 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(3),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5450a".into(),
            manufacturer: "Fluke".into(),
            model: "5450A".into(),
            family: InstrumentFamily::Calibrator,
            control_mode: ControlMode::Remote,
            supported_functions: vec![Resistance4W, Resistance2W],
            terminals: standard_calibrator_terminals(false),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(14),
        },
        // Programmable Sources, SMUs & Electrometers
        InstrumentDriverMeta {
            driver_id: "arroyo_5300".into(),
            manufacturer: "Arroyo".into(),
            model: "5300 TECSource".into(),
            family: InstrumentFamily::Source,
            control_mode: ControlMode::Remote,
            supported_functions: vec![Temperature],
            terminals: vec![
                TerminalSpec::new("TEC_POS", "TEC +", Some(15)),
                TerminalSpec::new("TEC_NEG", "TEC -", Some(15)),
                TerminalSpec::new("SENSOR_HI", "SENSOR HI", Some(5)),
                TerminalSpec::new("SENSOR_LO", "SENSOR LO", Some(5)),
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "keithley_2450".into(),
            manufacturer: "Keithley".into(),
            model: "2450 SMU".into(),
            family: InstrumentFamily::Smu,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, DcCurrent, Resistance2W, Resistance4W],
            terminals: vec![
                TerminalSpec::new("FORCE_HI", "FORCE HI", Some(210)),
                TerminalSpec::new("FORCE_LO", "FORCE LO", Some(210)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(210)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(210)),
                TerminalSpec::new("GUARD", "GUARD", Some(210)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("LAN", "LAN", None),
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(210.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: Some(1.05),
                max_ac_amps_rms: None,
                max_sense_peak_volts: Some(210.0),
            },
            default_gpib_pad: Some(18),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_237".into(),
            manufacturer: "Keithley".into(),
            model: "236/237/238 HV SMU".into(),
            family: InstrumentFamily::Smu,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, DcCurrent],
            terminals: vec![
                TerminalSpec::new("OUTPUT_HI", "OUTPUT HI", Some(1100)),
                TerminalSpec::new("OUTPUT_LO", "OUTPUT LO", Some(1100)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(1100)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(1100)),
                TerminalSpec::new("GUARD", "GUARD", Some(1100)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1100.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: Some(0.1),
                max_ac_amps_rms: None,
                max_sense_peak_volts: Some(1100.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_2510".into(),
            manufacturer: "Keithley".into(),
            model: "2510 TEC SourceMeter".into(),
            family: InstrumentFamily::Smu,
            control_mode: ControlMode::Remote,
            supported_functions: vec![Temperature, Resistance4W],
            terminals: vec![
                TerminalSpec::new("TEC_HI", "TEC HI", Some(10)),
                TerminalSpec::new("TEC_LO", "TEC LO", Some(10)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(10)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(10)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(15),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_6517b".into(),
            manufacturer: "Keithley".into(),
            model: "6517A/B Electrometer".into(),
            family: InstrumentFamily::Electrometer,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, DcCurrent, Resistance2W, Temperature],
            terminals: vec![
                TerminalSpec::new("TRIAX_HI", "INPUT TRIAX HI", Some(210)),
                TerminalSpec::new("LO", "INPUT LO", Some(210)),
                TerminalSpec::new("GUARD", "GUARD", Some(210)),
                TerminalSpec::new("V_SOURCE_HI", "V-SOURCE HI", Some(1000)),
                TerminalSpec::new("V_SOURCE_LO", "V-SOURCE LO", Some(1000)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(210.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: Some(0.02),
                max_ac_amps_rms: None,
                max_sense_peak_volts: None,
            },
            default_gpib_pad: Some(27),
        },
        // Reference Multimeters & AC Standards
        InstrumentDriverMeta {
            driver_id: "hp_3458a".into(),
            manufacturer: "HP/Keysight".into(),
            model: "3458A".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, false, false),
            spec_intervals: vec![
                DriverSpecInterval::new("24h", "24 Hours"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
                DriverSpecInterval::new("2y", "2 Years"),
            ],
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(700.0),
                max_ac_volt_hz: Some(1.0e8),
                max_dc_amps: Some(1.05),
                max_ac_amps_rms: Some(1.05),
                max_sense_peak_volts: Some(200.0),
            },
            default_gpib_pad: Some(22),
        },
        InstrumentDriverMeta {
            driver_id: "datron_1281".into(),
            manufacturer: "Datron".into(),
            model: "1281".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: datron_1281_terminals(),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(1000.0),
                max_ac_volt_hz: Some(3.0e7),
                max_dc_amps: Some(1.05),
                max_ac_amps_rms: Some(1.05),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "datron_1271".into(),
            manufacturer: "Datron".into(),
            model: "1271".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, true, false),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(1000.0),
                max_ac_volt_hz: Some(3.0e7),
                max_dc_amps: Some(1.05),
                max_ac_amps_rms: Some(1.05),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "datron_4950".into(),
            manufacturer: "Datron".into(),
            model: "4950".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, false, false),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(1000.0),
                max_ac_volt_hz: Some(3.0e7),
                max_dc_amps: Some(1.05),
                max_ac_amps_rms: Some(1.05),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_8508a".into(),
            manufacturer: "Fluke".into(),
            model: "8508A".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, true, true),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(1000.0),
                max_ac_volt_hz: Some(1.0e8),
                max_dc_amps: Some(20.0),
                max_ac_amps_rms: Some(20.0),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(10),
        },
        InstrumentDriverMeta {
            driver_id: "fluke_5790a".into(),
            manufacturer: "Fluke".into(),
            model: "5790A".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![AcVolts, DcVolts, WidebandAc],
            terminals: vec![
                TerminalSpec::new("INPUT_1", "INPUT 1", Some(1000)),
                TerminalSpec::new("INPUT_2_HI", "INPUT 2 FORCE HI", Some(1000)),
                TerminalSpec::new("INPUT_2_LO", "INPUT 2 FORCE LO", Some(1000)),
                TerminalSpec::new("AMPS_I", "AMPS (I)", Some(250)),
                TerminalSpec::new("WIDEBAND", "WIDEBAND N", Some(7)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(1000.0),
                max_ac_volt_hz: Some(2.2e8),
                max_dc_amps: None,
                max_ac_amps_rms: None,
                max_sense_peak_volts: None,
            },
            default_gpib_pad: Some(6),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_2002".into(),
            manufacturer: "Keithley".into(),
            model: "2002".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, false, false),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(750.0),
                max_ac_volt_hz: Some(2.0e7),
                max_dc_amps: Some(2.1),
                max_ac_amps_rms: Some(2.1),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_2001".into(),
            manufacturer: "Keithley".into(),
            model: "2001".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs.clone(),
            terminals: standard_dmm_terminals(1000, false, false),
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(750.0),
                max_ac_volt_hz: Some(2.0e7),
                max_dc_amps: Some(2.1),
                max_ac_amps_rms: Some(2.1),
                max_sense_peak_volts: Some(250.0),
            },
            default_gpib_pad: Some(16),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_dmm6500".into(),
            manufacturer: "Keithley".into(),
            model: "DMM6500".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![
                DcVolts,
                AcVolts,
                DcCurrent,
                AcCurrent,
                Resistance2W,
                Resistance4W,
                Frequency,
                Temperature,
            ],
            terminals: vec![
                TerminalSpec::new("HI", "INPUT HI", Some(1000)),
                TerminalSpec::new("LO", "INPUT LO", Some(1000)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(350)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(350)),
                TerminalSpec::new("AMPS_I", "AMPS 3A", Some(250)),
                TerminalSpec::new("AMPS_10A", "AMPS 10A", Some(250)),
                TerminalSpec::new("LAN", "LAN", None),
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(750.0),
                max_ac_volt_hz: Some(3.0e5),
                max_dc_amps: Some(10.0),
                max_ac_amps_rms: Some(10.0),
                max_sense_peak_volts: Some(350.0),
            },
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "siglent_sdm3065x".into(),
            manufacturer: "Siglent".into(),
            model: "SDM3065X".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: dmm_funcs,
            terminals: vec![
                TerminalSpec::new("HI", "INPUT HI", Some(1000)),
                TerminalSpec::new("LO", "INPUT LO", Some(1000)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(200)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(200)),
                TerminalSpec::new("GUARD", "GUARD", Some(200)),
                TerminalSpec::new("AMPS_I", "AMPS (I)", Some(250)),
                TerminalSpec::new("LAN", "LAN", None),
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(1000.0),
                max_ac_volts_rms: Some(750.0),
                max_ac_volt_hz: Some(2.0e7),
                max_dc_amps: Some(10.0),
                max_ac_amps_rms: Some(10.0),
                max_sense_peak_volts: Some(200.0),
            },
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "fluke_1529".into(),
            manufacturer: "Fluke".into(),
            model: "1529 Chub-E4".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![Temperature, Resistance4W],
            terminals: vec![
                TerminalSpec::new("CH1", "CH1 PROBE", Some(5)),
                TerminalSpec::new("CH2", "CH2 PROBE", Some(5)),
                TerminalSpec::new("CH3", "CH3 PROBE", Some(5)),
                TerminalSpec::new("CH4", "CH4 PROBE", Some(5)),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        // Nanovoltmeters / Voltmeters
        InstrumentDriverMeta {
            driver_id: "hp_34420a".into(),
            manufacturer: "HP/Agilent".into(),
            model: "34420A".into(),
            family: InstrumentFamily::Voltmeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, Resistance4W, Ratio],
            terminals: vec![
                TerminalSpec::new("CH1_HI", "CH1 HI", Some(120)),
                TerminalSpec::new("CH1_LO", "CH1 LO", Some(120)),
                TerminalSpec::new("CH2_HI", "CH2 HI", Some(12)),
                TerminalSpec::new("CH2_LO", "CH2 LO", Some(12)),
                TerminalSpec::new("EARTH", "EARTH", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
            ],
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(120.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: None,
                max_ac_amps_rms: None,
                max_sense_peak_volts: Some(12.0),
            },
            default_gpib_pad: Some(22),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_2182a".into(),
            manufacturer: "Keithley".into(),
            model: "2182A".into(),
            family: InstrumentFamily::Voltmeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts, Temperature],
            terminals: vec![
                TerminalSpec::new("CH1_HI", "CH1 HI", Some(120)),
                TerminalSpec::new("CH1_LO", "CH1 LO", Some(120)),
                TerminalSpec::new("CH2_HI", "CH2 HI", Some(12)),
                TerminalSpec::new("CH2_LO", "CH2 LO", Some(12)),
                TerminalSpec::new("EARTH", "EARTH", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
            ],
            spec_intervals: standard_cal_intervals(),
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(120.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: None,
                max_ac_amps_rms: None,
                max_sense_peak_volts: Some(12.0),
            },
            default_gpib_pad: Some(7),
        },
        InstrumentDriverMeta {
            driver_id: "keithley_182".into(),
            manufacturer: "Keithley".into(),
            model: "182".into(),
            family: InstrumentFamily::Voltmeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![DcVolts],
            terminals: vec![
                TerminalSpec::new("HI", "INPUT HI", Some(30)),
                TerminalSpec::new("LO", "INPUT LO", Some(30)),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope {
                max_dc_volts: Some(30.0),
                max_ac_volts_rms: None,
                max_ac_volt_hz: None,
                max_dc_amps: None,
                max_ac_amps_rms: None,
                max_sense_peak_volts: None,
            },
            default_gpib_pad: Some(7),
        },
        // Resistance Bridge
        InstrumentDriverMeta {
            driver_id: "mil_6010b".into(),
            manufacturer: "Measurements International".into(),
            model: "6010B".into(),
            family: InstrumentFamily::Multimeter,
            control_mode: ControlMode::Remote,
            supported_functions: vec![BridgeResistance, Ratio],
            terminals: vec![
                TerminalSpec::new("RX_C1", "Rx C1", Some(50)),
                TerminalSpec::new("RX_P1", "Rx P1", Some(50)),
                TerminalSpec::new("RX_P2", "Rx P2", Some(50)),
                TerminalSpec::new("RX_C2", "Rx C2", Some(50)),
                TerminalSpec::new("RS_C1", "Rs C1", Some(50)),
                TerminalSpec::new("RS_P1", "Rs P1", Some(50)),
                TerminalSpec::new("RS_P2", "Rs P2", Some(50)),
                TerminalSpec::new("RS_C2", "Rs C2", Some(50)),
                TerminalSpec::new("EARTH", "EARTH", None),
                TerminalSpec::new("ANALOG_GND", "ANALOG GND", None),
                TerminalSpec::new("DIGITAL_GND", "DIGITAL GND", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: Some(15),
        },
        // Fixed Point Standards, Manual Devices & Passive Interconnects
        InstrumentDriverMeta {
            driver_id: "fluke_732b".into(),
            manufacturer: "Fluke".into(),
            model: "732B".into(),
            family: InstrumentFamily::FixedPointStandard,
            control_mode: ControlMode::Manual,
            supported_functions: vec![DcVolts],
            terminals: vec![
                TerminalSpec::new("10V_HI", "10V +", Some(15)),
                TerminalSpec::new("10V_LO", "10V -", Some(15)),
                TerminalSpec::new("1V_HI", "1.018V +", Some(15)),
                TerminalSpec::new("1V_LO", "1.018V -", Some(15)),
                TerminalSpec::new("GUARD", "GUARD", Some(15)),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![
                DriverSpecInterval::new("30d", "30 Days"),
                DriverSpecInterval::new("90d", "90 Days"),
                DriverSpecInterval::new("1y", "1 Year"),
            ],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "fluke_742a".into(),
            manufacturer: "Fluke".into(),
            model: "742A".into(),
            family: InstrumentFamily::FixedPointStandard,
            control_mode: ControlMode::Manual,
            supported_functions: vec![Resistance4W],
            terminals: vec![
                TerminalSpec::new("C1", "C1 (HI)", Some(50)),
                TerminalSpec::new("P1", "P1 (SENSE HI)", Some(50)),
                TerminalSpec::new("P2", "P2 (SENSE LO)", Some(50)),
                TerminalSpec::new("C2", "C2 (LO)", Some(50)),
                TerminalSpec::new("GUARD", "CASE / GUARD", Some(50)),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "manual_fixed_resistor".into(),
            manufacturer: "Generic".into(),
            model: "Fixed Point Resistance Standard".into(),
            family: InstrumentFamily::FixedPointStandard,
            control_mode: ControlMode::Manual,
            supported_functions: vec![Resistance4W, Resistance2W],
            terminals: vec![
                TerminalSpec::new("C1", "C1 (HI)", Some(50)),
                TerminalSpec::new("P1", "P1 (SENSE HI)", Some(50)),
                TerminalSpec::new("P2", "P2 (SENSE LO)", Some(50)),
                TerminalSpec::new("C2", "C2 (LO)", Some(50)),
                TerminalSpec::new("GUARD", "CASE / GUARD", Some(50)),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "fluke_752a".into(),
            manufacturer: "Fluke".into(),
            model: "752A".into(),
            family: InstrumentFamily::ManualDevice,
            control_mode: ControlMode::Manual,
            supported_functions: vec![Ratio, DcVolts],
            terminals: vec![
                TerminalSpec::new("IN_HI", "INPUT HI", Some(1100)),
                TerminalSpec::new("IN_LO", "INPUT LO", Some(1100)),
                TerminalSpec::new("OUT_HI", "OUTPUT HI", Some(100)),
                TerminalSpec::new("OUT_LO", "OUTPUT LO", Some(100)),
                TerminalSpec::new("REF_HI", "REFERENCE HI", Some(15)),
                TerminalSpec::new("REF_LO", "REFERENCE LO", Some(15)),
                TerminalSpec::new("NULL_HI", "NULL DETECTOR HI", Some(15)),
                TerminalSpec::new("NULL_LO", "NULL DETECTOR LO", Some(15)),
                TerminalSpec::new("GUARD", "GUARD", Some(1100)),
                TerminalSpec::new("EARTH", "EARTH / CHASSIS", None),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "keithley_262".into(),
            manufacturer: "Keithley".into(),
            model: "262 Nanovolt Divider".into(),
            family: InstrumentFamily::ManualDevice,
            control_mode: ControlMode::Manual,
            supported_functions: vec![Ratio, DcVolts],
            terminals: vec![
                TerminalSpec::new("IN_HI", "INPUT HI", Some(100)),
                TerminalSpec::new("IN_LO", "INPUT LO", Some(100)),
                TerminalSpec::new("SENSE_HI", "SENSE HI", Some(100)),
                TerminalSpec::new("SENSE_LO", "SENSE LO", Some(100)),
                TerminalSpec::new("OUT_HI", "OUTPUT HI", Some(10)),
                TerminalSpec::new("OUT_LO", "OUTPUT LO", Some(10)),
                TerminalSpec::new("GUARD", "GUARD", Some(100)),
            ],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "generic_thp_sensor".into(),
            manufacturer: "Generic".into(),
            model: "THP Environmental Sensor".into(),
            family: InstrumentFamily::ManualDevice,
            control_mode: ControlMode::Hybrid,
            supported_functions: vec![Temperature, Humidity, Pressure],
            terminals: vec![TerminalSpec::new("PROBE", "AMBIENT PROBE", None)],
            spec_intervals: vec![DriverSpecInterval::new("1y", "1 Year")],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "generic_interconnect".into(),
            manufacturer: "Generic".into(),
            model: "Low-Thermal Interconnect".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("END_A", "END A", Some(1100)),
                TerminalSpec::new("END_B", "END B", Some(1100)),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_dcv_2w".into(),
            manufacturer: "Interconnect".into(),
            model: "DC Voltage Leads 2W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("HI", "HI"), ("LO", "LO")], Some(1000)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_hv_2w".into(),
            manufacturer: "Interconnect".into(),
            model: "High-voltage Leads 2W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("HI", "HI"), ("LO", "LO")], Some(2000)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_ptfe_kelvin_4w".into(),
            manufacturer: "Interconnect".into(),
            model: "PTFE Kelvin cable 4W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(
                &[
                    ("HI", "HI"),
                    ("LO", "LO"),
                    ("SENSE_HI", "SENSE HI"),
                    ("SENSE_LO", "SENSE LO"),
                ],
                Some(1000),
            ),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_ptfe_penta_5w".into(),
            manufacturer: "Interconnect".into(),
            model: "PTFE Penta-cable 5W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(
                &[
                    ("HI", "HI"),
                    ("LO", "LO"),
                    ("SENSE_HI", "SENSE HI"),
                    ("SENSE_LO", "SENSE LO"),
                    ("GUARD", "GUARD"),
                ],
                Some(1000),
            ),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_ptfe_octo_6w".into(),
            manufacturer: "Interconnect".into(),
            model: "PTFE Octo-cable 6W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(
                &[
                    ("HI", "HI"),
                    ("LO", "LO"),
                    ("SENSE_HI", "SENSE HI"),
                    ("SENSE_LO", "SENSE LO"),
                    ("GUARD", "GUARD"),
                    ("EARTH", "EARTH"),
                ],
                Some(1000),
            ),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_high_r_2w_guarded".into(),
            manufacturer: "Interconnect".into(),
            model: "2W high resistance cable guarded".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(
                &[("HI", "HI"), ("LO", "LO"), ("GUARD", "GUARD")],
                Some(1000),
            ),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_high_i_2w".into(),
            manufacturer: "Interconnect".into(),
            model: "High-current cable 2W".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("HI", "HI"), ("LO", "LO")], Some(250)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_coax_50_bnc".into(),
            manufacturer: "Interconnect".into(),
            model: "Coaxial 50 Ohm BNC".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("CENTER", "CENTER"), ("SHIELD", "SHIELD")], Some(500)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_coax_50_n".into(),
            manufacturer: "Interconnect".into(),
            model: "Coaxial 50 Ohm N".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("CENTER", "CENTER"), ("SHIELD", "SHIELD")], Some(1000)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_coax_50_uhf".into(),
            manufacturer: "Interconnect".into(),
            model: "Coaxial 50 Ohm UHF".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(&[("CENTER", "CENTER"), ("SHIELD", "SHIELD")], Some(500)),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_triax_guarded".into(),
            manufacturer: "Interconnect".into(),
            model: "Triaxial guarded".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: two_end_terminals(
                &[
                    ("CENTER", "CENTER"),
                    ("INNER_GUARD", "INNER GUARD"),
                    ("OUTER_SHIELD", "OUTER SHIELD"),
                ],
                Some(1000),
            ),
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interconnect_single_wire".into(),
            manufacturer: "Interconnect".into(),
            model: "Single wire".into(),
            family: InstrumentFamily::Interconnect,
            control_mode: ControlMode::Passive,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("END_A", "END A", Some(1000)),
                TerminalSpec::new("END_B", "END B", Some(1000)),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        // Communications Transport Backend Interfaces
        InstrumentDriverMeta {
            driver_id: "interface_vxi11".into(),
            manufacturer: "Interface".into(),
            model: "VXI-11 / LXI LAN Gateway".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("LAN", "LAN", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interface_prologix_lan".into(),
            manufacturer: "Interface".into(),
            model: "Prologix GPIB-ETHERNET".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("LAN", "LAN", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interface_prologix_usb".into(),
            manufacturer: "Interface".into(),
            model: "Prologix GPIB-USB".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interface_visa_gpib".into(),
            manufacturer: "Interface".into(),
            model: "NI-VISA / GPIB Controller".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("HOST", "HOST", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interface_serial".into(),
            manufacturer: "Interface".into(),
            model: "RS-232 / USB-Serial".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("USB", "USB", None),
                TerminalSpec::new("RS232", "RS-232", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
        InstrumentDriverMeta {
            driver_id: "interface_simulation".into(),
            manufacturer: "Interface".into(),
            model: "Pandora Simulation Bus".into(),
            family: InstrumentFamily::Interface,
            control_mode: ControlMode::Remote,
            supported_functions: vec![],
            terminals: vec![
                TerminalSpec::new("HOST", "HOST", None),
                TerminalSpec::new("IEEE-488", "IEEE-488", None),
                TerminalSpec::new("GUARD", "GUARD", None),
                TerminalSpec::new("EARTH", "EARTH", None),
            ],
            spec_intervals: vec![],
            protection_envelope: InputProtectionEnvelope::default(),
            default_gpib_pad: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_id_validation_rejects_empty_and_colons() {
        assert!(FootprintId::new("").is_err());
        assert!(FootprintId::new("   ").is_err());
        assert!(FootprintId::new("FP:BAD").is_err());
        assert!(FootprintId::new("FP BAD").is_err());
        let ok = FootprintId::new("  FP_DMM_1281_A ").expect("valid footprint id");
        assert_eq!(ok.as_str(), "FP_DMM_1281_A");
    }

    #[test]
    fn builtin_registry_contains_all_core_families() {
        let reg = DriverRegistry::with_builtin_drivers();
        assert!(reg.get("datron_4808").is_some());
        assert!(reg.get("datron_1281").is_some());
        assert!(reg.get("hp_3458a").is_some());
        assert!(reg.get("fluke_5720a").is_some());
        assert!(reg.get("fluke_5440b").is_some());
        assert!(reg.get("fluke_5450a").is_some());
        assert!(reg.get("fluke_732b").is_some());
        assert!(reg.get("generic_interconnect").is_some());
        assert!(reg.get("interconnect_generic").is_some());
        assert!(reg.get("keithley_dmm6500").is_some());
        assert!(reg.get("keithley_2450").is_some());
        assert!(reg.get("keithley_6517b").is_some());
        assert!(reg.get("keithley_262").is_some());
        assert!(reg.get("interconnect_ptfe_kelvin_4w").is_some());
        assert!(!reg.by_family(InstrumentFamily::Calibrator).is_empty());
        assert!(!reg.by_family(InstrumentFamily::Smu).is_empty());
        assert!(!reg.by_family(InstrumentFamily::Electrometer).is_empty());
        assert!(!reg.by_family(InstrumentFamily::Multimeter).is_empty());
        assert!(!reg.by_family(InstrumentFamily::Interconnect).is_empty());
    }

    #[test]
    fn bench_setup_computes_dynamic_protection_envelope_without_3458a_bleed() {
        let reg = DriverRegistry::with_builtin_drivers();
        let mut inv = FootprintInventory::default();
        let fp_cal = FootprintId::new("FP_CAL_4808_A").unwrap();
        let fp_dmm = FootprintId::new("FP_DMM_1281_A").unwrap();

        inv.upsert(InstrumentFootprint {
            footprint_id: fp_cal.clone(),
            display_tag: "4808-Main".into(),
            serial_number: "SN-000101".into(),
            manufacturer: "Datron".into(),
            model: "4808".into(),
            family: InstrumentFamily::Calibrator,
            driver_id: "datron_4808".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        inv.upsert(InstrumentFootprint {
            footprint_id: fp_dmm.clone(),
            display_tag: "1281-Ref".into(),
            serial_number: "SN-000202".into(),
            manufacturer: "Datron".into(),
            model: "1281".into(),
            family: InstrumentFamily::Multimeter,
            driver_id: "datron_1281".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });

        let setup = BenchSetup {
            name: "Datron 4808 via 1281".into(),
            description: String::new(),
            instances: vec![
                InstrumentInstance {
                    footprint_id: fp_cal.clone(),
                    instrument_type: InstrumentType::Dut,
                    enabled: true,
                    selected_spec_interval: Some("1y".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
                InstrumentInstance {
                    footprint_id: fp_dmm.clone(),
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: Some("90d".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
            ],
        };

        // Datron 1281 supports 1000 V ACV and 1.05 A direct DCI/ACI (protecting rear F1.6A H fuse F2).
        let env = setup.active_protection_envelope(&inv, &reg);
        assert_eq!(env.max_ac_volts_rms, Some(1000.0));
        assert_eq!(env.max_dc_amps, Some(1.05));

        // Labels must contain zero 3458A or 5720A strings.
        for inst in setup.active_instances() {
            let lbl = BenchSetup::spec_selector_label(inst, &inv);
            assert!(!lbl.contains("3458A"));
            assert!(!lbl.contains("5720A"));
        }
    }

    #[test]
    fn footprint_inventory_json_round_trip() {
        let mut inv = FootprintInventory::default();
        let id = FootprintId::new("FP_LEAD_01").unwrap();
        inv.upsert(InstrumentFootprint {
            footprint_id: id.clone(),
            display_tag: "Low-Thermal Copper Pair".into(),
            serial_number: "LT-01".into(),
            manufacturer: "Custom".into(),
            model: "PTFE Twisted Pair".into(),
            family: InstrumentFamily::Interconnect,
            driver_id: "generic_interconnect".into(),
            user_notes: "Tellurium copper spades".into(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: Some(InterconnectMetadata {
                wire_type: "PTFE OFHC 18AWG".into(),
                length_m: Some(1.2),
                connector_type: "Low-Thermal Spade".into(),
                thermal_emf_uv: Some(0.15),
                lead_resistance_ohm: Some(0.045),
            }),
            fixed_point_standard: None,
        });
        let json = inv.to_json_pretty().expect("serialize");
        let parsed = FootprintInventory::from_json(&json).expect("deserialize");
        assert_eq!(parsed, inv);
    }
}
