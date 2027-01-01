//! Standardized laboratory environmental sensors (Temperature, Relative Humidity,
//! Barometric Pressure) supporting:
//! - Combined THP probes: LAN TCP (`READ?3` / `READ?1` for Fluke 1620A DewK and
//!   BME280 THP servers), SCPI over TCP, and HTTP JSON/CSV endpoints
//! - Separate per-channel sensors (independent Temperature, Relative Humidity, and
//!   Barometric Pressure probes)
//! - Manual operator-entered ambient fallback (explicitly flagged as manual)
//! - Explicit freshness/staleness and `UNKNOWN` reporting (never synthetic `0.0`)

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SIM_THP_STEP: AtomicU64 = AtomicU64::new(0);

/// Legacy/compact connection settings for a LAN THP server or Fluke 1620A DewK thermo-hygrometer.
/// Retained for full backward compatibility with existing `.local.json` and monitor configs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThpSensorConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub timeout_ms: u64,
}

impl Default for ThpSensorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "127.0.0.1".to_string(),
            port: 10001,
            timeout_ms: 1500,
        }
    }
}

impl ThpSensorConfig {
    /// Creates an enabled THP sensor configuration for `host:port` with default `1500 ms` timeout.
    pub fn new_enabled(host: impl Into<String>, port: u16) -> Self {
        Self {
            enabled: true,
            host: host.into(),
            port,
            timeout_ms: 1500,
        }
    }
}

/// Single timestamped environmental reading from a LAN THP sensor or Fluke 1620A DewK.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThpReading {
    pub timestamp: DateTime<Utc>,
    pub temp_c: f64,
    pub rh_pct: f64,
    pub pressure_hpa: Option<f64>,
}

/// Generalized timestamped laboratory environmental reading where each physical channel
/// is explicitly optional (`None` = `UNKNOWN` / not configured / sensor offline — never `0.0`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LabEnvReading {
    pub timestamp_utc: DateTime<Utc>,
    pub temp_c: Option<f64>,
    pub rh_pct: Option<f64>,
    pub pressure_hpa: Option<f64>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub is_manual: bool,
    /// Optional per-channel temperature readings (°C) when sourced from a multi-channel
    /// RTD server (e.g. NI cDAQ-9174 / NI 9216).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rtd_channels_c: Vec<f64>,
}

impl LabEnvReading {
    /// Returns `true` if at least one physical channel has a valid finite reading.
    pub fn has_any_channel(&self) -> bool {
        self.temp_c.is_some() || self.rh_pct.is_some() || self.pressure_hpa.is_some()
    }

    /// Formats a compact human-readable line, omitting missing channels or showing `UNKNOWN`
    /// when all channels are absent.
    pub fn format_compact(&self) -> String {
        let mut parts = Vec::new();
        if let Some(t) = self.temp_c {
            parts.push(format!("{t:.2} °C"));
        }
        if let Some(rh) = self.rh_pct {
            parts.push(format!("{rh:.1} %RH"));
        }
        if let Some(p) = self.pressure_hpa {
            parts.push(format!("{p:.1} hPa"));
        }
        if parts.is_empty() {
            return "UNKNOWN".to_string();
        }
        let joined = parts.join(" • ");
        if self.is_manual {
            format!("{joined} (manual)")
        } else {
            joined
        }
    }

    /// Converts to a legacy `ThpReading` when both temperature and humidity are present.
    pub fn to_thp_reading(&self) -> Option<ThpReading> {
        Some(ThpReading {
            timestamp: self.timestamp_utc,
            temp_c: self.temp_c?,
            rh_pct: self.rh_pct?,
            pressure_hpa: self.pressure_hpa,
        })
    }
}

impl From<ThpReading> for LabEnvReading {
    fn from(r: ThpReading) -> Self {
        Self {
            timestamp_utc: r.timestamp,
            temp_c: Some(r.temp_c),
            rh_pct: Some(r.rh_pct),
            pressure_hpa: r.pressure_hpa,
            source: "LAN THP".to_string(),
            is_manual: false,
            rtd_channels_c: Vec::new(),
        }
    }
}

/// Sensor setup topology selected in `Lab Configuration`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SensorTopology {
    #[default]
    Disabled,
    CombinedThp,
    SeparateChannels,
    ManualOnly,
}

impl SensorTopology {
    pub const ALL: [Self; 4] = [
        Self::Disabled,
        Self::CombinedThp,
        Self::SeparateChannels,
        Self::ManualOnly,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled (No Lab Sensor)",
            Self::CombinedThp => "Combined THP Sensor (T + RH + P)",
            Self::SeparateChannels => "Separate Sensors per Channel (T / RH / P)",
            Self::ManualOnly => "Manual Ambient Fallback Only",
        }
    }
}

/// Transport/protocol used to query a laboratory environmental sensor.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnvSensorProtocol {
    /// LAN TCP Fluke 1620A DewK / BME280 THP server (`READ?3` with `READ?1` fallback).
    #[default]
    TcpThpDewk,
    /// Generic TCP SCPI query returning a numeric scalar or comma-separated `T,RH[,P]`.
    ScpiTcp,
    /// HTTP GET returning JSON (`{"temp_c":..,"rh_pct":..,"pressure_hpa":..}` or aliases) or CSV.
    HttpJson,
    /// Connect-and-read TCP multi-channel RTD server (e.g. NI cDAQ-9174 / NI 9216) returning
    /// comma-separated °C values terminated by `,END` (or `No data available,END`).
    TcpRtdCdaq,
    /// Deterministic simulated laboratory sensor (for bench verification without hardware).
    Simulated,
}

impl EnvSensorProtocol {
    pub const ALL: [Self; 5] = [
        Self::TcpThpDewk,
        Self::ScpiTcp,
        Self::HttpJson,
        Self::TcpRtdCdaq,
        Self::Simulated,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TcpThpDewk => "LAN TCP (DewK / BME280 THP)",
            Self::ScpiTcp => "SCPI over TCP",
            Self::HttpJson => "HTTP JSON / CSV",
            Self::TcpRtdCdaq => "TCP RTD Server (NI cDAQ / 9216)",
            Self::Simulated => "Simulated Lab Sensor",
        }
    }
}

fn default_sensor_host() -> String {
    "127.0.0.1".to_string()
}

fn default_sensor_port() -> u16 {
    10001
}

fn default_sensor_timeout_ms() -> u64 {
    1500
}

fn default_scpi_query() -> String {
    "READ?3".to_string()
}

fn default_stale_after_secs() -> u64 {
    300
}

/// Configuration for a combined Temperature / Humidity / Pressure probe.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CombinedThpSensorConfig {
    #[serde(default)]
    pub protocol: EnvSensorProtocol,
    #[serde(default = "default_sensor_host")]
    pub host: String,
    #[serde(default = "default_sensor_port")]
    pub port: u16,
    #[serde(default)]
    pub http_url: String,
    #[serde(default = "default_scpi_query")]
    pub scpi_query: String,
    #[serde(default = "default_sensor_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub sensor_tag: String,
    /// Selected 0-based channel index for multi-channel TCP RTD servers (`None` = mean of all channels).
    #[serde(default)]
    pub rtd_channel: Option<usize>,
}

