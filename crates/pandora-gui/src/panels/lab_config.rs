//! Unified **Lab Configuration** panel backed by `pandora-environmentals`.
//!
//! Provides a single visible home across all four Pandora applications
//! (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`) for:
//! 1. Static Laboratory Details (Lab Name, Location, optional Lat/Lon, Operator, Facility Notes)
//! 2. Standardized Lab Sensors (Combined THP, Separate T/RH/P channels, Manual Ambient Fallback)
//!    with explicit freshness/staleness tracking (`FRESH` / `STALE` / `UNKNOWN`, never `0.0`)
//! 3. Strictly opt-in, offline-safe Location-Based General Weather recording
//! 4. Operator-controlled inclusion in Analysis, Graphs, and Reports + optional tolerance flagging

use crate::theme::{card_frame, draw_pill, Palette};
use chrono::Utc;
use eframe::egui::{self, Color32, RichText};
use pandora_environmentals::{
    check_reading_tolerances, query_lab_sensors, spawn_weather_fetch, ChannelSensorConfig,
    EnvSensorProtocol, FreshnessState, LabConfiguration, LabEnvReading, SensorTopology,
    WeatherPollState, WeatherReading,
};
use std::sync::{Arc, Mutex};

/// Non-blocking runtime state for live sensor test probes and background weather polling.
#[derive(Debug, Default)]
pub struct LabSensorProbeState {
    pub in_flight: bool,
    pub latest: Option<LabEnvReading>,
    pub last_error: Option<String>,
}

/// Runtime UI state owned by each Pandora application for the `Lab Configuration` panel.
#[derive(Debug, Clone)]
pub struct LabConfigUiState {
    pub open: bool,
    pub sensor_probe: Arc<Mutex<LabSensorProbeState>>,
    pub weather_state: Arc<Mutex<WeatherPollState>>,
    pub lat_text: String,
    pub lon_text: String,
    pub manual_temp_text: String,
    pub manual_rh_text: String,
    pub manual_pressure_text: String,
    buffers_synced: bool,
    startup_sensor_probed: bool,
}

impl Default for LabConfigUiState {
    fn default() -> Self {
        Self {
            open: false,
            sensor_probe: Arc::new(Mutex::new(LabSensorProbeState::default())),
            weather_state: Arc::new(Mutex::new(WeatherPollState::default())),
            lat_text: String::new(),
            lon_text: String::new(),
            manual_temp_text: "23.0".to_string(),
            manual_rh_text: String::new(),
            manual_pressure_text: String::new(),
            buffers_synced: false,
            startup_sensor_probed: false,
        }
    }
}

impl LabConfigUiState {
    /// Triggers a non-blocking background poll of configured hardware lab sensors (if enabled
    /// and not already in flight). Called automatically on startup and on "Connect to Instruments".
    pub fn trigger_sensor_probe(&self, cfg: &LabConfiguration) {
        if matches!(
            cfg.sensors.topology,
            SensorTopology::Disabled | SensorTopology::ManualOnly
        ) {
            return;
        }
        let state_arc = self.sensor_probe.clone();
        {
            let mut g = state_arc.lock().unwrap_or_else(|e| e.into_inner());
            if g.in_flight {
                return;
            }
            g.in_flight = true;
        }
        let cfg_clone = cfg.sensors.clone();
        std::thread::spawn(move || {
            let res = query_lab_sensors(&cfg_clone, false);
            let mut g = state_arc.lock().unwrap_or_else(|e| e.into_inner());
            g.in_flight = false;
            match res {
                Ok(r) => {
                    g.latest = Some(r);
                    g.last_error = None;
                }
                Err(e) => {
                    g.last_error = Some(e);
                }
            }
        });
    }

    /// Runs a one-time non-blocking sensor poll on app startup when hardware lab sensors are configured.
    pub fn tick_startup_sensor_probe(&mut self, cfg: &LabConfiguration) {
        if !self.startup_sensor_probed {
            self.startup_sensor_probed = true;
            self.trigger_sensor_probe(cfg);
        }
    }

    /// Returns the latest live sensor probe reading if it is still within `stale_after_secs`.
    pub fn latest_fresh_sensor_reading(&self, stale_after_secs: u64) -> Option<LabEnvReading> {
        let g = self.sensor_probe.lock().unwrap_or_else(|e| e.into_inner());
        let r = g.latest.as_ref()?;
        let freshness = FreshnessState::evaluate(
            Some(r.timestamp_utc),
            Utc::now(),
            stale_after_secs,
            "No sample yet",
        );
        if freshness.is_fresh() {
            Some(r.clone())
        } else {
            None
        }
    }

