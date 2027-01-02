//! Standalone interactive data grid for Pandora metrology applications.
//!
//! Provides high-density tabular data presentation, keyboard navigation,
//! rectangular and disjoint selection, single-border highlight rendering,
//! clipboard serializers (display, headered, and machine formats with CSV/TSV
//! escaping and formula injection defense), auto-scrolling, summary statistics,
//! and cell inspection.

use egui::{Color32, Id, Key, Modifiers, Rect, Response, Sense, Stroke, Ui};
use std::collections::HashMap;

// The renderer-independent model lives in `pandora-datavisualization`; re-exported so
// existing `grid::Cell`, `grid::GridState`, ... paths keep working.
pub use pandora_datavisualization::{
    compare_cells, defend_formula, escape_tsv_field, format_raw_numeric, remap_selection,
    serialize_tsv_display, serialize_tsv_machine, sort_permutation, summarize, Cell, CellKind,
    GridState, Mods, SelectionMode, SelectionSummary, SortDirection, SortSpec,
};

/// Generic, lazy-evaluating high-density table grid.
pub struct Grid<F = fn(usize, usize) -> Cell>
where
    F: Fn(usize, usize) -> Cell,
{
    pub id: Id,
    pub focus_id: Id,
    pub headers: Vec<String>,
    pub ids: std::sync::Arc<Vec<u64>>,
    pub cell_fn: F,
    pub state: GridState,
    pub newly_activated: Option<usize>,
    pub rendered_cells: HashMap<(usize, usize), Rect>,
    pub header_rect: Option<Rect>,
    pub visible_min_row: usize,
    pub visible_max_row: usize,
}

impl Grid {
    pub fn sense() -> Sense {
        Sense::click_and_drag() - Sense::FOCUSABLE
    }

    /// The view-only sort of the grid named `name`, as left by the previous frame, or `None`
    /// (procedure order). A caller that opts in to sorting reads this before building its row
    /// ids, reorders its row list with [`sort_permutation`], and calls [`Grid::sort_header`]
    /// from its header cells. The sort is held with the grid's in-memory state only.
    pub fn stored_sort(ui: &Ui, name: impl std::hash::Hash, columns: usize) -> Option<SortSpec> {
        let id = ui.make_persistent_id(name);
        ui.ctx()
            .data(|d| d.get_temp::<GridState>(id))
            .and_then(|state| state.sort)
            .filter(|sort| sort.column < columns)
    }
}

impl<F: Fn(usize, usize) -> Cell> Grid<F> {
    /// Initializes a new grid instance, loading prior state from the UI context.
    pub fn new<H: AsRef<str>>(
        ui: &Ui,
        name: impl std::hash::Hash,
        headers: &[H],
        ids: Vec<u64>,
        cell_fn: F,
    ) -> Self {
        Self::new_shared(ui, name, headers, std::sync::Arc::new(ids), cell_fn)
    }

    /// Initializes a new grid instance using a shared `Arc<Vec<u64>>` row-ID list, avoiding
    /// per-frame `Vec<u64>` clones and enabling O(1) `Arc::ptr_eq` change detection.
    pub fn new_shared<H: AsRef<str>>(
        ui: &Ui,
        name: impl std::hash::Hash,
        headers: &[H],
        ids: std::sync::Arc<Vec<u64>>,
        cell_fn: F,
    ) -> Self {
        let id = ui.make_persistent_id(name);
        let focus_id = id.with("focus_lock");
        let headers: Vec<String> = headers.iter().map(|h| h.as_ref().to_string()).collect();

        let state = ui
            .ctx()
            .data_mut(|d| d.get_temp_mut_or_default::<GridState>(id).clone());

        let mut clean_state = state;
        ui.ctx().data_mut(|d| {
            let previous =
                d.get_temp_mut_or_default::<std::sync::Arc<Vec<u64>>>(id.with("records_arc"));
            if !std::sync::Arc::ptr_eq(previous, &ids) && **previous != *ids {
                remap_selection(&mut clean_state, previous.as_slice(), ids.as_slice());
                if let Some((er, ec)) = clean_state.editing_cell {
                    if er < ids.len() && ec < headers.len() {
                        clean_state.edit_buffer = cell_fn(er, ec).display;
                    } else {
                        clean_state.editing_cell = None;
                        clean_state.edit_buffer.clear();
                    }
                }
                *previous = std::sync::Arc::clone(&ids);
            } else if !std::sync::Arc::ptr_eq(previous, &ids) {
                *previous = std::sync::Arc::clone(&ids);
            }
        });
        Self {
            id,
            focus_id,
            headers,
            ids,
            cell_fn,
            state: clean_state,
            newly_activated: None,
            rendered_cells: HashMap::new(),
            header_rect: None,
            visible_min_row: usize::MAX,
            visible_max_row: 0,
        }
    }

    /// Target row view index for `TableBuilder::scroll_to_row(i, None)` when navigation requests auto-scroll.
    pub fn scroll_target(&self) -> Option<usize> {
        self.state.scroll_target
    }

    /// Tests whether view row index `r` is selected.
    pub fn selected_row(&self, r: usize) -> bool {
        self.state.is_row_selected(r)
    }
    pub fn selected_rows(&self) -> Vec<usize> {
        self.state.selected_rows()
    }

    /// Returns `true` when every row and column in this grid is currently selected.
    pub fn is_all_selected(&self) -> bool {
        self.state
            .is_all_selected(self.ids.len(), self.headers.len())
    }

    /// Disables egui selectable labels inside individual cells to allow uninterrupted
    /// drag selection, row clicks, and custom context menus.
    pub fn column(
        &self,
        row: &mut egui_extras::TableRow<'_, '_>,
        header: bool,
        contents: impl FnOnce(&mut Ui),
    ) -> Response {
        self.column_with_bg(row, header, None, None, contents)
    }