impl Default for CombinedThpSensorConfig {
    fn default() -> Self {
        Self {
            protocol: EnvSensorProtocol::TcpThpDewk,
            host: default_sensor_host(),
            port: default_sensor_port(),
            http_url: String::new(),
            scpi_query: default_scpi_query(),
            timeout_ms: default_sensor_timeout_ms(),
            sensor_tag: String::new(),
            rtd_channel: None,
        }
    }
}

/// Configuration for a single-channel environmental sensor (Temperature, RH, or Pressure).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelSensorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub protocol: EnvSensorProtocol,
    #[serde(default = "default_sensor_host")]
    pub host: String,
    #[serde(default = "default_sensor_port")]
    pub port: u16,
    #[serde(default)]
    pub http_url: String,
    #[serde(default = "default_scpi_query")]
    pub scpi_query: String,
    #[serde(default = "default_sensor_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub tag: String,
    /// Selected 0-based channel index for multi-channel TCP RTD servers (`None` = mean of all channels).
    #[serde(default)]
    pub rtd_channel: Option<usize>,
}

impl Default for ChannelSensorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: EnvSensorProtocol::ScpiTcp,
            host: default_sensor_host(),
            port: default_sensor_port(),
            http_url: String::new(),
            scpi_query: "MEAS:TEMP?".to_string(),
            timeout_ms: default_sensor_timeout_ms(),
            tag: String::new(),
            rtd_channel: None,
        }
    }
}

/// Optional manual operator-entered ambient conditions used only when `ManualOnly` is selected
/// or when explicitly enabled as fallback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManualAmbientFallback {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub temp_c: Option<f64>,
    #[serde(default)]
    pub rh_pct: Option<f64>,
    #[serde(default)]
    pub pressure_hpa: Option<f64>,
}

impl Default for ManualAmbientFallback {
    fn default() -> Self {
        Self {
            enabled: false,
            temp_c: Some(23.0),
            rh_pct: None,
            pressure_hpa: None,
        }
    }
}

/// Unified, standardized laboratory environmental sensor configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LabSensorsConfig {
    #[serde(default)]
    pub topology: SensorTopology,
    #[serde(default)]
    pub combined: CombinedThpSensorConfig,
    #[serde(default)]
    pub temp_channel: ChannelSensorConfig,
    #[serde(default)]
    pub rh_channel: ChannelSensorConfig,
    #[serde(default)]
    pub pressure_channel: ChannelSensorConfig,
    #[serde(default)]
    pub manual_fallback: ManualAmbientFallback,
    /// Maximum age (seconds) before a cached sensor reading is classified as `Stale` / `UNKNOWN`.
    #[serde(default = "default_stale_after_secs")]
    pub stale_after_secs: u64,
}

impl Default for LabSensorsConfig {
    fn default() -> Self {
        let rh_ch = ChannelSensorConfig {
            scpi_query: "MEAS:HUM?".to_string(),
            ..Default::default()
        };
        let p_ch = ChannelSensorConfig {
            scpi_query: "MEAS:PRES?".to_string(),
            ..Default::default()
        };
        Self {
            topology: SensorTopology::Disabled,
            combined: CombinedThpSensorConfig::default(),
            temp_channel: ChannelSensorConfig::default(),
            rh_channel: rh_ch,
            pressure_channel: p_ch,
            manual_fallback: ManualAmbientFallback::default(),
            stale_after_secs: default_stale_after_secs(),
        }
    }
}

impl LabSensorsConfig {
    /// Returns `true` if any live or manual environmental source is configured.
    pub fn is_active(&self) -> bool {
        match self.topology {
            SensorTopology::Disabled => false,
            SensorTopology::CombinedThp => true,
            SensorTopology::SeparateChannels => {
                self.temp_channel.enabled
                    || self.rh_channel.enabled
                    || self.pressure_channel.enabled
                    || self.manual_fallback.enabled
            }
            SensorTopology::ManualOnly => {
                self.manual_fallback.temp_c.is_some()
                    || self.manual_fallback.rh_pct.is_some()
                    || self.manual_fallback.pressure_hpa.is_some()
            }
        }
    }

    /// Exports a legacy `ThpSensorConfig` representation for backward-compatible callers.
    pub fn to_legacy_thp_config(&self) -> ThpSensorConfig {
        let enabled = matches!(self.topology, SensorTopology::CombinedThp)
            && matches!(
                self.combined.protocol,
                EnvSensorProtocol::TcpThpDewk | EnvSensorProtocol::Simulated
            );
        ThpSensorConfig {
            enabled,
            host: self.combined.host.clone(),
            port: self.combined.port,
            timeout_ms: self.combined.timeout_ms.max(100),
        }
    }

    /// Migrates a legacy `ThpSensorConfig` into this unified struct (used when loading old configs
    /// that have no `lab_config` field yet).
    pub fn apply_legacy_thp_config(&mut self, legacy: &ThpSensorConfig, tag: Option<&str>) {
        self.combined.host = legacy.host.clone();
        self.combined.port = legacy.port;
        self.combined.timeout_ms = legacy.timeout_ms.max(100);
        if let Some(t) = tag {
            if !t.trim().is_empty() {
                self.combined.sensor_tag = t.trim().to_string();
            }
        }
        if legacy.enabled {
            self.topology = SensorTopology::CombinedThp;
            self.combined.protocol = EnvSensorProtocol::TcpThpDewk;
        }
    }

    /// Concise summary badge text describing the active sensor configuration.
    pub fn summary_badge(&self) -> String {
        match self.topology {
            SensorTopology::Disabled => "Disabled".to_string(),
            SensorTopology::CombinedThp => match self.combined.protocol {
                EnvSensorProtocol::TcpThpDewk | EnvSensorProtocol::ScpiTcp => {
                    format!(
                        "Combined ({}:{})",
                        self.combined.host.trim(),
                        self.combined.port
                    )
                }
                EnvSensorProtocol::TcpRtdCdaq => {
                    format!(
                        "RTD cDAQ ({}:{})",
                        self.combined.host.trim(),
                        self.combined.port
                    )
                }
                EnvSensorProtocol::HttpJson => "Combined (HTTP)".to_string(),
                EnvSensorProtocol::Simulated => "Combined (Simulated)".to_string(),
            },
            SensorTopology::SeparateChannels => {
                let mut chs = Vec::new();
                if self.temp_channel.enabled {
                    chs.push("T");
                }
                if self.rh_channel.enabled {
                    chs.push("RH");
                }
                if self.pressure_channel.enabled {
                    chs.push("P");
                }
                if chs.is_empty() {
                    "Separate (none enabled)".to_string()
                } else {
                    format!("Separate ({})", chs.join("/"))
                }
            }
            SensorTopology::ManualOnly => "Manual Ambient".to_string(),
        }
    }
}

/// Aggregated environmental conditions across a calibration or verification run
/// for the ISO/IEC 17025 calibration certificate header.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvCampaignSummary {
    pub sample_count: usize,
    pub first_timestamp: DateTime<Utc>,
    pub last_timestamp: DateTime<Utc>,
    pub mean_temp_c: f64,
    pub min_temp_c: f64,
    pub max_temp_c: f64,
    pub half_span_temp_c: f64,
    pub mean_rh_pct: f64,
    pub min_rh_pct: f64,
    pub max_rh_pct: f64,
    pub mean_pressure_hpa: Option<f64>,
}

