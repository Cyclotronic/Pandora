//! Physics-based simulated semiconductor & passive DUT models for hardware-free
//! `VI-Tracer` verification in `Pandora - Characterization`.

use crate::smu::{SmuPointReading, SmuSourceMode};
use chrono::Utc;
use serde::{Deserialize, Serialize};

/// Selectable simulated Device Under Test (DUT) for offline VI-Tracer verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SimDutProfile {
    #[default]
    Diode1N4148,
    Zener5V1,
    Resistor1k,
    NpnBjt2N2222,
    NMosfet2N7000,
    NJfet2N5457,
    LowOhmShunt10mOhm,
}

impl SimDutProfile {
    pub const ALL: [Self; 7] = [
        Self::Diode1N4148,
        Self::Zener5V1,
        Self::Resistor1k,
        Self::NpnBjt2N2222,
        Self::NMosfet2N7000,
        Self::NJfet2N5457,
        Self::LowOhmShunt10mOhm,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Diode1N4148 => "1N4148 Silicon Switching Diode (2-Term)",
            Self::Zener5V1 => "1N4733A 5.1 V Zener Diode (2-Term)",
            Self::Resistor1k => "1.000 kΩ Precision Foil Resistor (2-Term)",
            Self::NpnBjt2N2222 => "2N2222A NPN BJT (3-Term, hFE ≈ 160)",
            Self::NMosfet2N7000 => "2N7000 N-Ch MOSFET (3-Term, Vth ≈ 1.8 V)",
            Self::NJfet2N5457 => "2N5457 N-Ch JFET (3-Term, Idss ≈ 4.5 mA)",
            Self::LowOhmShunt10mOhm => "10.00 mΩ Precision Current Shunt (Delta-Mode Low-R)",
        }
    }
}

/// Evaluates a deterministic physics-based operating point `(V_meas, I_meas, compliance_hit)`
/// with compliance clamping (`V-Limit` / `I-Limit`) and small deterministic SMU noise.
pub fn evaluate_sim_dut(
    dut: SimDutProfile,
    source_mode: SmuSourceMode,
    primary_level: f64,
    compliance_limit: f64,
    step_value: f64,
    sample_seed: usize,
) -> SmuPointReading {
    let limit = compliance_limit.abs().max(1e-12);
    // Tiny deterministic pseudo-noise (~0.02% or few nA floor) for realistic plots
    let jitter = (((sample_seed.wrapping_mul(2654435761) >> 16) & 0xFF) as f64 / 255.0 - 0.5) * 2.0;

    let (v_meas, i_meas, comp_hit) = match source_mode {
        SmuSourceMode::Voltage => {
            let v_set = primary_level;
            let raw_i = compute_dut_current(dut, v_set, step_value);
            if raw_i.abs() >= limit {
                let clamped_i = raw_i.signum() * limit;
                // Under current compliance, terminal voltage folds back to the DUT voltage at `clamped_i`.
                let folded_v = invert_dut_voltage(dut, clamped_i, step_value, v_set);
                (folded_v, clamped_i, true)
            } else {
                let noise_i = jitter * (raw_i.abs() * 2e-4 + 2e-9);
                (v_set + jitter * 1e-5, raw_i + noise_i, false)
            }
        }
        SmuSourceMode::Current => {
            let i_set = primary_level;
            let raw_v = invert_dut_voltage(dut, i_set, step_value, limit);
            if raw_v.abs() >= limit {
                let clamped_v = raw_v.signum() * limit;
                let actual_i = compute_dut_current(dut, clamped_v, step_value);
                (clamped_v, actual_i, true)
            } else {
                (
                    raw_v + jitter * 2e-5,
                    i_set + jitter * (i_set.abs() * 2e-4 + 1e-9),
                    false,
                )
            }
        }
    };

    SmuPointReading {
        timestamp: Utc::now(),
        channel_id: 1,
        v_forced: if source_mode == SmuSourceMode::Voltage {
            primary_level
        } else {
            v_meas
        },
        i_forced: if source_mode == SmuSourceMode::Current {
            primary_level
        } else {
            i_meas
        },
        v_measured: v_meas,
        i_measured: i_meas,
        compliance_hit: comp_hit,
        power_w: v_meas * i_meas,
    }
}