    /// Synchronizes text-edit buffers from a loaded `LabConfiguration`.
    pub fn sync_buffers_from_config(&mut self, cfg: &LabConfiguration) {
        self.lat_text = cfg
            .identity
            .latitude
            .map(|v| format!("{v:.4}"))
            .unwrap_or_default();
        self.lon_text = cfg
            .identity
            .longitude
            .map(|v| format!("{v:.4}"))
            .unwrap_or_default();
        self.manual_temp_text = cfg
            .sensors
            .manual_fallback
            .temp_c
            .map(|v| format!("{v:.2}"))
            .unwrap_or_default();
        self.manual_rh_text = cfg
            .sensors
            .manual_fallback
            .rh_pct
            .map(|v| format!("{v:.1}"))
            .unwrap_or_default();
        self.manual_pressure_text = cfg
            .sensors
            .manual_fallback
            .pressure_hpa
            .map(|v| format!("{v:.1}"))
            .unwrap_or_default();
        self.buffers_synced = true;
    }

    /// Returns the latest cached `WeatherReading` if still within the configured freshness window.
    pub fn fresh_weather(&self, cfg: &LabConfiguration) -> Option<WeatherReading> {
        let guard = self.weather_state.lock().unwrap_or_else(|e| e.into_inner());
        let w = guard.latest.as_ref()?;
        let freshness = FreshnessState::evaluate(
            Some(w.timestamp_utc),
            Utc::now(),
            cfg.weather.stale_after_secs,
            "Weather not fetched",
        );
        if freshness.is_fresh() {
            Some(w.clone())
        } else {
            None
        }
    }

    /// Returns the latest cached `LabEnvReading` from a live probe, if any.
    pub fn latest_lab_reading(&self) -> Option<LabEnvReading> {
        let guard = self.sensor_probe.lock().unwrap_or_else(|e| e.into_inner());
        guard.latest.clone()
    }

    /// Periodically triggers a non-blocking background weather fetch when opt-in weather is enabled
    /// and the poll interval has elapsed. Never blocks the UI or measurement threads.
    pub fn tick_background_weather(&self, cfg: &LabConfiguration) {
        if !cfg.weather.enabled {
            return;
        }
        let has_target = !cfg.identity.location.trim().is_empty()
            || (cfg.identity.latitude.is_some() && cfg.identity.longitude.is_some());
        if !has_target {
            return;
        }
        let interval_secs = (cfg.weather.poll_interval_mins.clamp(5, 1440) as i64) * 60;
        let should_fetch = {
            let guard = self.weather_state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.in_flight {
                false
            } else {
                match guard.last_attempt_utc {
                    None => true,
                    Some(ts) => (Utc::now() - ts).num_seconds() >= interval_secs,
                }
            }
        };
        if should_fetch {
            spawn_weather_fetch(
                self.weather_state.clone(),
                cfg.identity.location.clone(),
                cfg.identity.latitude,
                cfg.identity.longitude,
            );
        }
    }
}

/// Renders the non-modal **Lab Configuration** window.
/// Returns `true` if `cfg` was modified by the operator.
pub fn show_lab_config_window(
    ctx: &egui::Context,
    cfg: &mut LabConfiguration,
    ui_state: &mut LabConfigUiState,
    pal: &Palette,
) -> bool {
    if !ui_state.open {
        return false;
    }
    if !ui_state.buffers_synced {
        ui_state.sync_buffers_from_config(cfg);
    }

    let mut open = ui_state.open;
    let mut changed = false;

    egui::Window::new("Lab Configuration")
        .open(&mut open)
        .default_width(700.0)
        .default_height(640.0)
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "Single shared home for laboratory identity, environmental sensors (T/RH/P), optional location weather, and analysis/graph/report inclusion.",
                )
                .size(12.0)
                .color(pal.text_muted),
            );
            ui.add_space(6.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    changed |= show_lab_identity_card(ui, cfg, ui_state, pal);
                    ui.add_space(8.0);
                    changed |= show_lab_sensors_card(ui, cfg, ui_state, pal);
                    ui.add_space(8.0);
                    changed |= show_weather_card(ui, cfg, ui_state, pal);
                    ui.add_space(8.0);
                    changed |= show_inclusion_card(ui, cfg, ui_state, pal);
                });
        });

    ui_state.open = open;
    changed
}

