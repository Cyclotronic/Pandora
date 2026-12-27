//! Interactive schema-driven configuration form widget for `pandora-tui`.
//!
//! Enables full bench, instrument, endpoint, sweep/campaign, and web-server configuration
//! directly from `--tui` across all Pandora applications without requiring a desktop GUI.

use crate::theme::TuiPalette;
use crate::widgets::truncate_chars;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

/// Value and interaction kind for a single configuration form entry.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigFieldKind {
    /// Non-interactive section divider.
    Section,
    /// Boolean ON/OFF toggle (`Space`, `Enter`, `Left`, `Right`).
    Toggle(bool),
    /// Enumerated option selector (`Left`/`Right`/`Space`/`Enter` cycles options).
    Choice {
        selected: usize,
        options: Vec<String>,
    },
    /// Free-form text value (`Enter` starts inline edit, `Enter` commits, `Esc` cancels).
    Text(String),
    /// Bounded numeric value (`Left`/`Right` steps, `Enter` starts inline numeric edit).
    Number {
        value: f64,
        unit: String,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
    },
    /// Executable command button (`Enter` or `Space`).
    Action(String),
}

/// One row in the TUI configuration form.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigField {
    pub id: String,
    pub label: String,
    pub kind: ConfigFieldKind,
    pub hint: String,
}

impl ConfigField {
    pub fn section(title: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            label: title.into(),
            kind: ConfigFieldKind::Section,
            hint: String::new(),
        }
    }

    pub fn toggle(
        id: impl Into<String>,
        label: impl Into<String>,
        value: bool,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: ConfigFieldKind::Toggle(value),
            hint: hint.into(),
        }
    }

    pub fn choice(
        id: impl Into<String>,
        label: impl Into<String>,
        selected: usize,
        options: Vec<String>,
        hint: impl Into<String>,
    ) -> Self {
        let clamped = if options.is_empty() {
            0
        } else {
            selected.min(options.len() - 1)
        };
        Self {
            id: id.into(),
            label: label.into(),
            kind: ConfigFieldKind::Choice {
                selected: clamped,
                options,
            },
            hint: hint.into(),
        }
    }

    pub fn text(
        id: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: ConfigFieldKind::Text(value.into()),
            hint: hint.into(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn number(
        id: impl Into<String>,
        label: impl Into<String>,
        value: f64,
        unit: impl Into<String>,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: ConfigFieldKind::Number {
                value,
                unit: unit.into(),
                min,
                max,
                step,
                decimals,
            },
            hint: hint.into(),
        }
    }

    pub fn action(
        id: impl Into<String>,
        label: impl Into<String>,
        button_text: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: ConfigFieldKind::Action(button_text.into()),
            hint: hint.into(),
        }
    }

    pub fn is_selectable(&self) -> bool {
        !matches!(self.kind, ConfigFieldKind::Section)
    }
}

/// Mutation or command emitted by [`ConfigFormState::handle_key`].
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigFormEvent {
    Toggle {
        id: String,
        value: bool,
    },
    Choice {
        id: String,
        index: usize,
        value: String,
    },
    Text {
        id: String,
        value: String,
    },
    Number {
        id: String,
        value: f64,
    },
    Action {
        id: String,
    },
}

/// Mutable navigation and inline-editing state for the `5:Config` tab.
#[derive(Debug, Clone, Default)]
pub struct ConfigFormState {
    pub selected_idx: usize,
    pub scroll_offset: usize,
    pub editing: Option<String>,
    pub dirty: bool,
    pub status_msg: String,
}

impl ConfigFormState {
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    pub fn ensure_valid_selection(&mut self, fields: &[ConfigField]) {
        if fields.is_empty() {
            self.selected_idx = 0;
            return;
        }
        if self.selected_idx >= fields.len() || !fields[self.selected_idx].is_selectable() {
            if let Some(idx) = fields.iter().position(ConfigField::is_selectable) {
                self.selected_idx = idx;
            } else {
                self.selected_idx = 0;
            }
        }
    }

    pub fn select_prev(&mut self, fields: &[ConfigField]) {
        if fields.is_empty() {
            return;
        }
        self.ensure_valid_selection(fields);
        let mut idx = self.selected_idx;
        while idx > 0 {
            idx -= 1;
            if fields[idx].is_selectable() {
                self.selected_idx = idx;
                return;
            }
        }
    }

    pub fn select_next(&mut self, fields: &[ConfigField]) {
        if fields.is_empty() {
            return;
        }
        self.ensure_valid_selection(fields);
        let mut idx = self.selected_idx;
        while idx + 1 < fields.len() {
            idx += 1;
            if fields[idx].is_selectable() {
                self.selected_idx = idx;
                return;
            }
        }
    }