fn compute_dut_current(dut: SimDutProfile, v: f64, step_val: f64) -> f64 {
    match dut {
        SimDutProfile::Diode1N4148 => {
            // Shockley equation with series resistance Rs = 1.8 ohm, n = 1.75, Is = 2.5 nA
            let is = 2.5e-9;
            let n_vt = 1.75 * 0.02585;
            if v >= 0.0 {
                // Solve I = Is*(exp((V - I*Rs)/(n*Vt)) - 1) via few Newton steps
                let mut i = (is * ((v / n_vt).min(30.0).exp() - 1.0)).min(2.0);
                let rs = 1.8;
                for _ in 0..12 {
                    let vj = (v - i * rs).clamp(-5.0, 1.4);
                    let exp_term = (vj / n_vt).min(30.0).exp();
                    let f = i - is * (exp_term - 1.0);
                    let df = 1.0 + (is * rs / n_vt) * exp_term;
                    i = (i - f / df).clamp(0.0, 5.0);
                }
                i + v / 50e6
            } else {
                // Reverse leakage
                -is + v / 50e6
            }
        }
        SimDutProfile::Zener5V1 => {
            let is = 4.0e-9;
            let n_vt = 1.8 * 0.02585;
            if v >= 0.0 {
                let mut i = (is * ((v / n_vt).min(28.0).exp() - 1.0)).min(1.0);
                let rs = 1.2;
                for _ in 0..10 {
                    let vj = (v - i * rs).clamp(-2.0, 1.3);
                    let exp_term = (vj / n_vt).min(28.0).exp();
                    let f = i - is * (exp_term - 1.0);
                    let df = 1.0 + (is * rs / n_vt) * exp_term;
                    i = (i - f / df).clamp(0.0, 2.0);
                }
                i
            } else {
                // Reverse Zener breakdown around -5.10 V with Zz ≈ 7 ohm
                let vz = 5.10;
                let v_rev = -v;
                let knee = 1e-6 * (((v_rev - (vz - 0.35)) / 0.045).clamp(-40.0, 25.0).exp());
                let linear_bd = if v_rev > vz { (v_rev - vz) / 7.0 } else { 0.0 };
                -(is + v_rev / 10e6 + knee.min(0.05) + linear_bd)
            }
        }
        SimDutProfile::Resistor1k => v / 1000.0,
        SimDutProfile::LowOhmShunt10mOhm => v / 0.010,
        SimDutProfile::NpnBjt2N2222 => {
            // Ic(Vce, Ib): hFE = 160, Early voltage VA = 85 V, Vce_sat knee ~ 0.12 V
            let ib = step_val.max(0.0);
            if v <= 0.0 {
                return v * 1e-6;
            }
            let hfe = 160.0;
            let va = 85.0;
            let sat_factor = 1.0 - (-v / 0.09).exp();
            ib * hfe * sat_factor * (1.0 + v / va) + v * 1e-7
        }
        SimDutProfile::NMosfet2N7000 => {
            // Id(Vds, Vgs): Vth = 1.80 V, kn = 0.045 A/V^2, lambda = 0.025 V^-1
            let vgs = step_val;
            let vth = 1.80;
            let kn = 0.045;
            let lambda = 0.025;
            if v <= 0.0 {
                return v * 1e-7;
            }
            let vov = vgs - vth;
            if vov <= 0.0 {
                // Subthreshold leakage
                1e-9 * ((vov / 0.08).clamp(-40.0, 0.0).exp()) * (1.0 - (-v / 0.05).exp())
            } else if v < vov {
                kn * (vov * v - 0.5 * v * v) * (1.0 + lambda * v)
            } else {
                0.5 * kn * vov * vov * (1.0 + lambda * v)
            }
        }
        SimDutProfile::NJfet2N5457 => {
            // Id(Vds, Vgs): Idss = 4.5 mA, Vp = -2.5 V, lambda = 0.02
            let vgs = step_val;
            let idss = 4.5e-3;
            let vp = -2.5;
            let lambda = 0.02;
            if v <= 0.0 || vgs <= vp {
                return v * 1e-8;
            }
            let vov = vgs - vp; // > 0
            let sat_i = idss * (1.0 - vgs / vp).powi(2);
            if v < vov {
                sat_i * (2.0 * (v / vov) - (v / vov).powi(2)) * (1.0 + lambda * v)
            } else {
                sat_i * (1.0 + lambda * v)
            }
        }
    }
}

fn invert_dut_voltage(dut: SimDutProfile, target_i: f64, step_val: f64, v_hint: f64) -> f64 {
    // Simple monotonic bisection between -20 V and +20 V (or hint bounds)
    let mut lo = v_hint.min(-20.0).min(-v_hint.abs() - 1.0);
    let mut hi = v_hint.max(20.0).max(v_hint.abs() + 1.0);
    for _ in 0..32 {
        let mid = 0.5 * (lo + hi);
        let i_mid = compute_dut_current(dut, mid, step_val);
        if i_mid < target_i {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Evaluates a simulated external nanovoltmeter reading for Delta-Mode low-resistance sweeps,
/// including a realistic thermoelectric EMF offset (+18 µV) and linear drift (+0.4 µV/step)
/// so 3-point alternating `+I / -I / +I` delta cancellation can be verified offline.
pub fn evaluate_sim_delta_voltage(
    dut: SimDutProfile,
    current_a: f64,
    sub_step_idx: usize,
    sample_seed: usize,
) -> f64 {
    let r_ohm = match dut {
        SimDutProfile::LowOhmShunt10mOhm => 0.010,
        SimDutProfile::Resistor1k => 1000.0,
        _ => 0.100,
    };
    let thermal_emf_v = 18.0e-6 + 0.4e-6 * (sub_step_idx as f64);
    let jitter = (((sample_seed.wrapping_mul(2654435761) >> 16) & 0xFF) as f64 / 255.0 - 0.5) * 2.0;
    let noise_v = jitter * 5.0e-9; // ~5 nV peak-to-peak nanovoltmeter noise
    current_a * r_ohm + thermal_emf_v + noise_v
}