fn show_lab_identity_card(
    ui: &mut egui::Ui,
    cfg: &mut LabConfiguration,
    ui_state: &mut LabConfigUiState,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("1. Static Laboratory Details").size(14.5).strong());
            if cfg.identity.is_empty() {
                draw_pill(ui, "Optional (Empty)", pal.text_muted, pal.card_alt_bg);
            } else {
                draw_pill(ui, "Configured", Color32::WHITE, pal.good);
            }
        });
        ui.label(
            RichText::new("Persisted locally on this bench; unconfigured fields are omitted cleanly from reports and exports.")
                .size(11.5)
                .color(pal.text_muted),
        );
        ui.add_space(6.0);

        egui::Grid::new("lab_identity_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label("Lab Name:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.identity.lab_name)
                            .hint_text("e.g. Primary Electrical Metrology Lab")
                            .desired_width(360.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.end_row();

                ui.label("Location:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.identity.location)
                            .hint_text("e.g. Room 104 / City, Region or Postal Code")
                            .desired_width(360.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.end_row();

                ui.label("Lat / Lon (optional):");
                ui.horizontal(|ui| {
                    let lat_r = ui.add(
                        egui::TextEdit::singleline(&mut ui_state.lat_text)
                            .hint_text("Latitude (e.g. 40.0150)")
                            .desired_width(145.0),
                    );
                    let lon_r = ui.add(
                        egui::TextEdit::singleline(&mut ui_state.lon_text)
                            .hint_text("Longitude (e.g. -105.2705)")
                            .desired_width(155.0),
                    );
                    if lat_r.changed() {
                        cfg.identity.latitude = ui_state
                            .lat_text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && (-90.0..=90.0).contains(v));
                        changed = true;
                    }
                    if lon_r.changed() {
                        cfg.identity.longitude = ui_state
                            .lon_text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v));
                        changed = true;
                    }
                });
                ui.end_row();

                ui.label("Operator / Metrologist:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.identity.operator_name)
                            .hint_text("Optional operator name")
                            .desired_width(360.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.end_row();

                ui.label("Facility Notes:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut cfg.identity.facility_notes)
                            .hint_text("Optional HVAC / bench / shielding notes")
                            .desired_width(360.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.end_row();
            });
    });
    changed
}

