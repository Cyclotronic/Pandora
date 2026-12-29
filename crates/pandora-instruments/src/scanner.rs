//! Non-invasive GPIB bus scanner (`PAD 1..=30`) for discovering HP 3458A (including units with
//! dark/dead VFD displays) and optional SCPI instruments (`*IDN?`) on any configured gateway.

use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpibScannedKind {
    Hp3458A,
    Fluke57xx,
    Fluke5790A,
    Datron4708Or4808,
    Datron1271,
    Datron1281,
    Datron4950,
    Fluke8508a,
    Keithley2001,
    Keithley2002,
    Hp34420a,
    Keithley182,
    Keithley2182,
    SiglentSdm3065x,
    OtherScpi,
    /// Active GPIB listener confirmed via IEEE-488.1 Serial Poll that did not reply to
    /// `ID?`, `*IDN?`, or `V3=` (treated as legacy without sending additional commands).
    UnidentifiedListener,
}

impl GpibScannedKind {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Hp3458A => "HP 3458A",
            Self::Fluke57xx => "Fluke 57xx",
            Self::Fluke5790A => "Fluke 5790A",
            Self::Datron4708Or4808 => "Datron 4708/4808",
            Self::Datron1271 => "Datron 1271",
            Self::Datron1281 => "Datron 1281",
            Self::Datron4950 => "Datron 4950",
            Self::Fluke8508a => "Fluke 8508A",
            Self::Keithley2001 => "Keithley 2001",
            Self::Keithley2002 => "Keithley 2002",
            Self::Hp34420a => "HP 34420A",
            Self::Keithley182 => "Keithley 182",
            Self::Keithley2182 => "Keithley 2182/A",
            Self::SiglentSdm3065x => "Siglent SDM3065X",
            Self::OtherScpi => "SCPI Instrument",
            Self::UnidentifiedListener => "Unidentified",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpibScanHit {
    pub pad: u8,
    pub endpoint: EndpointConfig,
    pub kind: GpibScannedKind,
    pub id_string: String,
    pub firmware_or_rev: String,
    pub temp_c: Option<f64>,
    pub response_ms: u64,
}

/// Rewrites `template` to address GPIB Primary Address `pad` on the same gateway/interface.
pub fn endpoint_with_pad(template: &EndpointConfig, pad: u8) -> EndpointConfig {
    let mut ep = template.clone();
    match &mut ep {
        EndpointConfig::Visa { resource } => {
            let parts: Vec<&str> = resource.split("::").collect();
            if resource.to_ascii_uppercase().starts_with("TCPIP") && parts.len() >= 3 {
                if let Some((bus, _old_pad)) = parts[2].split_once(',') {
                    let tail = if parts.len() > 3 {
                        format!("::{}", parts[3..].join("::"))
                    } else {
                        "::INSTR".to_string()
                    };
                    *resource = format!("{}::{}::{bus},{pad}{tail}", parts[0], parts[1]);
                }
            } else if parts.len() >= 2 {
                let tail = if parts.len() > 2 {
                    format!("::{}", parts[2..].join("::"))
                } else {
                    "::INSTR".to_string()
                };
                *resource = format!("{}::{pad}{tail}", parts[0]);
            }
        }
        EndpointConfig::PrologixEthernet { pad: p, .. }
        | EndpointConfig::PrologixUsb { pad: p, .. }
        | EndpointConfig::Vxi11Lan { pad: p, .. }
        | EndpointConfig::Simulated { pad: p, .. } => {
            *p = pad;
        }
        EndpointConfig::LxiRaw { .. } | EndpointConfig::LxiVxi11 { .. } => {}
    }
    ep
}

/// Scans `start_pad..=end_pad` in the least invasive order:
/// 1. Interrogates `END ALWAYS; ID?` to detect HP 3458A multimeters (without halting active runs
///    or touching NVRAM, and reading `REV?` + `TEMP?` if `HP3458A` answers).
/// 2. Optionally (when `probe_scpi_idn == true`) interrogates `*IDN?` on addresses that did not
///    reply `HP3458A` to identify Fluke 5700A/5720A/5730A, Fluke 5790A, or other IEEE-488.2 gear.
#[allow(clippy::too_many_arguments)]
pub fn scan_gpib_bus<F>(
    hub: &TransportHub,
    base_endpoint: &EndpointConfig,
    start_pad: u8,
    end_pad: u8,
    probe_scpi_idn: bool,
    per_pad_timeout: Duration,
    cancel: &Arc<AtomicBool>,
    mut on_progress: F,
) -> Vec<GpibScanHit>
where
    F: FnMut(u8, u8, Option<&GpibScanHit>),
{
    let lo = start_pad.clamp(1, 30);
    let hi = end_pad.clamp(lo, 30);
    let t = per_pad_timeout.clamp(Duration::from_millis(150), Duration::from_millis(1900));
    let mut hits = Vec::new();

    let mut gateway_wedged = false;

    for pad in lo..=hi {
        if cancel.load(Ordering::Relaxed) || gateway_wedged {
            break;
        }
        let ep = endpoint_with_pad(base_endpoint, pad);
        let mut found: Option<GpibScanHit> = None;

        // Step 0: Passive listener check via IEEE-488.1 Serial Poll (`read_stb`) so non-listening
        // addresses bail out immediately without issuing a GPIB device clear (`SDC`) or writes.
        let spoll_t0 = Instant::now();
        let spoll_stb = match hub
            .open_session_with_timeout(
                &format!("scan_spoll_pad_{pad}"),
                ep.clone(),
                WriteGateMode::ReadOnly,
                t,
            )
            .and_then(|mut s| s.read_stb())
        {
            Ok(stb) => stb,
            Err(_) => {
                on_progress(pad, hi, None);
                continue;
            }
        };
        let spoll_ms = spoll_t0.elapsed().as_millis() as u64;

        // Step 1: Probe with `"3458"` in `target_name` so VISA enables `\n` termination on a cold
        // power-on 3458A (`END OFF`), skipping up to 3 queued autonomous `TARM AUTO` readings.
        // Running this before `*IDN?` on confirmed listeners avoids pushing HPL syntax error `103`
        // onto physical 3458As, while Step 0 (`read_stb`) ensures empty PADs receive zero writes
        // and no unconditional `clear()` is ever blasted across the bus.
        if !cancel.load(Ordering::Relaxed) {
            if let Ok(mut sess) = hub.open_session_with_timeout(
                &format!("scan_3458a_pad_{pad}"),
                ep.clone(),
                WriteGateMode::ReadOnly,
                t,
            ) {
                let t0 = Instant::now();
                for attempt in 0..2 {
                    if attempt == 1 {
                        // Only issue a device clear on a confirmed listener if the first read
                        // timed out (e.g. cold power-on 3458A with `END OFF` queued readings).
                        // If clear/reconnect fails on a VXI-11 gateway, attempt one bridge IFC
                        // and abort scanning this wedged gateway cleanly instead of hammering
                        // remaining PADs.
                        if sess.clear().is_err() {
                            if let EndpointConfig::Vxi11Lan {
                                ref host,
                                ref interface,
                                ..
                            } = ep
                            {
                                hub.close_pooled_connections();
                                if let Ok(mut iface) = hub.open_vxi11_interface_session(
                                    host,
                                    interface,
                                    Duration::from_secs(3),
                                ) {
                                    let _ = iface.ifc(Duration::from_secs(3));
                                }
                                gateway_wedged = true;
                            }
                            break;
                        }
                    }
                    if sess.write("END ALWAYS; ID?", t).is_ok() {
                        let mut timed_out = false;
                        for _ in 0..4 {
                            let id_raw = match sess.read_to_eoi(t) {
                                Ok(r) => r,
                                Err(pandora_transport::TransportError::Timeout(_)) => {
                                    timed_out = true;
                                    break;
                                }
                                Err(_) => break,
                            };
                            let id_clean = id_raw.trim();
                            let id_compact = id_clean.to_ascii_uppercase().replace(' ', "");
                            if id_compact.contains("3458A") {
                                let elapsed_ms = t0.elapsed().as_millis() as u64;
                                let rev = sess
                                    .query("REV?", t)
                                    .ok()
                                    .map(|s| {
                                        s.trim()
                                            .strip_prefix("REV ")
                                            .unwrap_or(s.trim())
                                            .trim()
                                            .to_string()
                                    })
                                    .unwrap_or_default();
                                // Only issue `TEMP?` when `ID?` explicitly returned `HP3458A`
                                // since `TEMP?` is unique to the HP 3458A.
                                let temp_c = if id_compact.contains("HP3458A") {
                                    sess.query("TEMP?", t).ok().and_then(|s| {
                                        s.trim()
                                            .strip_prefix("TEMP ")
                                            .unwrap_or(s.trim())
                                            .trim()
                                            .parse::<f64>()
                                            .ok()
                                    })
                                } else {
                                    None
                                };
                                let _ = sess.go_local();
                                found = Some(GpibScanHit {
                                    pad,
                                    endpoint: ep.clone(),
                                    kind: GpibScannedKind::Hp3458A,
                                    id_string: id_clean.to_string(),
                                    firmware_or_rev: rev,
                                    temp_c,
                                    response_ms: elapsed_ms,
                                });
                                break;
                            }
                            if id_clean.parse::<f64>().is_ok() {
                                continue;
                            }
                            break;
                        }
                        if found.is_some() || !timed_out {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
        }

        // Step 2: If not identified as a 3458A and SCPI probing is enabled, query standard `*IDN?`.
        if found.is_none() && probe_scpi_idn && !cancel.load(Ordering::Relaxed) && !gateway_wedged {
            if let Ok(mut sess) = hub.open_session_with_timeout(
                &format!("scan_scpi_pad_{pad}"),
                ep.clone(),
                WriteGateMode::ReadOnly,
                t,
            ) {
                let t1 = Instant::now();
                if let Ok(idn_raw) = sess.query("*IDN?", t) {
                    let idn = idn_raw.trim();
                    if !idn.is_empty() {
                        let elapsed_ms = t1.elapsed().as_millis() as u64;
                        let up = idn.to_ascii_uppercase();
                        let kind = if up.contains("5790A") || up.contains("5790B") {
                            GpibScannedKind::Fluke5790A
                        } else if up.contains("5700") || up.contains("5720") || up.contains("5730")
                        {
                            GpibScannedKind::Fluke57xx
                        } else if up.contains("3458A") {
                            GpibScannedKind::Hp3458A
                        } else if up.contains("1271") {
                            GpibScannedKind::Datron1271
                        } else if up.contains("1281") {
                            GpibScannedKind::Datron1281
                        } else if up.contains("4950") {
                            GpibScannedKind::Datron4950
                        } else if up.contains("8508") {
                            GpibScannedKind::Fluke8508a
                        } else if up.contains("KEITHLEY") && up.contains("2001") {
                            GpibScannedKind::Keithley2001
                        } else if up.contains("KEITHLEY") && up.contains("2002") {
                            GpibScannedKind::Keithley2002
                        } else if up.contains("34420") {
                            GpibScannedKind::Hp34420a
                        } else if up.contains("KEITHLEY") && up.contains("2182") {
                            GpibScannedKind::Keithley2182
                        } else if up.contains("SIGLENT") && up.contains("SDM3065X") {
                            GpibScannedKind::SiglentSdm3065x
                        } else {
                            GpibScannedKind::OtherScpi
                        };
                        let fw = idn
                            .split(',')
                            .nth(3)
                            .map(|s| s.trim().to_string())
                            .unwrap_or_default();
                        let _ = sess.go_local();
                        found = Some(GpibScanHit {
                            pad,
                            endpoint: ep.clone(),
                            kind,
                            id_string: idn.to_string(),
                            firmware_or_rev: fw,
                            temp_c: None,
                            response_ms: elapsed_ms,
                        });
                    }
                }
            }
        }

        // Step 3: Datron 4708 / 4808 R2D2 firmware query (`V3=`) on confirmed listeners that did
        // not reply to `ID?` or `*IDN?`.
        if found.is_none() && !cancel.load(Ordering::Relaxed) && !gateway_wedged {
            if let Ok(mut sess) = hub.open_session_with_timeout(
                &format!("scan_datron_pad_{pad}"),
                ep.clone(),
                WriteGateMode::ReadOnly,
                t,
            ) {
                let t2 = Instant::now();
                if let Ok(v3_raw) = sess.query("V3=", t) {
                    let v3 = v3_raw.trim();
                    if !v3.is_empty() && v3.chars().any(|c| c.is_ascii_alphanumeric()) {
                        let elapsed_ms = t2.elapsed().as_millis() as u64;
                        let _ = sess.go_local();
                        found = Some(GpibScanHit {
                            pad,
                            endpoint: ep.clone(),
                            kind: GpibScannedKind::Datron4708Or4808,
                            id_string: v3.to_string(),
                            firmware_or_rev: v3.to_string(),
                            temp_c: None,
                            response_ms: elapsed_ms,
                        });
                    }
                }
            }
        }

        // Step 4: Confirmed GPIB listener did not reply to `ID?`, `*IDN?`, or `V3=`.
        // Treat as legacy instrument — do NOT send any additional commands that could lock it up,
        // and report it as "Unidentified" with its serial-poll status byte.
        if found.is_none() && !cancel.load(Ordering::Relaxed) {
            found = Some(GpibScanHit {
                pad,
                endpoint: ep.clone(),
                kind: GpibScannedKind::UnidentifiedListener,
                id_string: format!("Unidentified (STB 0x{spoll_stb:02X})"),
                firmware_or_rev: String::new(),
                temp_c: None,
                response_ms: spoll_ms,
            });
        }

        on_progress(pad, hi, found.as_ref());
        if let Some(h) = found {
            hits.push(h);
        }
    }

    hits
}
