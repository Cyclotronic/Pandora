#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    pandora_gui::run_binary_entrypoint(pandora_gui::AppFlavor::Calibration)
}