impl EnvCampaignSummary {
    /// Formats a compact ISO/IEC 17025 environmental summary string
    /// (e.g. `"23.05 ± 0.08 °C, 44.2 %RH, 1013.2 hPa"`).
    pub fn format_iso17025_line(&self) -> String {
        match self.mean_pressure_hpa {
            Some(p) => format!(
                "{:.2} ± {:.2} °C ({:.2}..{:.2} °C), {:.1} %RH, {:.1} hPa",
                self.mean_temp_c,
                self.half_span_temp_c,
                self.min_temp_c,
                self.max_temp_c,
                self.mean_rh_pct,
                p
            ),
            None => format!(
                "{:.2} ± {:.2} °C ({:.2}..{:.2} °C), {:.1} %RH",
                self.mean_temp_c,
                self.half_span_temp_c,
                self.min_temp_c,
                self.max_temp_c,
                self.mean_rh_pct
            ),
        }
    }
}

/// Accumulates `ThpReading` samples across a calibration campaign and computes
/// mean/min/max/half-span statistics for ISO/IEC 17025 reporting.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EnvCampaignTracker {
    readings: Vec<ThpReading>,
}

impl EnvCampaignTracker {
    pub fn new() -> Self {
        Self {
            readings: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.readings.clear();
    }

    pub fn record(&mut self, reading: ThpReading) {
        self.readings.push(reading);
    }

    pub fn push(&mut self, reading: ThpReading) {
        self.readings.push(reading);
    }

    pub fn len(&self) -> usize {
        self.readings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.readings.is_empty()
    }

    pub fn readings(&self) -> &[ThpReading] {
        &self.readings
    }

    pub fn latest(&self) -> Option<&ThpReading> {
        self.readings.last()
    }

    pub fn mean_temp_c(&self) -> Option<f64> {
        if self.readings.is_empty() {
            return None;
        }
        let sum: f64 = self.readings.iter().map(|r| r.temp_c).sum();
        Some(sum / (self.readings.len() as f64))
    }

    pub fn min_temp_c(&self) -> Option<f64> {
        self.readings.iter().map(|r| r.temp_c).reduce(f64::min)
    }

    pub fn max_temp_c(&self) -> Option<f64> {
        self.readings.iter().map(|r| r.temp_c).reduce(f64::max)
    }

    /// Half-span temperature excursion `0.5 * (max_temp_c - min_temp_c)`.
    pub fn half_span_temp_c(&self) -> Option<f64> {
        let min_t = self.min_temp_c()?;
        let max_t = self.max_temp_c()?;
        Some(0.5 * (max_t - min_t))
    }

    pub fn mean_rh_pct(&self) -> Option<f64> {
        if self.readings.is_empty() {
            return None;
        }
        let sum: f64 = self.readings.iter().map(|r| r.rh_pct).sum();
        Some(sum / (self.readings.len() as f64))
    }

    pub fn mean_pressure_hpa(&self) -> Option<f64> {
        let mut sum = 0.0;
        let mut count = 0usize;
        for p in self.readings.iter().filter_map(|r| r.pressure_hpa) {
            sum += p;
            count += 1;
        }
        if count == 0 {
            None
        } else {
            Some(sum / (count as f64))
        }
    }

    /// Computes full campaign summary statistics if at least one sample was recorded.
    pub fn summary(&self) -> Option<EnvCampaignSummary> {
        let first = self.readings.first()?;
        let last = self.readings.last()?;
        let mean_temp_c = self.mean_temp_c()?;
        let min_temp_c = self.min_temp_c()?;
        let max_temp_c = self.max_temp_c()?;
        let half_span_temp_c = 0.5 * (max_temp_c - min_temp_c);
        let mean_rh_pct = self.mean_rh_pct()?;
        let min_rh_pct = self.readings.iter().map(|r| r.rh_pct).reduce(f64::min)?;
        let max_rh_pct = self.readings.iter().map(|r| r.rh_pct).reduce(f64::max)?;

        Some(EnvCampaignSummary {
            sample_count: self.readings.len(),
            first_timestamp: first.timestamp,
            last_timestamp: last.timestamp,
            mean_temp_c,
            min_temp_c,
            max_temp_c,
            half_span_temp_c,
            mean_rh_pct,
            min_rh_pct,
            max_rh_pct,
            mean_pressure_hpa: self.mean_pressure_hpa(),
        })
    }
}

/// Polls the unified `LabSensorsConfig` and returns a `LabEnvReading` where unavailable
/// channels stay `None` (never synthetic `0.0`).
pub fn poll_lab_sensors_monitored(
    cfg: &LabSensorsConfig,
    monitor: Option<&pandora_transport::BusMonitor>,
    force_simulated: bool,
) -> Result<LabEnvReading, String> {
    match cfg.topology {
        SensorTopology::Disabled => Err("Lab environmental sensors are disabled".to_string()),
        SensorTopology::ManualOnly => {
            let r = LabEnvReading {
                timestamp_utc: Utc::now(),
                temp_c: cfg.manual_fallback.temp_c.filter(|v| v.is_finite()),
                rh_pct: cfg.manual_fallback.rh_pct.filter(|v| v.is_finite()),
                pressure_hpa: cfg.manual_fallback.pressure_hpa.filter(|v| v.is_finite()),
                source: "Manual Ambient".to_string(),
                is_manual: true,
                rtd_channels_c: Vec::new(),
            };
            if r.has_any_channel() {
                Ok(r)
            } else {
                Err("Manual ambient fallback has no values configured".to_string())
            }
        }
        SensorTopology::CombinedThp => {
            let sim = force_simulated || cfg.combined.protocol == EnvSensorProtocol::Simulated;
            let res = match cfg.combined.protocol {
                EnvSensorProtocol::TcpThpDewk | EnvSensorProtocol::Simulated => {
                    let legacy = ThpSensorConfig {
                        enabled: true,
                        host: cfg.combined.host.clone(),
                        port: cfg.combined.port,
                        timeout_ms: cfg.combined.timeout_ms.max(100),
                    };
                    poll_thp_reading_monitored(&legacy, monitor, sim).map(|r| {
                        let mut lr = LabEnvReading::from(r);
                        if !cfg.combined.sensor_tag.trim().is_empty() {
                            lr.source = cfg.combined.sensor_tag.trim().to_string();
                        }
                        lr
                    })
                }
                EnvSensorProtocol::ScpiTcp => {
                    if sim {
                        let r = synthesize_sim_thp_reading();
                        Ok(LabEnvReading::from(r))
                    } else {
                        poll_scpi_tcp_combined(&cfg.combined, monitor)
                    }
                }
                EnvSensorProtocol::HttpJson => {
                    if sim {
                        let r = synthesize_sim_thp_reading();
                        Ok(LabEnvReading::from(r))
                    } else {
                        poll_http_combined(&cfg.combined)
                    }
                }
                EnvSensorProtocol::TcpRtdCdaq => {
                    let channels = if sim {
                        synthesize_sim_rtd_channels()
                    } else {
                        poll_tcp_rtd_cdaq(
                            &cfg.combined.host,
                            cfg.combined.port,
                            cfg.combined.timeout_ms,
                            monitor,
                        )?
                    };
                    let temp_c = select_rtd_channel_temp(&channels, cfg.combined.rtd_channel)?;
                    let src = if cfg.combined.sensor_tag.trim().is_empty() {
                        format!(
                            "RTD cDAQ {}:{}",
                            cfg.combined.host.trim(),
                            cfg.combined.port
                        )
                    } else {
                        cfg.combined.sensor_tag.trim().to_string()
                    };
                    Ok(LabEnvReading {
                        timestamp_utc: Utc::now(),
                        temp_c: Some(temp_c),
                        rh_pct: None,
                        pressure_hpa: None,
                        source: src,
                        is_manual: false,
                        rtd_channels_c: channels,
                    })
                }
            };
            match res {
                Ok(r) => Ok(r),
                Err(e) if cfg.manual_fallback.enabled => {
                    let fallback = LabEnvReading {
                        timestamp_utc: Utc::now(),
                        temp_c: cfg.manual_fallback.temp_c.filter(|v| v.is_finite()),
                        rh_pct: cfg.manual_fallback.rh_pct.filter(|v| v.is_finite()),
                        pressure_hpa: cfg.manual_fallback.pressure_hpa.filter(|v| v.is_finite()),
                        source: format!("Manual fallback (sensor offline: {e})"),
                        is_manual: true,
                        rtd_channels_c: Vec::new(),
                    };
                    if fallback.has_any_channel() {
                        Ok(fallback)
                    } else {
                        Err(e)
                    }
                }
                Err(e) => Err(e),
            }
        }
        SensorTopology::SeparateChannels => {
            let mut temp_c = None;
            let mut rh_pct = None;
            let mut pressure_hpa = None;
            let mut rtd_channels_c = Vec::new();
            let mut errors = Vec::new();
            let mut sources = Vec::new();

            if cfg.temp_channel.enabled {
                if cfg.temp_channel.protocol == EnvSensorProtocol::TcpRtdCdaq {
                    let res = if force_simulated {
                        Ok(synthesize_sim_rtd_channels())
                    } else {
                        poll_tcp_rtd_cdaq(
                            &cfg.temp_channel.host,
                            cfg.temp_channel.port,
                            cfg.temp_channel.timeout_ms,
                            monitor,
                        )
                    };
                    match res.and_then(|chs| {
                        select_rtd_channel_temp(&chs, cfg.temp_channel.rtd_channel)
                            .map(|t| (t, chs))
                    }) {
                        Ok((v, chs)) => {
                            temp_c = Some(v);
                            rtd_channels_c = chs;
                            sources.push(if cfg.temp_channel.tag.trim().is_empty() {
                                "RTD cDAQ".to_string()
                            } else {
                                cfg.temp_channel.tag.trim().to_string()
                            });
                        }
                        Err(e) => errors.push(format!("T: {e}")),
                    }
                } else {
                    match poll_single_channel(
                        &cfg.temp_channel,
                        ChannelKind::Temp,
                        monitor,
                        force_simulated,
                    ) {
                        Ok(v) => {
                            temp_c = Some(v);
                            sources.push(if cfg.temp_channel.tag.trim().is_empty() {
                                "T-Sensor".to_string()
                            } else {
                                cfg.temp_channel.tag.trim().to_string()
                            });
                        }
                        Err(e) => errors.push(format!("T: {e}")),
                    }
                }
            }
            if cfg.rh_channel.enabled {
                match poll_single_channel(
                    &cfg.rh_channel,
                    ChannelKind::Rh,
                    monitor,
                    force_simulated,
                ) {
                    Ok(v) => {
                        rh_pct = Some(v);
                        sources.push(if cfg.rh_channel.tag.trim().is_empty() {
                            "RH-Sensor".to_string()
                        } else {
                            cfg.rh_channel.tag.trim().to_string()
                        });
                    }
                    Err(e) => errors.push(format!("RH: {e}")),
                }
            }
            if cfg.pressure_channel.enabled {
                match poll_single_channel(
                    &cfg.pressure_channel,
                    ChannelKind::Pressure,
                    monitor,
                    force_simulated,
                ) {
                    Ok(v) => {
                        pressure_hpa = Some(v);
                        sources.push(if cfg.pressure_channel.tag.trim().is_empty() {
                            "P-Sensor".to_string()
                        } else {
                            cfg.pressure_channel.tag.trim().to_string()
                        });
                    }
                    Err(e) => errors.push(format!("P: {e}")),
                }
            }

            let mut is_manual = false;
            if temp_c.is_none()
                && rh_pct.is_none()
                && pressure_hpa.is_none()
                && cfg.manual_fallback.enabled
            {
                temp_c = cfg.manual_fallback.temp_c.filter(|v| v.is_finite());
                rh_pct = cfg.manual_fallback.rh_pct.filter(|v| v.is_finite());
                pressure_hpa = cfg.manual_fallback.pressure_hpa.filter(|v| v.is_finite());
                is_manual = true;
            }

            let reading = LabEnvReading {
                timestamp_utc: Utc::now(),
                temp_c,
                rh_pct,
                pressure_hpa,
                source: if sources.is_empty() {
                    if is_manual {
                        "Manual fallback".to_string()
                    } else {
                        "Separate Channels".to_string()
                    }
                } else {
                    sources.join(" + ")
                },
                is_manual,
                rtd_channels_c,
            };

            if reading.has_any_channel() {
                Ok(reading)
            } else if !errors.is_empty() {
                Err(errors.join("; "))
            } else {
                Err("No separate environmental channels are enabled".to_string())
            }
        }
    }
}

pub fn query_lab_sensors(
    cfg: &LabSensorsConfig,
    force_simulated: bool,
) -> Result<LabEnvReading, String> {
    poll_lab_sensors_monitored(cfg, None, force_simulated)
}

#[derive(Debug, Clone, Copy)]
enum ChannelKind {
    Temp,
    Rh,
    Pressure,
}

fn poll_single_channel(
    ch: &ChannelSensorConfig,
    kind: ChannelKind,
    monitor: Option<&pandora_transport::BusMonitor>,
    force_simulated: bool,
) -> Result<f64, String> {
    if force_simulated || ch.protocol == EnvSensorProtocol::Simulated {
        let r = synthesize_sim_thp_reading();
        return Ok(match kind {
            ChannelKind::Temp => r.temp_c,
            ChannelKind::Rh => r.rh_pct,
            ChannelKind::Pressure => r.pressure_hpa.unwrap_or(1013.25),
        });
    }
    match ch.protocol {
        EnvSensorProtocol::TcpThpDewk => {
            let legacy = ThpSensorConfig {
                enabled: true,
                host: ch.host.clone(),
                port: ch.port,
                timeout_ms: ch.timeout_ms.max(100),
            };
            let r = poll_thp_reading_monitored(&legacy, monitor, false)?;
            match kind {
                ChannelKind::Temp => Ok(r.temp_c),
                ChannelKind::Rh => Ok(r.rh_pct),
                ChannelKind::Pressure => r
                    .pressure_hpa
                    .ok_or_else(|| "THP sensor returned no pressure channel".to_string()),
            }
        }
        EnvSensorProtocol::ScpiTcp => {
            let timeout = Duration::from_millis(ch.timeout_ms.max(100));
            let addr = resolve_first_addr(&ch.host, ch.port)?;
            let mut cmd = ch.scpi_query.trim().to_string();
            if cmd.is_empty() {
                cmd = match kind {
                    ChannelKind::Temp => "MEAS:TEMP?".to_string(),
                    ChannelKind::Rh => "MEAS:HUM?".to_string(),
                    ChannelKind::Pressure => "MEAS:PRES?".to_string(),
                };
            }
            let wire = format!("{cmd}\r\n");
            let raw = send_and_read_cr_or_lf(&addr, timeout, wire.as_bytes())?;
            let val = parse_numeric_field(&raw)
                .ok_or_else(|| format!("unparseable SCPI response: {:?}", raw.trim()))?;
            validate_channel_value(val, kind)
        }
        EnvSensorProtocol::HttpJson => {
            let url = ch.http_url.trim();
            if url.is_empty() {
                return Err("HTTP sensor URL is empty".to_string());
            }
            let timeout = Duration::from_millis(ch.timeout_ms.max(200));
            let body = http_get_text(url, timeout)?;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                let extracted = match kind {
                    ChannelKind::Temp => json_first_f64(
                        &v,
                        &["temp_c", "temperature_c", "temperature", "temp", "value"],
                    ),
                    ChannelKind::Rh => json_first_f64(
                        &v,
                        &[
                            "rh_pct",
                            "humidity_pct",
                            "relative_humidity",
                            "humidity",
                            "rh",
                            "value",
                        ],
                    ),
                    ChannelKind::Pressure => json_first_f64(
                        &v,
                        &[
                            "pressure_hpa",
                            "pressure",
                            "barometric_pressure",
                            "hpa",
                            "value",
                        ],
                    ),
                };
                let val = extracted.ok_or_else(|| {
                    "HTTP JSON response missing expected numeric field".to_string()
                })?;
                return validate_channel_value(val, kind);
            }
            let val = parse_numeric_field(&body)
                .ok_or_else(|| format!("unparseable HTTP sensor body: {:?}", body.trim()))?;
            validate_channel_value(val, kind)
        }
        EnvSensorProtocol::TcpRtdCdaq => match kind {
            ChannelKind::Temp => {
                let chs = poll_tcp_rtd_cdaq(&ch.host, ch.port, ch.timeout_ms, monitor)?;
                select_rtd_channel_temp(&chs, ch.rtd_channel)
            }
            ChannelKind::Rh => {
                Err("TCP RTD server (NI cDAQ / 9216) provides temperature only, not RH".to_string())
            }
            ChannelKind::Pressure => Err(
                "TCP RTD server (NI cDAQ / 9216) provides temperature only, not barometric pressure"
                    .to_string(),
            ),
        },
        EnvSensorProtocol::Simulated => unreachable!(),
    }
}