fn show_lab_sensors_card(
    ui: &mut egui::Ui,
    cfg: &mut LabConfiguration,
    ui_state: &mut LabConfigUiState,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let now = Utc::now();
    let (probe_in_flight, latest_reading, last_err) = {
        let g = ui_state
            .sensor_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (g.in_flight, g.latest.clone(), g.last_error.clone())
    };
    let freshness = match &latest_reading {
        Some(r) if r.is_manual => FreshnessState::Fresh { age_secs: 0 },
        Some(r) => FreshnessState::evaluate(
            Some(r.timestamp_utc),
            now,
            cfg.sensors.stale_after_secs,
            "No sample yet",
        ),
        None => FreshnessState::Unknown {
            reason: "No sample yet".to_string(),
        },
    };

    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("2. Standardized Lab Sensors (Temperature, Humidity, Pressure)")
                    .size(14.5)
                    .strong(),
            );
            let (pill_fg, pill_bg) = match &freshness {
                FreshnessState::Fresh { .. } => (Color32::WHITE, pal.good),
                FreshnessState::Stale { .. } => (Color32::from_rgb(20, 20, 20), Color32::from_rgb(245, 158, 11)),
                FreshnessState::Unknown { .. } => (pal.text_muted, pal.card_alt_bg),
            };
            draw_pill(ui, &freshness.badge_text(), pill_fg, pill_bg);
        });
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Sensor Setup:").strong());
            crate::theme::combo_box("lab_sensor_topology_cb")
                .selected_text(cfg.sensors.topology.label())
                .width(300.0)
                .show_ui(ui, |ui| {
                    for topo in SensorTopology::ALL {
                        if ui
                            .selectable_value(&mut cfg.sensors.topology, topo, topo.label())
                            .changed()
                        {
                            changed = true;
                        }
                    }
                });

            ui.add_space(8.0);
            ui.label("Stale after:");
            if ui
                .add(
                    egui::DragValue::new(&mut cfg.sensors.stale_after_secs)
                        .range(10..=86400)
                        .suffix(" s"),
                )
                .on_hover_text(
                    "Readings older than this threshold are marked STALE / UNKNOWN (never synthetic 0.0).",
                )
                .changed()
            {
                changed = true;
            }
        });

        ui.add_space(6.0);

        match cfg.sensors.topology {
            SensorTopology::Disabled => {
                ui.label(
                    RichText::new("No laboratory environmental sensor configured. Environmental fields will report UNKNOWN or be omitted.")
                        .size(12.0)
                        .color(pal.text_muted),
                );
            }
            SensorTopology::CombinedThp => {
                egui::Grid::new("combined_thp_grid")
                    .num_columns(2)
                    .spacing([10.0, 5.0])
                    .show(ui, |ui| {
                        ui.label("Protocol:");
                        let prev_proto = cfg.sensors.combined.protocol;
                        crate::theme::combo_box("combined_proto_cb")
                            .selected_text(cfg.sensors.combined.protocol.label())
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                for p in EnvSensorProtocol::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut cfg.sensors.combined.protocol,
                                            p,
                                            p.label(),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        if cfg.sensors.combined.protocol != prev_proto {
                            if cfg.sensors.combined.protocol == EnvSensorProtocol::TcpRtdCdaq
                                && cfg.sensors.combined.port == 10001
                            {
                                cfg.sensors.combined.port = 3333;
                            } else if cfg.sensors.combined.protocol == EnvSensorProtocol::TcpThpDewk
                                && cfg.sensors.combined.port == 3333
                            {
                                cfg.sensors.combined.port = 10001;
                            }
                        }
                        ui.end_row();

                        if matches!(
                            cfg.sensors.combined.protocol,
                            EnvSensorProtocol::TcpThpDewk
                                | EnvSensorProtocol::ScpiTcp
                                | EnvSensorProtocol::TcpRtdCdaq
                        ) {
                            ui.label("Host / Port:");
                            ui.horizontal(|ui| {
                                let host_hint = if cfg.sensors.combined.protocol
                                    == EnvSensorProtocol::TcpRtdCdaq
                                {
                                    "192.0.2.110"
                                } else {
                                    "192.0.2.80"
                                };
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut cfg.sensors.combined.host)
                                            .hint_text(host_hint)
                                            .desired_width(180.0),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                ui.label(":");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut cfg.sensors.combined.port)
                                            .range(1..=65535),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        }

                        if cfg.sensors.combined.protocol == EnvSensorProtocol::TcpRtdCdaq {
                            ui.label("RTD Channel:");
                            changed |= show_rtd_channel_selector(
                                ui,
                                "combined_rtd_ch_cb",
                                &mut cfg.sensors.combined.rtd_channel,
                            );
                            ui.end_row();
                        }

                        if cfg.sensors.combined.protocol == EnvSensorProtocol::ScpiTcp {
                            ui.label("SCPI Query:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut cfg.sensors.combined.scpi_query)
                                        .hint_text("READ?3")
                                        .desired_width(180.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.end_row();
                        }

                        if cfg.sensors.combined.protocol == EnvSensorProtocol::HttpJson {
                            ui.label("HTTP URL:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut cfg.sensors.combined.http_url)
                                        .hint_text("http://192.0.2.80/api/thp")
                                        .desired_width(300.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.end_row();
                        }

                        ui.label("Sensor Tag / Timeout:");
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(
                                        &mut cfg.sensors.combined.sensor_tag,
                                    )
                                    .hint_text("e.g. Bench North DewK")
                                    .desired_width(180.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label("Timeout:");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut cfg.sensors.combined.timeout_ms)
                                        .range(100..=30000)
                                        .suffix(" ms"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.end_row();
                    });
            }
            SensorTopology::SeparateChannels => {
                changed |= show_channel_editor(
                    ui,
                    "Temperature [°C]",
                    "ch_temp",
                    &mut cfg.sensors.temp_channel,
                );
                changed |= show_channel_editor(
                    ui,
                    "Relative Humidity [%RH]",
                    "ch_rh",
                    &mut cfg.sensors.rh_channel,
                );
                changed |= show_channel_editor(
                    ui,
                    "Barometric Pressure [hPa]",
                    "ch_pres",
                    &mut cfg.sensors.pressure_channel,
                );
            }
            SensorTopology::ManualOnly => {}
        }

        if cfg.sensors.topology != SensorTopology::Disabled {
            ui.add_space(4.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if cfg.sensors.topology != SensorTopology::ManualOnly {
                    if ui
                        .checkbox(
                            &mut cfg.sensors.manual_fallback.enabled,
                            "Allow Manual Ambient Fallback when sensor is offline",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                } else {
                    ui.label(RichText::new("Manual Ambient Values:").strong());
                }
            });
            let show_manual_fields = cfg.sensors.topology == SensorTopology::ManualOnly
                || cfg.sensors.manual_fallback.enabled;
            if show_manual_fields {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Temp [°C]:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ui_state.manual_temp_text)
                                .hint_text("23.0")
                                .desired_width(65.0),
                        )
                        .changed()
                    {
                        cfg.sensors.manual_fallback.temp_c = ui_state
                            .manual_temp_text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite());
                        changed = true;
                    }
                    ui.label("RH [%]:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ui_state.manual_rh_text)
                                .hint_text("opt.")
                                .desired_width(65.0),
                        )
                        .changed()
                    {
                        cfg.sensors.manual_fallback.rh_pct = ui_state
                            .manual_rh_text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite());
                        changed = true;
                    }
                    ui.label("Pressure [hPa]:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ui_state.manual_pressure_text)
                                .hint_text("opt.")
                                .desired_width(75.0),
                        )
                        .changed()
                    {
                        cfg.sensors.manual_fallback.pressure_hpa = ui_state
                            .manual_pressure_text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite());
                        changed = true;
                    }
                });
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let test_lbl = if probe_in_flight {
                    "Testing Sensor..."
                } else {
                    "Test Lab Sensor"
                };
                if ui
                    .add_enabled(!probe_in_flight, egui::Button::new(test_lbl))
                    .clicked()
                {
                    let cfg_clone = cfg.sensors.clone();
                    let state_arc = ui_state.sensor_probe.clone();
                    {
                        let mut g = state_arc.lock().unwrap_or_else(|e| e.into_inner());
                        g.in_flight = true;
                    }
                    std::thread::spawn(move || {
                        let res = query_lab_sensors(&cfg_clone, false);
                        let mut g = state_arc.lock().unwrap_or_else(|e| e.into_inner());
                        g.in_flight = false;
                        match res {
                            Ok(r) => {
                                g.latest = Some(r);
                                g.last_error = None;
                            }
                            Err(e) => {
                                g.last_error = Some(e);
                            }
                        }
                    });
                }

                if let Some(ref r) = latest_reading {
                    if freshness.is_fresh() {
                        let ch_detail = if r.rtd_channels_c.is_empty() {
                            String::new()
                        } else {
                            let list = r
                                .rtd_channels_c
                                .iter()
                                .enumerate()
                                .map(|(i, v)| format!("ch{i}: {v:.2}"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!(" ({list} °C)")
                        };
                        ui.label(
                            RichText::new(format!(
                                "Latest: {}{ch_detail} [{}]",
                                r.format_compact(),
                                r.source
                            ))
                            .size(12.0)
                            .strong(),
                        );
                        let violations = check_reading_tolerances(r, &cfg.inclusion);
                        if !violations.is_empty() {
                            let msg = violations
                                .iter()
                                .map(|v| v.format_short())
                                .collect::<Vec<_>>()
                                .join("; ");
                            draw_pill(ui, &format!("OUT OF TOL: {msg}"), Color32::WHITE, pal.fail);
                        }
                    } else {
                        ui.label(
                            RichText::new("Latest: UNKNOWN (sample stale)")
                                .size(12.0)
                                .color(Color32::from_rgb(245, 158, 11)),
                        );
                    }
                } else if let Some(ref err) = last_err {
                    ui.label(
                        RichText::new(format!("UNKNOWN — {err}"))
                            .size(11.5)
                            .color(pal.fail),
                    );
                }
            });
        }
    });

    changed
}

