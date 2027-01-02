//! Command-Line Tool (CLI) and interactive headless CLI-TUI for **Pandora Parametric Analyzer (PPA)**.
//!
//! Enables `Pandora-PPA` to operate on headless Linux/Windows/macOS servers (including Raspberry Pi
//! and SSH sessions without X11/Wayland/OpenGL) while simultaneously hosting the full interactive
//! PPA web interface on a TCP port (`127.0.0.1:6381` by default, or `--web ADDR:PORT`).

use crate::characterization::characterization_window_title;
use crate::characterization::ppa_web::{
    default_ppa_web_bind, load_ppa_config, save_ppa_config_to, PpaRuntime, PpaWebServer,
    SharedPpaState,
};
pub use crate::cli::{
    format_endpoint_spec, parse_endpoint_spec, parse_smu_family, parse_topology, PpaCliAction,
    PpaCliArgs,
};
use pandora_core::vi_tracer::{ManualBusOpKind, SweepScale, ViTestTopology, ViTracerConfig};
use pandora_core::LogLevel;
use pandora_datavisualization::Cell;
use pandora_instruments::smu::sim_dut::SimDutProfile;
use pandora_instruments::smu::{SmuFamily, SmuSenseMode, SmuSourceMode};
use pandora_instruments::HardwareStateCertainty;
use pandora_transport::{BusDirection, EndpointConfig};
use pandora_tui::{
    is_interactive_tty, map_key_event, poll_key_event, render_app_frame, ConfigField,
    ConfigFormEvent, HardwareBadgeKind, HeaderStatus, LogEntryView, ReadoutCard, ReadoutRole,
    SparklineSeries, TerminalSession, TuiAction, TuiFrameModel, TuiPalette, TuiShellState,
    TuiTableColumn, TuiTableModel,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Backward-compatible alias for [`crate::cli::PpaCliArgs`].
pub type PpaCliOptions = PpaCliArgs;

/// Prints complete CLI, TUI, and Web UI usage help for `Pandora-PPA`.
pub fn print_ppa_help() {
    println!("{}", characterization_window_title());
    println!("{}", crate::CLI_CREDITS_LINE);
    println!();
    println!("USAGE:");
    println!("  Pandora-PPA [OPTIONS] [SUBCOMMAND]");
    println!();
    println!("MODES:");
    println!(
        "  (default)                   Launch desktop GUI (add --web to also host Web UI on TCP)"
    );
    println!(
        "  --tui, tui                  Launch interactive headless CLI-TUI + embedded TCP Web UI"
    );
    println!(
        "  --headless                  Run headless daemon hosting the full PPA Web UI on TCP"
    );
    println!("  --web [ADDR:PORT]           Host full PPA Web UI on TCP (default 0.0.0.0:6381)");
    println!("  --no-web                    Disable Web UI server in Desktop / --tui modes (rejected with --headless)");
    println!();
    println!("CLI SUBCOMMANDS (non-interactive automation):");
    println!(
        "  status, --status            Show active instrument, topology, endpoint, and validation"
    );
    println!(
        "  presets, --list-presets     List all supported SMU families, topologies, and sim DUTs"
    );
    println!(
        "  sweep, --run-sweep          Execute parametric I-V sweep headlessly and print summary"
    );
    println!("  idn, --idn                  Query *IDN? (and HP 4142B UNT? slots)");
    println!("  scan, --scan-bus            Scan GPIB bus (--start-pad N --end-pad M)");
    println!("  query <CMD>, --query <CMD>  Send manual SCPI/DDC query and print reply");
    println!("  emergency-off               Immediately force SMU outputs OFF and reset");
    println!();
    println!("SWEEP & CONFIGURATION OPTIONS:");
    println!("  --family <NAME>             SMU family (hp4142b, k2400, k2600, k6430, electrometer, k237, u2722a)");
    println!(
        "  --topology <NAME>           Topology (diode, zener, resistor, bjt, mosfet, jfet, delta)"
    );
    println!("  --sim                       Force simulated instrument endpoint");
    println!("  --endpoint <SPEC>           sim | visa:<RES> | vxi11:<HOST>[:INTF] | lxi-raw:<HOST>[:PORT] | lxi-vxi11:<HOST>[:DEVICE] | prologix-eth:<HOST>[:PORT]:<PAD> | prologix-usb:<PORT>:<PAD>");
    println!("  --start <VAL>               Primary sweep start (V or A)");
    println!("  --stop <VAL>                Primary sweep stop (V or A)");
    println!("  --points <N>                Sweep point count (2..2001)");
    println!("  --compliance <VAL>          Primary compliance limit (A or V)");
    println!(
        "  --hv-ack                    Acknowledge HV > 100 V interlock for high-voltage sweeps"
    );
    println!("  --export-csv <PATH>         Export completed sweep as CSV");
    println!("  --export-json <PATH>        Export completed sweep as JSON");
    println!("  --export-pdf <PATH>         Export completed sweep as PDF report");
    println!("  --export-xlsx <PATH>        Export completed sweep as Excel (.xlsx) workbook");
    println!("  --json                      Emit machine-readable JSON output for CLI subcommands");
    println!("  --config <PATH>             Use custom JSON config file (default Pandora-PPA.local.json)");
    println!("  --set-pin <PIN>             Configure salted SHA-256 Web Control PIN (required for LAN 0.0.0.0 bind)");
    println!("  --clear-pin                 Clear Web Control PIN in config file");
    println!();
    println!("DIAGNOSTICS & GENERAL:");
    println!("  --smoke                     Run headless UI & plot verification self-test");
    println!(
        "  --upgrade-records <PATH>    Upgrade older saved record files (originals preserved)"
    );
    println!("  -V, --version               Print version, git commit, and platform");
    println!("  -h, --help                  Print this help summary");
}

/// Runs a non-interactive CLI subcommand and returns the process exit code.
pub fn run_ppa_cli_action(opts: &PpaCliOptions, action: &PpaCliAction) -> i32 {
    let cfg_path = opts.effective_config_path();
    let mut cfg = load_ppa_config(opts.common.config_path.as_deref());
    opts.apply_overrides(&mut cfg);

    match action {
        PpaCliAction::ListPresets => {
            if opts.json_output {
                let val = serde_json::json!({
                    "families": SmuFamily::ALL.iter().map(|f| serde_json::json!({
                        "id": f, "label": f.short_label(), "default_gpib_pad": f.default_gpib_pad()
                    })).collect::<Vec<_>>(),
                    "topologies": ViTestTopology::ALL.iter().map(|t| serde_json::json!({
                        "id": t, "label": t.label()
                    })).collect::<Vec<_>>(),
                    "sim_duts": SimDutProfile::ALL.iter().map(|d| serde_json::json!({
                        "id": d, "label": d.label()
                    })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&val).unwrap_or_default());
            } else {
                println!("Supported SMU Families:");
                for f in SmuFamily::ALL {
                    println!(
                        "  - {:<26} (default PAD {})",
                        f.short_label(),
                        f.default_gpib_pad()
                    );
                }
                println!("\nSupported Topologies:");
                for t in ViTestTopology::ALL {
                    println!("  - {}", t.label());
                }
                println!("\nSimulated DUT Profiles:");
                for d in SimDutProfile::ALL {
                    println!("  - {}", d.label());
                }
            }
            0
        }
        PpaCliAction::Status => {
            let issues = cfg.validate();
            if opts.json_output {
                let val = serde_json::json!({
                    "config_path": cfg_path,
                    "instrument": cfg.active_instrument_summary(),
                    "topology": cfg.topology.label(),
                    "endpoint": cfg.endpoint.bus_summary(),
                    "web_bind": cfg.web_security.bind_addr,
                    "web_pin_configured": cfg.web_security.has_pin(),
                    "validation_issues": issues,
                    "config": cfg,
                });
                println!("{}", serde_json::to_string_pretty(&val).unwrap_or_default());
            } else {
                println!("{}", characterization_window_title());
                println!("Config Path : {}", cfg_path.display());
                println!("Instrument  : {}", cfg.active_instrument_summary());
                println!("Topology    : {}", cfg.topology.label());
                println!("Endpoint    : {}", cfg.endpoint.bus_summary());
                println!(
                    "Primary CH{} : {:?} {:?} {} -> {} ({} pts, comp {})",
                    cfg.primary.channel_id,
                    cfg.primary.source_mode,
                    cfg.primary.scale,
                    cfg.primary.start,
                    cfg.primary.stop,
                    cfg.primary.points,
                    cfg.primary.compliance_limit
                );
                if cfg.secondary.enabled {
                    println!(
                        "Step CH{}    : {:?} start={} step={} count={}",
                        cfg.secondary.channel_id,
                        cfg.secondary.source_mode,
                        cfg.secondary.start,
                        cfg.secondary.step,
                        cfg.secondary.count
                    );
                }
                println!(
                    "Web UI Bind : {} (PIN configured: {})",
                    cfg.web_security.bind_addr,
                    cfg.web_security.has_pin()
                );
                if issues.is_empty() {
                    println!("Validation  : OK (ready to sweep)");
                } else {
                    println!("Validation  :");
                    for iss in &issues {
                        println!(
                            "  [{}] {}",
                            if iss.is_error { "ERROR" } else { "WARN" },
                            iss.message
                        );
                    }
                }
            }
            0
        }
        PpaCliAction::QueryIdn => {
            let rt = PpaRuntime::spawn(cfg, cfg_path);
            rt.query_idn();
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                let s = rt.snapshot();
                if s.last_error.is_some() || !s.last_idn.starts_with("Not queried yet") {
                    if opts.json_output {
                        println!(
                            "{}",
                            serde_json::json!({
                                "ok": s.last_error.is_none(),
                                "idn": s.last_idn,
                                "error": s.last_error
                            })
                        );
                    } else if let Some(err) = s.last_error {
                        eprintln!("IDN query failed: {err}");
                        return 1;
                    } else {
                        println!("{}", s.last_idn);
                    }
                    return if s.last_error.is_some() { 1 } else { 0 };
                }
                thread::sleep(Duration::from_millis(25));
            }
            eprintln!("Timed out waiting for *IDN? response.");
            1
        }
        PpaCliAction::EmergencyOff => {
            let rt = PpaRuntime::spawn(cfg, cfg_path);
            rt.emergency_outputs_off();
            thread::sleep(Duration::from_millis(250));
            let s = rt.snapshot();
            if opts.json_output {
                println!(
                    "{}",
                    serde_json::json!({ "ok": true, "status": s.status_banner })
                );
            } else {
                println!("{}", s.status_banner);
            }
            0
        }
        PpaCliAction::ManualQuery(cmd) => {
            let rt = PpaRuntime::spawn(cfg, cfg_path);
            rt.manual_bus_op(ManualBusOpKind::Query, cmd.clone(), 4000);
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                let s = rt.snapshot();
                if let Some((ok, msg)) = s.manual_last_reply {
                    if opts.json_output {
                        println!("{}", serde_json::json!({ "ok": ok, "reply": msg }));
                    } else if ok {
                        println!("{msg}");
                    } else {
                        eprintln!("{msg}");
                    }
                    return if ok { 0 } else { 1 };
                }
                thread::sleep(Duration::from_millis(25));
            }
            eprintln!("Timed out waiting for manual query reply.");
            1
        }
        PpaCliAction::ScanBus {
            start_pad,
            end_pad,
            probe_scpi,
        } => {
            let rt = PpaRuntime::spawn(cfg, cfg_path);
            rt.start_bus_scan(*start_pad, *end_pad, *probe_scpi);
            let deadline = Instant::now() + Duration::from_secs(30);
            while Instant::now() < deadline {
                let s = rt.snapshot();
                if !s.scan_running {
                    if opts.json_output {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&s.scan_hits).unwrap_or_default()
                        );
                    } else {
                        println!("{}", s.status_banner);
                        for h in &s.scan_hits {
                            println!(
                                "  PAD {:2}: {}",
                                h.pad,
                                if h.id_string.is_empty() {
                                    "(Listener Present)"
                                } else {
                                    h.id_string.as_str()
                                }
                            );
                        }
                    }
                    return 0;
                }
                thread::sleep(Duration::from_millis(50));
            }
            rt.cancel_bus_scan();
            eprintln!("Timed out waiting for GPIB bus scan.");
            1
        }
        PpaCliAction::RunSweep => {
            let rt = PpaRuntime::spawn(cfg, cfg_path);
            if let Err(err) = rt.start_sweep() {
                if opts.json_output {
                    println!("{}", serde_json::json!({ "ok": false, "error": err }));
                } else {
                    eprintln!("Sweep validation failed: {err}");
                }
                return 2;
            }
            let deadline = Instant::now() + Duration::from_secs(600);
            let mut started_seen = false;
            while Instant::now() < deadline {
                let s = rt.snapshot();
                if s.running {
                    started_seen = true;
                }
                if s.last_error.is_some() {
                    if opts.json_output {
                        println!(
                            "{}",
                            serde_json::json!({ "ok": false, "error": s.last_error })
                        );
                    } else {
                        eprintln!("Sweep error: {}", s.last_error.unwrap_or_default());
                    }
                    return 1;
                }
                if let Some(fam) = s.active_family.as_ref().filter(|_| !s.running) {
                    // Handle requested file exports
                    for (fmt, path_opt) in [
                        ("csv", &opts.export_csv),
                        ("json", &opts.export_json),
                        ("pdf", &opts.export_pdf),
                        ("xlsx", &opts.export_xlsx),
                    ] {
                        if let Some(p) = path_opt {
                            if let Err(e) = rt.export_to_path(fmt, p) {
                                eprintln!("Failed exporting {fmt} to {}: {e}", p.display());
                                return 1;
                            }
                            if !opts.json_output {
                                println!("Exported {fmt}: {}", p.display());
                            }
                        }
                    }
                    if opts.json_output {
                        println!("{}", serde_json::to_string_pretty(fam).unwrap_or_default());
                    } else {
                        println!("{}", s.status_banner);
                        println!(
                            "Instrument : {}  |  Topology: {}",
                            s.config.active_instrument_summary(),
                            fam.topology.label()
                        );
                        println!(
                            "Traces     : {}  |  Total Points: {}  |  Compliance Hits: {}  |  Pmax: {}",
                            fam.traces.len(),
                            fam.extracted.total_points,
                            fam.extracted.compliance_hits,
                            format_eng(fam.extracted.max_power_w, "W")
                        );
                        if !fam.extracted.summary_items.is_empty() {
                            println!("Extracted Parameters:");
                            for (k, v) in &fam.extracted.summary_items {
                                println!("  {:<28} {}", k, v);
                            }
                        }
                    }
                    return 0;
                }
                if started_seen && !s.running {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
            eprintln!("Sweep did not finish before timeout.");
            1
        }
    }
}

