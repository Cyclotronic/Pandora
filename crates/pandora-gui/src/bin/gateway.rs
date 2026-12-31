#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    pandora_gui::gateway::run_gateway_entrypoint()
}
