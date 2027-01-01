//! Keithley Model 237 High-Voltage Source-Measure Unit (`236 / 237 / 238` family)
//! native IEEE-488.1 Device-Dependent Command (DDC) driver library.
//!
//! All commands strictly follow the OEM IEEE-488 DDC dialect (terminated by `X`):
//! - Identification: `U0X`
//! - Standby / Operate: `N0X` / `N1X`
//! - Local / Remote Kelvin Sense: `O0X` / `O1X`
//! - Source & Function: `F0,0X` (DC V-source / I-measure), `F1,0X` (DC I-source / V-measure),
//!   `F0,1X` / `F1,1X` (Sweep modes)
//! - 1100 V Range Control: `V0X` (disable, max 110 V) / `V1X` (enable 1100 V range, max 10 mA)
//! - Compliance & Range: `L<level>,<range>X`
//! - Bias Level & Delay: `B<level>,<range>,<delay_ms>X`
//! - Output Format: `G5,0,0X` (Source + Measure ASCII with `N`/`O` compliance prefix)
//! - Immediate Trigger: `H0X`

pub mod capabilities;
pub mod operations;
pub mod protocol;
pub mod service;
#[cfg(test)]
mod tests;

pub use capabilities::{default_channel_spec, envelope, validate_k237_soa};
pub use operations::{
    build_dc_step_commands, build_linear_sweep_commands, build_log_sweep_commands,
};
pub use protocol::{
    parse_g5_reading, parse_u0_idn, parse_u1_error_status, IntegrationTime, K237Reading,
};
pub use service::{
    build_diagnostic_queries, build_factory_defaults_command, build_self_test_commands,
};
