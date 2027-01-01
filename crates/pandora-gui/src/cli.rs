//! Shared zero-dependency typed CLI parser and web launch policy for all four Pandora binaries:
//! - `Pandora-57xx`
//! - `Pandora-Datron`
//! - `Pandora-3458A`
//! - `Pandora-PPA`

#[cfg(feature = "app-ppa")]
use pandora_core::vi_tracer::{ViTestTopology, ViTracerConfig};
#[cfg(feature = "app-ppa")]
use pandora_instruments::smu::SmuFamily;
#[cfg(feature = "app-ppa")]
use pandora_transport::resolve_app_path;
use pandora_transport::{default_lxi_raw_port, EndpointConfig, LxiTerminator};
#[cfg(feature = "app-ppa")]
use std::path::Path;
use std::path::PathBuf;

/// Execution mode selected via CLI flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    /// Standard desktop GUI window (`eframe` / `egui`); Web UI is opt-in (`--web`).
    Desktop,
    /// Headless HTTP daemon (`--headless`); Web UI is ON by default (`--no-web` rejected).
    Headless,
    /// OS service entrypoint (`--run-service`); Web UI is ON by default (`--no-web` rejected).
    Service,
    /// Interactive terminal UI (`--tui` / `tui`); Web UI is ON by default (`--no-web` opts out).
    Tui,
}

/// CLI flags shared across all four Pandora executables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommonCliArgs {
    pub show_help: bool,
    pub show_version: bool,
    pub smoke: bool,
    pub validate: bool,
    pub identify_display: bool,
    pub headless: bool,
    pub tui: bool,
    pub web_enabled: bool,
    pub no_web: bool,
    pub web_bind: Option<String>,
    pub sim: bool,
    pub config_path: Option<PathBuf>,
    pub set_pin: Option<String>,
    pub clear_pin: bool,
    pub upgrade_records: Option<PathBuf>,
}

/// Resolves whether the embedded Web UI should start and which `ADDR:PORT` it should bind.
///
/// Precedence for bind address: CLI `--web` override -> non-empty saved bind -> `default_bind`.
/// - `Desktop`: enabled only if `--web` was passed and `--no-web` was not.
/// - `Headless` / `Service`: enabled by default; `--no-web` is rejected with a CLI error.
/// - `Tui`: enabled by default (`!common.no_web`), with `--no-web` opting out.
pub fn resolve_web_launch_policy(
    mode: LaunchMode,
    common: &CommonCliArgs,
    saved_bind: Option<&str>,
    default_bind: &str,
) -> Result<(bool, String), String> {
    let enabled = match mode {
        LaunchMode::Desktop => common.web_enabled && !common.no_web,
        LaunchMode::Headless => {
            if common.no_web {
                return Err(
                    "--no-web cannot be used with --headless; headless mode exists to host the embedded Web UI."
                        .to_string(),
                );
            }
            true
        }
        LaunchMode::Service => {
            if common.no_web {
                return Err(
                    "--no-web cannot be used with --run-service; service mode exists to host the embedded Web UI."
                        .to_string(),
                );
            }
            true
        }
        LaunchMode::Tui => !common.no_web,
    };

    let cli_bind = common
        .web_bind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let saved = saved_bind.map(str::trim).filter(|s| !s.is_empty());
    let bind = if let Some(explicit) = cli_bind {
        explicit.to_string()
    } else if let Some(saved_addr) = saved {
        // Legacy configs saved before all-interfaces default stored `127.0.0.1:<port>`.
        // In Headless / Service / TUI modes, automatically upgrade a saved loopback bind to
        // `0.0.0.0:<port>` when the app's default bind is all-interfaces so remote LAN browsers
        // can reach headless hosts without manual config surgery. Operators who explicitly want
        // loopback-only can pass `--web 127.0.0.1:<port>`.
        let default_is_all =
            default_bind.starts_with("0.0.0.0:") || default_bind.starts_with("[::]:");
        let is_headless_like = matches!(
            mode,
            LaunchMode::Headless | LaunchMode::Service | LaunchMode::Tui
        );
        if is_headless_like && default_is_all {
            if let Some(port) = extract_loopback_port(saved_addr) {
                format!("0.0.0.0:{port}")
            } else {
                saved_addr.to_string()
            }
        } else {
            saved_addr.to_string()
        }
    } else {
        default_bind.to_string()
    };

    Ok((enabled, bind))
}

fn extract_loopback_port(addr: &str) -> Option<&str> {
    let trimmed = addr.trim();
    let port = trimmed
        .strip_prefix("127.0.0.1:")
        .or_else(|| trimmed.strip_prefix("[::1]:"))
        .or_else(|| {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("localhost:") {
                Some(&trimmed["localhost:".len()..])
            } else {
                None
            }
        })?;
    if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
        Some(port)
    } else {
        None
    }
}

/// Service control subcommands supported by the three metrology binaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceCliAction {
    Install,
    Uninstall,
    Start,
    Stop,
    Status,
}

impl ServiceCliAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Status => "status",
        }
    }
}

/// Typed CLI arguments for `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`.
#[derive(Debug, Clone, PartialEq)]
pub struct MetrologyCliArgs {
    pub common: CommonCliArgs,
    pub fullscreen: bool,
    pub fresh_session: bool,
    pub run_service: bool,
    pub service_action: Option<ServiceCliAction>,
    pub write_systemd: Option<PathBuf>,
    pub mcp: bool,
    pub mcp_attach: bool,
    pub mcp_attach_url: Option<String>,
    pub mcp_pin: Option<String>,
    pub export_qa_pack: Option<PathBuf>,
    pub capture_screenshots: Option<PathBuf>,
    pub capture_size: [f32; 2],
    pub capture_zoom: f32,
}

impl Default for MetrologyCliArgs {
    fn default() -> Self {
        Self {
            common: CommonCliArgs::default(),
            fullscreen: false,
            fresh_session: false,
            run_service: false,
            service_action: None,
            write_systemd: None,
            mcp: false,
            mcp_attach: false,
            mcp_attach_url: None,
            mcp_pin: None,
            export_qa_pack: None,
            capture_screenshots: None,
            capture_size: [1600.0, 960.0],
            capture_zoom: 1.0,
        }
    }
}

impl MetrologyCliArgs {
    pub fn parse_from<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let tokens: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
        let mut parsed = Self::default();
        let mut i = 0;