fn show_channel_editor(
    ui: &mut egui::Ui,
    title: &str,
    id_salt: &str,
    ch: &mut ChannelSensorConfig,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        if ui
            .checkbox(&mut ch.enabled, RichText::new(title).strong())
            .changed()
        {
            changed = true;
        }
        ui.add_enabled_ui(ch.enabled, |ui| {
            let prev_proto = ch.protocol;
            crate::theme::combo_box(format!("{id_salt}_proto"))
                .selected_text(ch.protocol.label())
                .width(205.0)
                .show_ui(ui, |ui| {
                    for p in EnvSensorProtocol::ALL {
                        if ui
                            .selectable_value(&mut ch.protocol, p, p.label())
                            .changed()
                        {
                            changed = true;
                        }
                    }
                });
            if ch.protocol != prev_proto {
                if ch.protocol == EnvSensorProtocol::TcpRtdCdaq && ch.port == 10001 {
                    ch.port = 3333;
                } else if ch.protocol == EnvSensorProtocol::TcpThpDewk && ch.port == 3333 {
                    ch.port = 10001;
                }
            }
            if matches!(
                ch.protocol,
                EnvSensorProtocol::TcpThpDewk
                    | EnvSensorProtocol::ScpiTcp
                    | EnvSensorProtocol::TcpRtdCdaq
            ) {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut ch.host)
                            .hint_text(if ch.protocol == EnvSensorProtocol::TcpRtdCdaq {
                                "192.0.2.110"
                            } else {
                                "192.0.2.80"
                            })
                            .desired_width(115.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .add(egui::DragValue::new(&mut ch.port).range(1..=65535))
                    .changed()
                {
                    changed = true;
                }
                if ch.protocol == EnvSensorProtocol::ScpiTcp
                    && ui
                        .add(
                            egui::TextEdit::singleline(&mut ch.scpi_query)
                                .hint_text("MEAS:TEMP?")
                                .desired_width(95.0),
                        )
                        .changed()
                {
                    changed = true;
                }
                if ch.protocol == EnvSensorProtocol::TcpRtdCdaq {
                    changed |= show_rtd_channel_selector(
                        ui,
                        &format!("{id_salt}_rtd_ch"),
                        &mut ch.rtd_channel,
                    );
                }
            } else if ch.protocol == EnvSensorProtocol::HttpJson
                && ui
                    .add(
                        egui::TextEdit::singleline(&mut ch.http_url)
                            .hint_text("http://192.0.2.80/sensor")
                            .desired_width(210.0),
                    )
                    .changed()
            {
                changed = true;
            }
        });
    });
    changed
}

