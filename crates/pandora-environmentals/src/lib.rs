//! Shared **Pandora Environmentals** crate (`pandora_environmentals`).
//!
//! Single canonical home for:
//! - Static laboratory identity (`LabIdentity`: lab name, location, optional lat/lon, operator, notes)
//! - Standardized laboratory environmental sensors (`LabSensorsConfig`: combined THP, separate
//!   T/RH/P channels, manual ambient fallback, and backward-compatible `ThpSensorConfig`)
//! - Strictly opt-in, offline-safe location-based general weather recording (`WeatherConfig`,
//!   `WeatherReading`, `spawn_weather_fetch`)
//! - Explicit freshness/staleness tracking (`FreshnessState`: `Fresh`, `Stale`, `Unknown` — never synthetic `0.0`)
//! - Operator-controlled inclusion policy (`EnvInclusionPolicy`: Analysis, Graphs, Reports + Tolerance Flagging)
//! - Environmental correlation helpers (`compute_env_correlation`)

pub mod analysis;
pub mod sensors;
pub mod weather;

pub use analysis::{
    compute_env_correlation, ChannelCorrelation, EnvCorrelationPoint, EnvCorrelationReport,
};
pub use sensors::{
    parse_cdaq_rtd_payload, parse_http_env_body, parse_numeric_field, parse_thp_csv,
    poll_lab_sensors_monitored, poll_thp_reading_monitored, query_lab_sensors, query_thp_reading,
    ChannelSensorConfig, CombinedThpSensorConfig, EnvCampaignSummary, EnvCampaignTracker,
    EnvSensorProtocol, LabEnvReading, LabSensorsConfig, ManualAmbientFallback, SensorTopology,
    ThpReading, ThpSensorConfig,
};
pub use weather::{
    fetch_location_weather, parse_open_meteo_current, parse_open_meteo_geocoding,
    spawn_weather_fetch, wmo_weather_code_description, WeatherConfig, WeatherPollState,
    WeatherReading,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Static laboratory details persisted locally; empty by default in shipped builds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LabIdentity {
    #[serde(default)]
    pub lab_name: String,
    /// Room/bench, city/region, postal code, or descriptive location.
    #[serde(default)]
    pub location: String,
    /// Optional explicit WGS84 latitude (degrees, -90..=90) for location weather.
    #[serde(default)]
    pub latitude: Option<f64>,
    /// Optional explicit WGS84 longitude (degrees, -180..=180) for location weather.
    #[serde(default)]
    pub longitude: Option<f64>,
    /// Optional operator / metrologist name.
    #[serde(default)]
    pub operator_name: String,
    /// Optional facility notes (omitted from reports when empty).
    #[serde(default)]
    pub facility_notes: String,
}

impl LabIdentity {
    pub fn is_empty(&self) -> bool {
        self.lab_name.trim().is_empty()
            && self.location.trim().is_empty()
            && self.operator_name.trim().is_empty()
            && self.facility_notes.trim().is_empty()
    }

    /// Formats a clean single-line header string for PDF reports / CSV metadata,
    /// omitting any unconfigured fields. Returns `None` when completely empty.
    pub fn format_report_line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.lab_name.trim().is_empty() {
            parts.push(format!("Lab: {}", self.lab_name.trim()));
        }
        if !self.location.trim().is_empty() {
            parts.push(format!("Location: {}", self.location.trim()));
        }
        if !self.operator_name.trim().is_empty() {
            parts.push(format!("Operator: {}", self.operator_name.trim()));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" | "))
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_temp_nominal() -> f64 {
    23.0
}

fn default_temp_tol() -> f64 {
    1.0
}

fn default_rh_min() -> f64 {
    30.0
}

fn default_rh_max() -> f64 {
    60.0
}

fn default_p_min() -> f64 {
    950.0
}

fn default_p_max() -> f64 {
    1050.0
}

/// Operator-controlled inclusion of lab sensors and optional outdoor weather in
/// Analysis, Graphs, and Reports, plus optional environmental tolerance flagging.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvInclusionPolicy {
    #[serde(default = "default_true")]
    pub include_lab_sensors_in_analysis: bool,
    #[serde(default = "default_true")]
    pub include_lab_sensors_in_graphs: bool,
    #[serde(default = "default_true")]
    pub include_lab_sensors_in_reports: bool,
    #[serde(default)]
    pub include_weather_in_analysis: bool,
    #[serde(default)]
    pub include_weather_in_graphs: bool,
    #[serde(default)]
    pub include_weather_in_reports: bool,
    /// Optional environmental tolerance flagging in analysis & reports.
    #[serde(default)]
    pub flag_env_tolerances: bool,
    #[serde(default = "default_temp_nominal")]
    pub temp_nominal_c: f64,
    #[serde(default = "default_temp_tol")]
    pub temp_tol_c: f64,
    #[serde(default = "default_rh_min")]
    pub rh_min_pct: f64,
    #[serde(default = "default_rh_max")]
    pub rh_max_pct: f64,
    #[serde(default = "default_p_min")]
    pub pressure_min_hpa: f64,
    #[serde(default = "default_p_max")]
    pub pressure_max_hpa: f64,
}

