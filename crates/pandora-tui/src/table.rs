//! Virtualized data table widget consuming `pandora_datavisualization::Cell`.
//!
//! Only the rows inside `[vertical_offset .. vertical_offset + viewport_rows]` and visible columns
//! starting from `horizontal_offset` are formatted and handed to `ratatui::widgets::Table`, so
//! rendering stays `O(viewport_rows)` even on 100,000+ row sessions.

use crate::theme::TuiPalette;
use crate::widgets::{cell_style, truncate_chars};
use pandora_datavisualization::Cell;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, Borders, Cell as RatatuiCell, Paragraph, Row, Table};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Scroll, selection, and viewport state for [`render_virtual_table`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuiTableState {
    pub selected_row: Option<usize>,
    pub vertical_offset: usize,
    pub horizontal_offset: usize,
    pub row_count: usize,
    pub col_count: usize,
    pub viewport_rows: usize,
}

impl TuiTableState {
    pub fn new(row_count: usize, col_count: usize) -> Self {
        Self {
            selected_row: if row_count > 0 { Some(0) } else { None },
            vertical_offset: 0,
            horizontal_offset: 0,
            row_count,
            col_count,
            viewport_rows: 10,
        }
    }

    /// Synchronizes row/column/viewport bounds and clamps offsets safely.
    pub fn set_dimensions(&mut self, row_count: usize, col_count: usize, viewport_rows: usize) {
        self.row_count = row_count;
        self.col_count = col_count;
        self.viewport_rows = viewport_rows.max(1);

        if row_count == 0 {
            self.selected_row = None;
            self.vertical_offset = 0;
        } else {
            let sel = self.selected_row.unwrap_or(0).min(row_count - 1);
            self.selected_row = Some(sel);
            let max_v = row_count.saturating_sub(self.viewport_rows);
            if self.vertical_offset > max_v {
                self.vertical_offset = max_v;
            }
            self.ensure_selected_visible();
        }

        if col_count == 0 {
            self.horizontal_offset = 0;
        } else if self.horizontal_offset >= col_count {
            self.horizontal_offset = col_count - 1;
        }
    }

    pub fn ensure_selected_visible(&mut self) {
        let Some(sel) = self.selected_row else {
            self.vertical_offset = 0;
            return;
        };
        let vp = self.viewport_rows.max(1);
        if sel < self.vertical_offset {
            self.vertical_offset = sel;
        } else if sel >= self.vertical_offset + vp {
            self.vertical_offset = sel + 1 - vp;
        }
    }

    pub fn select_next(&mut self) {
        if self.row_count == 0 {
            self.selected_row = None;
            return;
        }
        let cur = self.selected_row.unwrap_or(0);
        self.selected_row = Some((cur + 1).min(self.row_count - 1));
        self.ensure_selected_visible();
    }

    pub fn select_prev(&mut self) {
        if self.row_count == 0 {
            self.selected_row = None;
            return;
        }
        let cur = self.selected_row.unwrap_or(0);
        self.selected_row = Some(cur.saturating_sub(1));
        self.ensure_selected_visible();
    }

    pub fn page_down(&mut self, page_size: usize) {
        if self.row_count == 0 {
            self.selected_row = None;
            return;
        }
        let step = if page_size == 0 {
            self.viewport_rows.max(1)
        } else {
            page_size
        };
        let cur = self.selected_row.unwrap_or(0);
        self.selected_row = Some((cur + step).min(self.row_count - 1));
        self.ensure_selected_visible();
    }

    pub fn page_up(&mut self, page_size: usize) {
        if self.row_count == 0 {
            self.selected_row = None;
            return;
        }
        let step = if page_size == 0 {
            self.viewport_rows.max(1)
        } else {
            page_size
        };
        let cur = self.selected_row.unwrap_or(0);
        self.selected_row = Some(cur.saturating_sub(step));
        self.ensure_selected_visible();
    }

    pub fn home(&mut self) {
        if self.row_count == 0 {
            self.selected_row = None;
            self.vertical_offset = 0;
        } else {
            self.selected_row = Some(0);
            self.vertical_offset = 0;
        }
    }

    pub fn end(&mut self) {
        if self.row_count == 0 {
            self.selected_row = None;
            self.vertical_offset = 0;
        } else {
            self.selected_row = Some(self.row_count - 1);
            self.ensure_selected_visible();
        }
    }

    pub fn scroll_left(&mut self) {
        self.horizontal_offset = self.horizontal_offset.saturating_sub(1);
    }

    pub fn scroll_right(&mut self) {
        if self.col_count > 1 {
            self.horizontal_offset = (self.horizontal_offset + 1).min(self.col_count - 1);
        }
    }
}

/// Column definition for [`TuiTableModel`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuiTableColumn {
    pub title: String,
    pub width: u16,
}