fn show_rtd_channel_selector(
    ui: &mut egui::Ui,
    id_salt: &str,
    rtd_channel: &mut Option<usize>,
) -> bool {
    let mut changed = false;
    let selected_lbl = match *rtd_channel {
        None => "Mean (all channels)".to_string(),
        Some(i) => format!("Channel {i} (ai{i})"),
    };
    crate::theme::combo_box(id_salt)
        .selected_text(selected_lbl)
        .width(150.0)
        .show_ui(ui, |ui| {
            if ui
                .selectable_value(rtd_channel, None, "Mean (all channels)")
                .changed()
            {
                changed = true;
            }
            for i in 0..8usize {
                if ui
                    .selectable_value(rtd_channel, Some(i), format!("Channel {i} (ai{i})"))
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn show_weather_card(
    ui: &mut egui::Ui,
    cfg: &mut LabConfiguration,
    ui_state: &mut LabConfigUiState,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let now = Utc::now();
    let (in_flight, latest_wx, last_err) = {
        let g = ui_state
            .weather_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (g.in_flight, g.latest.clone(), g.last_error.clone())
    };
    let freshness = FreshnessState::evaluate(
        latest_wx.as_ref().map(|w| w.timestamp_utc),
        now,
        cfg.weather.stale_after_secs,
        "Weather not fetched / offline",
    );

    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("3. Optional Location-Based General Weather")
                    .size(14.5)
                    .strong(),
            );
            if !cfg.weather.enabled {
                draw_pill(ui, "Off (Opt-In)", pal.text_muted, pal.card_alt_bg);
            } else {
                let (fg, bg) = match &freshness {
                    FreshnessState::Fresh { .. } => (Color32::WHITE, pal.good),
                    FreshnessState::Stale { .. } => (Color32::from_rgb(20, 20, 20), Color32::from_rgb(245, 158, 11)),
                    FreshnessState::Unknown { .. } => (pal.text_muted, pal.card_alt_bg),
                };
                draw_pill(ui, &freshness.badge_text(), fg, bg);
            }
        });
        ui.label(
            RichText::new("Strictly optional & offline-safe: queries outdoor T/RH/P & conditions asynchronously in the background using your configured Location or Lat/Lon; degrades cleanly to UNKNOWN when offline.")
                .size(11.5)
                .color(pal.text_muted),
        );
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut cfg.weather.enabled,
                    RichText::new("Enable periodic outdoor weather recording").strong(),
                )
                .changed()
            {
                changed = true;
            }
            ui.add_enabled_ui(cfg.weather.enabled, |ui| {
                ui.label("Interval:");
                if ui
                    .add(
                        egui::DragValue::new(&mut cfg.weather.poll_interval_mins)
                            .range(5..=1440)
                            .suffix(" min"),
                    )
                    .changed()
                {
                    changed = true;
                }
                let btn_lbl = if in_flight {
                    "Fetching..."
                } else {
                    "Fetch Weather Now"
                };
                if ui
                    .add_enabled(!in_flight, egui::Button::new(btn_lbl))
                    .clicked()
                {
                    spawn_weather_fetch(
                        ui_state.weather_state.clone(),
                        cfg.identity.location.clone(),
                        cfg.identity.latitude,
                        cfg.identity.longitude,
                    );
                }
            });
        });

        if cfg.weather.enabled {
            if let Some(ref w) = latest_wx {
                if freshness.is_fresh() {
                    ui.label(
                        RichText::new(format!(
                            "{}: {} — Source: {}",
                            w.resolved_location,
                            w.format_compact(),
                            w.source_attribution
                        ))
                        .size(12.0),
                    );
                } else {
                    ui.label(
                        RichText::new("Outdoor weather: UNKNOWN (cached sample expired)")
                            .size(12.0)
                            .color(Color32::from_rgb(245, 158, 11)),
                    );
                }
            } else if let Some(ref err) = last_err {
                ui.label(
                    RichText::new(format!("Outdoor weather: UNKNOWN ({err})"))
                        .size(11.5)
                        .color(pal.text_muted),
                );
            }
        }
    });
    changed
}

