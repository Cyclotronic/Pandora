#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    cal5700_gui::run_binary_entrypoint(cal5700_gui::AppFlavor::Study3458a)
}