        while i < tokens.len() {
            if let Some(step) = try_parse_common_arg(&mut parsed.common, &tokens, i, |_| false)? {
                i += step;
                continue;
            }

            let (flag, inline_val) = split_long_flag(&tokens[i]);
            match flag {
                "--fullscreen" => {
                    reject_inline(flag, inline_val)?;
                    parsed.fullscreen = true;
                    i += 1;
                }
                "--fresh-session" => {
                    reject_inline(flag, inline_val)?;
                    parsed.fresh_session = true;
                    i += 1;
                }
                "--run-service" => {
                    reject_inline(flag, inline_val)?;
                    parsed.run_service = true;
                    i += 1;
                }
                "--install-service" => {
                    reject_inline(flag, inline_val)?;
                    parsed.service_action = Some(ServiceCliAction::Install);
                    i += 1;
                }
                "--uninstall-service" => {
                    reject_inline(flag, inline_val)?;
                    parsed.service_action = Some(ServiceCliAction::Uninstall);
                    i += 1;
                }
                "--start-service" => {
                    reject_inline(flag, inline_val)?;
                    parsed.service_action = Some(ServiceCliAction::Start);
                    i += 1;
                }
                "--stop-service" => {
                    reject_inline(flag, inline_val)?;
                    parsed.service_action = Some(ServiceCliAction::Stop);
                    i += 1;
                }
                "--service-status" => {
                    reject_inline(flag, inline_val)?;
                    parsed.service_action = Some(ServiceCliAction::Status);
                    i += 1;
                }
                "--write-systemd" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--write-systemd requires a file path",
                    )?;
                    parsed.write_systemd = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--mcp" => {
                    reject_inline(flag, inline_val)?;
                    parsed.mcp = true;
                    i += 1;
                }
                "--attach" => {
                    parsed.mcp = true;
                    parsed.mcp_attach = true;
                    let (url, extra) =
                        next_optional_value(flag, inline_val, &tokens, i, |_| false)?;
                    if let Some(u) = url {
                        parsed.mcp_attach_url = Some(u);
                    }
                    i += 1 + extra;
                }
                "--pin" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--pin requires a PIN value",
                    )?;
                    parsed.mcp_pin = Some(val);
                    i += 1 + extra;
                }
                "--export-qa-pack" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--export-qa-pack requires a directory path",
                    )?;
                    parsed.export_qa_pack = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--capture-screenshots" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--capture-screenshots requires a directory path",
                    )?;
                    parsed.capture_screenshots = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--capture-size" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--capture-size requires <WxH>",
                    )?;
                    let (w_s, h_s) = val
                        .split_once(['x', 'X'])
                        .ok_or_else(|| format!("Invalid --capture-size '{val}', expected <WxH>"))?;
                    let w: f32 = w_s
                        .parse()
                        .map_err(|_| format!("Invalid --capture-size width '{w_s}'"))?;
                    let h: f32 = h_s
                        .parse()
                        .map_err(|_| format!("Invalid --capture-size height '{h_s}'"))?;
                    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                        return Err(format!(
                            "Invalid --capture-size '{val}', dimensions must be positive"
                        ));
                    }
                    parsed.capture_size = [w, h];
                    i += 1 + extra;
                }
                "--capture-zoom" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--capture-zoom requires a zoom factor",
                    )?;
                    let z: f32 = val
                        .parse()
                        .map_err(|_| format!("Invalid --capture-zoom value '{val}'"))?;
                    if !z.is_finite() {
                        return Err(format!("Invalid --capture-zoom value '{val}'"));
                    }
                    parsed.capture_zoom = z.clamp(0.75, 2.25);
                    i += 1 + extra;
                }
                other => {
                    return Err(format!(
                        "Unknown argument '{other}'. Run with --help for usage."
                    ));
                }
            }
        }

        Ok(parsed)
    }

    pub fn launch_mode(&self) -> LaunchMode {
        if self.run_service {
            LaunchMode::Service
        } else if self.common.headless {
            LaunchMode::Headless
        } else if self.common.tui {
            LaunchMode::Tui
        } else {
            LaunchMode::Desktop
        }
    }

    pub fn effective_mcp_attach_url(&self, default_bind: &str) -> Option<String> {
        if !self.mcp_attach {
            return None;
        }
        Some(
            self.mcp_attach_url
                .clone()
                .unwrap_or_else(|| format!("http://{default_bind}")),
        )
    }
}

/// Parsed non-interactive CLI action for `Pandora-PPA`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PpaCliAction {
    Status,
    ListPresets,
    RunSweep,
    QueryIdn,
    ScanBus {
        start_pad: u8,
        end_pad: u8,
        probe_scpi: bool,
    },
    ManualQuery(String),
    EmergencyOff,
}

/// Typed CLI arguments for `Pandora-PPA`.
#[cfg(feature = "app-ppa")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PpaCliArgs {
    pub common: CommonCliArgs,
    pub tui: bool,
    pub action: Option<PpaCliAction>,
    pub json_output: bool,
    pub family_override: Option<SmuFamily>,
    pub topology_override: Option<ViTestTopology>,
    pub endpoint_override: Option<EndpointConfig>,
    pub start_override: Option<f64>,
    pub stop_override: Option<f64>,
    pub points_override: Option<usize>,
    pub compliance_override: Option<f64>,
    pub hv_ack: bool,
    pub export_csv: Option<PathBuf>,
    pub export_json: Option<PathBuf>,
    pub export_pdf: Option<PathBuf>,
    pub export_xlsx: Option<PathBuf>,
}

#[cfg(feature = "app-ppa")]
fn is_ppa_subcommand_token(token: &str) -> bool {
    matches!(
        token,
        "status" | "presets" | "sweep" | "idn" | "scan" | "query" | "emergency-off" | "tui"
    )
}

#[cfg(feature = "app-ppa")]
impl PpaCliArgs {
    pub fn parse_from<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let tokens: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
        let mut opts = Self::default();
        let mut scan_start: u8 = 1;
        let mut scan_end: u8 = 30;
        let mut scan_probe = true;
        let mut want_scan = false;

