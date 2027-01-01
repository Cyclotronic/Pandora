//! Thin desktop/CLI launcher wrapper re-exporting [`pandora_web::web_server`].

pub use pandora_web::web_server::*;

use crate::presets::UserProfilesStore;
use crate::AppFlavor;
use pandora_core::{EngineChannels, EngineCommand};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Runs `cal5700` in pure headless daemon mode (no X11/Wayland/OpenGL required — ideal for
/// Raspberry Pi, Linux `systemd`, or Windows Services), serving the Web UI until `stop_signal` or termination.
pub fn run_headless_web_daemon(
    flavor: AppFlavor,
    bind_override: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
) -> Result<(), String> {
    run_headless_web_daemon_until_stop(
        flavor,
        bind_override,
        start_in_sim,
        fresh_session,
        store_path,
        Arc::new(AtomicBool::new(false)),
    )
}

/// Spawns the engine worker, loads the profile store into a new [`SharedWebSnapshot`], and
/// initializes any `Pandora-3458A` session state for headless or TUI operation.
pub(crate) fn prepare_headless_engine_snapshot(
    flavor: AppFlavor,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: &std::path::Path,
) -> (EngineChannels, Arc<RwLock<SharedWebSnapshot>>) {
    let store = UserProfilesStore::load_for_flavor(store_path, flavor);
    let channels = pandora_core::spawn_engine();
    let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(flavor, start_in_sim)));

    {
        let mut guard = shared.write().unwrap_or_else(|e| e.into_inner());
        if let Ok(js) = serde_json::to_string_pretty(&store) {
            guard.config_export_json = redact_config_export_json(&js);
        }
        if let Some(ref snap) = store.last_session {
            guard.security = snap.web_security.clone();
            if !start_in_sim {
                guard.run_config.calibrator_endpoint = snap.calibrator.to_endpoint();
                guard.run_config.meter_endpoint = snap.meter.to_endpoint();
            }
            if let Some(saved_fam) = snap.calibrator_family {
                guard.apply_calibrator_family_change(saved_fam);
            }
            guard.run_config.datron_opt_20_acv = snap.datron_opt_20_acv;
            guard.run_config.datron_opt_30_hv_1000v = snap.datron_opt_30_hv_1000v;
            guard.run_config.datron_opt_40_current = snap.datron_opt_40_current;
            guard.run_config.datron_opt_50_resistance = snap.datron_opt_50_resistance;
            guard.run_config.datron_opt_60_current_10a = snap.datron_opt_60_current_10a;
            guard.run_config.datron_opt_70_wideband = snap.datron_opt_70_wideband;
            guard.run_config.meter_has_opt002 = snap.meter_has_opt002;
            guard.graph_time_axis_mode = snap.graph_time_axis_mode;
            if let Some(ref c72) = snap.cal72_monitor {
                guard.cal72_config = c72.clone();
            } else {
                guard.cal72_config.log_dir = PathBuf::from(snap.cal72_log_dir_text.trim());
            }
        }
        if guard.security.bind_addr.trim().is_empty() {
            guard.security.bind_addr = flavor.default_web_bind().to_string();
        }
    }

    let (log_dir, auto_res, cal72_cfg) = {
        let g = shared.read().unwrap_or_else(|e| e.into_inner());
        (
            g.cal72_config.log_dir.clone(),
            g.cal72_config.auto_resume_on_launch,
            g.cal72_config.clone(),
        )
    };
    if fresh_session && flavor == AppFlavor::Study3458a {
        let _ = channels
            .cmd_tx
            .send(EngineCommand::ArchiveAndResetAllCal72 {
                config: cal72_cfg,
                start_immediately: false,
            });
    } else if flavor == AppFlavor::Study3458a {
        let _ = channels
            .cmd_tx
            .send(EngineCommand::LoadOrResumeCal72Session {
                log_dir,
                allow_auto_resume: auto_res,
            });
    }

    (channels, shared)
}

pub fn run_headless_web_daemon_until_stop(
    flavor: AppFlavor,
    bind_override: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
    stop_signal: Arc<AtomicBool>,
) -> Result<(), String> {
    let (channels, shared) =
        prepare_headless_engine_snapshot(flavor, start_in_sim, fresh_session, &store_path);

    let (default_bind, has_pin) = {
        let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
        g.security.enabled = true;
        (g.security.bind_addr.clone(), g.security.has_pin())
    };

    let common = crate::cli::CommonCliArgs {
        headless: true,
        web_bind: bind_override,
        ..Default::default()
    };
    let (_web_on, bind) = crate::cli::resolve_web_launch_policy(
        crate::cli::LaunchMode::Headless,
        &common,
        Some(&default_bind),
        flavor.default_web_bind(),
    )?;
    let (mut srv, _) =
        spawn_web_server_with_port_fallback(&bind, shared.clone(), channels.clone())?;
    println!("{}", flavor.window_title());
    println!("{}", crate::CLI_CREDITS_LINE);
    println!(
        "{} headless server listening on {} (PIN required: {})",
        flavor.bin_name(),
        crate::service_manager::format_reachable_web_url(&srv.bound_addr),
        has_pin
    );

    while !stop_signal.load(Ordering::SeqCst) {
        match channels.recv_event_timeout(Duration::from_millis(200)) {
            Ok(Some(ev)) => {
                shared
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .apply_engine_event(&ev);
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }

    // Graceful service shutdown: place instruments in LOCAL / STANDBY and close HTTP socket
    channels.trigger_emergency_standby();
    let _ = channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
    srv.stop();
    Ok(())
}
