//! Keithley 237 read-only diagnostics, status polling, and safe self-test command builders.
//!
//! Note: Calibration writes (`C<step>[,<value>]X`) are intentionally omitted and blocked
//! by the transport safety gate in `WriteGateMode::SmuCharacterization`.

/// Returns the non-destructive read-only status queries for a Keithley 237 bench health check.
pub fn build_diagnostic_queries() -> Vec<&'static str> {
    vec![
        "U0X", // Model number and firmware revision (e.g. 237A10)
        "U1X", // Error status word (ERS...) including Interlock Open bit
        "U3X", // Machine status word (MST...)
        "U4X", // Measurement parameters
        "U5X", // Compliance value (ICP / VCP)
        "U9X", // Warning status word (WRS...)
    ]
}

/// Returns the factory-default restore command (`J0X`).
pub const fn build_factory_defaults_command() -> &'static str {
    "J0X"
}

/// Returns the non-destructive self-test commands (`J1X` memory test, `J2X` display test).
pub fn build_self_test_commands() -> Vec<&'static str> {
    vec!["J1X", "J2X"]
}
