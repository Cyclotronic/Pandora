//! Strictly opt-in, offline-safe location-based general weather recording.
//!
//! Uses Open-Meteo's public keyless geocoding & current-weather endpoints when
//! explicitly enabled by the operator in `Lab Configuration`. Runs strictly
//! asynchronously on a background thread and degrades cleanly to `UNKNOWN` when
//! offline, unconfigured, or timed out — with zero UI or measurement stalls.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn default_weather_poll_mins() -> u32 {
    30
}

fn default_weather_stale_secs() -> u64 {
    3600
}

/// Opt-in configuration for periodic outdoor general weather recording.
/// Strictly disabled (`enabled: false`) by default in shipped builds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WeatherConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Polling interval in minutes (`5..=1440`, default `30`).
    #[serde(default = "default_weather_poll_mins")]
    pub poll_interval_mins: u32,
    /// Age threshold in seconds after which cached weather data is considered `Stale` / `UNKNOWN`.
    #[serde(default = "default_weather_stale_secs")]
    pub stale_after_secs: u64,
}

impl Default for WeatherConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_mins: default_weather_poll_mins(),
            stale_after_secs: default_weather_stale_secs(),
        }
    }
}

/// Single timestamped outdoor general weather snapshot with source attribution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WeatherReading {
    pub timestamp_utc: DateTime<Utc>,
    #[serde(default)]
    pub resolved_location: String,
    #[serde(default)]
    pub outdoor_temp_c: Option<f64>,
    #[serde(default)]
    pub outdoor_rh_pct: Option<f64>,
    #[serde(default)]
    pub outdoor_pressure_hpa: Option<f64>,
    #[serde(default)]
    pub conditions: String,
    #[serde(default)]
    pub source_attribution: String,
}

impl WeatherReading {
    pub fn has_any_value(&self) -> bool {
        self.outdoor_temp_c.is_some()
            || self.outdoor_rh_pct.is_some()
            || self.outdoor_pressure_hpa.is_some()
    }

    pub fn format_compact(&self) -> String {
        let mut parts = Vec::new();
        if let Some(t) = self.outdoor_temp_c {
            parts.push(format!("{t:.1} °C"));
        }
        if let Some(rh) = self.outdoor_rh_pct {
            parts.push(format!("{rh:.0} %RH"));
        }
        if let Some(p) = self.outdoor_pressure_hpa {
            parts.push(format!("{p:.1} hPa"));
        }
        if !self.conditions.trim().is_empty() {
            parts.push(self.conditions.trim().to_string());
        }
        if parts.is_empty() {
            "UNKNOWN".to_string()
        } else {
            parts.join(" • ")
        }
    }
}

/// Shared non-blocking state for background weather polling.
#[derive(Debug, Clone, Default)]
pub struct WeatherPollState {
    pub in_flight: bool,
    pub latest: Option<WeatherReading>,
    pub last_attempt_utc: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
}

/// Maps WMO weather interpretation codes (0–99) to concise human-readable conditions.
pub fn wmo_weather_code_description(code: i64) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 | 65 => "Rain",
        66 | 67 => "Freezing rain",
        71 | 73 | 75 => "Snow",
        77 => "Snow grains",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Thunderstorm w/ hail",
        _ => "Unknown",
    }
}

/// Spawns a detached, non-blocking background fetch for the given location / coordinates
/// and updates `state` on completion. Safe to call from UI threads; never stalls.
pub fn spawn_weather_fetch(
    state: Arc<Mutex<WeatherPollState>>,
    location: String,
    lat: Option<f64>,
    lon: Option<f64>,
) {
    {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.in_flight {
            return;
        }
        guard.in_flight = true;
        guard.last_attempt_utc = Some(Utc::now());
    }

    std::thread::spawn(move || {
        let result = fetch_location_weather(&location, lat, lon, Duration::from_secs(5));
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight = false;
        match result {
            Ok(reading) => {
                guard.latest = Some(reading);
                guard.last_error = None;
            }
            Err(err) => {
                guard.last_error = Some(err);
            }
        }
    });
}