fn validate_channel_value(raw: f64, kind: ChannelKind) -> Result<f64, String> {
    if !raw.is_finite() {
        return Err("non-finite sensor value".to_string());
    }
    match kind {
        ChannelKind::Temp => {
            if (-60.0..=120.0).contains(&raw) {
                Ok(raw)
            } else {
                Err(format!(
                    "temperature {raw} °C out of plausible range [-60, 120]"
                ))
            }
        }
        ChannelKind::Rh => {
            if (0.0..=105.0).contains(&raw) {
                Ok(raw)
            } else {
                Err(format!(
                    "relative humidity {raw} %RH out of plausible range [0, 105]"
                ))
            }
        }
        ChannelKind::Pressure => {
            let hpa = if raw > 5_000.0 { raw * 0.01 } else { raw };
            if (300.0..=1_500.0).contains(&hpa) {
                Ok(hpa)
            } else {
                Err(format!(
                    "barometric pressure {hpa} hPa out of plausible range [300, 1500]"
                ))
            }
        }
    }
}

fn poll_scpi_tcp_combined(
    cfg: &CombinedThpSensorConfig,
    monitor: Option<&pandora_transport::BusMonitor>,
) -> Result<LabEnvReading, String> {
    let timeout = Duration::from_millis(cfg.timeout_ms.max(100));
    let addr = resolve_first_addr(&cfg.host, cfg.port)?;
    let cmd = if cfg.scpi_query.trim().is_empty() {
        "READ?3"
    } else {
        cfg.scpi_query.trim()
    };
    let wire = format!("{cmd}\r\n");
    let target = format!("SCPI THP [{}|tcp:{}|0]", cfg.host.trim(), cfg.port);
    let t0 = std::time::Instant::now();
    if let Some(m) = monitor {
        m.broadcast(pandora_transport::BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "tcp-thp".to_string(),
            target: target.clone(),
            direction: pandora_transport::BusDirection::Tx,
            payload: cmd.to_string(),
            eoi: true,
            stb: None,
            elapsed_us: 0,
        });
    }
    let raw = send_and_read_cr_or_lf(&addr, timeout, wire.as_bytes())?;
    let el = t0.elapsed().as_micros() as u64;
    if let Some(m) = monitor {
        m.broadcast(pandora_transport::BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "tcp-thp".to_string(),
            target,
            direction: pandora_transport::BusDirection::Rx,
            payload: raw.clone(),
            eoi: true,
            stb: None,
            elapsed_us: el,
        });
    }
    if let Some((t, rh, p)) = parse_thp_csv(&raw) {
        return Ok(LabEnvReading {
            timestamp_utc: Utc::now(),
            temp_c: Some(t),
            rh_pct: Some(rh),
            pressure_hpa: p,
            source: if cfg.sensor_tag.trim().is_empty() {
                format!("SCPI {}:{}", cfg.host.trim(), cfg.port)
            } else {
                cfg.sensor_tag.trim().to_string()
            },
            is_manual: false,
            rtd_channels_c: Vec::new(),
        });
    }
    Err(format!(
        "unparseable combined SCPI response: {:?}",
        raw.trim()
    ))
}