/// Runs headless daemon mode: hosts the full PPA Web UI on TCP until terminated.
pub fn run_ppa_headless_daemon(opts: &PpaCliOptions) -> Result<(), String> {
    let cfg_path = opts.effective_config_path();
    let mut cfg = load_ppa_config(opts.common.config_path.as_deref());
    opts.apply_overrides(&mut cfg);
    let (web_enabled, bind) = crate::cli::resolve_web_launch_policy(
        crate::cli::LaunchMode::Headless,
        &opts.common,
        Some(&cfg.web_security.bind_addr),
        &default_ppa_web_bind(),
    )?;
    cfg.web_security.enabled = web_enabled;
    cfg.web_security.bind_addr = bind.clone();

    let rt = Arc::new(PpaRuntime::spawn(cfg, cfg_path.clone()));
    let server = PpaWebServer::start(Arc::clone(&rt), &bind)?;
    println!("{}", characterization_window_title());
    println!(
        "Headless Web UI server listening on {}",
        server.display_url()
    );
    println!("Press Ctrl+C to stop (all SMU outputs return safely to OFF on exit).");

    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

/// Active view tab inside the interactive CLI-TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiTab {
    Tracer,
    Config,
    DataTable,
    BusLog,
    Help,
}

impl TuiTab {
    pub fn from_index(idx: usize) -> Self {
        match idx {
            2 => Self::Config,
            3 => Self::DataTable,
            4 => Self::BusLog,
            5 => Self::Help,
            _ => Self::Tracer,
        }
    }
}