    pub fn page_up(&mut self, fields: &[ConfigField]) {
        for _ in 0..8 {
            self.select_prev(fields);
        }
    }

    pub fn page_down(&mut self, fields: &[ConfigField]) {
        for _ in 0..8 {
            self.select_next(fields);
        }
    }

    /// Processes a key event while the `5:Config` tab is active.
    ///
    /// Returns `(consumed, Option<ConfigFormEvent>)`. When `consumed` is `true`, the caller
    /// should not forward the key to the global shell keymap.
    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        fields: &[ConfigField],
    ) -> (bool, Option<ConfigFormEvent>) {
        if key.kind == KeyEventKind::Release {
            return (false, None);
        }
        self.ensure_valid_selection(fields);

        // Ctrl+E is always reserved for Emergency Standby even while inline-editing.
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('e') | KeyCode::Char('E'))
        {
            self.editing = None;
            return (false, None);
        }

        // Ctrl+S emits the standard save action when present.
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
        {
            self.editing = None;
            return (
                true,
                Some(ConfigFormEvent::Action {
                    id: "action.save".to_string(),
                }),
            );
        }

        // Inline text / numeric editing mode.
        if let Some(mut buf) = self.editing.take() {
            match key.code {
                KeyCode::Esc => {
                    self.status_msg = "Edit cancelled".to_string();
                    return (true, None);
                }
                KeyCode::Backspace => {
                    buf.pop();
                    self.editing = Some(buf);
                    return (true, None);
                }
                KeyCode::Enter => {
                    let Some(field) = fields.get(self.selected_idx) else {
                        return (true, None);
                    };
                    match &field.kind {
                        ConfigFieldKind::Text(_) => {
                            self.dirty = true;
                            self.status_msg = format!("Updated {}", field.label);
                            return (
                                true,
                                Some(ConfigFormEvent::Text {
                                    id: field.id.clone(),
                                    value: buf.trim().to_string(),
                                }),
                            );
                        }
                        ConfigFieldKind::Number { min, max, .. } => {
                            let trimmed = buf.trim();
                            match trimmed.parse::<f64>() {
                                Ok(v) if v.is_finite() => {
                                    let clamped = v.clamp(*min, *max);
                                    self.dirty = true;
                                    self.status_msg = format!("Updated {}", field.label);
                                    return (
                                        true,
                                        Some(ConfigFormEvent::Number {
                                            id: field.id.clone(),
                                            value: clamped,
                                        }),
                                    );
                                }
                                _ => {
                                    self.status_msg = format!(
                                        "Invalid number '{trimmed}' (expected {min}..={max})"
                                    );
                                    return (true, None);
                                }
                            }
                        }
                        _ => return (true, None),
                    }
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buf.push(c);
                    self.editing = Some(buf);
                    return (true, None);
                }
                _ => {
                    self.editing = Some(buf);
                    return (true, None);
                }
            }
        }

        // Normal Config tab navigation & field manipulation.
        let Some(field) = fields.get(self.selected_idx) else {
            return (false, None);
        };

        match key.code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                self.select_prev(fields);
                (true, None)
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                self.select_next(fields);
                (true, None)
            }
            KeyCode::PageUp => {
                self.page_up(fields);
                (true, None)
            }
            KeyCode::PageDown => {
                self.page_down(fields);
                (true, None)
            }
            KeyCode::Left => match &field.kind {
                ConfigFieldKind::Toggle(v) => {
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Toggle {
                            id: field.id.clone(),
                            value: !*v,
                        }),
                    )
                }
                ConfigFieldKind::Choice { selected, options } if !options.is_empty() => {
                    let next = if *selected == 0 {
                        options.len() - 1
                    } else {
                        *selected - 1
                    };
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Choice {
                            id: field.id.clone(),
                            index: next,
                            value: options[next].clone(),
                        }),
                    )
                }
                ConfigFieldKind::Number {
                    value,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let next = (*value - *step).clamp(*min, *max);
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Number {
                            id: field.id.clone(),
                            value: next,
                        }),
                    )
                }
                _ => (true, None),
            },
            KeyCode::Right | KeyCode::Char(' ') => match &field.kind {
                ConfigFieldKind::Toggle(v) => {
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Toggle {
                            id: field.id.clone(),
                            value: !*v,
                        }),
                    )
                }
                ConfigFieldKind::Choice { selected, options } if !options.is_empty() => {
                    let next = (*selected + 1) % options.len();
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Choice {
                            id: field.id.clone(),
                            index: next,
                            value: options[next].clone(),
                        }),
                    )
                }
                ConfigFieldKind::Number {
                    value,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let next = (*value + *step).clamp(*min, *max);
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Number {
                            id: field.id.clone(),
                            value: next,
                        }),
                    )
                }
                ConfigFieldKind::Action(_) => (
                    true,
                    Some(ConfigFormEvent::Action {
                        id: field.id.clone(),
                    }),
                ),
                _ => (true, None),
            },
            KeyCode::Enter => match &field.kind {
                ConfigFieldKind::Toggle(v) => {
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Toggle {
                            id: field.id.clone(),
                            value: !*v,
                        }),
                    )
                }
                ConfigFieldKind::Choice { selected, options } if !options.is_empty() => {
                    let next = (*selected + 1) % options.len();
                    self.dirty = true;
                    (
                        true,
                        Some(ConfigFormEvent::Choice {
                            id: field.id.clone(),
                            index: next,
                            value: options[next].clone(),
                        }),
                    )
                }
                ConfigFieldKind::Text(s) => {
                    self.editing = Some(s.clone());
                    self.status_msg = format!("Editing {} (Enter=commit, Esc=cancel)", field.label);
                    (true, None)
                }
                ConfigFieldKind::Number {
                    value, decimals, ..
                } => {
                    self.editing = Some(format!("{value:.prec$}", prec = *decimals));
                    self.status_msg = format!("Editing {} (Enter=commit, Esc=cancel)", field.label);
                    (true, None)
                }
                ConfigFieldKind::Action(_) => (
                    true,
                    Some(ConfigFormEvent::Action {
                        id: field.id.clone(),
                    }),
                ),
                ConfigFieldKind::Choice { .. } | ConfigFieldKind::Section => (true, None),
            },
            _ => (false, None),
        }
    }
}