fn poll_http_combined(cfg: &CombinedThpSensorConfig) -> Result<LabEnvReading, String> {
    let url = cfg.http_url.trim();
    if url.is_empty() {
        return Err("HTTP sensor URL is empty".to_string());
    }
    let timeout = Duration::from_millis(cfg.timeout_ms.max(200));
    let body = http_get_text(url, timeout)?;
    parse_http_env_body(&body, &cfg.sensor_tag)
}

/// Parses an HTTP sensor response body (either JSON object or `temp,rh[,pressure]` CSV).
pub fn parse_http_env_body(body: &str, sensor_tag: &str) -> Result<LabEnvReading, String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        let temp_c = json_first_f64(&v, &["temp_c", "temperature_c", "temperature", "temp"])
            .and_then(|x| validate_channel_value(x, ChannelKind::Temp).ok());
        let rh_pct = json_first_f64(
            &v,
            &[
                "rh_pct",
                "humidity_pct",
                "relative_humidity",
                "humidity",
                "rh",
            ],
        )
        .and_then(|x| validate_channel_value(x, ChannelKind::Rh).ok());
        let pressure_hpa = json_first_f64(
            &v,
            &["pressure_hpa", "pressure", "barometric_pressure", "hpa"],
        )
        .and_then(|x| validate_channel_value(x, ChannelKind::Pressure).ok());
        let r = LabEnvReading {
            timestamp_utc: Utc::now(),
            temp_c,
            rh_pct,
            pressure_hpa,
            source: if sensor_tag.trim().is_empty() {
                "HTTP Sensor".to_string()
            } else {
                sensor_tag.trim().to_string()
            },
            is_manual: false,
            rtd_channels_c: Vec::new(),
        };
        if r.has_any_channel() {
            return Ok(r);
        }
        return Err("HTTP JSON payload contained no valid T/RH/P fields".to_string());
    }
    if let Some((t, rh, p)) = parse_thp_csv(body) {
        return Ok(LabEnvReading {
            timestamp_utc: Utc::now(),
            temp_c: Some(t),
            rh_pct: Some(rh),
            pressure_hpa: p,
            source: if sensor_tag.trim().is_empty() {
                "HTTP Sensor".to_string()
            } else {
                sensor_tag.trim().to_string()
            },
            is_manual: false,
            rtd_channels_c: Vec::new(),
        });
    }
    Err(format!("unparseable HTTP sensor body: {:?}", body.trim()))
}