/// Renders an ASCII I-V curve plot for terminal display (works on any SSH/VT100 terminal).
pub fn render_ascii_iv_plot(state: &SharedPpaState, width: usize, height: usize) -> String {
    let w = width.clamp(32, 120);
    let h = height.clamp(8, 30);
    let mut grid = vec![vec![' '; w]; h];

    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for tr in &state.live_traces {
        for p in &tr.points {
            xs.push(p.v_measured);
            ys.push(p.i_measured);
        }
    }
    if xs.is_empty() {
        let msg = "No sweep points yet — type `run` to execute sweep";
        let row = h / 2;
        let col = w.saturating_sub(msg.len()) / 2;
        for (i, ch) in msg.chars().enumerate() {
            if col + i < w {
                grid[row][col + i] = ch;
            }
        }
        let mut out = String::new();
        out.push_str(&format!("  +{}+\n", "-".repeat(w)));
        for r in grid {
            let line: String = r.into_iter().collect();
            out.push_str(&format!("  |{line}|\n"));
        }
        out.push_str(&format!("  +{}+\n", "-".repeat(w)));
        return out;
    }

    let xmin = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let xmax = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let ymin = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let ymax = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let dx = (xmax - xmin).abs().max(1e-12);
    let dy = (ymax - ymin).abs().max(1e-15);

    let markers = ['*', '+', 'o', 'x', '#', '@', '%', '~'];
    for (ti, tr) in state.live_traces.iter().enumerate() {
        let sym = markers[ti % markers.len()];
        for p in &tr.points {
            let col = (((p.v_measured - xmin) / dx) * (w - 1) as f64)
                .round()
                .clamp(0.0, (w - 1) as f64) as usize;
            let row = (h - 1)
                - (((p.i_measured - ymin) / dy) * (h - 1) as f64)
                    .round()
                    .clamp(0.0, (h - 1) as f64) as usize;
            grid[row][col] = if p.compliance_hit { '!' } else { sym };
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "  Ymax: {:<12} +{}+\n",
        format_eng(ymax, "A"),
        "-".repeat(w)
    ));
    for (r_idx, r) in grid.into_iter().enumerate() {
        let line: String = r.into_iter().collect();
        let y_lbl = if r_idx == h / 2 {
            format_eng((ymin + ymax) * 0.5, "A")
        } else {
            String::new()
        };
        out.push_str(&format!("  {:<18} |{line}|\n", y_lbl));
    }
    out.push_str(&format!(
        "  Ymin: {:<12} +{}+\n",
        format_eng(ymin, "A"),
        "-".repeat(w)
    ));
    out.push_str(&format!(
        "                     Xmin: {:<16}  Xmax: {}\n",
        format_eng(xmin, "V"),
        format_eng(xmax, "V")
    ));
    out
}

/// Renders one complete CLI-TUI screen frame as a string (pure function, unit-testable).
pub fn render_tui_frame(
    state: &SharedPpaState,
    tab: TuiTab,
    web_url: Option<&str>,
    last_feedback: &str,
) -> String {
    let mut out = String::new();
    let bar = "=".repeat(88);
    out.push_str(&format!("{bar}\n"));
    out.push_str(&format!(
        "  {}  |  Headless CLI-TUI\n",
        characterization_window_title()
    ));
    out.push_str(&format!(
        "  Web UI: {}  |  Status: {}  |  HW: {:?}\n",
        web_url.unwrap_or("disabled (--no-web)"),
        if state.running { "SWEEPING" } else { "STANDBY" },
        state.state_certainty
    ));
    out.push_str(&format!(
        "  SMU: {}  |  Topology: {}  |  Link: {}\n",
        state.config.active_instrument_summary(),
        state.config.topology.label(),
        state.config.endpoint.bus_summary()
    ));
    out.push_str(&format!("{bar}\n"));

    let tabs = [
        (TuiTab::Tracer, "1:VI-Tracer"),
        (TuiTab::Config, "2:Config"),
        (TuiTab::DataTable, "3:Data Table"),
        (TuiTab::BusLog, "4:Bus Log"),
        (TuiTab::Help, "5:Help"),
    ];
    out.push_str("  Tabs: ");
    for (t, lbl) in tabs {
        if t == tab {
            out.push_str(&format!("[*{lbl}*]  "));
        } else {
            out.push_str(&format!("[ {lbl} ]  "));
        }
    }
    out.push_str("\n\n");

    match tab {
        TuiTab::Tracer => {
            out.push_str(&render_ascii_iv_plot(state, 62, 12));
            out.push('\n');
            if let Some(pt) = &state.last_sample {
                out.push_str(&format!(
                    "  Live Readout: V = {}   I = {}   P = {}   {}\n",
                    format_eng(pt.v_measured, "V"),
                    format_eng(pt.i_measured, "A"),
                    format_eng(pt.power_w, "W"),
                    if pt.compliance_hit {
                        "[COMPLIANCE]"
                    } else {
                        ""
                    }
                ));
            }
            let ext = state
                .active_family
                .as_ref()
                .map(|f| f.extracted.clone())
                .unwrap_or_else(|| {
                    pandora_core::vi_tracer::extract_vi_parameters(
                        state.config.topology,
                        &state.live_traces,
                    )
                });
            if !ext.summary_items.is_empty() || ext.total_points > 0 {
                out.push_str(&format!(
                    "  Extracted ({} pts, {} comp hits, Pmax {}):\n",
                    ext.total_points,
                    ext.compliance_hits,
                    format_eng(ext.max_power_w, "W")
                ));
                for (k, v) in &ext.summary_items {
                    out.push_str(&format!("    - {:<26} {}\n", k, v));
                }
            }
        }
        TuiTab::Config => {
            let c = &state.config;
            out.push_str(&format!(
                "  Config File : {}\n",
                state.config_path.display()
            ));
            out.push_str(&format!("  Last *IDN?  : {}\n", state.last_idn));
            out.push_str(&format!(
                "  Primary CH{} : {:?} {:?} {} -> {} ({} pts, comp {}, NPLC {}, settle {} ms)\n",
                c.primary.channel_id,
                c.primary.source_mode,
                c.primary.scale,
                c.primary.start,
                c.primary.stop,
                c.primary.points,
                c.primary.compliance_limit,
                c.primary.nplc,
                c.primary.settling_ms
            ));
            out.push_str(&format!(
                "  Step CH{}    : enabled={} {:?} start={} step={} count={} comp={}\n",
                c.secondary.channel_id,
                c.secondary.enabled,
                c.secondary.source_mode,
                c.secondary.start,
                c.secondary.step,
                c.secondary.count,
                c.secondary.compliance_limit
            ));
            out.push_str(&format!(
                "  Channel Map : common={:?} sense={:?} guard={:?}\n",
                c.channel_map.common_return_channel,
                c.channel_map.sense_monitor_channel,
                c.channel_map.guard_channel
            ));
            out.push_str(&format!(
                "  Delta-Mode  : enabled={} detector={:?} cycles={} cancel_emf={}\n",
                c.delta_mode.enabled,
                c.delta_mode.detector,
                c.delta_mode.alternating_cycles,
                c.delta_mode.cancel_thermal_emf
            ));
            let issues = c.validate();
            if issues.is_empty() {
                out.push_str("  Validation  : OK\n");
            } else {
                out.push_str("  Validation  :\n");
                for i in issues {
                    out.push_str(&format!(
                        "    [{}] {}\n",
                        if i.is_error { "ERROR" } else { "WARN" },
                        i.message
                    ));
                }
            }
        }
        TuiTab::DataTable => {
            out.push_str("  Trace            Pt    V_forced [V]    V_meas [V]      I_meas [A]      Power [W]   Comp\n");
            out.push_str("  --------------------------------------------------------------------------------------\n");
            let mut shown = 0usize;
            for tr in state.live_traces.iter().rev() {
                for p in tr.points.iter().rev() {
                    if shown >= 18 {
                        break;
                    }
                    out.push_str(&format!(
                        "  {:<15} {:>4}  {:>13.6}  {:>13.6}  {:>14.5e}  {:>11.3e}  {}\n",
                        tr.label.chars().take(15).collect::<String>(),
                        p.point_idx,
                        p.v_forced,
                        p.v_measured,
                        p.i_measured,
                        p.power_w,
                        if p.compliance_hit { "COMP" } else { "" }
                    ));
                    shown += 1;
                }
            }
            if shown == 0 {
                out.push_str("  (No points captured yet — type `run` to execute a sweep.)\n");
            }
        }
        TuiTab::BusLog => {
            if let Some((ok, msg)) = &state.manual_last_reply {
                out.push_str(&format!(
                    "  Last Manual I/O [{}]: {msg}\n",
                    if *ok { "OK" } else { "ERR" }
                ));
            }
            if !state.scan_hits.is_empty() {
                out.push_str(&format!("  GPIB Scan Hits ({}):\n", state.scan_hits.len()));
                for h in &state.scan_hits {
                    out.push_str(&format!(
                        "    PAD {:2}: {}\n",
                        h.pad,
                        if h.id_string.is_empty() {
                            "(Listener)"
                        } else {
                            h.id_string.as_str()
                        }
                    ));
                }
            }
            out.push_str("  Recent Bus Traffic:\n");
            for ev in state.bus_events.iter().rev().take(14).rev() {
                out.push_str(&format!(
                    "    #{:<4} {:<5} {:<16} {}\n",
                    ev.seq,
                    format!("{:?}", ev.direction),
                    ev.target,
                    ev.payload
                ));
            }
            if state.bus_events.is_empty() {
                out.push_str("    (No bus events recorded yet.)\n");
            }
        }
        TuiTab::Help => {
            out.push_str("  Interactive CLI-TUI Commands:\n");
            out.push_str("    run | r                         Start parametric I-V sweep\n");
            out.push_str("    stop | s                        Stop active sweep (outputs OFF)\n");
            out.push_str(
                "    off | e                         EMERGENCY OUTPUTS OFF + device reset\n",
            );
            out.push_str("    idn                             Query instrument identity (*IDN?)\n");
            out.push_str(
                "    preset <family> <topology>      Load OEM preset (e.g. `preset k2600 bjt`)\n",
            );
            out.push_str("    sim                             Switch endpoint to Simulated\n");
            out.push_str(
                "    scan [start] [end]              Scan GPIB bus PADs (default 1..30)\n",
            );
            out.push_str("    query <SCPI>                    Send manual SCPI/DDC query\n");
            out.push_str("    export <csv|json|pdf|xlsx> <p>  Export captured sweep to path <p>\n");
            out.push_str("    clear                           Clear captured trace data\n");
            out.push_str("    1 | 2 | 3 | 4 | 5               Switch view tab\n");
            out.push_str(
                "    quit | q                        Exit CLI-TUI and stop Web UI server\n",
            );
        }
    }

    out.push_str(&format!("\n  Banner  : {}\n", state.status_banner));
    if !last_feedback.is_empty() {
        out.push_str(&format!("  Command : {last_feedback}\n"));
    }
    out.push_str("  ppa> [run|stop|off|idn|preset|scan|query|export|1-5|quit]: ");
    out
}