        let mut i = 0;
        while i < tokens.len() {
            if let Some(step) =
                try_parse_common_arg(&mut opts.common, &tokens, i, is_ppa_subcommand_token)?
            {
                i += step;
                continue;
            }

            let (flag, inline_val) = split_long_flag(&tokens[i]);
            match flag {
                "tui" => {
                    reject_inline(flag, inline_val)?;
                    opts.tui = true;
                    opts.common.tui = true;
                    i += 1;
                }
                "--json" => {
                    reject_inline(flag, inline_val)?;
                    opts.json_output = true;
                    i += 1;
                }
                "--hv-ack" => {
                    reject_inline(flag, inline_val)?;
                    opts.hv_ack = true;
                    i += 1;
                }
                "--family" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--family requires an SMU family name",
                    )?;
                    opts.family_override = Some(parse_smu_family(&val)?);
                    i += 1 + extra;
                }
                "--topology" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--topology requires a topology name",
                    )?;
                    opts.topology_override = Some(parse_topology(&val)?);
                    i += 1 + extra;
                }
                "--endpoint" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--endpoint requires an endpoint spec",
                    )?;
                    opts.endpoint_override = Some(parse_endpoint_spec(&val)?);
                    i += 1 + extra;
                }
                "--start" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--start requires a numeric value",
                    )?;
                    opts.start_override = Some(
                        val.parse::<f64>()
                            .map_err(|_| format!("Invalid --start value '{val}'"))?,
                    );
                    i += 1 + extra;
                }
                "--stop" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--stop requires a numeric value",
                    )?;
                    opts.stop_override = Some(
                        val.parse::<f64>()
                            .map_err(|_| format!("Invalid --stop value '{val}'"))?,
                    );
                    i += 1 + extra;
                }
                "--points" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--points requires an integer",
                    )?;
                    opts.points_override = Some(
                        val.parse::<usize>()
                            .map_err(|_| format!("Invalid --points value '{val}'"))?,
                    );
                    i += 1 + extra;
                }
                "--compliance" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--compliance requires a numeric value",
                    )?;
                    opts.compliance_override = Some(
                        val.parse::<f64>()
                            .map_err(|_| format!("Invalid --compliance value '{val}'"))?,
                    );
                    i += 1 + extra;
                }
                "--start-pad" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--start-pad requires a PAD (0..30)",
                    )?;
                    scan_start = val
                        .parse::<u8>()
                        .map_err(|_| format!("Invalid --start-pad '{val}'"))?
                        .min(30);
                    i += 1 + extra;
                }
                "--end-pad" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--end-pad requires a PAD (0..30)",
                    )?;
                    scan_end = val
                        .parse::<u8>()
                        .map_err(|_| format!("Invalid --end-pad '{val}'"))?
                        .min(30);
                    i += 1 + extra;
                }
                "--no-scpi-probe" => {
                    reject_inline(flag, inline_val)?;
                    scan_probe = false;
                    i += 1;
                }
                "--export-csv" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--export-csv requires a path",
                    )?;
                    opts.export_csv = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--export-json" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--export-json requires a path",
                    )?;
                    opts.export_json = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--export-pdf" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--export-pdf requires a path",
                    )?;
                    opts.export_pdf = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--export-xlsx" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--export-xlsx requires a path",
                    )?;
                    opts.export_xlsx = Some(PathBuf::from(val));
                    i += 1 + extra;
                }
                "--status" | "status" => {
                    reject_inline(flag, inline_val)?;
                    opts.action = Some(PpaCliAction::Status);
                    i += 1;
                }
                "--list-presets" | "presets" => {
                    reject_inline(flag, inline_val)?;
                    opts.action = Some(PpaCliAction::ListPresets);
                    i += 1;
                }
                "--run-sweep" | "sweep" => {
                    reject_inline(flag, inline_val)?;
                    opts.action = Some(PpaCliAction::RunSweep);
                    i += 1;
                }
                "--idn" | "idn" => {
                    reject_inline(flag, inline_val)?;
                    opts.action = Some(PpaCliAction::QueryIdn);
                    i += 1;
                }
                "--scan-bus" | "scan" => {
                    reject_inline(flag, inline_val)?;
                    want_scan = true;
                    i += 1;
                }
                "--emergency-off" | "emergency-off" => {
                    reject_inline(flag, inline_val)?;
                    opts.action = Some(PpaCliAction::EmergencyOff);
                    i += 1;
                }
                "--query" | "query" => {
                    let (val, extra) = next_required_value(
                        flag,
                        inline_val,
                        &tokens,
                        i,
                        "--query requires a SCPI/DDC command string",
                    )?;
                    opts.action = Some(PpaCliAction::ManualQuery(val));
                    i += 1 + extra;
                }
                other => {
                    return Err(format!(
                        "Unknown Pandora-PPA argument '{other}'. Run `Pandora-PPA --help` for usage."
                    ));
                }
            }
        }

        if opts.common.tui {
            opts.tui = true;
        }
        if want_scan {
            opts.action = Some(PpaCliAction::ScanBus {
                start_pad: scan_start,
                end_pad: scan_end,
                probe_scpi: scan_probe,
            });
        }
        Ok(opts)
    }

    pub fn parse<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::parse_from(args)
    }

    pub fn launch_mode(&self) -> LaunchMode {
        if self.tui || self.common.tui {
            LaunchMode::Tui
        } else if self.common.headless {
            LaunchMode::Headless
        } else {
            LaunchMode::Desktop
        }
    }

    pub fn effective_config_path(&self) -> PathBuf {
        self.common
            .config_path
            .clone()
            .unwrap_or_else(|| resolve_app_path(Path::new("Pandora-PPA.local.json")))
    }

    pub fn apply_overrides(&self, cfg: &mut ViTracerConfig) {
        if self.family_override.is_some() || self.topology_override.is_some() {
            let fam = self.family_override.unwrap_or(cfg.family);
            let topo = self.topology_override.unwrap_or(cfg.topology);
            let prev_sec = cfg.web_security.clone();
            let prev_lab = cfg.lab_config.clone();
            let prev_ep = cfg.endpoint.clone();
            *cfg = ViTracerConfig::preset_for(fam, topo);
            cfg.web_security = prev_sec;
            cfg.lab_config = prev_lab;
            if !self.common.sim && self.endpoint_override.is_none() {
                cfg.endpoint = prev_ep;
            }
        }
        if self.common.sim {
            cfg.endpoint = EndpointConfig::Simulated {
                profile: cfg.family.short_label().to_string(),
                pad: cfg.family.default_gpib_pad(),
            };
        }
        if let Some(ep) = &self.endpoint_override {
            cfg.endpoint = ep.clone();
        }
        if let Some(s) = self.start_override {
            cfg.primary.start = s;
        }
        if let Some(s) = self.stop_override {
            cfg.primary.stop = s;
        }
        if let Some(pts) = self.points_override {
            cfg.primary.points = pts.clamp(2, 2001);
        }
        if let Some(comp) = self.compliance_override {
            cfg.primary.compliance_limit = comp.abs();
        }
        if self.hv_ack {
            cfg.allow_hv_above_100v = true;
        }
    }
}

#[cfg(feature = "app-ppa")]
pub fn parse_smu_family(raw: &str) -> Result<SmuFamily, String> {
    let k = raw.trim().to_ascii_lowercase().replace(['-', '_', ' '], "");
    match k.as_str() {
        "hp4142" | "hp4142b" | "4142" | "4142b" | "agilent4142b" => Ok(SmuFamily::Hp4142B),
        "k2400" | "2400" | "keithley2400" | "keithley2400series" => Ok(SmuFamily::Keithley2400),
        "k2450" | "2450" | "2460" | "2470" | "keithley2450" | "keithley2450series" => {
            Ok(SmuFamily::Keithley2450Series)
        }
        "k2600" | "2600" | "2602" | "2635" | "keithley2600" | "keithley2600series" => {
            Ok(SmuFamily::Keithley2600Series)
        }
        "k6430" | "6430" | "keithley6430" => Ok(SmuFamily::Keithley6430),
        "electrometer" | "6517" | "6517a" | "6517b" | "6485" | "6487" | "487"
        | "keithleyelectrometer" => Ok(SmuFamily::KeithleyElectrometer),
        "k236" | "236" | "k237" | "237" | "238" | "keithley237" => Ok(SmuFamily::Keithley237),
        "u2722a" | "u2722" | "keysightu2722a" | "agilentu2722a" => Ok(SmuFamily::KeysightU2722A),
        _ => Err(format!(
            "Unknown SMU family '{raw}'. Valid: hp4142b, k2400, k2600, k6430, electrometer, k237, u2722a."
        )),
    }
}

#[cfg(feature = "app-ppa")]
pub fn parse_topology(raw: &str) -> Result<ViTestTopology, String> {
    let k = raw.trim().to_ascii_lowercase().replace(['-', '_', ' '], "");
    match k.as_str() {
        "diode" | "led" | "twoterminaldiode" => Ok(ViTestTopology::TwoTerminalDiode),
        "zener" | "breakdown" | "twoterminalzener" => Ok(ViTestTopology::TwoTerminalZener),
        "resistor" | "linear" | "twoterminalresistor" => Ok(ViTestTopology::TwoTerminalResistor),
        "bjt" | "npn" | "pnp" | "threeterminalbjtoutput" => {
            Ok(ViTestTopology::ThreeTerminalBjtOutput)
        }
        "mosfet" | "fet" | "threeterminalmosfetoutput" => {
            Ok(ViTestTopology::ThreeTerminalMosfetOutput)
        }
        "jfet" | "threeterminaljfetoutput" => Ok(ViTestTopology::ThreeTerminalJfetOutput),
        "delta" | "deltamode" | "lowr" | "deltamodelowresistance" => {
            Ok(ViTestTopology::DeltaModeLowResistance)
        }
        _ => Err(format!(
            "Unknown topology '{raw}'. Valid: diode, zener, resistor, bjt, mosfet, jfet, delta."
        )),
    }
}

/// Formats an [`EndpointConfig`] into the canonical compact CLI/TUI spec string accepted by
/// [`parse_endpoint_spec`].
pub fn format_endpoint_spec(ep: &EndpointConfig) -> String {
    match ep {
        EndpointConfig::Simulated { .. } => "sim".to_string(),
        EndpointConfig::Visa { resource } => format!("visa:{resource}"),
        EndpointConfig::Vxi11Lan {
            host,
            interface,
            pad,
            sad,
        } => {
            if let Some(s) = sad {
                format!("vxi11:{host}:{interface}:{pad}:{s}")
            } else {
                format!("vxi11:{host}:{interface}:{pad}")
            }
        }
        EndpointConfig::LxiRaw { host, port, .. } => {
            if host.contains(':') {
                format!("lxi-raw:[{host}]:{port}")
            } else {
                format!("lxi-raw:{host}:{port}")
            }
        }
        EndpointConfig::LxiVxi11 { host, device } => {
            if host.contains(':') {
                format!("lxi-vxi11:[{host}]:{device}")
            } else {
                format!("lxi-vxi11:{host}:{device}")
            }
        }
        EndpointConfig::PrologixEthernet {
            host, port, pad, ..
        } => {
            format!("prologix-eth:{host}:{port}:{pad}")
        }
        EndpointConfig::PrologixUsb { port_name, pad, .. } => {
            format!("prologix-usb:{port_name}:{pad}")
        }
    }
}

