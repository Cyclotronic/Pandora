//! LAN Temperature / Humidity / Barometric Pressure (`THP`) environmental sensor client
//! supporting both `thp_server.py` (`READ?3` -> `temp_c,rh_pct,pressure_hpa\r`) and
//! Fluke 1620A DewK thermo-hygrometers (`READ?3\r\n` with automatic `READ?1\r\n` 2-channel fallback),
//! plus `EnvCampaignTracker` for ISO/IEC 17025 calibration certificate header statistics.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SIM_THP_STEP: AtomicU64 = AtomicU64::new(0);

/// Connection settings for a LAN THP server or Fluke 1620A DewK thermo-hygrometer.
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

/// Queries a single environmental reading from a LAN THP / Fluke 1620A DewK sensor,
/// or synthesizes a smooth deterministic lab ambient reading when `simulated` is `true`.
///
/// Protocol sequence over TCP:
/// 1. Connects with `cfg.timeout_ms` and sends `"READ?3\r\n"`.
/// 2. Reads a CR- or LF-terminated line (`thp_server.py` terminates with bare `'\r'`,
///    while Fluke 1620A DewK terminates with `"\r\n"`).
/// 3. Parses `temp,rh,hpa` (or 2-field `temp,rh`).
/// 4. If `"READ?3\r\n"` returns an empty/error string or fails on a strict 2-channel
///    Fluke 1620A DewK, reconnects and sends `"READ?1\r\n"` (`ch1_temp,ch1_rh`), returning
///    `pressure_hpa: None`.
pub fn poll_thp_reading_monitored(
    cfg: &ThpSensorConfig,
    monitor: Option<&cal5700_transport::BusMonitor>,
    simulated: bool,
) -> Result<ThpReading, String> {
    let target = format!("THP Sensor [{}|tcp:{}|0]", cfg.host.trim(), cfg.port);

    let record_event = |dir: cal5700_transport::BusDirection, payload: &str, elapsed_us: u64| {
        if let Some(m) = monitor {
            m.broadcast(cal5700_transport::BusEvent {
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
        record_event(cal5700_transport::BusDirection::Tx, "READ?3\\r\\n", 0);
        let r = _old_query_thp_reading(cfg, true)?;
        let rx_str = match r.pressure_hpa {
            Some(p) => format!("{:.3},{:.2},{:.2}", r.temp_c, r.rh_pct, p),
            None => format!("{:.3},{:.2}", r.temp_c, r.rh_pct),
        };
        record_event(cal5700_transport::BusDirection::Rx, &rx_str, 42);
        return Ok(r);
    }

    let timeout = Duration::from_millis(cfg.timeout_ms.max(100));
    let addr = match resolve_first_addr(&cfg.host, cfg.port) {
        Ok(a) => a,
        Err(e) => {
            record_event(cal5700_transport::BusDirection::Error, &e, 0);
            return Err(e);
        }
    };

    // Attempt 1: READ?3
    let t_start = std::time::Instant::now();
    record_event(cal5700_transport::BusDirection::Tx, "READ?3\r\n", 0);
    match send_and_read_cr_or_lf(&addr, timeout, b"READ?3\r\n") {
        Ok(raw3) => {
            let el = t_start.elapsed().as_micros() as u64;
            record_event(cal5700_transport::BusDirection::Rx, &raw3, el);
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
            record_event(cal5700_transport::BusDirection::Error, &e, el);
        }
    }

    // Attempt 2: READ?1
    let t_start2 = std::time::Instant::now();
    record_event(cal5700_transport::BusDirection::Tx, "READ?1\r\n", 0);
    let raw1 = match send_and_read_cr_or_lf(&addr, timeout, b"READ?1\r\n") {
        Ok(s) => {
            let el = t_start2.elapsed().as_micros() as u64;
            record_event(cal5700_transport::BusDirection::Rx, &s, el);
            s
        }
        Err(e) => {
            let el = t_start2.elapsed().as_micros() as u64;
            let err_msg = format!(
                "THP sensor {}:{} failed READ?3 and READ?1 fallback: {}",
                cfg.host, cfg.port, e
            );
            record_event(cal5700_transport::BusDirection::Error, &err_msg, el);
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
        record_event(cal5700_transport::BusDirection::Error, &err_msg, 0);
        Err(err_msg)
    }
}

pub fn query_thp_reading(cfg: &ThpSensorConfig, simulated: bool) -> Result<ThpReading, String> {
    poll_thp_reading_monitored(cfg, None, simulated)
}

fn _old_query_thp_reading(cfg: &ThpSensorConfig, simulated: bool) -> Result<ThpReading, String> {
    if simulated {
        let step = SIM_THP_STEP.fetch_add(1, Ordering::Relaxed);
        let phase = (step as f64) * 0.17;
        let temp_c = 23.05 + 0.035 * phase.sin() + 0.012 * (phase * 0.41).cos();
        let rh_pct = 44.2 + 0.30 * (phase * 0.53).sin();
        let pressure_hpa = 1013.2 + 0.15 * (phase * 0.29).cos();
        return Ok(ThpReading {
            timestamp: Utc::now(),
            temp_c,
            rh_pct,
            pressure_hpa: Some(pressure_hpa),
        });
    }

    let timeout = Duration::from_millis(cfg.timeout_ms.max(100));
    let addr = resolve_first_addr(&cfg.host, cfg.port)?;

    // Attempt 1: `READ?3\r\n` (3-field BME280 THP server or 3-field DewK extension).
    if let Ok(raw3) = send_and_read_cr_or_lf(&addr, timeout, b"READ?3\r\n") {
        if let Some((temp_c, rh_pct, pressure_hpa)) = parse_thp_csv(&raw3) {
            return Ok(ThpReading {
                timestamp: Utc::now(),
                temp_c,
                rh_pct,
                pressure_hpa,
            });
        }
    }

    // Attempt 2: Fallback to `READ?1\r\n` for strict 2-channel Fluke 1620A DewK (`ch1_temp,ch1_rh`).
    let raw1 = send_and_read_cr_or_lf(&addr, timeout, b"READ?1\r\n").map_err(|e| {
        format!(
            "THP sensor {}:{} failed READ?3 and READ?1 fallback: {e}",
            cfg.host, cfg.port
        )
    })?;

    if let Some((temp_c, rh_pct, _)) = parse_thp_csv(&raw1) {
        Ok(ThpReading {
            timestamp: Utc::now(),
            temp_c,
            rh_pct,
            pressure_hpa: None,
        })
    } else {
        Err(format!(
            "THP sensor {}:{} returned unparseable READ?1 response: {:?}",
            cfg.host,
            cfg.port,
            raw1.trim()
        ))
    }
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

/// Connects to `addr`, writes `command`, and reads up to the first `'\r'`, `'\n'`, or EOF
/// so both `\r`-only servers (`3604_thp_server.py`) and `\r\n` instruments (`Fluke 1620A`)
/// return immediately without waiting for socket close or read timeout.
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

fn parse_numeric_field(field: &str) -> Option<f64> {
    let trimmed = field.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip optional unit suffix such as "C", "%", "hPa" if configured on a DewK port.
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

fn parse_thp_csv(raw: &str) -> Option<(f64, f64, Option<f64>)> {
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
        // Normalize raw Pascals (e.g. 101325.0 Pa) to hPa if > 5000, while keeping hPa (1012.8).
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
            // Connection 1: standard CRLF 3-field response
            let (mut s1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut line = String::new();
            r1.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s1.write_all(b"23.18,45.2,1012.8\r\n").unwrap();
            s1.flush().unwrap();

            // Connection 2: 3604_thp_server.py bare-CR response on open socket
            let (mut s2, _) = listener.accept().unwrap();
            let mut r2 = BufReader::new(s2.try_clone().unwrap());
            line.clear();
            r2.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s2.write_all(b"22.94,43.7,1014.125\r").unwrap();
            s2.flush().unwrap();
            // Keep s2 alive briefly to prove client does not block waiting for '\n' or EOF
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
            // Connection 1: strict 2-channel DewK rejects READ?3 with error/empty string
            let (mut s1, _) = listener.accept().unwrap();
            let mut r1 = BufReader::new(s1.try_clone().unwrap());
            let mut line = String::new();
            r1.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READ?3");
            s1.write_all(b"\r\n").unwrap();
            s1.flush().unwrap();
            drop(s1);

            // Connection 2: fallback READ?1 returns ch1_temp,ch1_rh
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
}