/// Processes a single CLI-TUI command line. Returns `(should_quit, feedback_message)`.
pub fn handle_tui_command(line: &str, rt: &PpaRuntime, active_tab: &mut TuiTab) -> (bool, String) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return (false, String::new());
    }
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let rest: Vec<&str> = parts.collect();

    match cmd.as_str() {
        "q" | "quit" | "exit" => (true, "Shutting down Pandora-PPA CLI-TUI...".to_string()),
        "1" | "2" | "3" | "4" | "5" => {
            *active_tab = TuiTab::from_index(cmd.parse::<usize>().unwrap_or(1));
            (false, format!("Switched to tab {cmd}."))
        }
        "tab" => {
            let idx = rest
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            *active_tab = TuiTab::from_index(idx);
            (false, format!("Switched to tab {idx}."))
        }
        "h" | "help" | "?" => {
            *active_tab = TuiTab::Help;
            (false, "Showing help.".to_string())
        }
        "r" | "run" => match rt.start_sweep() {
            Ok(()) => {
                *active_tab = TuiTab::Tracer;
                (false, "Sweep started.".to_string())
            }
            Err(e) => (false, format!("Cannot start sweep: {e}")),
        },
        "s" | "stop" => {
            rt.stop_sweep();
            (false, "Stop requested.".to_string())
        }
        "e" | "off" | "estop" => {
            rt.emergency_outputs_off();
            (false, "EMERGENCY OUTPUTS OFF dispatched.".to_string())
        }
        "idn" => {
            rt.query_idn();
            (false, "Queried *IDN?.".to_string())
        }
        "clear" => {
            rt.clear_data();
            (false, "Cleared captured trace data.".to_string())
        }
        "sim" => {
            let mut cfg = rt.snapshot().config;
            cfg.endpoint = EndpointConfig::Simulated {
                profile: cfg.family.short_label().to_string(),
                pad: cfg.family.default_gpib_pad(),
            };
            match rt.update_config(cfg) {
                Ok(()) => (false, "Switched endpoint to Simulated.".to_string()),
                Err(e) => (false, format!("Config save error: {e}")),
            }
        }
        "preset" => {
            if rest.len() < 2 {
                return (
                    false,
                    "Usage: preset <family> <topology>  (e.g. `preset k2600 bjt`)".to_string(),
                );
            }
            match (parse_smu_family(rest[0]), parse_topology(rest[1])) {
                (Ok(fam), Ok(topo)) => {
                    rt.apply_preset(fam, topo);
                    (
                        false,
                        format!("Loaded preset {} / {}.", fam.short_label(), topo.label()),
                    )
                }
                (Err(e), _) | (_, Err(e)) => (false, e),
            }
        }
        "scan" => {
            let s = rest
                .first()
                .and_then(|v| v.parse::<u8>().ok())
                .unwrap_or(1)
                .min(30);
            let e = rest
                .get(1)
                .and_then(|v| v.parse::<u8>().ok())
                .unwrap_or(30)
                .min(30);
            rt.start_bus_scan(s, e, true);
            *active_tab = TuiTab::BusLog;
            (false, format!("Started GPIB bus scan PAD {s}..{e}."))
        }
        "query" => {
            if rest.is_empty() {
                return (false, "Usage: query <SCPI command>".to_string());
            }
            let scpi = rest.join(" ");
            rt.manual_bus_op(ManualBusOpKind::Query, scpi.clone(), 3000);
            *active_tab = TuiTab::BusLog;
            (false, format!("Sent manual query `{scpi}`."))
        }
        "export" => {
            if rest.len() < 2 {
                return (
                    false,
                    "Usage: export <csv|json|pdf|xlsx> <output_path>".to_string(),
                );
            }
            let fmt = rest[0];
            let path = PathBuf::from(rest[1..].join(" "));
            match rt.export_to_path(fmt, &path) {
                Ok(bytes) => (
                    false,
                    format!("Exported {fmt} ({bytes} bytes) -> {}", path.display()),
                ),
                Err(e) => (false, format!("Export failed: {e}")),
            }
        }
        "refresh" => (false, "Refreshed.".to_string()),
        _ => (
            false,
            format!("Unknown command '{trimmed}'. Type `help` for commands."),
        ),
    }
}

struct PpaTuiSafetyGuard {
    rt: Arc<PpaRuntime>,
    web_server: Option<PpaWebServer>,
}

impl Drop for PpaTuiSafetyGuard {
    fn drop(&mut self) {
        self.rt.emergency_outputs_off();
        if let Some(mut srv) = self.web_server.take() {
            srv.stop();
        }
    }
}