fn json_first_f64(v: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(val) = v.get(*k) {
            if let Some(f) = val.as_f64() {
                if f.is_finite() {
                    return Some(f);
                }
            }
            if let Some(s) = val.as_str() {
                if let Some(f) = parse_numeric_field(s) {
                    return Some(f);
                }
            }
        }
    }
    None
}

fn http_get_text(url: &str, timeout: Duration) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout(timeout)
        .build();
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("HTTP GET {url} failed: {e}"))?;
    resp.into_string()
        .map_err(|e| format!("HTTP read body from {url} failed: {e}"))
}

fn synthesize_sim_rtd_channels() -> Vec<f64> {
    let base = synthesize_sim_thp_reading().temp_c;
    vec![base, base - 0.03, base + 0.02, base - 0.01]
}

fn select_rtd_channel_temp(channels: &[f64], selected: Option<usize>) -> Result<f64, String> {
    if channels.is_empty() {
        return Err("TCP RTD server returned no temperature channels".to_string());
    }
    match selected {
        Some(idx) => channels.get(idx).copied().ok_or_else(|| {
            format!(
                "RTD channel {idx} out of range (server returned {} channel(s))",
                channels.len()
            )
        }),
        None => {
            let sum: f64 = channels.iter().sum();
            Ok(sum / (channels.len() as f64))
        }
    }
}

/// Parses a connect-and-read TCP RTD server payload (e.g. NI cDAQ-9174 / NI 9216):
/// comma-separated temperatures in °C terminated by `,END` (or `No data available,END`).
pub fn parse_cdaq_rtd_payload(raw: &str) -> Result<Vec<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty response from TCP RTD server".to_string());
    }
    let body = if let Some(idx) = trimmed.find(",END") {
        &trimmed[..idx]
    } else if let Some(idx) = trimmed.find("END") {
        trimmed[..idx].trim_end_matches(',')
    } else {
        trimmed
    }
    .trim();

    if body.is_empty() || body.eq_ignore_ascii_case("no data available") {
        return Err("TCP RTD server reported: No data available".to_string());
    }

    let mut temps = Vec::new();
    for (idx, token) in body.split(',').enumerate() {
        let tok = token.trim();
        if tok.is_empty() {
            continue;
        }
        let val = parse_numeric_field(tok)
            .ok_or_else(|| format!("unparseable TCP RTD channel {} value: {:?}", idx, tok))?;
        let valid = validate_channel_value(val, ChannelKind::Temp)?;
        temps.push(valid);
    }

    if temps.is_empty() {
        return Err(format!(
            "TCP RTD server payload contained no valid channels: {:?}",
            trimmed
        ));
    }
    Ok(temps)
}

fn poll_tcp_rtd_cdaq(
    host: &str,
    port: u16,
    timeout_ms: u64,
    monitor: Option<&pandora_transport::BusMonitor>,
) -> Result<Vec<f64>, String> {
    let target = format!("RTD cDAQ [{}|tcp:{}|0]", host.trim(), port);
    let record_event = |dir: pandora_transport::BusDirection, payload: &str, elapsed_us: u64| {
        if let Some(m) = monitor {
            m.broadcast(pandora_transport::BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "tcp-rtd-cdaq".to_string(),
                target: target.clone(),
                direction: dir,
                payload: payload.to_string(),
                eoi: true,
                stb: None,
                elapsed_us,
            });
        }
    };

    let timeout = Duration::from_millis(timeout_ms.max(100));
    let addr = match resolve_first_addr(host, port) {
        Ok(a) => a,
        Err(e) => {
            record_event(pandora_transport::BusDirection::Error, &e, 0);
            return Err(e);
        }
    };

    let t0 = std::time::Instant::now();
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(e) => {
            let err = format!("connect timeout/error to RTD server {host}:{port}: {e}");
            record_event(
                pandora_transport::BusDirection::Error,
                &err,
                t0.elapsed().as_micros() as u64,
            );
            return Err(err);
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));

    let mut buf = Vec::with_capacity(128);
    let mut chunk = [0u8; 256];
    while buf.len() < 4096 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(3).any(|w| w == b"END") {
                    break;
                }
            }
            Err(e) => {
                if !buf.is_empty() {
                    break;
                }
                let err = format!("read error from RTD server {host}:{port}: {e}");
                record_event(
                    pandora_transport::BusDirection::Error,
                    &err,
                    t0.elapsed().as_micros() as u64,
                );
                return Err(err);
            }
        }
    }

    let elapsed_us = t0.elapsed().as_micros() as u64;
    let raw = String::from_utf8(buf).map_err(|e| format!("invalid UTF-8 from RTD server: {e}"))?;
    record_event(pandora_transport::BusDirection::Rx, &raw, elapsed_us);
    parse_cdaq_rtd_payload(&raw)
}

fn synthesize_sim_thp_reading() -> ThpReading {
    let step = SIM_THP_STEP.fetch_add(1, Ordering::Relaxed);
    let phase = (step as f64) * 0.17;
    let temp_c = 23.05 + 0.035 * phase.sin() + 0.012 * (phase * 0.41).cos();
    let rh_pct = 44.2 + 0.30 * (phase * 0.53).sin();
    let pressure_hpa = 1013.2 + 0.15 * (phase * 0.29).cos();
    ThpReading {
        timestamp: Utc::now(),
        temp_c,
        rh_pct,
        pressure_hpa: Some(pressure_hpa),
    }
}