fn show_inclusion_card(
    ui: &mut egui::Ui,
    cfg: &mut LabConfiguration,
    _ui_state: &mut LabConfigUiState,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new("4. Inclusion in Analysis, Graphs & Reports")
                .size(14.5)
                .strong(),
        );
        ui.add_space(4.0);

        egui::Grid::new("env_inclusion_grid")
            .num_columns(4)
            .spacing([14.0, 5.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Data Source").strong());
                ui.label(RichText::new("Analysis").strong());
                ui.label(RichText::new("Graphs").strong());
                ui.label(RichText::new("Reports & Exports").strong());
                ui.end_row();

                ui.label("Lab Sensors (T/RH/P)");
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_lab_sensors_in_analysis, "")
                    .changed();
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_lab_sensors_in_graphs, "")
                    .changed();
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_lab_sensors_in_reports, "")
                    .changed();
                ui.end_row();

                ui.label("General Weather (Outdoor)");
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_weather_in_analysis, "")
                    .changed();
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_weather_in_graphs, "")
                    .changed();
                changed |= ui
                    .checkbox(&mut cfg.inclusion.include_weather_in_reports, "")
                    .changed();
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.separator();
        changed |= ui
            .checkbox(
                &mut cfg.inclusion.flag_env_tolerances,
                RichText::new("Flag environmental tolerance excursions in analysis & reports")
                    .strong(),
            )
            .changed();
        if cfg.inclusion.flag_env_tolerances {
            ui.horizontal_wrapped(|ui| {
                ui.label("Temp:");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.temp_nominal_c)
                            .speed(0.1)
                            .range(10.0..=35.0)
                            .suffix(" °C"),
                    )
                    .changed();
                ui.label("±");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.temp_tol_c)
                            .speed(0.1)
                            .range(0.05..=15.0)
                            .suffix(" °C"),
                    )
                    .changed();

                ui.add_space(8.0);
                ui.label("RH:");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.rh_min_pct)
                            .speed(1.0)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    )
                    .changed();
                ui.label("..");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.rh_max_pct)
                            .speed(1.0)
                            .range(0.0..=100.0)
                            .suffix("%"),
                    )
                    .changed();

                ui.add_space(8.0);
                ui.label("P:");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.pressure_min_hpa)
                            .speed(1.0)
                            .range(500.0..=1200.0)
                            .suffix(" hPa"),
                    )
                    .changed();
                ui.label("..");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut cfg.inclusion.pressure_max_hpa)
                            .speed(1.0)
                            .range(500.0..=1200.0)
                            .suffix(" hPa"),
                    )
                    .changed();
            });
        }
    });
    changed
}