/// Pure [`SharedPpaState`]-to-[`TuiFrameModel`] adapter rendering `Pandora-PPA` via `pandora-tui`.
pub fn build_ppa_tui_frame(state: &SharedPpaState, web_url: Option<&str>) -> TuiFrameModel {
    let (badge, badge_label) = match &state.state_certainty {
        HardwareStateCertainty::Unknown { .. } => {
            (HardwareBadgeKind::Unknown, "STATE UNKNOWN".to_string())
        }
        HardwareStateCertainty::LocalControlUnknown => (
            HardwareBadgeKind::Unknown,
            "LOCAL (STATE UNKNOWN)".to_string(),
        ),
        HardwareStateCertainty::Verified => {
            if state.last_error.is_some() {
                (HardwareBadgeKind::Fault, "FAULT".to_string())
            } else if state.running {
                let hv = state
                    .last_sample
                    .as_ref()
                    .is_some_and(|p| p.v_measured.abs() > 100.0);
                if hv {
                    (HardwareBadgeKind::HighVoltage, "HV SWEEPING".to_string())
                } else {
                    (HardwareBadgeKind::Operate, "SWEEPING".to_string())
                }
            } else {
                (HardwareBadgeKind::Standby, "STANDBY".to_string())
            }
        }
    };

    let mut header = HeaderStatus::new("Pandora-PPA");
    header.hardware_badge = badge;
    header.hardware_state_label = badge_label;
    header.web_url = web_url.map(str::to_string);
    header.emergency_hint = "[Esc] EMERGENCY OFF".to_string();

    let (v_card, i_card) = if !matches!(state.state_certainty, HardwareStateCertainty::Verified) {
        (
            ReadoutCard::new(
                ReadoutRole::Source,
                format!("Primary CH{} Voltage", state.config.primary.channel_id),
            ),
            ReadoutCard::new(ReadoutRole::Reference, "Measured Current & Power"),
        )
    } else if let Some(pt) = &state.last_sample {
        let mut vc = ReadoutCard::new(
            ReadoutRole::Source,
            format!("Primary CH{} Voltage", state.config.primary.channel_id),
        )
        .with_reading(
            format!("{:+.5}", pt.v_measured),
            "V",
            format!(
                "Forced: {:+.5} V | {}",
                pt.v_forced,
                state.config.endpoint.bus_summary()
            ),
        )
        .with_badge(
            if pt.v_measured.abs() > 100.0 {
                HardwareBadgeKind::HighVoltage
            } else if state.running {
                HardwareBadgeKind::Operate
            } else {
                HardwareBadgeKind::Standby
            },
            if state.running { "SWEEPING" } else { "STANDBY" },
        );
        if pt.v_measured.abs() > 100.0 {
            vc = vc.with_indicator("HV >100 V");
        } else if pt.compliance_hit {
            vc = vc.with_indicator("COMPLIANCE");
        }

        let i_str = format_eng(pt.i_measured, "A");
        let (iv, iu) = i_str.rsplit_once(' ').unwrap_or((&i_str, "A"));
        let mut ic = ReadoutCard::new(ReadoutRole::Reference, "Measured Current & Power")
            .with_reading(
                iv,
                iu,
                format!(
                    "Power: {} | Comp: {}",
                    format_eng(pt.power_w, "W"),
                    format_eng(state.config.primary.compliance_limit, "A")
                ),
            )
            .with_badge(
                if pt.compliance_hit {
                    HardwareBadgeKind::Fault
                } else if state.running {
                    HardwareBadgeKind::Measuring
                } else {
                    HardwareBadgeKind::Standby
                },
                if pt.compliance_hit {
                    "COMPLIANCE"
                } else if state.running {
                    "MEASURING"
                } else {
                    "STANDBY"
                },
            );
        if pt.compliance_hit {
            ic = ic.with_indicator("LIMIT");
        }
        (vc, ic)
    } else {
        (
            ReadoutCard::new(
                ReadoutRole::Source,
                format!("Primary CH{} Voltage", state.config.primary.channel_id),
            )
            .with_reading(
                "—",
                "V",
                format!(
                    "Sweep {} -> {} ({} pts)",
                    state.config.primary.start,
                    state.config.primary.stop,
                    state.config.primary.points
                ),
            )
            .with_badge(HardwareBadgeKind::Standby, "STANDBY"),
            ReadoutCard::new(ReadoutRole::Reference, "Measured Current & Power")
                .with_reading(
                    "—",
                    "A",
                    format!(
                        "Comp: {} | NPLC {:.1}",
                        state.config.primary.compliance_limit, state.config.primary.nplc
                    ),
                )
                .with_badge(HardwareBadgeKind::Standby, "STANDBY"),
        )
    };

    let total_pts: usize = state.live_traces.iter().map(|t| t.points.len()).sum();
    let status_card = ReadoutCard::new(
        ReadoutRole::Status,
        state.config.active_instrument_summary(),
    )
    .with_reading(
        state.config.topology.label(),
        format!("{total_pts} pts"),
        format!(
            "Traces: {} | IDN: {}",
            state.live_traces.len(),
            state.last_idn
        ),
    )
    .with_badge(badge, header.hardware_state_label.clone());

    let mut i_samples = Vec::with_capacity(total_pts);
    let mut p_samples = Vec::with_capacity(total_pts);
    for tr in &state.live_traces {
        for p in &tr.points {
            i_samples.push(p.i_measured);
            p_samples.push(p.power_w);
        }
    }
    let sparklines = vec![
        SparklineSeries::new("I-V Measured Current", "A", i_samples),
        SparklineSeries::new("Dissipated Power", "W", p_samples),
    ];

    let columns = vec![
        TuiTableColumn::new("Trace", 14),
        TuiTableColumn::new("Pt", 5),
        TuiTableColumn::new("V_forced [V]", 13),
        TuiTableColumn::new("V_meas [V]", 13),
        TuiTableColumn::new("I_meas [A]", 13),
        TuiTableColumn::new("Power [W]", 12),
        TuiTableColumn::new("Comp", 6),
    ];
    let mut rows = Vec::with_capacity(total_pts);
    for tr in state.live_traces.iter().rev() {
        for p in tr.points.iter().rev() {
            rows.push(vec![
                Cell::text(&tr.label),
                Cell::number(format!("{}", p.point_idx), p.point_idx as f64, ""),
                Cell::number(format!("{:+.6}", p.v_forced), p.v_forced, "V"),
                Cell::number(format!("{:+.6}", p.v_measured), p.v_measured, "V"),
                Cell::number(format!("{:+.4e}", p.i_measured), p.i_measured, "A"),
                Cell::number(format!("{:.3e}", p.power_w), p.power_w, "W"),
                Cell::text(if p.compliance_hit { "COMP" } else { "" }),
            ]);
        }
    }
    let table = TuiTableModel::new("I-V Sweep Points", columns, rows);

    let logs: Vec<LogEntryView> = state
        .bus_events
        .iter()
        .map(|ev| {
            let lvl = match ev.direction {
                BusDirection::Error | BusDirection::GateRefused => LogLevel::Error,
                BusDirection::Clear | BusDirection::AddrSwitch => LogLevel::Warn,
                _ => LogLevel::Info,
            };
            LogEntryView::new(
                ev.timestamp,
                lvl,
                format!("{:?} {}", ev.direction, ev.target),
                &ev.payload,
            )
        })
        .collect();

    let config_fields = build_ppa_config_fields(&state.config);

    TuiFrameModel {
        header,
        status_banner: state.status_banner.clone(),
        progress: None,
        readouts: vec![v_card, i_card, status_card],
        sparklines,
        table,
        logs,
        config_fields,
        extra_footer_hint: Some("[r] Sweep  [x] Stop".to_string()),
    }
}

const PPA_SCALES: [SweepScale; 3] = [
    SweepScale::Linear,
    SweepScale::DualLinear,
    SweepScale::Logarithmic,
];