/// Queries a single environmental reading from a LAN THP / Fluke 1620A DewK sensor,
/// or synthesizes a smooth deterministic lab ambient reading when `simulated` is `true`.
pub fn poll_thp_reading_monitored(
    cfg: &ThpSensorConfig,
    monitor: Option<&pandora_transport::BusMonitor>,
    simulated: bool,
) -> Result<ThpReading, String> {
    let target = format!("THP Sensor [{}|tcp:{}|0]", cfg.host.trim(), cfg.port);

    let record_event = |dir: pandora_transport::BusDirection, payload: &str, elapsed_us: u64| {
        if let Some(m) = monitor {
            m.broadcast(pandora_transport::BusEvent {
                seq: 0,
                timestamp: chrono::Utc::now(),
                backend: "tcp-thp".to_string(),
                target: target.clone(),
                direction: dir,
                payload: payload.to_string(),
                eoi: true,
                stb: None,
                elapsed_us,
            });
        }
    };

    if simulated {
        record_event(pandora_transport::BusDirection::Tx, "READ?3\\r\\n", 0);
        let r = synthesize_sim_thp_reading();
        let rx_str = match r.pressure_hpa {
            Some(p) => format!("{:.3},{:.2},{:.2}", r.temp_c, r.rh_pct, p),
            None => format!("{:.3},{:.2}", r.temp_c, r.rh_pct),
        };
        record_event(pandora_transport::BusDirection::Rx, &rx_str, 42);
        return Ok(r);
    }

    let timeout = Duration::from_millis(cfg.timeout_ms.max(100));
    let addr = match resolve_first_addr(&cfg.host, cfg.port) {
        Ok(a) => a,
        Err(e) => {
            record_event(pandora_transport::BusDirection::Error, &e, 0);
            return Err(e);
        }
    };

    // Attempt 1: READ?3
    let t_start = std::time::Instant::now();
    record_event(pandora_transport::BusDirection::Tx, "READ?3\r\n", 0);
    match send_and_read_cr_or_lf(&addr, timeout, b"READ?3\r\n") {
        Ok(raw3) => {
            let el = t_start.elapsed().as_micros() as u64;
            record_event(pandora_transport::BusDirection::Rx, &raw3, el);
            if let Some((temp_c, rh_pct, pressure_hpa)) = parse_thp_csv(&raw3) {
                return Ok(ThpReading {
                    timestamp: Utc::now(),
                    temp_c,
                    rh_pct,
                    pressure_hpa,
                });
            }
        }
        Err(e) => {
            let el = t_start.elapsed().as_micros() as u64;
            record_event(pandora_transport::BusDirection::Error, &e, el);
        }
    }

    // Attempt 2: READ?1
    let t_start2 = std::time::Instant::now();
    record_event(pandora_transport::BusDirection::Tx, "READ?1\r\n", 0);
    let raw1 = match send_and_read_cr_or_lf(&addr, timeout, b"READ?1\r\n") {
        Ok(s) => {
            let el = t_start2.elapsed().as_micros() as u64;
            record_event(pandora_transport::BusDirection::Rx, &s, el);
            s
        }
        Err(e) => {
            let el = t_start2.elapsed().as_micros() as u64;
            let err_msg = format!(
                "THP sensor {}:{} failed READ?3 and READ?1 fallback: {}",
                cfg.host, cfg.port, e
            );
            record_event(pandora_transport::BusDirection::Error, &err_msg, el);
            return Err(err_msg);
        }
    };

    if let Some((temp_c, rh_pct, _)) = parse_thp_csv(&raw1) {
        Ok(ThpReading {
            timestamp: Utc::now(),
            temp_c,
            rh_pct,
            pressure_hpa: None,
        })
    } else {
        let err_msg = format!(
            "THP sensor {}:{} returned unparseable READ?1 response: {:?}",
            cfg.host,
            cfg.port,
            raw1.trim()
        );
        record_event(pandora_transport::BusDirection::Error, &err_msg, 0);
        Err(err_msg)
    }
}

pub fn query_thp_reading(cfg: &ThpSensorConfig, simulated: bool) -> Result<ThpReading, String> {
    poll_thp_reading_monitored(cfg, None, simulated)
}