pub fn parse_endpoint_spec(raw: &str) -> Result<EndpointConfig, String> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("sim") || s.eq_ignore_ascii_case("simulated") {
        return Ok(EndpointConfig::Simulated {
            profile: "CLI-Simulated".to_string(),
            pad: 26,
        });
    }
    if let Some(rest) = s.strip_prefix("visa:") {
        return Ok(EndpointConfig::Visa {
            resource: rest.trim().to_string(),
        });
    }
    if let Some(rest) = s.strip_prefix("vxi11:") {
        let parts: Vec<&str> = rest.split(':').collect();
        let (host, intf, pad, sad) = match parts.as_slice() {
            [h] => ((*h).trim(), "gpib0", 26u8, None),
            [h, i_or_p] => {
                if let Ok(p) = i_or_p.parse::<u8>() {
                    ((*h).trim(), "gpib0", p, None)
                } else {
                    ((*h).trim(), (*i_or_p).trim(), 26u8, None)
                }
            }
            [h, intf, pad_s] => {
                let p = pad_s
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid GPIB PAD '{pad_s}'"))?;
                ((*h).trim(), (*intf).trim(), p, None)
            }
            [h, intf, pad_s, sad_s] => {
                let p = pad_s
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid GPIB PAD '{pad_s}'"))?;
                let sad = sad_s
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid GPIB SAD '{sad_s}'"))?;
                ((*h).trim(), (*intf).trim(), p, Some(sad))
            }
            _ => {
                return Err("Invalid vxi11 spec. Use vxi11:<HOST>[:INTF][:PAD[:SAD]]".to_string());
            }
        };
        let (pad, norm_sad) =
            pandora_transport::validate_gpib_address(pad, sad).map_err(|e| e.to_string())?;
        return Ok(EndpointConfig::Vxi11Lan {
            host: host.to_string(),
            interface: intf.to_string(),
            pad,
            sad: norm_sad,
        });
    }
    if let Some(rest) = s.strip_prefix("prologix-eth:") {
        let parts: Vec<&str> = rest.split(':').collect();
        match parts.as_slice() {
            [host, pad] => {
                let pad = pad
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid GPIB PAD '{pad}'"))?;
                return Ok(EndpointConfig::PrologixEthernet {
                    host: (*host).to_string(),
                    port: 1234,
                    pad,
                    sad: None,
                });
            }
            [host, port, pad] => {
                let port = port
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid TCP port '{port}'"))?;
                let pad = pad
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid GPIB PAD '{pad}'"))?;
                return Ok(EndpointConfig::PrologixEthernet {
                    host: (*host).to_string(),
                    port,
                    pad,
                    sad: None,
                });
            }
            _ => {
                return Err(
                    "Invalid prologix-eth spec. Use prologix-eth:<HOST>[:PORT]:<PAD>".to_string(),
                );
            }
        }
    }
    if let Some(rest) = s.strip_prefix("prologix-usb:") {
        let (port, pad_s) = rest
            .rsplit_once(':')
            .ok_or_else(|| "Use prologix-usb:<PORT>:<PAD>".to_string())?;
        let pad = pad_s
            .parse::<u8>()
            .map_err(|_| format!("Invalid GPIB PAD '{pad_s}'"))?;
        return Ok(EndpointConfig::PrologixUsb {
            port_name: port.trim().to_string(),
            baud_rate: 115_200,
            pad,
            sad: None,
        });
    }
    if let Some(rest) = s.strip_prefix("lxi-raw:") {
        let rest = rest.trim();
        let (host, port) = if let Some(after_open) = rest.strip_prefix('[') {
            let (inner, tail) = after_open
                .split_once(']')
                .ok_or_else(|| "Invalid bracketed IPv6 host in lxi-raw spec".to_string())?;
            let tail = tail.trim();
            let port = if tail.is_empty() {
                default_lxi_raw_port()
            } else if let Some(port_s) = tail.strip_prefix(':') {
                let p = port_s
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid TCP port '{port_s}'"))?;
                if p == 0 {
                    return Err("Invalid TCP port '0' (expected 1..=65535)".to_string());
                }
                p
            } else {
                return Err("Invalid lxi-raw spec. Use lxi-raw:<HOST>[:PORT]".to_string());
            };
            (inner.trim(), port)
        } else {
            let parts: Vec<&str> = rest.split(':').collect();
            match parts.as_slice() {
                [h] => (h.trim(), default_lxi_raw_port()),
                [h, port_s] => {
                    let p = port_s
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| format!("Invalid TCP port '{port_s}'"))?;
                    if p == 0 {
                        return Err("Invalid TCP port '0' (expected 1..=65535)".to_string());
                    }
                    (h.trim(), p)
                }
                _ => return Err("Invalid lxi-raw spec. Use lxi-raw:<HOST>[:PORT]".to_string()),
            }
        };
        if host.is_empty() {
            return Err("Missing host in lxi-raw spec. Use lxi-raw:<HOST>[:PORT]".to_string());
        }
        return Ok(EndpointConfig::LxiRaw {
            host: host.to_string(),
            port,
            terminator: LxiTerminator::Lf,
        });
    }
    if let Some(rest) = s.strip_prefix("lxi-vxi11:") {
        let rest = rest.trim();
        let (host, device) = if let Some(after_open) = rest.strip_prefix('[') {
            let (inner, tail) = after_open
                .split_once(']')
                .ok_or_else(|| "Invalid bracketed IPv6 host in lxi-vxi11 spec".to_string())?;
            let tail = tail.trim();
            let dev = if tail.is_empty() {
                "inst0"
            } else if let Some(dev_s) = tail.strip_prefix(':') {
                let d = dev_s.trim();
                if d.is_empty() {
                    return Err("Empty device name in lxi-vxi11 spec".to_string());
                }
                d
            } else {
                return Err("Invalid lxi-vxi11 spec. Use lxi-vxi11:<HOST>[:DEVICE]".to_string());
            };
            (inner.trim(), dev)
        } else {
            let parts: Vec<&str> = rest.split(':').collect();
            match parts.as_slice() {
                [h] => (h.trim(), "inst0"),
                [h, dev_s] => {
                    let d = dev_s.trim();
                    if d.is_empty() {
                        return Err("Empty device name in lxi-vxi11 spec".to_string());
                    }
                    (h.trim(), d)
                }
                _ => {
                    return Err("Invalid lxi-vxi11 spec. Use lxi-vxi11:<HOST>[:DEVICE]".to_string())
                }
            }
        };
        if host.is_empty() {
            return Err(
                "Missing host in lxi-vxi11 spec. Use lxi-vxi11:<HOST>[:DEVICE]".to_string(),
            );
        }
        return Ok(EndpointConfig::LxiVxi11 {
            host: host.to_string(),
            device: device.to_string(),
        });
    }
    Err(format!(
        "Invalid --endpoint '{raw}'. Use sim, visa:<RES>, vxi11:<HOST>[:INTF], lxi-raw:<HOST>[:PORT], lxi-vxi11:<HOST>[:DEVICE], prologix-eth:<HOST>[:PORT]:<PAD>, or prologix-usb:<PORT>:<PAD>."
    ))
}