impl Default for EnvInclusionPolicy {
    fn default() -> Self {
        Self {
            include_lab_sensors_in_analysis: true,
            include_lab_sensors_in_graphs: true,
            include_lab_sensors_in_reports: true,
            include_weather_in_analysis: false,
            include_weather_in_graphs: false,
            include_weather_in_reports: false,
            flag_env_tolerances: false,
            temp_nominal_c: default_temp_nominal(),
            temp_tol_c: default_temp_tol(),
            rh_min_pct: default_rh_min(),
            rh_max_pct: default_rh_max(),
            pressure_min_hpa: default_p_min(),
            pressure_max_hpa: default_p_max(),
        }
    }
}

/// Explicit sample freshness / validity state. Disconnected or stale sensors
/// are always surfaced as `Stale` or `Unknown` — never synthetic `0.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreshnessState {
    Fresh { age_secs: u64 },
    Stale { age_secs: u64 },
    Unknown { reason: String },
}

impl FreshnessState {
    pub fn evaluate(
        timestamp_utc: Option<DateTime<Utc>>,
        now_utc: DateTime<Utc>,
        stale_after_secs: u64,
        missing_reason: &str,
    ) -> Self {
        match timestamp_utc {
            None => Self::Unknown {
                reason: missing_reason.to_string(),
            },
            Some(ts) => {
                let age = (now_utc - ts).num_seconds().max(0) as u64;
                if age <= stale_after_secs.max(1) {
                    Self::Fresh { age_secs: age }
                } else {
                    Self::Stale { age_secs: age }
                }
            }
        }
    }

    pub fn is_fresh(&self) -> bool {
        matches!(self, Self::Fresh { .. })
    }

    pub fn badge_text(&self) -> String {
        match self {
            Self::Fresh { age_secs } => format!("FRESH ({age_secs}s ago)"),
            Self::Stale { age_secs } => format!("STALE / UNKNOWN ({age_secs}s old)"),
            Self::Unknown { .. } => "UNKNOWN".to_string(),
        }
    }
}

/// Environmental tolerance check violation for a single reading.
#[derive(Debug, Clone, PartialEq)]
pub struct ToleranceViolation {
    pub channel: &'static str,
    pub observed: f64,
    pub allowed_min: f64,
    pub allowed_max: f64,
    pub unit: &'static str,
}

impl ToleranceViolation {
    pub fn format_short(&self) -> String {
        format!(
            "{} {:.2} {} outside [{:.2}..{:.2} {}]",
            self.channel, self.observed, self.unit, self.allowed_min, self.allowed_max, self.unit
        )
    }
}

/// Evaluates a `LabEnvReading` against `EnvInclusionPolicy` tolerance limits.
pub fn check_reading_tolerances(
    reading: &LabEnvReading,
    policy: &EnvInclusionPolicy,
) -> Vec<ToleranceViolation> {
    if !policy.flag_env_tolerances {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(t) = reading.temp_c {
        let lo = policy.temp_nominal_c - policy.temp_tol_c.abs();
        let hi = policy.temp_nominal_c + policy.temp_tol_c.abs();
        if t < lo || t > hi {
            out.push(ToleranceViolation {
                channel: "Temp",
                observed: t,
                allowed_min: lo,
                allowed_max: hi,
                unit: "°C",
            });
        }
    }
    if let Some(rh) = reading.rh_pct {
        if rh < policy.rh_min_pct || rh > policy.rh_max_pct {
            out.push(ToleranceViolation {
                channel: "RH",
                observed: rh,
                allowed_min: policy.rh_min_pct,
                allowed_max: policy.rh_max_pct,
                unit: "%RH",
            });
        }
    }
    if let Some(p) = reading.pressure_hpa {
        if p < policy.pressure_min_hpa || p > policy.pressure_max_hpa {
            out.push(ToleranceViolation {
                channel: "Pressure",
                observed: p,
                allowed_min: policy.pressure_min_hpa,
                allowed_max: policy.pressure_max_hpa,
                unit: "hPa",
            });
        }
    }
    out
}

/// Combined live environmental snapshot (lab sensors + optional outdoor weather).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EnvSnapshot {
    #[serde(default)]
    pub lab_reading: Option<LabEnvReading>,
    #[serde(default)]
    pub weather_reading: Option<WeatherReading>,
}

impl EnvSnapshot {
    pub fn lab_freshness(&self, now_utc: DateTime<Utc>, stale_after_secs: u64) -> FreshnessState {
        match &self.lab_reading {
            Some(r) if r.is_manual => FreshnessState::Fresh { age_secs: 0 },
            Some(r) => FreshnessState::evaluate(
                Some(r.timestamp_utc),
                now_utc,
                stale_after_secs,
                "No lab sensor sample yet",
            ),
            None => FreshnessState::Unknown {
                reason: "No lab sensor sample yet".to_string(),
            },
        }
    }