    /// Like [`Grid::column`], but paints a gapless full-cell background tint and optional left
    /// border stroke directly on the outer `TableRow::col` rectangle (bridging `item_spacing.x`
    /// between columns) before the inner `Margin::same(2)` content frame is laid out.
    pub fn column_with_bg(
        &self,
        row: &mut egui_extras::TableRow<'_, '_>,
        header: bool,
        bg_fill: Option<Color32>,
        left_stroke: Option<Stroke>,
        contents: impl FnOnce(&mut Ui),
    ) -> Response {
        // TableRow::col's child Ui response can refer to last frame's content-sized
        // rectangle. Give the whole allocated cell one stable interaction owner.
        let col_idx = row.col_index();
        let id = self.id.with((header, row.index(), col_idx));
        let mut response = None;
        row.col(|ui| {
            ui.style_mut().interaction.selectable_labels = false;
            let outer_rect = ui.max_rect();
            if bg_fill.is_some() || left_stroke.is_some() {
                let sp = ui.spacing().item_spacing;
                let half_x = sp.x * 0.5;
                let half_y = sp.y * 0.5;
                let fill_rect = egui::Rect::from_min_max(
                    egui::pos2(
                        if col_idx == 0 {
                            outer_rect.left()
                        } else {
                            outer_rect.left() - half_x
                        },
                        outer_rect.top() - half_y,
                    ),
                    egui::pos2(outer_rect.right() + half_x, outer_rect.bottom() + half_y),
                );
                let mut clip = ui.clip_rect();
                clip.min.x = clip.min.x.min(fill_rect.min.x);
                clip.max.x = clip.max.x.max(fill_rect.max.x);
                let p = ui.painter().with_clip_rect(clip);
                if let Some(fill) = bg_fill {
                    p.rect_filled(fill_rect, 0.0, fill);
                }
                if let Some(stroke) = left_stroke {
                    p.line_segment([fill_rect.left_top(), fill_rect.left_bottom()], stroke);
                }
            }
            response = Some(ui.interact(outer_rect, id, Grid::sense()));
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    contents(ui);
                });
        });
        response.expect("table column closure runs synchronously")
    }

    pub fn compute_summary(&self) -> SelectionSummary {
        let (rows, cols) = self.get_selected_row_col_slices();
        summarize(&rows, &cols, &self.cell_fn)
    }

    /// Resolves the current row and column index sets represented by the selection.
    fn get_selected_row_col_slices(&self) -> (Vec<usize>, Vec<usize>) {
        self.state
            .selected_row_col_slices(self.ids.len(), self.headers.len())
    }

    /// Kept as a lightweight no-op so tables retain the clean `v0.6.9` layout without extra
    /// copy toolbar buttons while mouse drag selection and keyboard copy shortcuts remain active.
    pub fn toolbar(&mut self, _ui: &mut Ui) {}
    fn acquire(&mut self, ctx: &egui::Context) {
        let mut labels = egui::text_selection::LabelSelectionState::load(ctx);
        labels.clear_selection();
        labels.store(ctx);
        ctx.memory_mut(|m| m.request_focus(self.focus_id));
        self.state.is_focused = true;
    }
    pub fn header(&mut self, resp: &Response, c: usize) {
        self.header_rect = Some(match self.header_rect {
            Some(prev) => prev.union(resp.rect),
            None => resp.rect,
        });
        if resp.clicked() {
            self.acquire(&resp.ctx);
            self.clear_selection();
            self.state.mode = Some(SelectionMode::Column);
            self.state.selected_cols.insert(c);
        }
        self.attach_default_context_menu(resp);
    }
    /// Header indicator to append to the title of column `c`: ` ▲`, ` ▼` or nothing.
    pub fn sort_marker(&self, c: usize) -> &'static str {
        SortSpec::marker(self.state.sort, c)
    }

    /// Header handling for a grid that sorts. A plain click cycles the column's sort
    /// (ascending, descending, procedure order) and leaves the row selection alone;
    /// Ctrl/Cmd+click keeps the original column selection. Resizing is not affected: the
    /// table's column-edge handle is a separate widget laid over the gap between header cells,
    /// so a press there never reaches the cell, and a drag that starts on a cell is not a click.
    pub fn sort_header(&mut self, resp: &Response, c: usize) {
        if resp.ctx.input(|i| i.modifiers.command) {
            self.header(resp, c);
            return;
        }
        self.header_rect = Some(match self.header_rect {
            Some(prev) => prev.union(resp.rect),
            None => resp.rect,
        });
        if resp.clicked() && !resp.dragged() {
            // Like any header click, take keyboard focus so arrows and copy keep working.
            self.acquire(&resp.ctx);
            self.state.sort = SortSpec::cycle(self.state.sort, c);
            resp.ctx.request_repaint();
        }
        self.attach_default_context_menu(resp);
    }

    fn attach_default_context_menu(&mut self, resp: &Response) {
        resp.context_menu(|ui| {
            if ui.button("Select All  (Ctrl+A)").clicked() {
                self.acquire(ui.ctx());
                self.select_all();
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Copy as text").clicked() {
                let (rows, cols) = self.get_selected_row_col_slices();
                let include_headers = rows.len() > 1 || cols.len() > 1;
                self.copy_to_clipboard(ui, include_headers, false);
                ui.close_menu();
            }
            if ui.button("Copy as CSV").clicked() {
                let (rows, cols) = self.get_selected_row_col_slices();
                let include_headers = rows.len() > 1 || cols.len() > 1;
                self.copy_csv_to_clipboard(ui, include_headers);
                ui.close_menu();
            }
        });
    }

    fn press(&mut self, r: usize, c: usize, mods: Modifiers) {
        self.state.press(
            r,
            c,
            Mods {
                shift: mods.shift,
                command: mods.command,
            },
        );
        self.newly_activated = Some(r);
    }
    pub fn cell(&mut self, resp: &Response, r: usize, c: usize) {
        self.cell_inner(resp, r, c, true);
    }

    /// Same as [`Self::cell`] without attaching the default `Copy as text` / `Copy as CSV`
    /// right-click context menu, allowing callers (such as Test Points Editor) to render a
    /// dedicated row context menu without conflicting egui popup closures.
    pub fn cell_no_context_menu(&mut self, resp: &Response, r: usize, c: usize) {
        self.cell_inner(resp, r, c, false);
    }

    fn cell_inner(&mut self, resp: &Response, r: usize, c: usize, with_default_context_menu: bool) {
        self.rendered_cells.insert((r, c), resp.rect);
        self.visible_min_row = self.visible_min_row.min(r);
        self.visible_max_row = self.visible_max_row.max(r);
        if self.state.active_record == Some(r) {
            let painter = resp
                .ctx
                .layer_painter(resp.layer_id)
                .with_clip_rect(resp.interact_rect);
            painter.rect_filled(
                resp.rect,
                0.,
                Color32::from_rgba_unmultiplied(65, 130, 225, 18),
            );
            if c == 0 {
                painter.line_segment(
                    [resp.rect.left_top(), resp.rect.left_bottom()],
                    Stroke::new(4_f32, Color32::from_rgb(45, 134, 227)),
                );
            }
        }
        let is_cell_selected = self.is_cell_selected(r, c);
        let pressed = resp.ctx.input(|i| i.pointer.primary_pressed());
        if pressed
            && (resp.is_pointer_button_down_on() || resp.clicked())
            && resp.ctx.input(|i| {
                i.pointer
                    .press_origin()
                    .is_some_and(|p| resp.interact_rect.contains(p))
            })
        {
            self.acquire(&resp.ctx);
            let mods = resp.ctx.input(|i| i.modifiers);
            self.press(r, c, mods);
            self.state.dragging = !mods.command;
        }
        let is_row_selected = self
            .state
            .selected_row_col_slices(self.ids.len(), self.headers.len())
            .0
            .contains(&r);
        if resp.secondary_clicked() && !is_cell_selected && !is_row_selected {
            self.acquire(&resp.ctx);
            self.press(r, c, Modifiers::NONE);
        }
        if with_default_context_menu {
            self.attach_default_context_menu(resp);
        }
        if resp.double_clicked() {
            self.newly_activated = Some(r);
            self.state.editing_cell = Some((r, c));
            self.state.edit_buffer = (self.cell_fn)(r, c).display;
        }

        self.paint_cell_highlights(resp, r, c);
    }

    /// Determines if cell `(r, c)` is part of the current active selection.
    pub fn is_cell_selected(&self, r: usize, c: usize) -> bool {
        self.state.is_cell_selected(r, c)
    }

    /// Renders search highlights, selection background fill, and single perimeter border.
    fn paint_cell_highlights(&self, resp: &Response, r: usize, c: usize) {
        let painter = resp
            .ctx
            .layer_painter(resp.layer_id)
            .with_clip_rect(resp.interact_rect);
        if !self.is_cell_selected(r, c) {
            return;
        }

        let selection_fill = Color32::from_rgba_unmultiplied(65, 130, 225, 40);
        painter.rect_filled(resp.rect, 0.0, selection_fill);

        let border_stroke = Stroke::new(1.5_f32, Color32::from_rgb(30, 144, 255));
        let (top, bottom, left, right) = self.get_selection_boundary_flags(r, c);

        if top {
            painter.line_segment([resp.rect.left_top(), resp.rect.right_top()], border_stroke);
        }
        if bottom {
            painter.line_segment(
                [resp.rect.left_bottom(), resp.rect.right_bottom()],
                border_stroke,
            );
        }
        if left {
            painter.line_segment(
                [resp.rect.left_top(), resp.rect.left_bottom()],
                border_stroke,
            );
        }
        if right {
            painter.line_segment(
                [resp.rect.right_top(), resp.rect.right_bottom()],
                border_stroke,
            );
        }
    }

    /// Computes which borders of cell `(r, c)` form the outer perimeter of the selection.
    fn get_selection_boundary_flags(&self, r: usize, c: usize) -> (bool, bool, bool, bool) {
        self.state
            .selection_boundary_flags(r, c, self.ids.len(), self.headers.len())
    }

    /// Selects all rows and cells visible in the table.
    pub fn select_all(&mut self) {
        self.state.select_all(self.ids.len(), self.headers.len());
    }

    /// Clears any active selection.
    pub fn clear_selection(&mut self) {
        self.state.clear_selection();
    }

    /// Serializes and writes current selection to system clipboard.
    fn copy_to_clipboard(&self, ui: &Ui, include_headers: bool, machine_format: bool) {
        let (rows, cols) = self.get_selected_row_col_slices();
        if rows.is_empty() || cols.is_empty() {
            return;
        }

        let tsv = if machine_format {
            serialize_tsv_machine(&rows, &cols, &self.headers, &self.cell_fn)
        } else {
            serialize_tsv_display(&rows, &cols, include_headers, &self.headers, &self.cell_fn)
        };

        ui.ctx().copy_text(tsv);
    }

    /// Serializes and writes current selection as RFC 4180 CSV to system clipboard.
    fn copy_csv_to_clipboard(&self, ui: &Ui, include_headers: bool) {
        let (rows, cols) = self.get_selected_row_col_slices();
        if rows.is_empty() || cols.is_empty() {
            return;
        }
        let escape_csv = |field: &str| -> String {
            let safe = defend_formula(field);
            if safe.contains(',')
                || safe.contains('"')
                || safe.contains('\n')
                || safe.contains('\r')
            {
                format!("\"{}\"", safe.replace('"', "\"\""))
            } else {
                safe
            }
        };
        let mut out = String::new();
        if include_headers {
            for (i, &c) in cols.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let hdr = self.headers.get(c).map(String::as_str).unwrap_or("");
                out.push_str(&escape_csv(hdr));
            }
            out.push('\n');
        }
        for (ri, &r) in rows.iter().enumerate() {
            if ri > 0 {
                out.push('\n');
            }
            for (ci, &c) in cols.iter().enumerate() {
                if ci > 0 {
                    out.push(',');
                }
                let val = (self.cell_fn)(r, c).display;
                out.push_str(&escape_csv(&val));
            }
        }
        ui.ctx().copy_text(out);
    }

    /// Finishes table rendering, executes keyboard locks, processes copy events,
    /// runs drag auto-scrolling, and displays any active cell inspection window.
    /// Returns `Some(view_index)` if a row was newly activated (e.g. Enter or double-click).
    pub fn finish(&mut self, ui: &mut Ui, inner_rect: Rect) -> Option<usize> {
        self.state.scroll_target = None;
        let interactive_bounds = self
            .header_rect
            .map_or(inner_rect, |hdr| hdr.union(inner_rect));
        let focus = ui.interact(inner_rect, self.focus_id, Sense::focusable_noninteractive());
        let outside = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !interactive_bounds.contains(p))
        });
        if self.newly_activated.is_some()
            || (self.state.mode == Some(SelectionMode::Column)
                && ui.input(|i| i.pointer.primary_released())
                && self.state.is_focused)
        {
            focus.request_focus();
        } else if outside {
            focus.surrender_focus();
        }
        self.state.is_focused = focus.has_focus();
        if !self.state.is_focused {
            self.state.dragging = false;
        }
        let other_widget_editing_text =
            ui.ctx().wants_keyboard_input() && ui.memory(|m| m.focused() != Some(self.focus_id));
        let other_widget_focused =
            ui.memory(|m| m.focused().is_some_and(|focused| focused != self.focus_id));
        let pointer_over_grid = ui.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| interactive_bounds.contains(p))
        });
        if !self.state.is_focused
            && self.state.editing_cell.is_none()
            && !other_widget_editing_text
            && (!other_widget_focused || pointer_over_grid)
            && !self.ids.is_empty()
            && ui.input(|i| i.modifiers.command && i.key_pressed(Key::A))
        {
            focus.request_focus();
            self.state.is_focused = true;
            self.select_all();
            ui.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: Key::A,
                            pressed: true,
                            modifiers,
                            ..
                        } if modifiers.command
                    )
                });
            });
        }
        if self.state.is_focused && self.state.editing_cell.is_none() && !other_widget_editing_text
        {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    self.focus_id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        tab: true,
                    },
                )
            });
            self.handle_keyboard_navigation(ui);
        }
        if self.state.dragging && self.state.is_focused {
            self.handle_drag_auto_scroll(ui, inner_rect);
        }
        self.render_cell_inspector(ui);
        ui.ctx().data_mut(|d| {
            d.insert_temp(self.id, self.state.clone());
        });
        self.newly_activated.take()
    }

    /// Handles keyboard events when the grid holds focus lock.
    fn handle_keyboard_navigation(&mut self, ui: &mut Ui) {
        let num_rows = self.ids.len();
        let num_cols = self.headers.len();
        if num_rows == 0 || num_cols == 0 {
            return;
        }

        if !ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Copy | egui::Event::Key { pressed: true, .. }
                )
            })
        }) {
            return;
        }
        let input = ui.input_mut(|i| {
            let snapshot = i.clone();
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if matches!(
                        key,
                        Key::ArrowLeft
                            | Key::ArrowRight
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::Home
                            | Key::End
                            | Key::PageUp
                            | Key::PageDown
                            | Key::F2
                            | Key::Enter
                            | Key::Escape
                            | Key::Tab
                    ) || (*key == Key::Space && modifiers.shift)
                        || (modifiers.command
                            && (matches!(key, Key::A | Key::C)
                                || (modifiers.shift && matches!(key, Key::H | Key::D))))
                )
            });
            snapshot
        });
        let shift = input.modifiers.shift;
        let cmd = input.modifiers.command;

        if input.key_pressed(Key::Escape) {
            ui.memory_mut(|m| m.surrender_focus(self.focus_id));
            self.state.is_focused = false;
            self.clear_selection();
            return;
        }

        if input.key_pressed(Key::Tab) {
            ui.memory_mut(|m| m.surrender_focus(self.focus_id));
            self.state.is_focused = false;
            return;
        }

        let copy_requested = input.events.iter().any(|e| matches!(e, egui::Event::Copy))
            || (cmd && (input.key_pressed(Key::C) || (shift && input.key_pressed(Key::H))));

        if copy_requested {
            let include_headers = shift || (cmd && input.key_pressed(Key::H));
            self.copy_to_clipboard(ui, include_headers, false);

            ui.input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
            });
        }

        if cmd && shift && input.key_pressed(Key::D) {
            self.copy_to_clipboard(ui, true, true);
        }

        if cmd && input.key_pressed(Key::A) {
            self.select_all();
            return;
        }

        let (mut curr_r, mut curr_c) = self.state.focused_cell.unwrap_or((0, 0));
        let mut moved = true;
        if input.key_pressed(Key::Home) {
            if cmd {
                curr_r = 0;
            } else {
                curr_c = 0;
            }
        } else if input.key_pressed(Key::End) {
            if cmd {
                curr_r = num_rows - 1;
            } else {
                curr_c = num_cols - 1;
            }
        } else if input.key_pressed(Key::PageDown) {
            curr_r = (curr_r
                + self
                    .visible_max_row
                    .saturating_sub(self.visible_min_row)
                    .max(1))
            .min(num_rows - 1);
        } else if input.key_pressed(Key::PageUp) {
            curr_r = curr_r.saturating_sub(
                self.visible_max_row
                    .saturating_sub(self.visible_min_row)
                    .max(1),
            );
        } else {
            moved = false;
        }
        if input.key_pressed(Key::ArrowUp) {
            curr_r = curr_r.saturating_sub(1);
            moved = true;
        }
        if input.key_pressed(Key::ArrowDown) {
            if curr_r + 1 < num_rows {
                curr_r += 1;
            }
            moved = true;
        }
        if input.key_pressed(Key::ArrowLeft) {
            curr_c = curr_c.saturating_sub(1);
            moved = true;
        }
        if input.key_pressed(Key::ArrowRight) {
            if curr_c + 1 < num_cols {
                curr_c += 1;
            }
            moved = true;
        }

        if moved {
            let col = if self.state.mode == Some(SelectionMode::Row)
                && curr_c == self.state.focused_cell.map_or(0, |x| x.1)
            {
                0
            } else {
                curr_c
            };
            self.press(
                curr_r,
                col,
                Modifiers {
                    shift,
                    ..Default::default()
                },
            );
            self.state.scroll_target = Some(curr_r);
        }
        if shift && input.key_pressed(Key::Space) {
            self.press(curr_r, 0, Modifiers::NONE);
        }
        if input.key_pressed(Key::F2) {
            self.state.editing_cell = Some((curr_r, curr_c));
            self.state.edit_buffer = (self.cell_fn)(curr_r, curr_c).display;
        }

        if input.key_pressed(Key::Enter) {
            self.newly_activated = Some(curr_r);
        }
    }

    /// Evaluates mouse pointer position during drag gestures to trigger vertical auto-scrolling.
    fn handle_drag_auto_scroll(&mut self, ui: &Ui, body: Rect) {
        let (pointer, press_origin, down, now, focused) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
                i.pointer.primary_down(),
                i.time,
                i.focused,
            )
        });
        self.state.dragging = down && focused;
        if !focused || self.ids.is_empty() {
            return;
        }
        let (Some(p), Some((ar, _))) = (pointer, self.state.anchor_cell) else {
            return;
        };
        // Only engage drag-selection once the pointer actually moves past a drag threshold,
        // preventing stationary single clicks from triggering range multiselect.
        if let Some(origin) = press_origin {
            if origin.distance(p) < 4.0 {
                return;
            }
        }
        let Some((&(r, c), _)) = self
            .rendered_cells
            .iter()
            .filter(|(_, rect)| rect.intersects(body))
            .min_by(|a, b| {
                a.1.distance_sq_to_pos(p)
                    .total_cmp(&b.1.distance_sq_to_pos(p))
                    .then(a.0.cmp(b.0))
            })
        else {
            return;
        };
        if self.newly_activated.is_none() && self.state.focused_cell != Some((r, c)) {
            self.state.focused_cell = Some((r, c));
            if self.state.mode == Some(SelectionMode::Row) {
                self.state.selected_rows = (ar.min(r)..=ar.max(r)).collect();
            } else {
                self.state.range_end = Some((r, c));
            }
            ui.ctx().request_repaint();
        }
        if down && (p.y < body.top() || p.y > body.bottom()) {
            if now + 0.001 < self.state.next_scroll - 0.045 {
                self.state.next_scroll = 0.0;
            }
            if now >= self.state.next_scroll {
                let overshoot = if p.y < body.top() {
                    body.top() - p.y
                } else {
                    p.y - body.bottom()
                };
                let step = 1 + ((overshoot / 32.0) as usize).min(16);
                let next_r = if p.y < body.top() {
                    r.saturating_sub(step)
                } else {
                    (r + step).min(self.ids.len() - 1)
                };
                self.state.scroll_target = Some(next_r);
                self.state.next_scroll = now + 0.045;
            }
            ui.ctx().request_repaint();
        }
    }
    fn render_cell_inspector(&mut self, ui: &mut Ui) {
        if let Some((r, c)) = self.state.editing_cell {
            let Some(col_title) = self.headers.get(c).cloned() else {
                self.state.editing_cell = None;
                return;
            };
            if r >= self.ids.len() {
                self.state.editing_cell = None;
                return;
            }
            let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
            let id = self.id.with("inspect");
            egui::Window::new(format!("Row {} · {}", r + 1, col_title))
                .id(id)
                .open(&mut open)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    let mut text = self.state.edit_buffer.as_str();
                    let mut out = egui::TextEdit::multiline(&mut text)
                        .desired_rows(2)
                        .show(ui);
                    if out.response.gained_focus()
                        || !ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false))
                    {
                        out.response.request_focus();
                        out.state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(text.chars().count()),
                            )));
                        out.state.store(ui.ctx(), out.response.id);
                        ui.data_mut(|d| d.insert_temp(id, true));
                    }
                    if ui.button("Copy Cell").clicked() {
                        ui.ctx().copy_text(text.to_owned());
                    }
                });
            if !open {
                self.state.editing_cell = None;
                ui.data_mut(|d| d.remove::<bool>(id));
                self.acquire(ui.ctx());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_summary_calculation() {
        let headers = vec!["#".to_string(), "Value".to_string()];
        let ids = vec![101, 102, 103];
        let cell_fn = |r: usize, c: usize| -> Cell {
            match (r, c) {
                (0, 1) => Cell::number("10.0 V", 10.0, "V"),
                (1, 1) => Cell::number("20.0 V", 20.0, "V"),
                (2, 1) => Cell::number("30.0 V", 30.0, "V"),
                _ => Cell::text(format!("{}", r + 1)),
            }
        };

        let grid = Grid {
            id: Id::new("test_grid"),
            focus_id: Id::new("test_focus"),
            headers,
            ids: std::sync::Arc::new(ids),
            cell_fn,
            state: GridState {
                mode: Some(SelectionMode::Range),
                range_start: Some((0, 1)),
                range_end: Some((2, 1)),
                ..Default::default()
            },
            newly_activated: None,
            rendered_cells: HashMap::new(),
            header_rect: None,
            visible_min_row: 0,
            visible_max_row: 2,
        };

        let summary = grid.compute_summary();
        assert_eq!(summary.total_cells, 3);
        assert_eq!(summary.numeric_count, 3);
        assert_eq!(summary.sum, 60.0);
        assert_eq!(summary.min, 10.0);
        assert_eq!(summary.max, 30.0);
        assert_eq!(summary.avg, 20.0);
        assert_eq!(summary.common_unit, Some("V".to_string()));
    }

    #[test]
    fn sort_is_never_serialized_and_only_sortable_headers_cycle_it() {
        let state = GridState {
            sort: SortSpec::cycle(None, 1),
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(!json.contains("sort"), "{json}");
        let restored: GridState = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.sort, None);

        // `header` (grids that do not sort) leaves the sort alone; `sort_header` cycles it.
        use egui::{Event, PointerButton, Pos2, RawInput};
        let ctx = egui::Context::default();
        let sort_seen = std::cell::RefCell::new(Vec::new());
        let run = |events: Vec<Event>, sortable: bool| {
            let mut pos = Pos2::ZERO;
            let _ = ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(300., 200.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut grid =
                            Grid::new(ui, "sortable", &["A", "B"], vec![1, 2], |_, _| {
                                Cell::text("x")
                            });
                        egui_extras::TableBuilder::new(ui)
                            .columns(egui_extras::Column::exact(80.), 2)
                            .header(20., |mut h| {
                                let resp = grid.column(&mut h, true, |ui| {
                                    ui.label("A");
                                });
                                pos = resp.rect.center();
                                if sortable {
                                    grid.sort_header(&resp, 0);
                                } else {
                                    grid.header(&resp, 0);
                                }
                                let resp = grid.column(&mut h, true, |ui| {
                                    ui.label("B");
                                });
                                if sortable {
                                    grid.sort_header(&resp, 1);
                                } else {
                                    grid.header(&resp, 1);
                                }
                            })
                            .body(|_| {});
                        let _ = grid.finish(
                            ui,
                            Rect::from_min_size(Pos2::new(0., 20.), egui::vec2(160., 80.)),
                        );
                        sort_seen
                            .borrow_mut()
                            .push((grid.state.sort, grid.state.mode));
                    });
                },
            );
            pos
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        run(vec![], true);
        let pos = run(vec![], true);
        run(vec![Event::PointerMoved(pos), button(pos, true)], true);
        run(vec![button(pos, false)], true);
        let (sort, mode) = *sort_seen.borrow().last().unwrap();
        assert_eq!(sort, SortSpec::cycle(None, 0));
        assert_eq!(mode, None, "a sort click does not select the column");
        // The plain `header` still selects the column and leaves the sort as it was.
        run(vec![Event::PointerMoved(pos), button(pos, true)], false);
        run(vec![button(pos, false)], false);
        let (sort, mode) = *sort_seen.borrow().last().unwrap();
        assert_eq!(sort, SortSpec::cycle(None, 0));
        assert_eq!(mode, Some(SelectionMode::Column));
    }

    #[test]
    fn test_row_selection_helpers() {
        let headers = vec!["#".to_string(), "Data".to_string()];
        let ids = vec![1, 2, 3, 4, 5];
        let cell_fn = |r: usize, _c: usize| Cell::text(format!("Row {}", r));

        let grid = Grid {
            id: Id::new("test_grid_rows"),
            focus_id: Id::new("test_grid_rows_focus"),
            headers,
            ids: std::sync::Arc::new(ids),
            cell_fn,
            state: GridState {
                mode: Some(SelectionMode::Row),
                selected_rows: [1, 3].into_iter().collect(),
                ..Default::default()
            },
            newly_activated: None,
            rendered_cells: HashMap::new(),
            header_rect: None,
            visible_min_row: 0,
            visible_max_row: 4,
        };

        assert!(!grid.selected_row(0));
        assert!(grid.selected_row(1));
        assert!(!grid.selected_row(2));
        assert!(grid.selected_row(3));
        assert!(!grid.selected_row(4));
        assert_eq!(grid.selected_rows(), vec![1, 3]);
    }

    #[test]
    fn pointer_drag_clipboard_and_view_identity() {
        use egui::{Event, PointerButton, Pos2, RawInput};
        use egui_extras::{Column, TableBuilder};
        let ctx = egui::Context::default();
        let run = |events: Vec<Event>, ids: Vec<u64>| {
            let mut coords = Vec::new();
            let mut activated = None;
            let output = ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(620., 480.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        coords.clear();
                        for name in ["one", "two"] {
                            let mut grid =
                                Grid::new(ui, name, &["#", "A", "B"], ids.clone(), |r, c| {
                                    Cell::text(format!("{}-{c}", ids[r]))
                                });
                            let out = TableBuilder::new(ui)
                                .id_salt(name)
                                .columns(Column::exact(80.), 3)
                                .max_scroll_height(120.)
                                .body(|mut body| {
                                    for r in 0..ids.len() {
                                        body.row(if r == 0 { 20. } else { 34. }, |mut row| {
                                            for c in 0..3 {
                                                let resp = grid.column(&mut row, false, |ui| {
                                                    ui.label("value");
                                                });
                                                coords.push(resp.rect.center());
                                                grid.cell(&resp, r, c);
                                            }
                                        });
                                    }
                                });
                            activated = grid.finish(ui, out.inner_rect).or(activated);
                        }
                    });
                },
            );
            let copies = output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(t) => Some(t),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (coords, activated, copies)
        };
        let ids = vec![10, 20, 30];
        run(vec![], ids.clone());
        let (pos, _, _) = run(vec![], ids.clone());
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let (_, active, _) = run(
            vec![Event::PointerMoved(pos[1]), button(pos[1], true)],
            ids.clone(),
        );
        assert_eq!(active, Some(0), "{pos:?}");
        assert_eq!(run(vec![Event::PointerMoved(pos[5])], ids.clone()).1, None);
        run(vec![button(pos[5], false)], ids.clone());
        assert_eq!(
            run(vec![Event::Copy], ids.clone()).2,
            ["10-1\t10-2\n20-1\t20-2"]
        );
        assert_eq!(
            run(vec![Event::Copy], vec![30, 20, 10]).2,
            ["20-1\t20-2\n10-1\t10-2"]
        );
        run(
            vec![Event::PointerMoved(pos[13]), button(pos[13], true)],
            ids.clone(),
        );
        run(vec![button(pos[13], false)], ids.clone());
        assert_eq!(run(vec![Event::Copy], ids.clone()).2, ["20-1"]);
        run(vec![button(egui::pos2(580., 440.), true)], ids.clone());
        assert!(run(vec![Event::Copy], ids).2.is_empty());
    }

    #[test]
    fn mixed_units_and_disjoint_rows() {
        let ids = vec![9, 7, 4, 2];
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut grid = Grid::new(ui, "test", &["#", "Reading"], ids.clone(), |r, _| {
                    Cell::number("display", ids[r] as f64, if r == 0 { "V" } else { "A" })
                });
                grid.press(0, 1, Modifiers::NONE);
                grid.press(3, 1, Modifiers::COMMAND);
                assert_eq!(grid.selected_rows(), [0, 3]);
                assert_eq!(
                    serialize_tsv_machine(
                        &grid.selected_rows(),
                        &[1],
                        &grid.headers,
                        &grid.cell_fn
                    ),
                    "Reading\tReading unit\n9\tV\n2\tA"
                );
                grid.press(1, 1, Modifiers::SHIFT);
                assert_eq!(grid.selected_rows(), [1, 2, 3]);
            });
        });
    }

    #[test]
    fn row_zero_and_col_zero_draw_outer_selection_borders() {
        let headers = vec!["#".to_string(), "A".to_string(), "B".to_string()];
        let ids = vec![10, 20, 30];
        let mut grid = Grid {
            id: Id::new("border_test"),
            focus_id: Id::new("border_test_focus"),
            headers,
            ids: std::sync::Arc::new(ids),
            cell_fn: |_, _| Cell::text("x"),
            state: GridState {
                mode: Some(SelectionMode::Row),
                selected_rows: [0, 1].into_iter().collect(),
                ..Default::default()
            },
            newly_activated: None,
            rendered_cells: HashMap::new(),
            header_rect: None,
            visible_min_row: 0,
            visible_max_row: 2,
        };
        assert_eq!(
            grid.get_selection_boundary_flags(0, 0),
            (true, false, true, false),
            "Row 0 must draw its top perimeter border"
        );
        assert_eq!(
            grid.get_selection_boundary_flags(1, 2),
            (false, true, false, true)
        );

        grid.state.mode = Some(SelectionMode::Column);
        grid.state.selected_cols = [0, 1].into_iter().collect();
        assert_eq!(
            grid.get_selection_boundary_flags(0, 0),
            (true, false, true, false),
            "Col 0 must draw its left perimeter border"
        );
        assert_eq!(
            grid.get_selection_boundary_flags(2, 1),
            (false, true, false, true)
        );
    }

    #[test]
    fn prepend_and_append_50k_rows_preserve_selection_and_dataset_switch_resets() {
        let ctx = egui::Context::default();
        let base_ids: Vec<u64> = (0..50_000).collect();

        // 1. Select disjoint rows 2 and 10
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut grid = Grid::new(
                    ui,
                    "stream_grid",
                    &["#", "Payload"],
                    base_ids.clone(),
                    |r, _| Cell::text(format!("row-{r}")),
                );
                grid.press(2, 0, Modifiers::NONE);
                grid.press(10, 0, Modifiers::COMMAND);
                grid.state.active_record = Some(2);
                let _ = grid.finish(
                    ui,
                    Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.)),
                );
            });
        });

        // 2. Prepend 5 new frames at index 0 (50,005 total) -> selected rows shift by +5 in O(1)
        let mut prepended: Vec<u64> = (50_000..50_005).rev().collect();
        prepended.extend_from_slice(&base_ids);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut grid = Grid::new(
                    ui,
                    "stream_grid",
                    &["#", "Payload"],
                    prepended.clone(),
                    |r, _| Cell::text(format!("row-{r}")),
                );
                assert_eq!(grid.selected_rows(), vec![7, 15]);
                assert_eq!(grid.state.active_record, Some(7));
                let _ = grid.finish(
                    ui,
                    Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.)),
                );
            });
        });

        // 3. Append 3 new frames at tail (50,008 total) -> selected rows stay [7, 15]
        let mut appended = prepended.clone();
        appended.extend([90_001, 90_002, 90_003]);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut grid = Grid::new(
                    ui,
                    "stream_grid",
                    &["#", "Payload"],
                    appended.clone(),
                    |r, _| Cell::text(format!("row-{r}")),
                );
                assert_eq!(grid.selected_rows(), vec![7, 15]);
                assert_eq!(grid.state.active_record, Some(7));
                let _ = grid.finish(
                    ui,
                    Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.)),
                );
            });
        });

        // 4. Switch to a completely new dataset (distinct record fingerprints) -> selection clears
        let new_dataset: Vec<u64> = (500_000..500_020).collect();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut grid = Grid::new(
                    ui,
                    "stream_grid",
                    &["#", "Payload"],
                    new_dataset.clone(),
                    |r, _| Cell::text(format!("new-{r}")),
                );
                assert!(grid.selected_rows().is_empty());
                assert_eq!(grid.state.mode, None);
                assert_eq!(grid.state.active_record, None);
                let _ = grid.finish(
                    ui,
                    Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 200.)),
                );
            });
        });
    }

    #[test]
    fn long_drag_beyond_viewport_scrolls_both_ways_and_escape_is_consumed() {
        use egui::{Event, PointerButton, Pos2, RawInput};
        use egui_extras::{Column, TableBuilder};

        let ctx = egui::Context::default();
        let ids: Vec<u64> = (1..=40).collect();
        let mut filter_text = String::from("10V");

        let mut run_frame = |time: f64, events: Vec<Event>| {
            let mut first_cell_pos = Pos2::ZERO;
            let mut body_rect = Rect::NOTHING;
            let mut filter_rect = Rect::NOTHING;
            let mut escape_leaked = false;
            let mut vis_range = (usize::MAX, 0usize);
            let out = ctx.run(
                RawInput {
                    time: Some(time),
                    events,
                    focused: true,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(500., 360.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let te = ui.text_edit_singleline(&mut filter_text);
                        filter_rect = te.rect;

                        let mut grid =
                            Grid::new(ui, "drag_scroll_tbl", &["#", "Val"], ids.clone(), |r, c| {
                                if c == 0 {
                                    Cell::number(format!("{}", r + 1), (r + 1) as f64, "")
                                } else {
                                    Cell::number(
                                        format!("{:+.6} V", (r + 1) as f64),
                                        (r + 1) as f64,
                                        "V",
                                    )
                                }
                            });
                        let mut tbl = TableBuilder::new(ui)
                            .id_salt("drag_scroll_tbl")
                            .resizable(true)
                            .max_scroll_height(100.0)
                            .column(Column::initial(50.0))
                            .column(Column::initial(120.0));
                        if let Some(t) = grid.scroll_target() {
                            tbl = tbl.scroll_to_row(t, None);
                        }
                        let tbl_out = tbl
                            .header(22.0, |mut h| {
                                for (c, lbl) in ["#", "Val"].iter().enumerate() {
                                    let resp = grid.column(&mut h, true, |ui| {
                                        ui.label(*lbl);
                                    });
                                    grid.header(&resp, c);
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, ids.len(), |mut row| {
                                    let r = row.index();
                                    for c in 0..2 {
                                        let resp = grid.column(&mut row, false, |ui| {
                                            ui.monospace(format!("r{r}c{c}"));
                                        });
                                        if r == 0 && c == 1 {
                                            first_cell_pos = resp.rect.center();
                                        }
                                        grid.cell(&resp, r, c);
                                    }
                                });
                            });
                        body_rect = tbl_out.inner_rect;
                        vis_range = (grid.visible_min_row, grid.visible_max_row);
                        let _ = grid.finish(ui, tbl_out.inner_rect);
                        // Downstream fullscreen/modal handler must NOT see Escape when Grid consumed it
                        escape_leaked = ui.input(|i| i.key_pressed(Key::Escape));
                    });
                },
            );
            let copies: Vec<String> = out
                .platform_output
                .commands
                .into_iter()
                .filter_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(t) => Some(t),
                    _ => None,
                })
                .collect();
            (
                first_cell_pos,
                body_rect,
                filter_rect,
                vis_range,
                escape_leaked,
                copies,
            )
        };

        let _ = run_frame(0.0, vec![]);
        let (cell01, body_rect, filter_rect, _, _, _) = run_frame(0.05, vec![]);

        // Press on row 0 col 1 and drag far below viewport across multiple frames -> auto-scrolls down!
        let _ = run_frame(
            0.10,
            vec![
                Event::PointerMoved(cell01),
                Event::PointerButton {
                    pos: cell01,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let below = egui::pos2(cell01.x, body_rect.bottom() + 90.0);
        for step in 1..=10 {
            let _ = run_frame(0.10 + step as f64 * 0.06, vec![Event::PointerMoved(below)]);
        }
        let (_, _, _, vis_down, _, _) = run_frame(0.80, vec![Event::PointerMoved(below)]);
        assert!(
            vis_down.1 >= 15,
            "Dragging below viewport should auto-scroll down past row 15, got {vis_down:?}"
        );

        // Now drag back above viewport -> auto-scrolls back up to row 0!
        let above = egui::pos2(cell01.x, body_rect.top() - 90.0);
        for step in 1..=12 {
            let _ = run_frame(0.85 + step as f64 * 0.06, vec![Event::PointerMoved(above)]);
        }
        let (_, _, _, vis_up, _, _) = run_frame(
            1.65,
            vec![
                Event::PointerMoved(above),
                Event::PointerButton {
                    pos: above,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert_eq!(
            vis_up.0, 0,
            "Dragging above viewport should scroll back to row 0"
        );

        // Pressing Escape clears grid selection AND consumes Key::Escape so fullscreen doesn't exit
        let (_, _, _, _, escape_leaked, _) = run_frame(
            1.75,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(
            !escape_leaked,
            "Grid Escape must be consumed without leaking downstream"
        );

        // Clicking filter TextEdit transfers focus so Copy is owned exclusively by TextEdit
        let _ = run_frame(
            1.85,
            vec![
                Event::PointerMoved(filter_rect.center()),
                Event::PointerButton {
                    pos: filter_rect.center(),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: filter_rect.center(),
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let (_, _, _, _, _, copies_after_blur) = run_frame(1.95, vec![Event::Copy]);
        assert!(
            copies_after_blur.len() <= 1,
            "At most one focused widget may emit CopyText, got {copies_after_blur:?}"
        );
    }

    #[test]
    fn ctrl_a_selects_all_respecting_focus_across_multiple_grids() {
        use egui::{Event, Key, Modifiers, PointerButton};
        use egui_extras::{Column, TableBuilder};

        let ctx = egui::Context::default();
        let headers = ["#", "Val"];
        let mut filter_text = String::from("abc");

        let mut run_frame = |time: f64, modifiers: Modifiers, events: Vec<Event>| {
            let mut a_all = false;
            let mut b_all = false;
            let mut b_cell_pos = egui::Pos2::ZERO;
            let mut filter_rect = egui::Rect::NOTHING;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(600.0, 500.0),
                )),
                time: Some(time),
                modifiers,
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    filter_rect = ui.text_edit_singleline(&mut filter_text).rect;

                    let mut grid_a =
                        Grid::new(ui, "multi_grid_a", &headers, vec![1, 2, 3], |r, c| {
                            Cell::text(format!("A{r}_{c}"))
                        });
                    let out_a = ui.scope(|ui| {
                        TableBuilder::new(ui)
                            .id_salt("multi_tbl_a")
                            .vscroll(false)
                            .column(Column::exact(60.0))
                            .column(Column::exact(100.0))
                            .body(|body| {
                                body.rows(20.0, 3, |mut row| {
                                    let r = row.index();
                                    for c in 0..2 {
                                        let resp = grid_a.column(&mut row, false, |ui| {
                                            ui.label(format!("A{r}_{c}"));
                                        });
                                        grid_a.cell(&resp, r, c);
                                    }
                                });
                            });
                    });
                    let _ = grid_a.finish(ui, out_a.response.rect);
                    a_all = grid_a.is_all_selected();

                    ui.add_space(12.0);

                    let mut grid_b =
                        Grid::new(ui, "multi_grid_b", &headers, vec![10, 20], |r, c| {
                            Cell::text(format!("B{r}_{c}"))
                        });
                    let out_b = ui.scope(|ui| {
                        TableBuilder::new(ui)
                            .id_salt("multi_tbl_b")
                            .vscroll(false)
                            .column(Column::exact(60.0))
                            .column(Column::exact(100.0))
                            .body(|body| {
                                body.rows(20.0, 2, |mut row| {
                                    let r = row.index();
                                    for c in 0..2 {
                                        let resp = grid_b.column(&mut row, false, |ui| {
                                            ui.label(format!("B{r}_{c}"));
                                        });
                                        if r == 0 && c == 1 {
                                            b_cell_pos = resp.rect.center();
                                        }
                                        grid_b.cell(&resp, r, c);
                                    }
                                });
                            });
                    });
                    let _ = grid_b.finish(ui, out_b.response.rect);
                    b_all = grid_b.is_all_selected();
                });
            });
            (a_all, b_all, b_cell_pos, filter_rect)
        };

        let _ = run_frame(0.0, Modifiers::NONE, vec![]);
        let (_, _, b_cell_pos, filter_rect) = run_frame(0.05, Modifiers::NONE, vec![]);

        // Focus Grid B by clicking its cell, then press Ctrl+A -> Grid B selects all, Grid A does NOT steal it.
        let _ = run_frame(
            0.10,
            Modifiers::NONE,
            vec![
                Event::PointerMoved(b_cell_pos),
                Event::PointerButton {
                    pos: b_cell_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let _ = run_frame(
            0.12,
            Modifiers::NONE,
            vec![Event::PointerButton {
                pos: b_cell_pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        let (a_all, b_all, _, _) = run_frame(
            0.15,
            Modifiers::COMMAND,
            vec![Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
        );
        assert!(
            !a_all,
            "Unfocused Grid A must not steal Ctrl+A when Grid B holds focus"
        );
        assert!(b_all, "Focused Grid B must select all rows/cells on Ctrl+A");

        // Clear Grid B with Escape, focus the TextEdit, and press Ctrl+A -> neither grid selects all.
        let _ = run_frame(
            0.20,
            Modifiers::NONE,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        let _ = run_frame(
            0.25,
            Modifiers::NONE,
            vec![
                Event::PointerMoved(filter_rect.center()),
                Event::PointerButton {
                    pos: filter_rect.center(),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: filter_rect.center(),
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let (a_all_txt, b_all_txt, _, _) = run_frame(
            0.30,
            Modifiers::COMMAND,
            vec![Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
        );
        assert!(
            !a_all_txt && !b_all_txt,
            "Ctrl+A inside a focused TextEdit must not select grid cells"
        );
    }
}