/// Builds the full interactive `5:Config` form for `Pandora-PPA --tui`.
pub fn build_ppa_config_fields(cfg: &ViTracerConfig) -> Vec<ConfigField> {
    let fam_idx = SmuFamily::ALL
        .iter()
        .position(|f| *f == cfg.family)
        .unwrap_or(0);
    let top_idx = ViTestTopology::ALL
        .iter()
        .position(|t| *t == cfg.topology)
        .unwrap_or(0);
    let dut_idx = SimDutProfile::ALL
        .iter()
        .position(|d| *d == cfg.sim_dut)
        .unwrap_or(0);
    let p_mode_idx = usize::from(matches!(cfg.primary.source_mode, SmuSourceMode::Current));
    let scale_idx = PPA_SCALES
        .iter()
        .position(|s| *s == cfg.primary.scale)
        .unwrap_or(0);
    let sense_idx = usize::from(matches!(
        cfg.primary.sense_mode,
        SmuSenseMode::FourWireKelvin
    ));
    let s_mode_idx = usize::from(matches!(cfg.secondary.source_mode, SmuSourceMode::Current));

    vec![
        ConfigField::section("Instrument & Topology"),
        ConfigField::choice(
            "ppa.family",
            "SMU Family",
            fam_idx,
            SmuFamily::ALL
                .iter()
                .map(|f| f.short_label().to_string())
                .collect(),
            "Select SMU / Electrometer hardware family",
        ),
        ConfigField::choice(
            "ppa.topology",
            "Test Topology",
            top_idx,
            ViTestTopology::ALL
                .iter()
                .map(|t| t.label().to_string())
                .collect(),
            "Select 2-terminal, 3-terminal transistor, or Delta-Mode topology",
        ),
        ConfigField::choice(
            "ppa.sim_dut",
            "Simulated DUT Profile",
            dut_idx,
            SimDutProfile::ALL
                .iter()
                .map(|d| d.label().to_string())
                .collect(),
            "DUT model used when endpoint is Simulated",
        ),
        ConfigField::text(
            "ppa.endpoint",
            "Instrument Endpoint",
            format_endpoint_spec(&cfg.endpoint),
            "sim | visa:<RES> | vxi11:<HOST>[:INTF[:PAD]] | lxi-raw:<HOST>[:PORT] | prologix-eth:<HOST>:<PORT>:<PAD>",
        ),
        ConfigField::section("Primary Sweep Channel"),
        ConfigField::number(
            "ppa.p_ch",
            "Primary Channel ID",
            cfg.primary.channel_id as f64,
            "",
            1.0,
            8.0,
            1.0,
            0,
            "Physical SMU channel or HP 4142B slot number",
        ),
        ConfigField::choice(
            "ppa.p_mode",
            "Primary Source Mode",
            p_mode_idx,
            vec!["Voltage [V]".into(), "Current [A]".into()],
            "Force Voltage / Measure Current, or Force Current / Measure Voltage",
        ),
        ConfigField::choice(
            "ppa.p_scale",
            "Sweep Scale",
            scale_idx,
            PPA_SCALES.iter().map(|s| s.label().to_string()).collect(),
            "Linear, Dual/Hysteresis, or Logarithmic sweep spacing",
        ),
        ConfigField::number(
            "ppa.p_start",
            "Sweep Start",
            cfg.primary.start,
            "",
            -1100.0,
            1100.0,
            0.1,
            4,
            "Primary sweep start value (V or A)",
        ),
        ConfigField::number(
            "ppa.p_stop",
            "Sweep Stop",
            cfg.primary.stop,
            "",
            -1100.0,
            1100.0,
            0.1,
            4,
            "Primary sweep stop value (V or A)",
        ),
        ConfigField::number(
            "ppa.p_points",
            "Sweep Points",
            cfg.primary.points as f64,
            "pts",
            2.0,
            2001.0,
            5.0,
            0,
            "Number of points per sweep trace (2..=2001)",
        ),
        ConfigField::number(
            "ppa.p_comp",
            "Primary Compliance",
            cfg.primary.compliance_limit,
            "",
            1e-9,
            1100.0,
            0.01,
            5,
            "Primary compliance limit (A for V-source, V for I-source)",
        ),
        ConfigField::choice(
            "ppa.p_sense",
            "Sense Mode",
            sense_idx,
            vec!["2-Wire (Local)".into(), "4-Wire (Kelvin)".into()],
            "2-wire local sense or 4-wire remote Kelvin sense",
        ),
        ConfigField::toggle(
            "ppa.p_guard",
            "Guard Enabled",
            cfg.primary.guard_enabled,
            "Enable driven guard output if supported by SMU",
        ),
        ConfigField::number(
            "ppa.p_nplc",
            "Integration NPLC",
            cfg.primary.nplc,
            "PLC",
            0.01,
            100.0,
            0.5,
            2,
            "Power-line cycles per measurement point",
        ),
        ConfigField::number(
            "ppa.p_settling",
            "Settling Delay",
            cfg.primary.settling_ms as f64,
            "ms",
            0.0,
            60000.0,
            5.0,
            0,
            "Wait time after stepping source before measuring",
        ),
        ConfigField::toggle(
            "ppa.p_pulse",
            "Pulse Mode",
            cfg.primary.pulse_mode,
            "Use pulsed sourcing to minimize DUT self-heating",
        ),
        ConfigField::number(
            "ppa.p_pulse_ms",
            "Pulse Width",
            cfg.primary.pulse_width_ms,
            "ms",
            0.1,
            1000.0,
            1.0,
            1,
            "Pulse duration in milliseconds",
        ),
        ConfigField::section("Secondary Step / Bias Channel"),
        ConfigField::toggle(
            "ppa.s_enabled",
            "Secondary Step Enabled",
            cfg.secondary.enabled,
            "Enable stepped base/gate channel for 3-terminal families",
        ),
        ConfigField::number(
            "ppa.s_ch",
            "Secondary Channel ID",
            cfg.secondary.channel_id as f64,
            "",
            1.0,
            8.0,
            1.0,
            0,
            "Physical SMU channel for stepped bias",
        ),
        ConfigField::choice(
            "ppa.s_mode",
            "Secondary Source Mode",
            s_mode_idx,
            vec!["Voltage [V]".into(), "Current [A]".into()],
            "Step Voltage (MOSFET/JFET gate) or Step Current (BJT base)",
        ),
        ConfigField::number(
            "ppa.s_start",
            "Step Start",
            cfg.secondary.start,
            "",
            -200.0,
            200.0,
            0.1,
            5,
            "Initial bias value for secondary channel",
        ),
        ConfigField::number(
            "ppa.s_step",
            "Step Increment",
            cfg.secondary.step,
            "",
            -200.0,
            200.0,
            0.1,
            5,
            "Step size between curves",
        ),
        ConfigField::number(
            "ppa.s_count",
            "Step Count",
            cfg.secondary.count as f64,
            "steps",
            1.0,
            50.0,
            1.0,
            0,
            "Number of stepped curves in family",
        ),
        ConfigField::number(
            "ppa.s_comp",
            "Secondary Compliance",
            cfg.secondary.compliance_limit,
            "",
            1e-9,
            200.0,
            0.01,
            5,
            "Secondary channel compliance limit",
        ),
        ConfigField::section("Safety & Web Server"),
        ConfigField::toggle(
            "ppa.hv_ack",
            "Allow HV (>100 V)",
            cfg.allow_hv_above_100v,
            "Acknowledge high-voltage >100 V safety interlock",
        ),
        ConfigField::text(
            "web.bind_addr",
            "Web Bind Address",
            cfg.web_security.bind_addr.clone(),
            "ADDR:PORT for embedded PPA Web UI (default 0.0.0.0:6381)",
        ),
        ConfigField::text(
            "web.set_pin",
            "Set Web Control PIN",
            if cfg.web_security.has_pin() {
                "(PIN configured — Enter to change)"
            } else {
                "(no PIN — Enter to set)"
            },
            "Optional salted SHA-256 PIN protecting mutating Web actions",
        ),
        ConfigField::action(
            "web.clear_pin",
            "Clear Web Control PIN",
            "Clear PIN",
            "Remove configured Web Control PIN",
        ),
        ConfigField::section("Actions"),
        ConfigField::action(
            "action.save",
            "Persist Configuration",
            "Save to Local JSON (Ctrl+S)",
            "Save Pandora-PPA configuration to disk",
        ),
        ConfigField::action(
            "action.idn",
            "Instrument Identity",
            "Query *IDN?",
            "Query *IDN? (and HP 4142B slots) on configured endpoint",
        ),
        ConfigField::action(
            "action.run_sweep",
            "Execute Sweep",
            "Run I-V Sweep",
            "Start parametric I-V sweep with current configuration",
        ),
    ]
}