    pub fn weather_freshness(
        &self,
        now_utc: DateTime<Utc>,
        stale_after_secs: u64,
    ) -> FreshnessState {
        FreshnessState::evaluate(
            self.weather_reading.as_ref().map(|w| w.timestamp_utc),
            now_utc,
            stale_after_secs,
            "Weather not fetched / offline",
        )
    }
}

/// Unified top-level `Lab Configuration` shared by all Pandora applications
/// (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LabConfiguration {
    #[serde(default)]
    pub identity: LabIdentity,
    #[serde(default)]
    pub sensors: LabSensorsConfig,
    #[serde(default)]
    pub weather: WeatherConfig,
    #[serde(default)]
    pub inclusion: EnvInclusionPolicy,
}

impl LabConfiguration {
    /// Returns `true` if any laboratory identity, sensor, or weather feature is configured.
    pub fn has_any_configuration(&self) -> bool {
        !self.identity.is_empty() || self.sensors.is_active() || self.weather.enabled
    }

    /// Formats a clean optional outdoor weather attribution line for reports/exports
    /// when `include_weather_in_reports` is enabled and a weather reading is available.
    pub fn format_weather_report_line(&self, reading: Option<&WeatherReading>) -> Option<String> {
        if !self.inclusion.include_weather_in_reports {
            return None;
        }
        let w = reading?;
        if !w.has_any_value() {
            return None;
        }
        let loc = if w.resolved_location.trim().is_empty() {
            self.identity.location.trim()
        } else {
            w.resolved_location.trim()
        };
        Some(format!(
            "Outdoor Weather ({loc}): {} [{} @ {}]",
            w.format_compact(),
            w.source_attribution,
            w.timestamp_utc.format("%Y-%m-%d %H:%M UTC")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    #[test]
    fn default_lab_configuration_is_empty_and_opt_in() {
        let cfg = LabConfiguration::default();
        assert!(cfg.identity.is_empty());
        assert!(!cfg.sensors.is_active());
        assert!(!cfg.weather.enabled);
        assert!(!cfg.has_any_configuration());
        assert!(cfg.identity.format_report_line().is_none());
    }

    #[test]
    fn freshness_state_transitions_from_fresh_to_stale_without_zero_fallback() {
        let now = Utc::now();
        let fresh =
            FreshnessState::evaluate(Some(now - ChronoDuration::seconds(30)), now, 300, "none");
        assert!(fresh.is_fresh());
        assert!(fresh.badge_text().starts_with("FRESH"));

        let stale =
            FreshnessState::evaluate(Some(now - ChronoDuration::seconds(600)), now, 300, "none");
        assert!(!stale.is_fresh());
        assert!(stale.badge_text().contains("STALE"));

        let unknown = FreshnessState::evaluate(None, now, 300, "disconnected");
        assert!(!unknown.is_fresh());
        assert_eq!(unknown.badge_text(), "UNKNOWN");
    }

    #[test]
    fn lab_configuration_roundtrips_json_and_omits_empty_report_fields() {
        let mut cfg = LabConfiguration::default();
        cfg.identity.lab_name = "Primary Voltage Lab".to_string();
        cfg.identity.location = "Room 104, Metrology Wing".to_string();
        cfg.sensors.topology = SensorTopology::CombinedThp;
        cfg.sensors.combined.host = "192.0.2.42".to_string();
        cfg.sensors.combined.port = 10001;
        cfg.weather.enabled = true;
        cfg.inclusion.include_weather_in_reports = true;

        let json = serde_json::to_string_pretty(&cfg).expect("serialize");
        let parsed: LabConfiguration = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, cfg);

        let line = parsed.identity.format_report_line().expect("report line");
        assert!(line.contains("Primary Voltage Lab"));
        assert!(line.contains("Room 104"));
        assert!(
            !line.contains("Operator:"),
            "empty operator must be omitted"
        );
    }

    #[test]
    fn tolerance_checker_flags_only_out_of_range_channels() {
        let policy = EnvInclusionPolicy {
            flag_env_tolerances: true,
            temp_nominal_c: 23.0,
            temp_tol_c: 0.5,
            rh_min_pct: 35.0,
            rh_max_pct: 55.0,
            ..Default::default()
        };

        let reading = LabEnvReading {
            timestamp_utc: Utc::now(),
            temp_c: Some(24.1),
            rh_pct: Some(45.0),
            pressure_hpa: None,
            source: "Test".to_string(),
            is_manual: false,
            rtd_channels_c: Vec::new(),
        };
        let violations = check_reading_tolerances(&reading, &policy);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].channel, "Temp");
    }
}