/// Console attachment policy for single-binary Windows (`WINDOWS_GUI`) executables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsConsolePolicy {
    /// Standard desktop GUI launch (or OS service): never attach or allocate a console window.
    None,
    /// Non-interactive CLI / pipe / CI flags (`--help`, `--version`, `--smoke`, `--validate`,
    /// `--upgrade-records`, `--service-*`, `--mcp`, etc.): preserve redirected stdio handles;
    /// otherwise attach to the parent console (`AttachConsole(ATTACH_PARENT_PROCESS)`), falling
    /// back to `AllocConsole()` only if no parent console and no redirected stdio exist.
    AttachOrPreserveRedirected,
    /// Interactive `--tui` or `--headless` daemon: allocate a clean dedicated console via
    /// `AllocConsole()` (preserving redirected stdio for `--headless`), rebind `CONIN$`/`CONOUT$`,
    /// and set the console window title to the application name.
    DedicatedConsole { is_tui: bool },
}

/// Classifies the Windows console attachment policy for a CLI argument vector.
pub fn windows_console_policy(args: &[String]) -> WindowsConsolePolicy {
    let mut is_tui = false;
    let mut is_headless = false;
    for a in args {
        let token = if a.starts_with("--") {
            a.split_once('=').map(|(k, _)| k).unwrap_or(a.as_str())
        } else {
            a.as_str()
        };
        match token {
            "--tui" | "tui" => is_tui = true,
            "--headless" => is_headless = true,
            _ => {}
        }
    }
    if is_tui {
        WindowsConsolePolicy::DedicatedConsole { is_tui: true }
    } else if is_headless {
        WindowsConsolePolicy::DedicatedConsole { is_tui: false }
    } else if cli_args_need_console(args) {
        WindowsConsolePolicy::AttachOrPreserveRedirected
    } else {
        WindowsConsolePolicy::None
    }
}

/// Returns `true` only when CLI arguments request an explicit console/headless/service
/// subcommand that expects stdout/stderr output on the launching terminal. Normal desktop
/// GUI launches return `false` so Windows GUI binaries never attach to or print back into
/// a parent `cmd.exe` / PowerShell prompt or batch script.
pub fn cli_args_need_console(args: &[String]) -> bool {
    args.iter().any(|a| {
        let token = if a.starts_with("--") {
            a.split_once('=').map(|(k, _)| k).unwrap_or(a.as_str())
        } else {
            a.as_str()
        };
        matches!(
            token,
            "-h" | "--help"
                | "-V"
                | "--version"
                | "--smoke"
                | "--validate"
                | "--identify-display"
                | "--export-qa-pack"
                | "--upgrade-records"
                | "--headless"
                | "--tui"
                | "tui"
                | "--status"
                | "status"
                | "--list-presets"
                | "presets"
                | "--run-sweep"
                | "sweep"
                | "--idn"
                | "idn"
                | "--scan-bus"
                | "scan"
                | "--query"
                | "query"
                | "--emergency-off"
                | "emergency-off"
                | "--set-pin"
                | "--clear-pin"
                | "--mcp"
                | "--attach"
                | "--write-systemd"
                | "--install-service"
                | "--uninstall-service"
                | "--start-service"
                | "--stop-service"
                | "--service-status"
        )
    })
}

fn split_long_flag(arg: &str) -> (&str, Option<&str>) {
    if arg.starts_with("--") {
        if let Some((k, v)) = arg.split_once('=') {
            return (k, Some(v));
        }
    }
    (arg, None)
}

fn reject_inline(flag: &str, inline_val: Option<&str>) -> Result<(), String> {
    if inline_val.is_some() {
        Err(format!("{flag} does not accept an inline '=value'"))
    } else {
        Ok(())
    }
}

fn next_required_value(
    flag: &str,
    inline_val: Option<&str>,
    args: &[String],
    idx: usize,
    missing_msg: &str,
) -> Result<(String, usize), String> {
    if let Some(v) = inline_val {
        if v.is_empty() && flag != "--set-pin" {
            return Err(missing_msg.to_string());
        }
        return Ok((v.to_string(), 0));
    }
    let val = args.get(idx + 1).ok_or_else(|| missing_msg.to_string())?;
    Ok((val.clone(), 1))
}

fn next_optional_value<F>(
    flag: &str,
    inline_val: Option<&str>,
    args: &[String],
    idx: usize,
    is_non_value_token: F,
) -> Result<(Option<String>, usize), String>
where
    F: Fn(&str) -> bool,
{
    if let Some(v) = inline_val {
        if v.trim().is_empty() {
            return Err(format!("{flag}= requires a non-empty value"));
        }
        return Ok((Some(v.to_string()), 0));
    }
    if let Some(next) = args.get(idx + 1) {
        if !next.starts_with('-') && !is_non_value_token(next) {
            return Ok((Some(next.clone()), 1));
        }
    }
    Ok((None, 0))
}