fn apply_ppa_config_event(
    ev: ConfigFormEvent,
    rt: &Arc<PpaRuntime>,
    cfg_path: &std::path::Path,
    shell_state: &mut TuiShellState,
) {
    let mut cfg = rt.snapshot().config;
    let mut mutate = true;
    match ev {
        ConfigFormEvent::Action { id } => {
            mutate = false;
            match id.as_str() {
                "action.save" => match save_ppa_config_to(&cfg, cfg_path) {
                    Ok(()) => {
                        shell_state.config_state.dirty = false;
                        let msg = format!("Saved PPA config to {}", cfg_path.display());
                        shell_state.config_state.status_msg = msg.clone();
                        shell_state.last_feedback = msg;
                    }
                    Err(e) => {
                        let msg = format!("Save failed: {e}");
                        shell_state.config_state.status_msg = msg.clone();
                        shell_state.last_feedback = msg;
                    }
                },
                "web.clear_pin" => {
                    cfg.web_security.clear_pin();
                    mutate = true;
                    shell_state.config_state.status_msg =
                        "Cleared Web Control PIN (Ctrl+S to save)".to_string();
                }
                "action.idn" => {
                    rt.query_idn();
                    shell_state.config_state.status_msg = "Queried *IDN?".to_string();
                    shell_state.last_feedback = "Queried *IDN?".to_string();
                }
                "action.run_sweep" => match rt.start_sweep() {
                    Ok(()) => {
                        shell_state.config_state.status_msg = "Sweep started".to_string();
                        shell_state.last_feedback = "Sweep started".to_string();
                    }
                    Err(e) => {
                        shell_state.config_state.status_msg = format!("Cannot start: {e}");
                        shell_state.last_feedback = shell_state.config_state.status_msg.clone();
                    }
                },
                _ => {}
            }
        }
        ConfigFormEvent::Toggle { id, value } => match id.as_str() {
            "ppa.p_guard" => cfg.primary.guard_enabled = value,
            "ppa.p_pulse" => cfg.primary.pulse_mode = value,
            "ppa.s_enabled" => cfg.secondary.enabled = value,
            "ppa.hv_ack" => cfg.allow_hv_above_100v = value,
            _ => mutate = false,
        },
        ConfigFormEvent::Choice { id, index, .. } => match id.as_str() {
            "ppa.family" => {
                if let Some(&f) = SmuFamily::ALL.get(index) {
                    cfg.family = f;
                }
            }
            "ppa.topology" => {
                if let Some(&t) = ViTestTopology::ALL.get(index) {
                    cfg.topology = t;
                }
            }
            "ppa.sim_dut" => {
                if let Some(&d) = SimDutProfile::ALL.get(index) {
                    cfg.sim_dut = d;
                }
            }
            "ppa.p_mode" => {
                cfg.primary.source_mode = if index == 1 {
                    SmuSourceMode::Current
                } else {
                    SmuSourceMode::Voltage
                };
            }
            "ppa.p_scale" => {
                if let Some(&s) = PPA_SCALES.get(index) {
                    cfg.primary.scale = s;
                }
            }
            "ppa.p_sense" => {
                cfg.primary.sense_mode = if index == 1 {
                    SmuSenseMode::FourWireKelvin
                } else {
                    SmuSenseMode::TwoWire
                };
            }
            "ppa.s_mode" => {
                cfg.secondary.source_mode = if index == 1 {
                    SmuSourceMode::Current
                } else {
                    SmuSourceMode::Voltage
                };
            }
            _ => mutate = false,
        },
        ConfigFormEvent::Number { id, value } => match id.as_str() {
            "ppa.p_ch" => cfg.primary.channel_id = value.round().clamp(1.0, 8.0) as u8,
            "ppa.p_start" => cfg.primary.start = value,
            "ppa.p_stop" => cfg.primary.stop = value,
            "ppa.p_points" => cfg.primary.points = value.round().clamp(2.0, 2001.0) as usize,
            "ppa.p_comp" => cfg.primary.compliance_limit = value,
            "ppa.p_nplc" => cfg.primary.nplc = value,
            "ppa.p_settling" => cfg.primary.settling_ms = value.round().clamp(0.0, 60000.0) as u32,
            "ppa.p_pulse_ms" => cfg.primary.pulse_width_ms = value,
            "ppa.s_ch" => cfg.secondary.channel_id = value.round().clamp(1.0, 8.0) as u8,
            "ppa.s_start" => cfg.secondary.start = value,
            "ppa.s_step" => cfg.secondary.step = value,
            "ppa.s_count" => cfg.secondary.count = value.round().clamp(1.0, 50.0) as usize,
            "ppa.s_comp" => cfg.secondary.compliance_limit = value,
            _ => mutate = false,
        },
        ConfigFormEvent::Text { id, value } => match id.as_str() {
            "ppa.endpoint" => match parse_endpoint_spec(&value) {
                Ok(ep) => cfg.endpoint = ep,
                Err(e) => {
                    shell_state.config_state.status_msg = e.clone();
                    shell_state.last_feedback = e;
                    mutate = false;
                }
            },
            "web.bind_addr" => {
                if !value.is_empty() {
                    cfg.web_security.bind_addr = value;
                }
            }
            "web.set_pin" => {
                if !value.is_empty() && !value.starts_with('(') {
                    cfg.web_security.set_pin(&value);
                } else {
                    mutate = false;
                }
            }
            _ => mutate = false,
        },
    }

    if mutate {
        match rt.update_config(cfg) {
            Ok(()) => {
                shell_state.config_state.dirty = true;
                shell_state.last_feedback = "Updated PPA configuration".to_string();
            }
            Err(e) => {
                shell_state.config_state.status_msg = format!("Config rejected: {e}");
                shell_state.last_feedback = shell_state.config_state.status_msg.clone();
            }
        }
    }
}

/// Runs the interactive `pandora-tui` terminal UI while simultaneously hosting the full PPA Web UI on TCP.
pub fn run_ppa_tui(opts: &PpaCliOptions) -> Result<(), String> {
    if !is_interactive_tty() {
        return Err(
            "Pandora-PPA --tui requires an interactive terminal (TTY). Use --headless for background daemon mode or CLI subcommands (`status`, `sweep`, ...)."
                .to_string(),
        );
    }

    let cfg_path = opts.effective_config_path();
    let mut cfg = load_ppa_config(opts.common.config_path.as_deref());
    opts.apply_overrides(&mut cfg);

    let (web_enabled, bind) = crate::cli::resolve_web_launch_policy(
        crate::cli::LaunchMode::Tui,
        &opts.common,
        Some(&cfg.web_security.bind_addr),
        &default_ppa_web_bind(),
    )?;
    cfg.web_security.enabled = web_enabled;
    if web_enabled {
        cfg.web_security.bind_addr = bind.clone();
    }

    let rt = Arc::new(PpaRuntime::spawn(cfg, cfg_path.clone()));
    let web_server = if web_enabled {
        Some(PpaWebServer::start(Arc::clone(&rt), &bind)?)
    } else {
        None
    };
    let web_url = web_server.as_ref().map(|s| s.display_url());

    let _guard = PpaTuiSafetyGuard {
        rt: Arc::clone(&rt),
        web_server,
    };

    let mut session = TerminalSession::enter()
        .map_err(|e| format!("Failed initializing Pandora-PPA terminal UI: {e}"))?;

    let palette = TuiPalette::METRIC_DARK;
    let mut shell_state = TuiShellState::new();
    shell_state.last_feedback = "Ready ([r] Sweep, [Esc] Emergency OFF, [q] Quit)".to_string();
    let mut last_render = Instant::now() - Duration::from_secs(10);
    let mut last_seq = 0u64;
    let mut last_pts = 0usize;

    loop {
        let mut need_redraw = false;

        match poll_key_event(Duration::from_millis(40)) {
            Ok(Some(key)) => {
                let mut consumed = false;
                if shell_state.active_tab == pandora_tui::TuiTab::Config && !shell_state.show_help {
                    let fields = build_ppa_config_fields(&rt.snapshot().config);
                    let (c, ev) = shell_state.config_state.handle_key(key, &fields);
                    consumed = c;
                    if let Some(cfg_ev) = ev {
                        apply_ppa_config_event(cfg_ev, &rt, &cfg_path, &mut shell_state);
                    }
                }
                if !consumed {
                    let action = map_key_event(key);
                    if !shell_state.apply_action(action) {
                        match action {
                            TuiAction::Quit => break,
                            TuiAction::EmergencyStandby => {
                                rt.emergency_outputs_off();
                                shell_state.last_feedback =
                                    "EMERGENCY OUTPUTS OFF dispatched".to_string();
                            }
                            TuiAction::StartOrRun => match rt.start_sweep() {
                                Ok(()) => shell_state.last_feedback = "Sweep started".to_string(),
                                Err(e) => shell_state.last_feedback = format!("Cannot start: {e}"),
                            },
                            TuiAction::Stop => {
                                rt.stop_sweep();
                                shell_state.last_feedback = "Stop requested".to_string();
                            }
                            _ => {}
                        }
                    }
                }
                need_redraw = true;
            }
            Ok(None) => {}
            Err(_) => break,
        }

        let snap = rt.snapshot();
        let cur_pts: usize = snap.live_traces.iter().map(|t| t.points.len()).sum();
        if snap.control_seq != last_seq
            || (snap.running && cur_pts != last_pts)
            || last_render.elapsed() >= Duration::from_millis(250)
        {
            need_redraw = true;
        }

        if need_redraw {
            last_seq = snap.control_seq;
            last_pts = cur_pts;
            last_render = Instant::now();
            let model = build_ppa_tui_frame(&snap, web_url.as_deref());
            session
                .terminal_mut()
                .draw(|frame| {
                    render_app_frame(frame, &model, &mut shell_state, palette);
                })
                .map_err(|e| format!("PPA TUI draw failed: {e}"))?;
        }
    }

    let _ = session.leave();
    Ok(())
}

