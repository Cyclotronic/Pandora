#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    cal5700_gui::characterization::run_characterization_entrypoint()
}