/// Renders the interactive `5:Config` workspace panel.
pub fn render_config_form(
    frame: &mut Frame<'_>,
    area: Rect,
    fields: &[ConfigField],
    state: &mut ConfigFormState,
    palette: TuiPalette,
) {
    if area.width < 4 || area.height < 4 {
        return;
    }

    let title = if state.dirty {
        " Configuration & Setup [UNSAVED — Ctrl+S to Save] "
    } else {
        " Configuration & Setup "
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(palette.active_border_style())
        .style(palette.panel_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if fields.is_empty() {
        frame.render_widget(
            Paragraph::new("No configurable settings exposed for this mode.")
                .style(palette.muted_style()),
            inner,
        );
        return;
    }

    state.ensure_valid_selection(fields);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(2), Constraint::Length(2)])
        .split(inner);

    let list_area = chunks[0];
    let help_area = chunks[1];
    let visible_rows = list_area.height as usize;

    if visible_rows > 0 {
        if state.selected_idx < state.scroll_offset {
            state.scroll_offset = state.selected_idx;
        } else if state.selected_idx >= state.scroll_offset + visible_rows {
            state.scroll_offset = state.selected_idx + 1 - visible_rows;
        }
    }

    let label_col_w = ((list_area.width as usize) * 42 / 100).clamp(16, 36);
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(visible_rows);

    for (idx, field) in fields
        .iter()
        .enumerate()
        .skip(state.scroll_offset)
        .take(visible_rows)
    {
        let is_selected = idx == state.selected_idx;
        match &field.kind {
            ConfigFieldKind::Section => {
                let hdr = format!("── {} ", field.label);
                let fill_len = (list_area.width as usize).saturating_sub(hdr.chars().count());
                let full = format!("{hdr}{}", "─".repeat(fill_len));
                lines.push(Line::from(Span::styled(
                    truncate_chars(&full, list_area.width as usize),
                    palette.reference_style().add_modifier(Modifier::BOLD),
                )));
            }
            kind => {
                let prefix = if is_selected { "▶ " } else { "  " };
                let label_txt = format!(
                    "{prefix}{:<width$}",
                    truncate_chars(&field.label, label_col_w.saturating_sub(2)),
                    width = label_col_w.saturating_sub(2)
                );
                let val_txt = if is_selected && state.editing.is_some() {
                    format!("[ {}_ ]", state.editing.as_deref().unwrap_or(""))
                } else {
                    match kind {
                        ConfigFieldKind::Toggle(v) => {
                            if *v {
                                "[ ON  ]".to_string()
                            } else {
                                "[ OFF ]".to_string()
                            }
                        }
                        ConfigFieldKind::Choice { selected, options } => {
                            let cur = options.get(*selected).map(String::as_str).unwrap_or("—");
                            format!("◀ {cur} ▶")
                        }
                        ConfigFieldKind::Text(s) => {
                            if s.is_empty() {
                                "(empty)".to_string()
                            } else {
                                s.clone()
                            }
                        }
                        ConfigFieldKind::Number {
                            value,
                            unit,
                            decimals,
                            ..
                        } => {
                            if unit.is_empty() {
                                format!("{value:.prec$}", prec = *decimals)
                            } else {
                                format!("{value:.prec$} {unit}", prec = *decimals)
                            }
                        }
                        ConfigFieldKind::Action(btn) => format!("[ {btn} ]"),
                        ConfigFieldKind::Section => String::new(),
                    }
                };

                let row_style = if is_selected {
                    palette.tab_active_style()
                } else {
                    palette.panel_style()
                };
                let val_style = if is_selected {
                    palette.tab_active_style().add_modifier(Modifier::BOLD)
                } else if matches!(kind, ConfigFieldKind::Action(_)) {
                    palette.source_style().add_modifier(Modifier::BOLD)
                } else if matches!(kind, ConfigFieldKind::Toggle(true)) {
                    palette.reference_style()
                } else {
                    palette.panel_style()
                };

                let avail_val = (list_area.width as usize).saturating_sub(label_col_w + 1);
                lines.push(Line::from(vec![
                    Span::styled(label_txt, row_style),
                    Span::styled(" ", row_style),
                    Span::styled(truncate_chars(&val_txt, avail_val), val_style),
                ]));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), list_area);

    let selected_hint = fields
        .get(state.selected_idx)
        .map(|f| f.hint.as_str())
        .unwrap_or("");
    let controls = if state.is_editing() {
        "[Type] Edit value  [Enter] Commit  [Esc] Cancel  [Ctrl+E] Emergency STBY"
    } else {
        "[Up/Dn] Select  [Left/Right/Space] Change  [Enter] Edit/Run  [Ctrl+S] Save"
    };
    let hint_line = if !state.status_msg.is_empty() {
        format!("{} | {}", state.status_msg, selected_hint)
    } else {
        selected_hint.to_string()
    };
    let help_lines = vec![
        Line::from(Span::styled(
            truncate_chars(&hint_line, help_area.width as usize),
            palette.source_style(),
        )),
        Line::from(Span::styled(
            truncate_chars(controls, help_area.width as usize),
            palette.muted_style(),
        )),
    ];
    frame.render_widget(Paragraph::new(help_lines), help_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::render_to_test_buffer;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn config_form_navigates_skips_sections_and_edits_all_field_kinds() {
        let fields = vec![
            ConfigField::section("Bench"),
            ConfigField::toggle("sim", "Simulation Mode", false, "Use simulator"),
            ConfigField::choice(
                "model",
                "Calibrator Model",
                0,
                vec!["5700A".into(), "5720A".into(), "4808".into()],
                "Select model",
            ),
            ConfigField::text("host", "Host", "192.0.2.10", "IP address"),
            ConfigField::number("nplc", "NPLC", 10.0, "PLC", 1.0, 100.0, 5.0, 1, "Aperture"),
            ConfigField::action("action.save", "Persist", "Save Config", "Write JSON"),
        ];
        let mut st = ConfigFormState::default();
        st.ensure_valid_selection(&fields);
        assert_eq!(st.selected_idx, 1);

        // Toggle
        let (consumed, ev) = st.handle_key(key(KeyCode::Char(' ')), &fields);
        assert!(consumed);
        assert_eq!(
            ev,
            Some(ConfigFormEvent::Toggle {
                id: "sim".into(),
                value: true
            })
        );

        // Choice
        st.handle_key(key(KeyCode::Down), &fields);
        assert_eq!(st.selected_idx, 2);
        let (_, ev) = st.handle_key(key(KeyCode::Right), &fields);
        assert_eq!(
            ev,
            Some(ConfigFormEvent::Choice {
                id: "model".into(),
                index: 1,
                value: "5720A".into()
            })
        );

        // Text inline edit
        st.handle_key(key(KeyCode::Down), &fields);
        assert_eq!(st.selected_idx, 3);
        let (consumed, ev) = st.handle_key(key(KeyCode::Enter), &fields);
        assert!(consumed && ev.is_none() && st.is_editing());
        st.handle_key(key(KeyCode::Backspace), &fields);
        st.handle_key(key(KeyCode::Char('9')), &fields);
        let (_, ev) = st.handle_key(key(KeyCode::Enter), &fields);
        assert_eq!(
            ev,
            Some(ConfigFormEvent::Text {
                id: "host".into(),
                value: "192.0.2.19".into()
            })
        );
        assert!(!st.is_editing());

        // Number step & render
        st.handle_key(key(KeyCode::Down), &fields);
        let (_, ev) = st.handle_key(key(KeyCode::Right), &fields);
        assert_eq!(
            ev,
            Some(ConfigFormEvent::Number {
                id: "nplc".into(),
                value: 15.0
            })
        );

        let buf = render_to_test_buffer(100, 20, |f| {
            render_config_form(f, f.area(), &fields, &mut st, TuiPalette::METRIC_DARK);
        });
        let mut txt = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                txt.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(txt.contains("Configuration & Setup"));
        assert!(txt.contains("Calibrator Model"));
    }
}