/// Applies `--set-pin` or `--clear-pin` to the PPA config file and saves it.
pub fn handle_ppa_pin_cli(opts: &PpaCliOptions) -> Result<bool, String> {
    if opts.common.set_pin.is_none() && !opts.common.clear_pin {
        return Ok(false);
    }
    let cfg_path = opts.effective_config_path();
    let mut cfg = load_ppa_config(opts.common.config_path.as_deref());
    if let Some(pin) = &opts.common.set_pin {
        if pin.trim().is_empty() {
            return Err("PIN cannot be empty (use --clear-pin to remove PIN).".to_string());
        }
        cfg.web_security.set_pin(pin.trim());
        save_ppa_config_to(&cfg, &cfg_path)?;
        println!(
            "Configured salted SHA-256 Web Control PIN in {}.",
            cfg_path.display()
        );
    } else if opts.common.clear_pin {
        cfg.web_security.clear_pin();
        save_ppa_config_to(&cfg, &cfg_path)?;
        println!("Cleared Web Control PIN in {}.", cfg_path.display());
    }
    Ok(true)
}

fn format_eng(val: f64, unit: &str) -> String {
    let a = val.abs();
    if a == 0.0 {
        format!("0.000 {unit}")
    } else if a >= 1.0 {
        format!("{val:+.4} {unit}")
    } else if a >= 1e-3 {
        format!("{:+.3} m{unit}", val * 1e3)
    } else if a >= 1e-6 {
        format!("{:+.3} u{unit}", val * 1e6)
    } else if a >= 1e-9 {
        format!("{:+.3} n{unit}", val * 1e9)
    } else {
        format!("{:+.3} p{unit}", val * 1e12)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_core::vi_tracer::ViTracerConfig;

    #[test]
    fn cli_parser_handles_tui_web_and_sweep_flags() {
        let args: Vec<String> = vec![
            "--tui",
            "--web",
            "127.0.0.1:6399",
            "--family",
            "hp4142b",
            "--topology",
            "delta",
            "--sim",
            "--points",
            "25",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let opts = PpaCliOptions::parse(&args).expect("parse valid CLI args");
        assert!(opts.tui);
        assert!(opts.common.web_enabled);
        assert_eq!(opts.common.web_bind.as_deref(), Some("127.0.0.1:6399"));
        assert_eq!(opts.family_override, Some(SmuFamily::Hp4142B));
        assert_eq!(
            opts.topology_override,
            Some(ViTestTopology::DeltaModeLowResistance)
        );
        assert!(opts.common.sim);
        assert_eq!(opts.points_override, Some(25));
    }

    #[test]
    fn cli_endpoint_parser_supports_all_backends() {
        assert!(matches!(
            parse_endpoint_spec("sim").unwrap(),
            EndpointConfig::Simulated { .. }
        ));
        assert!(matches!(
            parse_endpoint_spec("visa:GPIB0::26::INSTR").unwrap(),
            EndpointConfig::Visa { .. }
        ));
        assert!(matches!(
            parse_endpoint_spec("vxi11:192.0.2.10:gpib0:14").unwrap(),
            EndpointConfig::Vxi11Lan { pad: 14, .. }
        ));
        assert!(matches!(
            parse_endpoint_spec("prologix-eth:192.0.2.20:1234:24").unwrap(),
            EndpointConfig::PrologixEthernet {
                port: 1234,
                pad: 24,
                ..
            }
        ));
        assert!(matches!(
            parse_endpoint_spec("prologix-usb:COM4:22").unwrap(),
            EndpointConfig::PrologixUsb { pad: 22, .. }
        ));
        assert!(matches!(
            parse_endpoint_spec("lxi-raw:192.0.2.10:5025").unwrap(),
            EndpointConfig::LxiRaw { port: 5025, .. }
        ));
        assert!(matches!(
            parse_endpoint_spec("lxi-vxi11:192.0.2.10:inst0").unwrap(),
            EndpointConfig::LxiVxi11 { .. }
        ));
    }

    #[test]
    fn tui_renderer_and_command_dispatcher_work_across_all_tabs() {
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalDiode,
        );
        cfg.primary.points = 11;
        cfg.primary.settling_ms = 0;
        let tmp_cfg = std::env::temp_dir().join("pandora_ppa_tui_test.json");
        let rt = PpaRuntime::spawn(cfg, tmp_cfg.clone());
        let mut tab = TuiTab::Tracer;

        let (quit, msg) = handle_tui_command("run", &rt, &mut tab);
        assert!(!quit);
        assert!(msg.contains("Sweep started"));

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let s = rt.snapshot();
            if s.active_family.is_some() && !s.running {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        let snap = rt.snapshot();
        assert!(snap.active_family.is_some());
        for idx in 1..=5 {
            let t = TuiTab::from_index(idx);
            let frame = render_tui_frame(&snap, t, Some("http://127.0.0.1:6381"), "OK");
            assert!(frame.contains("Headless CLI-TUI"));
            assert!(frame.contains("http://127.0.0.1:6381"));
        }

        let (quit, _) = handle_tui_command("quit", &rt, &mut tab);
        assert!(quit);

        // Verify shared pandora-tui frame builder renders cleanly across all tabs and narrow viewport
        let ppa_model = build_ppa_tui_frame(&snap, Some("http://127.0.0.1:6381"));
        assert!(ppa_model.readouts.len() == 3);
        let mut shell = TuiShellState::new();
        for t in pandora_tui::TuiTab::ALL {
            shell.active_tab = t;
            let buf = pandora_tui::render_to_test_buffer(120, 36, |frame| {
                render_app_frame(frame, &ppa_model, &mut shell, TuiPalette::METRIC_DARK);
            });
            let mut text = String::new();
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    text.push_str(buf[(x, y)].symbol());
                }
            }
            assert!(text.contains("Pandora-PPA"));
            let _ = pandora_tui::render_to_test_buffer(40, 14, |frame| {
                render_app_frame(frame, &ppa_model, &mut shell, TuiPalette::METRIC_DARK);
            });
        }

        let _ = std::fs::remove_file(&tmp_cfg);
    }
}