fn try_parse_common_arg<F>(
    common: &mut CommonCliArgs,
    args: &[String],
    idx: usize,
    is_non_web_token: F,
) -> Result<Option<usize>, String>
where
    F: Fn(&str) -> bool,
{
    let (flag, inline_val) = split_long_flag(&args[idx]);
    let consumed = match flag {
        "-h" | "--help" => {
            reject_inline(flag, inline_val)?;
            common.show_help = true;
            1
        }
        "-V" | "--version" => {
            reject_inline(flag, inline_val)?;
            common.show_version = true;
            1
        }
        "--smoke" => {
            reject_inline(flag, inline_val)?;
            common.smoke = true;
            1
        }
        "--validate" => {
            reject_inline(flag, inline_val)?;
            common.validate = true;
            1
        }
        "--identify-display" => {
            reject_inline(flag, inline_val)?;
            common.identify_display = true;
            1
        }
        "--headless" => {
            reject_inline(flag, inline_val)?;
            common.headless = true;
            1
        }
        "--tui" => {
            reject_inline(flag, inline_val)?;
            common.tui = true;
            1
        }
        "--no-web" => {
            reject_inline(flag, inline_val)?;
            common.no_web = true;
            1
        }
        "--sim" => {
            reject_inline(flag, inline_val)?;
            common.sim = true;
            1
        }
        "--clear-pin" => {
            reject_inline(flag, inline_val)?;
            common.clear_pin = true;
            1
        }
        "--web" => {
            common.web_enabled = true;
            let (bind, extra) = next_optional_value(flag, inline_val, args, idx, is_non_web_token)?;
            if let Some(b) = bind {
                common.web_bind = Some(b);
            }
            1 + extra
        }
        "--config" => {
            let (val, extra) =
                next_required_value(flag, inline_val, args, idx, "--config requires a file path")?;
            common.config_path = Some(PathBuf::from(val));
            1 + extra
        }
        "--set-pin" => {
            let (val, extra) = next_required_value(
                flag,
                inline_val,
                args,
                idx,
                "--set-pin requires a PIN value",
            )?;
            common.set_pin = Some(val);
            1 + extra
        }
        "--upgrade-records" => {
            if let Some(v) = inline_val {
                if v.trim().is_empty() {
                    return Err("--upgrade-records needs a file or folder to upgrade".to_string());
                }
                common.upgrade_records = Some(PathBuf::from(v));
                1
            } else {
                let path = args
                    .get(idx + 1)
                    .filter(|a| !a.starts_with("--"))
                    .ok_or_else(|| {
                        "--upgrade-records needs a file or folder to upgrade".to_string()
                    })?;
                common.upgrade_records = Some(PathBuf::from(path));
                2
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(consumed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_web_launch_policy_enforces_mode_defaults_and_precedence() {
        let metro_default = "127.0.0.1:6380";
        let ppa_default = "127.0.0.1:6381";

        // Desktop: OFF by default, ON only with --web (unless --no-web)
        let plain = CommonCliArgs::default();
        assert_eq!(
            resolve_web_launch_policy(LaunchMode::Desktop, &plain, None, metro_default).unwrap(),
            (false, metro_default.to_string())
        );
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Desktop,
                &plain,
                Some("0.0.0.0:7000"),
                metro_default
            )
            .unwrap(),
            (false, "0.0.0.0:7000".to_string())
        );

        let with_web = CommonCliArgs {
            web_enabled: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_web_launch_policy(LaunchMode::Desktop, &with_web, Some(""), metro_default)
                .unwrap(),
            (true, metro_default.to_string())
        );
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Desktop,
                &with_web,
                Some("127.0.0.1:6390"),
                metro_default
            )
            .unwrap(),
            (true, "127.0.0.1:6390".to_string())
        );

        let web_and_no_web = CommonCliArgs {
            web_enabled: true,
            no_web: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_web_launch_policy(LaunchMode::Desktop, &web_and_no_web, None, metro_default)
                .unwrap(),
            (false, metro_default.to_string())
        );

        // Headless / Service: ON by default even without --web; CLI > saved > default; --no-web rejected
        assert_eq!(
            resolve_web_launch_policy(LaunchMode::Headless, &plain, Some("   "), metro_default)
                .unwrap(),
            (true, metro_default.to_string())
        );
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Service,
                &plain,
                Some("0.0.0.0:6380"),
                metro_default
            )
            .unwrap(),
            (true, "0.0.0.0:6380".to_string())
        );
        let cli_override = CommonCliArgs {
            web_enabled: true,
            web_bind: Some("0.0.0.0:7443".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Headless,
                &cli_override,
                Some("127.0.0.1:6380"),
                ppa_default
            )
            .unwrap(),
            (true, "0.0.0.0:7443".to_string())
        );

        let no_web = CommonCliArgs {
            no_web: true,
            ..Default::default()
        };
        let headless_err =
            resolve_web_launch_policy(LaunchMode::Headless, &no_web, None, metro_default)
                .expect_err("headless + --no-web must be rejected");
        assert!(headless_err.contains("--no-web"));
        assert!(headless_err.contains("--headless"));

        let service_err =
            resolve_web_launch_policy(LaunchMode::Service, &no_web, None, metro_default)
                .expect_err("service + --no-web must be rejected");
        assert!(service_err.contains("--no-web"));

        // Tui: ON by default, --no-web opts out
        assert_eq!(
            resolve_web_launch_policy(LaunchMode::Tui, &plain, None, ppa_default).unwrap(),
            (true, ppa_default.to_string())
        );
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Tui,
                &no_web,
                Some("127.0.0.1:6399"),
                ppa_default
            )
            .unwrap(),
            (false, "127.0.0.1:6399".to_string())
        );
    }

    #[test]
    fn metrology_cli_parses_all_flags_and_optional_value_edge_cases() {
        let a = MetrologyCliArgs::parse_from(["--web", "0.0.0.0:6380", "--sim"]).unwrap();
        assert!(a.common.web_enabled);
        assert_eq!(a.common.web_bind.as_deref(), Some("0.0.0.0:6380"));
        assert!(a.common.sim);
        assert_eq!(a.launch_mode(), LaunchMode::Desktop);

        let b = MetrologyCliArgs::parse_from(["--web=0.0.0.0:6380"]).unwrap();
        assert!(b.common.web_enabled);
        assert_eq!(b.common.web_bind.as_deref(), Some("0.0.0.0:6380"));

        let c = MetrologyCliArgs::parse_from(["--web", "--sim"]).unwrap();
        assert!(c.common.web_enabled);
        assert_eq!(c.common.web_bind, None);
        assert!(c.common.sim);

        let d = MetrologyCliArgs::parse_from(["--attach", "--pin", "1234"]).unwrap();
        assert!(d.mcp);
        assert!(d.mcp_attach);
        assert_eq!(d.mcp_attach_url, None);
        assert_eq!(
            d.effective_mcp_attach_url("127.0.0.1:6380").as_deref(),
            Some("http://127.0.0.1:6380")
        );
        assert_eq!(d.mcp_pin.as_deref(), Some("1234"));

        let e = MetrologyCliArgs::parse_from(["--attach", "http://127.0.0.1:6380"]).unwrap();
        assert!(e.mcp);
        assert!(e.mcp_attach);
        assert_eq!(e.mcp_attach_url.as_deref(), Some("http://127.0.0.1:6380"));

        let full = MetrologyCliArgs::parse_from([
            "--fullscreen",
            "--fresh-session",
            "--headless",
            "--config",
            "bench.json",
            "--set-pin",
            "9012",
            "--clear-pin",
            "--write-systemd",
            "/tmp/pandora.service",
            "--export-qa-pack",
            "/tmp/qa",
            "--capture-screenshots",
            "/tmp/shots",
            "--capture-size",
            "1920x1080",
            "--capture-zoom",
            "1.5",
            "--upgrade-records",
            "/tmp/recs",
        ])
        .unwrap();
        assert!(full.fullscreen);
        assert!(full.fresh_session);
        assert!(full.common.headless);
        assert_eq!(full.launch_mode(), LaunchMode::Headless);
        assert_eq!(full.common.config_path, Some(PathBuf::from("bench.json")));
        assert_eq!(full.common.set_pin.as_deref(), Some("9012"));
        assert!(full.common.clear_pin);
        assert_eq!(
            full.write_systemd,
            Some(PathBuf::from("/tmp/pandora.service"))
        );
        assert_eq!(full.export_qa_pack, Some(PathBuf::from("/tmp/qa")));
        assert_eq!(full.capture_screenshots, Some(PathBuf::from("/tmp/shots")));
        assert_eq!(full.capture_size, [1920.0, 1080.0]);
        assert_eq!(full.capture_zoom, 1.5);
        assert_eq!(
            full.common.upgrade_records,
            Some(PathBuf::from("/tmp/recs"))
        );

        for (flag, expected) in [
            ("--install-service", ServiceCliAction::Install),
            ("--uninstall-service", ServiceCliAction::Uninstall),
            ("--start-service", ServiceCliAction::Start),
            ("--stop-service", ServiceCliAction::Stop),
            ("--service-status", ServiceCliAction::Status),
        ] {
            let s = MetrologyCliArgs::parse_from([flag]).unwrap();
            assert_eq!(s.service_action, Some(expected));
        }

        let svc = MetrologyCliArgs::parse_from(["--run-service"]).unwrap();
        assert!(svc.run_service);
        assert_eq!(svc.launch_mode(), LaunchMode::Service);
        assert_eq!(
            resolve_web_launch_policy(svc.launch_mode(), &svc.common, None, "127.0.0.1:6380")
                .unwrap(),
            (true, "127.0.0.1:6380".to_string())
        );
    }

    #[cfg(feature = "app-ppa")]
    #[test]
    fn ppa_cli_preserves_subcommands_overrides_and_optional_web_edge_cases() {
        let a = PpaCliArgs::parse_from(["--web", "status", "--json"]).unwrap();
        assert!(a.common.web_enabled);
        assert_eq!(a.common.web_bind, None);
        assert_eq!(a.action, Some(PpaCliAction::Status));
        assert!(a.json_output);

        let b = PpaCliArgs::parse_from(["--web=0.0.0.0:6381", "tui"]).unwrap();
        assert!(b.common.web_enabled);
        assert_eq!(b.common.web_bind.as_deref(), Some("0.0.0.0:6381"));
        assert!(b.tui);
        assert_eq!(b.launch_mode(), LaunchMode::Tui);

        let c = PpaCliArgs::parse_from([
            "sweep",
            "--family",
            "k2600",
            "--topology",
            "bjt",
            "--endpoint",
            "prologix-eth:192.0.2.20:1234:24",
            "--start",
            "-2.5",
            "--stop",
            "5.0",
            "--points",
            "51",
            "--compliance",
            "0.1",
            "--hv-ack",
            "--export-csv",
            "out.csv",
            "--export-json",
            "out.json",
            "--export-pdf",
            "out.pdf",
            "--export-xlsx",
            "out.xlsx",
        ])
        .unwrap();
        assert_eq!(c.action, Some(PpaCliAction::RunSweep));
        assert_eq!(c.family_override, Some(SmuFamily::Keithley2600Series));
        assert_eq!(
            c.topology_override,
            Some(ViTestTopology::ThreeTerminalBjtOutput)
        );
        assert_eq!(c.start_override, Some(-2.5));
        assert_eq!(c.stop_override, Some(5.0));
        assert_eq!(c.points_override, Some(51));
        assert_eq!(c.compliance_override, Some(0.1));
        assert!(c.hv_ack);
        assert_eq!(c.export_csv, Some(PathBuf::from("out.csv")));
        assert_eq!(c.export_json, Some(PathBuf::from("out.json")));
        assert_eq!(c.export_pdf, Some(PathBuf::from("out.pdf")));
        assert_eq!(c.export_xlsx, Some(PathBuf::from("out.xlsx")));

        let scan = PpaCliArgs::parse_from([
            "scan",
            "--start-pad",
            "3",
            "--end-pad",
            "18",
            "--no-scpi-probe",
        ])
        .unwrap();
        assert_eq!(
            scan.action,
            Some(PpaCliAction::ScanBus {
                start_pad: 3,
                end_pad: 18,
                probe_scpi: false
            })
        );

        let q = PpaCliArgs::parse_from(["query", "*IDN?"]).unwrap();
        assert_eq!(
            q.action,
            Some(PpaCliAction::ManualQuery("*IDN?".to_string()))
        );

        let eoff = PpaCliArgs::parse_from(["emergency-off"]).unwrap();
        assert_eq!(eoff.action, Some(PpaCliAction::EmergencyOff));

        let tui_no_web = PpaCliArgs::parse_from(["--tui", "--no-web"]).unwrap();
        assert_eq!(
            resolve_web_launch_policy(
                tui_no_web.launch_mode(),
                &tui_no_web.common,
                None,
                "127.0.0.1:6381"
            )
            .unwrap(),
            (false, "127.0.0.1:6381".to_string())
        );

        let headless_no_web = PpaCliArgs::parse_from(["--headless", "--no-web"]).unwrap();
        assert!(resolve_web_launch_policy(
            headless_no_web.launch_mode(),
            &headless_no_web.common,
            None,
            "127.0.0.1:6381"
        )
        .is_err());
    }

    #[test]
    fn unified_cli_and_web_launch_defaults() {
        let metro_plain = MetrologyCliArgs::parse_from([] as [&str; 0]).unwrap();
        let (desk_on, desk_bind) = resolve_web_launch_policy(
            metro_plain.launch_mode(),
            &metro_plain.common,
            None,
            crate::AppFlavor::Study3458a.default_web_bind(),
        )
        .unwrap();
        assert!(!desk_on);
        assert_eq!(desk_bind, "0.0.0.0:6380");

        let metro_headless = MetrologyCliArgs::parse_from(["--headless"]).unwrap();
        let (hd_on, hd_bind) = resolve_web_launch_policy(
            metro_headless.launch_mode(),
            &metro_headless.common,
            None,
            crate::AppFlavor::Study3458a.default_web_bind(),
        )
        .unwrap();
        assert!(hd_on);
        assert_eq!(hd_bind, "0.0.0.0:6380");

        #[cfg(feature = "app-ppa")]
        {
            let ppa_tui = PpaCliArgs::parse_from(["--tui"]).unwrap();
            let (tui_on, tui_bind) = resolve_web_launch_policy(
                ppa_tui.launch_mode(),
                &ppa_tui.common,
                None,
                &crate::characterization::ppa_web::default_ppa_web_bind(),
            )
            .unwrap();
            assert!(tui_on);
            assert_eq!(tui_bind, "0.0.0.0:6381");

            let ppa_headless = PpaCliArgs::parse_from(["--headless"]).unwrap();
            let (ppa_hd_on, ppa_hd_bind) = resolve_web_launch_policy(
                ppa_headless.launch_mode(),
                &ppa_headless.common,
                None,
                &crate::characterization::ppa_web::default_ppa_web_bind(),
            )
            .unwrap();
            assert!(ppa_hd_on);
            assert_eq!(ppa_hd_bind, "0.0.0.0:6381");
        }

        #[cfg(feature = "app-gateway")]
        assert_eq!(
            crate::gateway::gateway_headless::DEFAULT_GATEWAY_WEB_BIND,
            "0.0.0.0:6382"
        );
    }

    #[test]
    fn rejects_unknown_flags_and_missing_or_invalid_values() {
        assert!(MetrologyCliArgs::parse_from(["--unknown-flag"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--config"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--set-pin"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--pin"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--web="]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--upgrade-records"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--upgrade-records", "--sim"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--capture-size", "bad"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--capture-size", "0x960"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--capture-zoom", "notanumber"]).is_err());
        assert!(MetrologyCliArgs::parse_from(["--sim=true"]).is_err());

        #[cfg(feature = "app-ppa")]
        {
            assert!(PpaCliArgs::parse_from(["--unknown-ppa-flag"]).is_err());
            assert!(PpaCliArgs::parse_from(["--query"]).is_err());
            assert!(PpaCliArgs::parse_from(["--start", "abc"]).is_err());
            assert!(PpaCliArgs::parse_from(["--points", "abc"]).is_err());
            assert!(PpaCliArgs::parse_from(["--web="]).is_err());
        }
    }

    #[test]
    fn windows_console_policy_distinguishes_gui_cli_headless_and_tui() {
        let to_vec =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_string()).collect() };
        assert_eq!(
            windows_console_policy(&to_vec(&[])),
            WindowsConsolePolicy::None
        );
        assert_eq!(
            windows_console_policy(&to_vec(&["--sim", "--fullscreen"])),
            WindowsConsolePolicy::None
        );
        assert_eq!(
            windows_console_policy(&to_vec(&["--run-service"])),
            WindowsConsolePolicy::None
        );
        assert_eq!(
            windows_console_policy(&to_vec(&["--tui"])),
            WindowsConsolePolicy::DedicatedConsole { is_tui: true }
        );
        assert_eq!(
            windows_console_policy(&to_vec(&["tui", "--no-web"])),
            WindowsConsolePolicy::DedicatedConsole { is_tui: true }
        );
        assert_eq!(
            windows_console_policy(&to_vec(&["--headless"])),
            WindowsConsolePolicy::DedicatedConsole { is_tui: false }
        );
        for flag in [
            "--help",
            "--version",
            "--smoke",
            "--validate",
            "--upgrade-records",
            "--install-service",
            "--service-status",
            "--mcp",
        ] {
            assert_eq!(
                windows_console_policy(&to_vec(&[flag])),
                WindowsConsolePolicy::AttachOrPreserveRedirected,
                "expected {flag} to use AttachOrPreserveRedirected"
            );
        }
    }

    #[test]
    fn cli_args_need_console_handles_inline_values_and_desktop_flags() {
        let to_vec =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_string()).collect() };
        assert!(!cli_args_need_console(&to_vec(&[])));
        assert!(!cli_args_need_console(&to_vec(&["--sim", "--no-web"])));
        assert!(!cli_args_need_console(&to_vec(&["--web=127.0.0.1:6380"])));
        assert!(cli_args_need_console(&to_vec(&["--headless"])));
        assert!(cli_args_need_console(&to_vec(&[
            "--attach=http://127.0.0.1:6380"
        ])));
        assert!(cli_args_need_console(&to_vec(&[
            "--upgrade-records=records"
        ])));
        assert!(cli_args_need_console(&to_vec(&["tui"])));
        assert!(cli_args_need_console(&to_vec(&["--tui"])));
        assert!(cli_args_need_console(&to_vec(&["--tui", "--no-web"])));
    }

    #[test]
    fn tui_flags_and_web_policy_work_for_metrology_and_ppa() {
        let m_tui = MetrologyCliArgs::parse_from(["--tui"]).unwrap();
        assert!(m_tui.common.tui);
        assert_eq!(m_tui.launch_mode(), LaunchMode::Tui);
        assert_eq!(
            resolve_web_launch_policy(m_tui.launch_mode(), &m_tui.common, None, "127.0.0.1:6380")
                .unwrap(),
            (true, "127.0.0.1:6380".to_string())
        );

        let m_tui_no_web = MetrologyCliArgs::parse_from(["--tui", "--no-web"]).unwrap();
        assert!(m_tui_no_web.common.tui);
        assert!(m_tui_no_web.common.no_web);
        assert_eq!(m_tui_no_web.launch_mode(), LaunchMode::Tui);
        assert_eq!(
            resolve_web_launch_policy(
                m_tui_no_web.launch_mode(),
                &m_tui_no_web.common,
                None,
                "127.0.0.1:6380"
            )
            .unwrap(),
            (false, "127.0.0.1:6380".to_string())
        );

        let m_tui_custom =
            MetrologyCliArgs::parse_from(["--tui", "--web", "127.0.0.1:7000"]).unwrap();
        assert_eq!(m_tui_custom.launch_mode(), LaunchMode::Tui);
        assert_eq!(
            resolve_web_launch_policy(
                m_tui_custom.launch_mode(),
                &m_tui_custom.common,
                None,
                "127.0.0.1:6380"
            )
            .unwrap(),
            (true, "127.0.0.1:7000".to_string())
        );

        #[cfg(feature = "app-ppa")]
        {
            let p_tui_custom =
                PpaCliArgs::parse_from(["--tui", "--web", "127.0.0.1:7000"]).unwrap();
            assert!(p_tui_custom.tui);
            assert!(p_tui_custom.common.tui);
            assert_eq!(p_tui_custom.launch_mode(), LaunchMode::Tui);
            assert_eq!(
                resolve_web_launch_policy(
                    p_tui_custom.launch_mode(),
                    &p_tui_custom.common,
                    None,
                    "127.0.0.1:6381"
                )
                .unwrap(),
                (true, "127.0.0.1:7000".to_string())
            );

            let p_sub_tui = PpaCliArgs::parse_from(["tui", "--no-web"]).unwrap();
            assert!(p_sub_tui.tui);
            assert!(p_sub_tui.common.tui);
            assert_eq!(p_sub_tui.launch_mode(), LaunchMode::Tui);
            assert_eq!(
                resolve_web_launch_policy(
                    p_sub_tui.launch_mode(),
                    &p_sub_tui.common,
                    None,
                    "127.0.0.1:6381"
                )
                .unwrap(),
                (false, "127.0.0.1:6381".to_string())
            );
        }

        assert!(MetrologyCliArgs::parse_from(["--tui=true"]).is_err());
        #[cfg(feature = "app-ppa")]
        assert!(PpaCliArgs::parse_from(["--tui=true"]).is_err());
    }

    #[test]
    fn parse_endpoint_spec_supports_lxi_raw_and_lxi_vxi11() {
        assert_eq!(
            parse_endpoint_spec("lxi-raw:192.0.2.10").unwrap(),
            EndpointConfig::LxiRaw {
                host: "192.0.2.10".to_string(),
                port: 5025,
                terminator: LxiTerminator::Lf,
            }
        );
        assert_eq!(
            parse_endpoint_spec("lxi-raw:192.0.2.10:5026").unwrap(),
            EndpointConfig::LxiRaw {
                host: "192.0.2.10".to_string(),
                port: 5026,
                terminator: LxiTerminator::Lf,
            }
        );
        assert_eq!(
            parse_endpoint_spec("lxi-raw:[::1]:5025").unwrap(),
            EndpointConfig::LxiRaw {
                host: "::1".to_string(),
                port: 5025,
                terminator: LxiTerminator::Lf,
            }
        );
        assert!(parse_endpoint_spec("lxi-raw:192.0.2.10:0").is_err());
        assert!(parse_endpoint_spec("lxi-raw:192.0.2.10:notaport").is_err());
        assert!(parse_endpoint_spec("lxi-raw:192.0.2.10:99999").is_err());
        assert!(parse_endpoint_spec("lxi-raw:").is_err());

        assert_eq!(
            parse_endpoint_spec("lxi-vxi11:192.0.2.10").unwrap(),
            EndpointConfig::LxiVxi11 {
                host: "192.0.2.10".to_string(),
                device: "inst0".to_string(),
            }
        );
        assert_eq!(
            parse_endpoint_spec("lxi-vxi11:192.0.2.10:inst0").unwrap(),
            EndpointConfig::LxiVxi11 {
                host: "192.0.2.10".to_string(),
                device: "inst0".to_string(),
            }
        );
        assert_eq!(
            parse_endpoint_spec("lxi-vxi11:192.0.2.10:inst2").unwrap(),
            EndpointConfig::LxiVxi11 {
                host: "192.0.2.10".to_string(),
                device: "inst2".to_string(),
            }
        );
        assert!(parse_endpoint_spec("lxi-vxi11:").is_err());
        assert!(parse_endpoint_spec("lxi-vxi11:192.0.2.10:").is_err());
    }

    #[test]
    fn resolve_web_launch_policy_upgrades_legacy_loopback_in_headless_and_tui() {
        let plain = CommonCliArgs::default();
        // Legacy saved 127.0.0.1:6380 auto-upgrades to 0.0.0.0:6380 in Headless / Service / TUI
        for mode in [LaunchMode::Headless, LaunchMode::Service, LaunchMode::Tui] {
            assert_eq!(
                resolve_web_launch_policy(mode, &plain, Some("127.0.0.1:6380"), "0.0.0.0:6380")
                    .unwrap(),
                (true, "0.0.0.0:6380".to_string())
            );
            assert_eq!(
                resolve_web_launch_policy(mode, &plain, Some("localhost:6395"), "0.0.0.0:6380")
                    .unwrap(),
                (true, "0.0.0.0:6395".to_string())
            );
        }
        // Explicit CLI --web 127.0.0.1:6380 is always respected
        let explicit_local = CommonCliArgs {
            web_enabled: true,
            web_bind: Some("127.0.0.1:6380".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_web_launch_policy(
                LaunchMode::Headless,
                &explicit_local,
                Some("0.0.0.0:6380"),
                "0.0.0.0:6380",
            )
            .unwrap(),
            (true, "127.0.0.1:6380".to_string())
        );
    }

    #[test]
    fn format_endpoint_spec_roundtrips_all_backends() {
        let cases = [
            "sim",
            "visa:GPIB0::22::INSTR",
            "vxi11:192.0.2.10:gpib0:22",
            "vxi11:192.0.2.10:gpib0:22:3",
            "lxi-raw:192.0.2.10:5025",
            "lxi-vxi11:192.0.2.10:inst0",
            "prologix-eth:192.0.2.20:1234:24",
            "prologix-usb:COM4:22",
        ];
        for spec in cases {
            let parsed = parse_endpoint_spec(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
            let formatted = format_endpoint_spec(&parsed);
            assert_eq!(formatted, spec);
        }
    }
}