impl TuiTableColumn {
    pub fn new(title: impl Into<String>, width: u16) -> Self {
        Self {
            title: title.into(),
            width: width.max(4),
        }
    }
}

/// Renderer-independent table data model backed by [`pandora_datavisualization::Cell`].
#[derive(Debug, Clone, Default)]
pub struct TuiTableModel {
    pub title: String,
    pub columns: Vec<TuiTableColumn>,
    pub rows: Vec<Vec<Cell>>,
}

impl TuiTableModel {
    pub fn new(
        title: impl Into<String>,
        columns: Vec<TuiTableColumn>,
        rows: Vec<Vec<Cell>>,
    ) -> Self {
        Self {
            title: title.into(),
            columns,
            rows,
        }
    }
}

/// Renders a virtualized `ratatui::widgets::Table` for `model`, strictly bounding work to the
/// visible viewport rows and horizontally visible columns.
pub fn render_virtual_table(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &TuiTableModel,
    state: &mut TuiTableState,
    palette: TuiPalette,
) {
    if area.width < 6 || area.height < 3 {
        return;
    }

    // Reserve 2 rows for top/bottom borders and 1 row for the sticky table header.
    let inner_h = area.height.saturating_sub(2) as usize;
    let viewport_rows = inner_h.saturating_sub(1).max(1);
    state.set_dimensions(model.rows.len(), model.columns.len(), viewport_rows);

    let sel_label = state
        .selected_row
        .map(|r| format!("{}/{}", r + 1, model.rows.len()))
        .unwrap_or_else(|| "0/0".to_string());
    let col_suffix = if state.horizontal_offset > 0 {
        format!(" col+{}", state.horizontal_offset)
    } else {
        String::new()
    };
    let title = format!(" {} ({}{}) ", model.title, sel_label, col_suffix);

    let block = Block::default()
        .title(truncate_chars(
            &title,
            area.width.saturating_sub(2) as usize,
        ))
        .borders(Borders::ALL)
        .border_style(palette.border_style())
        .style(palette.panel_style());

    if model.columns.is_empty() || model.rows.is_empty() {
        let msg = if model.columns.is_empty() {
            "No columns configured"
        } else {
            "No measurement rows yet"
        };
        let p = Paragraph::new(truncate_chars(msg, area.width.saturating_sub(2) as usize))
            .style(palette.muted_style())
            .block(block);
        frame.render_widget(p, area);
        return;
    }

    // Determine visible columns starting at horizontal_offset that fit in inner_w.
    let inner_w = area.width.saturating_sub(2);
    let mut visible_cols: Vec<(usize, u16)> = Vec::new();
    let mut used_w: u16 = 0;
    for (col_idx, col) in model
        .columns
        .iter()
        .enumerate()
        .skip(state.horizontal_offset)
    {
        let desired = col.width;
        let sep = u16::from(!visible_cols.is_empty());
        if used_w + sep + 4 > inner_w && !visible_cols.is_empty() {
            break;
        }
        let avail = inner_w.saturating_sub(used_w + sep).max(1);
        let w = desired.min(avail);
        visible_cols.push((col_idx, w));
        used_w = used_w.saturating_add(sep + w);
        if used_w >= inner_w {
            break;
        }
    }

    let header_cells: Vec<RatatuiCell<'_>> = visible_cols
        .iter()
        .map(|&(c_idx, w)| {
            RatatuiCell::from(truncate_chars(&model.columns[c_idx].title, w as usize))
                .style(palette.reference_style().add_modifier(Modifier::UNDERLINED))
        })
        .collect();
    let header = Row::new(header_cells).height(1);

    let start_row = state.vertical_offset;
    let end_row = (start_row + viewport_rows).min(model.rows.len());

    let visible_rows: Vec<Row<'_>> = (start_row..end_row)
        .map(|r_idx| {
            let row_data = &model.rows[r_idx];
            let is_selected = state.selected_row == Some(r_idx);
            let cells: Vec<RatatuiCell<'_>> = visible_cols
                .iter()
                .map(|&(c_idx, w)| {
                    if let Some(cell) = row_data.get(c_idx) {
                        let style = if is_selected {
                            palette.selected_row_style()
                        } else {
                            cell_style(cell, palette)
                        };
                        RatatuiCell::from(truncate_chars(&cell.display, w as usize)).style(style)
                    } else {
                        RatatuiCell::from("").style(palette.muted_style())
                    }
                })
                .collect();
            let row = Row::new(cells).height(1);
            if is_selected {
                row.style(palette.selected_row_style())
            } else {
                row
            }
        })
        .collect();

    let widths: Vec<Constraint> = visible_cols
        .iter()
        .map(|&(_, w)| Constraint::Length(w))
        .collect();

    let table = Table::new(visible_rows, widths)
        .header(header)
        .column_spacing(1)
        .block(block);
    frame.render_widget(table, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::render_to_test_buffer;
    use std::time::Instant;

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn table_navigation_helpers_clamp_and_scroll_accurately() {
        let mut state = TuiTableState::new(50, 5);
        state.set_dimensions(50, 5, 10);
        assert_eq!(state.selected_row, Some(0));
        assert_eq!(state.vertical_offset, 0);

        state.select_prev();
        assert_eq!(state.selected_row, Some(0));

        state.page_down(10);
        assert_eq!(state.selected_row, Some(10));
        assert_eq!(state.vertical_offset, 1);

        state.end();
        assert_eq!(state.selected_row, Some(49));
        assert_eq!(state.vertical_offset, 40);

        state.page_up(15);
        assert_eq!(state.selected_row, Some(34));
        assert_eq!(state.vertical_offset, 34);

        state.home();
        assert_eq!(state.selected_row, Some(0));
        assert_eq!(state.vertical_offset, 0);

        state.scroll_right();
        state.scroll_right();
        assert_eq!(state.horizontal_offset, 2);
        state.scroll_left();
        assert_eq!(state.horizontal_offset, 1);

        // Shrink row count below current selection -> clamps cleanly
        state.end();
        state.set_dimensions(5, 2, 10);
        assert_eq!(state.selected_row, Some(4));
        assert_eq!(state.vertical_offset, 0);
        assert_eq!(state.horizontal_offset, 1);

        // Empty table -> None
        state.set_dimensions(0, 2, 10);
        assert_eq!(state.selected_row, None);
        state.select_next();
        assert_eq!(state.selected_row, None);
    }

    #[test]
    fn virtual_table_renders_large_dataset_in_viewport_time_and_handles_narrow_viewport() {
        let cols = vec![
            TuiTableColumn::new("#", 6),
            TuiTableColumn::new("Point", 14),
            TuiTableColumn::new("Error (ppm)", 14),
            TuiTableColumn::new("Grade", 8),
        ];
        let total = 25_000usize;
        let rows: Vec<Vec<Cell>> = (0..total)
            .map(|i| {
                vec![
                    Cell::number(format!("{i}"), i as f64, ""),
                    Cell::text(format!("PT-{i:05}")),
                    Cell::number(format!("{:.3}", (i % 100) as f64 * 0.1), i as f64, "ppm"),
                    Cell::text("Good"),
                ]
            })
            .collect();
        let model = TuiTableModel::new("Verification Results", cols, rows);
        let mut state = TuiTableState::new(total, 4);
        state.selected_row = Some(12_345);
        state.set_dimensions(total, 4, 8);

        let started = Instant::now();
        let buf = render_to_test_buffer(60, 12, |frame| {
            render_virtual_table(
                frame,
                frame.area(),
                &model,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
        assert!(started.elapsed().as_secs_f64() < 1.0);
        let text = buffer_text(&buf);
        assert!(text.contains("PT-12345"));
        assert!(!text.contains("PT-00000"));

        // Narrow viewport does not panic
        let _ = render_to_test_buffer(20, 6, |frame| {
            render_virtual_table(
                frame,
                frame.area(),
                &model,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
    }
}
