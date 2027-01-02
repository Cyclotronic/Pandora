pub mod ac_flatness;
pub mod block_diagram;
pub mod cal72_analyzer_ui;
pub mod cal72_monitor;
pub mod cal_deep_analyzer_ui;
pub mod cal_specs;
pub mod calcheck_service;
pub mod config_modal;
pub mod connection;
pub mod datalogger_3458a;
pub mod dcc_bridge;
pub mod export_data;
pub mod gpib_monitor;
pub mod header;
pub mod help_reference;
pub mod lab_config;
pub mod modals;
pub mod options_drawer;
pub mod plots;
pub mod results;
pub mod sequencer;
pub mod service_3458a;
pub mod service_panel;
pub mod stage;
pub mod vault;

/// Steps an index-based selector (`ComboBox`, segmented toggle, etc.) up or down when the user
/// scrolls the mouse wheel while hovering over `rect` (ignoring Ctrl/Cmd+Wheel UI zoom gestures).
/// Consumes the vertical scroll delta so parent scroll areas do not simultaneously scroll.
pub fn wheel_step_index(
    ui: &egui::Ui,
    rect: egui::Rect,
    current: usize,
    len: usize,
) -> Option<usize> {
    if len <= 1 || !ui.rect_contains_pointer(rect) {
        return None;
    }
    let mut step: i32 = 0;
    ui.ctx().input_mut(|i| {
        if i.modifiers.ctrl || i.modifiers.command {
            return;
        }
        let dy = if i.raw_scroll_delta.y.abs() > 0.1 {
            i.raw_scroll_delta.y
        } else {
            i.smooth_scroll_delta.y
        };
        if dy > 0.1 {
            step = -1;
            i.raw_scroll_delta.y = 0.0;
            i.smooth_scroll_delta.y = 0.0;
        } else if dy < -0.1 {
            step = 1;
            i.raw_scroll_delta.y = 0.0;
            i.smooth_scroll_delta.y = 0.0;
        }
    });
    if step == 0 {
        return None;
    }
    let next = if step < 0 {
        current.saturating_sub(1)
    } else {
        (current + 1).min(len - 1)
    };
    (next != current).then_some(next)
}
