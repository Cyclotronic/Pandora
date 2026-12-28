//! Fluke 5790A identification and error-queue handling.

use super::{Fluke5790ADriver, Fluke5790AError, Fluke5790ALiveState};
use crate::HardwareStateCertainty;
use chrono::Utc;
use std::time::Duration;

impl Fluke5790ADriver {
    pub fn identify(&mut self) -> Result<Fluke5790ALiveState, Fluke5790AError> {
        let is_sim = self.is_simulated_endpoint();
        let _ = self.link.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.io_timeout.max(Duration::from_secs(4));
        // `*IDN?` and `*OPT?` return Indefinite ASCII (`IAD`) and MUST each be sent as the sole query in a message.
        let idn = self.link.query("*IDN?", t)?;
        let mut parts = idn.split(',');
        let _mfg = parts.next().unwrap_or("").trim();
        let model = parts.next().unwrap_or("5790A").trim();
        let serial = parts.next().unwrap_or("").trim();
        let fw_field_4 = parts.next().unwrap_or("").trim();
        let fw_field_5 = parts.next().unwrap_or("").trim();
        let (fw1, fw2) = if fw_field_5.is_empty() {
            if let Some((m, ig)) = fw_field_4.split_once('+') {
                (m.trim(), ig.trim())
            } else {
                (fw_field_4, "")
            }
        } else {
            (fw_field_4, fw_field_5)
        };

        let opt = self.link.query("*OPT?", t).unwrap_or_default();
        let opt_upper = opt.to_ascii_uppercase();
        // 5790A reports `WBND`; 5790B wideband options report `WBEX` or `WBAF` (5790B p. 6-21).
        let has_wbnd =
            opt_upper.contains("WBND") || opt_upper.contains("WBEX") || opt_upper.contains("WBAF");

        self.link.write("*CLS; EXTRIG ON", t)?;

        let mut active_inp = "INPUT2".to_string();
        if let Ok(inp) = self.link.query("INPUT?", t) {
            let trimmed = inp.trim();
            if !trimmed.is_empty() {
                active_inp = trimmed.to_string();
            }
        }
        // Protect the 5790A/5790B thermal element on connect: ensure a 1000 V-capable input
        // (`INPUT1` or `INPUT2`) is selected if currently on `SHUNT`, `WBND`, `AUX` (5790B),
        // or any other non-1000 V input, and lock onto `RANGE 1000` before any source is energized.
        if !active_inp.eq_ignore_ascii_case("INPUT1") && !active_inp.eq_ignore_ascii_case("INPUT2")
        {
            let _ = self.link.write("INPUT INPUT2; RANGE 1.000000E+03 V", t);
            active_inp = "INPUT2".to_string();
        } else {
            let _ = self.link.write("RANGE 1.000000E+03 V", t);
        }

        let isr = self
            .link
            .query("ISR?", t)
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .unwrap_or(0);

        let mut st = Fluke5790ALiveState {
            state_certainty: HardwareStateCertainty::Verified,
            updated_at: Utc::now(),
            model: if model.is_empty() {
                "5790A".to_string()
            } else {
                model.to_string()
            },
            serial: serial.to_string(),
            main_fw: fw1.to_string(),
            inguard_fw: fw2.to_string(),
            has_wbnd,
            active_input: active_inp,
            active_range_v: 1000.0,
            range_locked: true,
            ext_guard: false,
            filter_mode: "MEDIUM".to_string(),
            hires: false,
            extrig: true,
            isr,
            latest_volts: 0.0,
            latest_freq_hz: 0.0,
            status_code: 0,
            live_uncert_ppm: None,
        };

        if let Ok(rng) = self.link.query("RANGE?", t) {
            let fields: Vec<&str> = rng.split(',').map(str::trim).collect();
            if let Some(first) = fields.first().and_then(|v| v.parse::<f64>().ok()) {
                st.active_range_v = first;
            }
            if let Some(last) = fields.last().and_then(|v| v.parse::<i32>().ok()) {
                st.range_locked = last == 0;
            }
        }
        if let Ok(eg) = self.link.query("EXTGUARD?", t) {
            st.ext_guard = eg.trim() == "1" || eg.trim().eq_ignore_ascii_case("ON");
        }
        if let Ok(df) = self.link.query("DFILT?", t) {
            if let Some(mode) = df.split(',').next() {
                let m = mode.trim();
                if !m.is_empty() {
                    st.filter_mode = m.to_string();
                }
            }
        }

        if let Ok(hr) = self.link.query("HIRES?", t) {
            st.hires = hr.trim() == "1" || hr.trim().eq_ignore_ascii_case("ON");
        }

        self.live_state = Some(st.clone());
        Ok(st)
    }

    /// Drains the Fluke 5790A 16-entry FIFO error queue (`ERR?` removes 1 entry per call)
    /// until `0,"No Error"`, returning all collected non-zero `(code, message)` entries.
    pub fn drain_errors(&mut self) -> Result<Vec<(u16, String)>, Fluke5790AError> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let mut faults = Vec::new();
        for _ in 0..16 {
            let e = self.link.query("ERR?", t)?;
            let trimmed = e.trim();
            if trimmed.starts_with("0,") || trimmed == "0" {
                break;
            }
            let mut parts = trimmed.splitn(2, ',');
            let code = parts
                .next()
                .unwrap_or("0")
                .trim()
                .parse::<u16>()
                .unwrap_or(0);
            let msg = parts
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .to_string();
            if code != 0 {
                faults.push((code, msg));
            }
        }
        Ok(faults)
    }

    /// Drains the entire 16-entry FIFO error queue and returns the first fatal fault if any occurred.
    pub fn check_errors(&mut self) -> Result<(), Fluke5790AError> {
        let faults = self.drain_errors()?;
        if let Some((code, msg)) = faults.into_iter().next() {
            return Err(Fluke5790AError::Fault { code, msg });
        }
        Ok(())
    }
}