/// Synchronously fetches outdoor general weather for explicit `(lat, lon)` or a free-text
/// `location` string via Open-Meteo (keyless). Returns `Err` cleanly when offline or unconfigured.
pub fn fetch_location_weather(
    location: &str,
    lat: Option<f64>,
    lon: Option<f64>,
    timeout: Duration,
) -> Result<WeatherReading, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout(timeout)
        .build();

    let (resolved_lat, resolved_lon, resolved_name) = match (lat, lon) {
        (Some(la), Some(lo)) if la.is_finite() && lo.is_finite() => {
            let label = if location.trim().is_empty() {
                format!("{la:.3}, {lo:.3}")
            } else {
                location.trim().to_string()
            };
            (la, lo, label)
        }
        _ => {
            let trimmed = location.trim();
            if trimmed.is_empty() {
                return Err(
                    "Location is empty (set Location or Lat/Lon in Lab Configuration)".to_string(),
                );
            }
            let encoded = percent_encode_query(trimmed);
            let geo_url = format!(
                "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=1&language=en&format=json"
            );
            let geo_body = agent
                .get(&geo_url)
                .call()
                .map_err(|e| format!("Weather geocoding unavailable (offline?): {e}"))?
                .into_string()
                .map_err(|e| format!("Weather geocoding read failed: {e}"))?;
            parse_open_meteo_geocoding(&geo_body)?
        }
    };

    let wx_url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={resolved_lat:.4}&longitude={resolved_lon:.4}&current=temperature_2m,relative_humidity_2m,surface_pressure,weather_code&timezone=UTC"
    );
    let wx_body = agent
        .get(&wx_url)
        .call()
        .map_err(|e| format!("Weather forecast unavailable (offline?): {e}"))?
        .into_string()
        .map_err(|e| format!("Weather forecast read failed: {e}"))?;

    parse_open_meteo_current(&wx_body, &resolved_name)
}

/// Parses Open-Meteo geocoding JSON into `(latitude, longitude, display_name)`.
pub fn parse_open_meteo_geocoding(json_body: &str) -> Result<(f64, f64, String), String> {
    let v: serde_json::Value =
        serde_json::from_str(json_body).map_err(|e| format!("invalid geocoding JSON: {e}"))?;
    let first = v
        .get("results")
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| "Location not found in geocoding response".to_string())?;
    let lat = first
        .get("latitude")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| "Geocoding response missing latitude".to_string())?;
    let lon = first
        .get("longitude")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| "Geocoding response missing longitude".to_string())?;
    let name = first.get("name").and_then(|x| x.as_str()).unwrap_or("");
    let admin1 = first.get("admin1").and_then(|x| x.as_str()).unwrap_or("");
    let country = first
        .get("country_code")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let display = [name, admin1, country]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Ok((lat, lon, display))
}

/// Parses Open-Meteo `/v1/forecast?...&current=...` JSON into a `WeatherReading`.
pub fn parse_open_meteo_current(
    json_body: &str,
    resolved_location: &str,
) -> Result<WeatherReading, String> {
    let v: serde_json::Value =
        serde_json::from_str(json_body).map_err(|e| format!("invalid weather JSON: {e}"))?;
    let cur = v
        .get("current")
        .ok_or_else(|| "Weather response missing 'current' object".to_string())?;
    let outdoor_temp_c = cur
        .get("temperature_2m")
        .and_then(|x| x.as_f64())
        .filter(|x| x.is_finite());
    let outdoor_rh_pct = cur
        .get("relative_humidity_2m")
        .and_then(|x| x.as_f64())
        .filter(|x| x.is_finite());
    let outdoor_pressure_hpa = cur
        .get("surface_pressure")
        .and_then(|x| x.as_f64())
        .filter(|x| x.is_finite());
    let conditions = cur
        .get("weather_code")
        .and_then(|x| x.as_i64())
        .map(wmo_weather_code_description)
        .unwrap_or("Unknown")
        .to_string();

    Ok(WeatherReading {
        timestamp_utc: Utc::now(),
        resolved_location: resolved_location.to_string(),
        outdoor_temp_c,
        outdoor_rh_pct,
        outdoor_pressure_hpa,
        conditions,
        source_attribution: "Open-Meteo (open-meteo.com)".to_string(),
    })
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_meteo_parsers_extract_weather_and_attribution() {
        let geo = r#"{"results":[{"name":"Boulder","admin1":"Colorado","country_code":"US","latitude":40.015,"longitude":-105.2705}]}"#;
        let (lat, lon, label) = parse_open_meteo_geocoding(geo).expect("parse geo");
        assert!((lat - 40.015).abs() < 1e-6);
        assert!((lon + 105.2705).abs() < 1e-6);
        assert_eq!(label, "Boulder, Colorado, US");

        let wx = r#"{"current":{"temperature_2m":18.4,"relative_humidity_2m":38,"surface_pressure":835.2,"weather_code":2}}"#;
        let r = parse_open_meteo_current(wx, &label).expect("parse current");
        assert_eq!(r.outdoor_temp_c, Some(18.4));
        assert_eq!(r.outdoor_rh_pct, Some(38.0));
        assert_eq!(r.outdoor_pressure_hpa, Some(835.2));
        assert_eq!(r.conditions, "Partly cloudy");
        assert!(r.source_attribution.contains("Open-Meteo"));
        assert!(r.format_compact().contains("18.4 °C"));
    }

    #[test]
    fn empty_location_returns_clean_error_without_network() {
        let err = fetch_location_weather("", None, None, Duration::from_millis(200))
            .expect_err("empty location must fail cleanly");
        assert!(err.contains("Location is empty"));
    }
}