fn resolve_first_addr(host: &str, port: u16) -> Result<SocketAddr, String> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return Err("THP sensor host is empty".to_string());
    }
    (trimmed, port)
        .to_socket_addrs()
        .map_err(|e| format!("failed to resolve THP sensor {trimmed}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("no socket address resolved for THP sensor {trimmed}:{port}"))
}

fn send_and_read_cr_or_lf(
    addr: &SocketAddr,
    timeout: Duration,
    command: &[u8],
) -> Result<String, String> {
    let mut stream = TcpStream::connect_timeout(addr, timeout)
        .map_err(|e| format!("connect timeout/error: {e}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| format!("set_read_timeout failed: {e}"))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| format!("set_write_timeout failed: {e}"))?;

    stream
        .write_all(command)
        .map_err(|e| format!("send error: {e}"))?;
    let _ = stream.flush();

    let mut buf = Vec::with_capacity(64);
    let mut byte = [0u8; 1];
    while buf.len() < 512 {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                let b = byte[0];
                if b == b'\r' || b == b'\n' {
                    if !buf.is_empty() {
                        break;
                    }
                    continue;
                }
                buf.push(b);
            }
            Err(e) => {
                if !buf.is_empty() {
                    break;
                }
                return Err(format!("read error: {e}"));
            }
        }
    }

    String::from_utf8(buf).map_err(|e| format!("invalid UTF-8 from THP sensor: {e}"))
}

pub fn parse_numeric_field(field: &str) -> Option<f64> {
    let trimmed = field.trim();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E')))
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    let val = trimmed[..end].parse::<f64>().ok()?;
    if val.is_finite() {
        Some(val)
    } else {
        None
    }
}

pub fn parse_thp_csv(raw: &str) -> Option<(f64, f64, Option<f64>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(',').collect();
    if parts.len() < 2 {
        return None;
    }
    let temp_c = parse_numeric_field(parts[0])?;
    let rh_pct = parse_numeric_field(parts[1])?;
    if !(-60.0..=120.0).contains(&temp_c) || !(0.0..=105.0).contains(&rh_pct) {
        return None;
    }

    let pressure_hpa = if parts.len() >= 3 {
        let raw_p = parse_numeric_field(parts[2])?;
        let hpa = if raw_p > 5_000.0 { raw_p * 0.01 } else { raw_p };
        if (300.0..=1_500.0).contains(&hpa) {
            Some(hpa)
        } else {
            return None;
        }
    } else {
        None
    };

    Some((temp_c, rh_pct, pressure_hpa))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn simulated_thp_and_campaign_tracker_compute_iso17025_stats() {
        let cfg = ThpSensorConfig::default();
        let mut tracker = EnvCampaignTracker::new();
        assert!(tracker.is_empty());
        assert!(tracker.summary().is_none());

        for _ in 0..6 {
            let r = query_thp_reading(&cfg, true).expect("simulated THP reading");
            assert!((r.temp_c - 23.05).abs() < 0.2);
            assert!((r.rh_pct - 44.2).abs() < 1.0);
            assert!((r.pressure_hpa.unwrap() - 1013.2).abs() < 1.0);
            tracker.record(r);
        }

        assert_eq!(tracker.len(), 6);
        let summary = tracker.summary().expect("campaign summary");
        assert_eq!(summary.sample_count, 6);
        assert!(summary.min_temp_c <= summary.mean_temp_c);
        assert!(summary.mean_temp_c <= summary.max_temp_c);
        assert!(
            (summary.half_span_temp_c - 0.5 * (summary.max_temp_c - summary.min_temp_c)).abs()
                < 1e-12
        );
        assert!(summary.mean_pressure_hpa.is_some());
        assert!(summary.format_iso17025_line().contains("°C"));
    }

    #[test]
    fn tcp_read3_parses_three_field_thp_and_bare_cr_server() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral listener");
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut line = String::new();
            r1.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s1.write_all(b"23.18,45.2,1012.8\r\n").unwrap();
            s1.flush().unwrap();

            let (mut s2, _) = listener.accept().unwrap();
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            line.clear();
            r2.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s2.write_all(b"22.94,43.7,1014.125\r").unwrap();
            s2.flush().unwrap();
            thread::sleep(Duration::from_millis(50));
        });

        let cfg = ThpSensorConfig {
            enabled: true,
            host: "127.0.0.1".to_string(),
            port,
            timeout_ms: 1000,
        };

        let rdg1 = query_thp_reading(&cfg, false).expect("READ?3 CRLF");
        assert!((rdg1.temp_c - 23.18).abs() < 1e-9);
        assert!((rdg1.rh_pct - 45.2).abs() < 1e-9);
        assert_eq!(rdg1.pressure_hpa, Some(1012.8));

        let rdg2 = query_thp_reading(&cfg, false).expect("READ?3 bare CR");
        assert!((rdg2.temp_c - 22.94).abs() < 1e-9);
        assert!((rdg2.rh_pct - 43.7).abs() < 1e-9);
        assert_eq!(rdg2.pressure_hpa, Some(1014.125));

        handle.join().unwrap();
    }

    #[test]
    fn tcp_read1_fallback_for_strict_two_channel_fluke_1620a_dewk() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral listener");
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut line = String::new();
            r1.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s1.write_all(b"\r\n").unwrap();
            s1.flush().unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            line.clear();
            r2.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?1");
            s2.write_all(b"23.11,46.4\r\n").unwrap();
            s2.flush().unwrap();
        });

        let cfg = ThpSensorConfig {
            enabled: true,
            host: "127.0.0.1".to_string(),
            port,
            timeout_ms: 1000,
        };

        let rdg = query_thp_reading(&cfg, false).expect("READ?1 fallback");
        assert!((rdg.temp_c - 23.11).abs() < 1e-9);
        assert!((rdg.rh_pct - 46.4).abs() < 1e-9);
        assert_eq!(rdg.pressure_hpa, None);

        handle.join().unwrap();
    }

    #[test]
    fn separate_channels_poll_only_enabled_channels_without_synthetic_zeros() {
        let mut cfg = LabSensorsConfig {
            topology: SensorTopology::SeparateChannels,
            ..Default::default()
        };
        cfg.temp_channel.enabled = true;
        cfg.temp_channel.protocol = EnvSensorProtocol::Simulated;
        cfg.temp_channel.tag = "PRT-100".to_string();
        cfg.rh_channel.enabled = false;
        cfg.pressure_channel.enabled = true;
        cfg.pressure_channel.protocol = EnvSensorProtocol::Simulated;
        cfg.pressure_channel.tag = "Barometer".to_string();

        let reading = query_lab_sensors(&cfg, false).expect("separate channels reading");
        assert!(reading.temp_c.is_some());
        assert!(
            reading.rh_pct.is_none(),
            "disabled RH channel must remain None, never 0.0"
        );
        assert!(reading.pressure_hpa.is_some());
        assert!(reading.source.contains("PRT-100"));
        assert!(reading.source.contains("Barometer"));
    }

    #[test]
    fn parse_http_env_body_supports_json_and_csv() {
        let json = r#"{"temp_c": 22.85, "rh_pct": 46.1, "pressure_hpa": 1011.4}"#;
        let r = parse_http_env_body(json, "Lab-HTTP").expect("json parse");
        assert!((r.temp_c.unwrap() - 22.85).abs() < 1e-9);
        assert!((r.rh_pct.unwrap() - 46.1).abs() < 1e-9);
        assert!((r.pressure_hpa.unwrap() - 1011.4).abs() < 1e-9);
        assert_eq!(r.source, "Lab-HTTP");

        let partial = r#"{"temperature": 23.0}"#;
        let r2 = parse_http_env_body(partial, "").expect("partial json");
        assert_eq!(r2.temp_c, Some(23.0));
        assert_eq!(r2.rh_pct, None);
        assert_eq!(r2.pressure_hpa, None);
    }

    #[test]
    fn parse_cdaq_rtd_payload_handles_multichannel_and_no_data() {
        let chs = parse_cdaq_rtd_payload("23.12,23.08,22.95,23.15,END").expect("4ch payload");
        assert_eq!(chs.len(), 4);
        assert!((chs[0] - 23.12).abs() < 1e-9);
        assert!((chs[3] - 23.15).abs() < 1e-9);

        let err = parse_cdaq_rtd_payload("No data available,END").unwrap_err();
        assert!(err.contains("No data available"));
    }

    #[test]
    fn tcp_rtd_cdaq_client_reads_connect_and_send_server_in_combined_and_separate_modes() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral listener");
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            // Connection 1: Combined mode, mean of 4 channels
            let (mut s1, _) = listener.accept().unwrap();
            s1.write_all(b"23.10,23.20,23.30,23.40,END").unwrap();
            s1.flush().unwrap();
            drop(s1);

            // Connection 2: Separate temp channel mode, selecting channel 2 (ai2)
            let (mut s2, _) = listener.accept().unwrap();
            s2.write_all(b"22.50,22.75,23.05,23.25,END").unwrap();
            s2.flush().unwrap();
            drop(s2);

            // Connection 3: Server buffer empty -> clean error (no synthetic 0.0)
            let (mut s3, _) = listener.accept().unwrap();
            s3.write_all(b"No data available,END").unwrap();
            s3.flush().unwrap();
            drop(s3);
        });

        let mut combined_cfg = LabSensorsConfig {
            topology: SensorTopology::CombinedThp,
            ..Default::default()
        };
        combined_cfg.combined.protocol = EnvSensorProtocol::TcpRtdCdaq;
        combined_cfg.combined.host = "127.0.0.1".to_string();
        combined_cfg.combined.port = port;
        combined_cfg.combined.rtd_channel = None; // mean of all 4
        combined_cfg.combined.sensor_tag = "NI cDAQ-9174".to_string();

        let r1 = query_lab_sensors(&combined_cfg, false).expect("combined RTD mean");
        assert!((r1.temp_c.unwrap() - 23.25).abs() < 1e-9);
        assert_eq!(r1.rh_pct, None);
        assert_eq!(r1.pressure_hpa, None);
        assert_eq!(r1.rtd_channels_c.len(), 4);
        assert_eq!(r1.source, "NI cDAQ-9174");

        let mut sep_cfg = LabSensorsConfig {
            topology: SensorTopology::SeparateChannels,
            ..Default::default()
        };
        sep_cfg.temp_channel.enabled = true;
        sep_cfg.temp_channel.protocol = EnvSensorProtocol::TcpRtdCdaq;
        sep_cfg.temp_channel.host = "127.0.0.1".to_string();
        sep_cfg.temp_channel.port = port;
        sep_cfg.temp_channel.rtd_channel = Some(2);
        sep_cfg.temp_channel.tag = "NI 9216 ai2".to_string();

        let r2 = query_lab_sensors(&sep_cfg, false).expect("separate RTD ch2");
        assert!((r2.temp_c.unwrap() - 23.05).abs() < 1e-9);
        assert_eq!(r2.rh_pct, None);
        assert_eq!(r2.rtd_channels_c.len(), 4);
        assert!(r2.source.contains("NI 9216 ai2"));

        let err3 = query_lab_sensors(&combined_cfg, false).unwrap_err();
        assert!(err3.contains("No data available"));

        handle.join().unwrap();
    }
}
