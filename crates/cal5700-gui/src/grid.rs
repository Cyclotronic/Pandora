//! Standalone interactive data grid for Pandora metrology applications.
//!
//! Provides high-density tabular data presentation, keyboard navigation,
//! rectangular and disjoint selection, single-border highlight rendering,
//! clipboard serializers (display, headered, and machine formats with CSV/TSV
//! escaping and formula injection defense), auto-scrolling, summary statistics,
//! and cell inspection.

use egui::{Color32, Id, Key, Modifiers, Rect, Response, Sense, Stroke, Ui};
use std::collections::{BTreeSet, HashMap};

/// Represents the content and metrology semantics of an individual grid cell.
#[derive(Clone, Debug, PartialEq)]
pub enum CellKind {
    /// Arbitrary human-readable text.
    Text,
    /// Finite raw floating point number with an associated physical unit.
    Number { raw: f64, unit: String },
    /// Empty or missing measurement value.
    Empty,
    /// Compound cell containing multiple subfields (e.g., nominal + deviation + uncertainty).
    /// Field labels include physical units.
    Compound { fields: Vec<(String, Option<f64>)> },
}

/// Grid cell with display representation and typed data semantics.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub display: String,
    pub kind: CellKind,
}

impl Cell {
    /// Creates a plain text cell.
    pub fn text(display: impl ToString) -> Self {
        Self {
            display: display.to_string(),
            kind: CellKind::Text,
        }
    }

    /// Creates a numeric cell with raw measurement value and unit.
    pub fn number(display: impl ToString, raw: f64, unit: &str) -> Self {
        Self {
            display: display.to_string(),
            kind: CellKind::Number {
                raw,
                unit: unit.to_string(),
            },
        }
    }

    /// Creates an empty cell with placeholder display text.
    pub fn empty(display: impl ToString) -> Self {
        Self {
            display: display.to_string(),
            kind: CellKind::Empty,
        }
    }

    /// Creates a compound cell with multiple labeled subfields.
    /// Each field label is expected to contain its respective units.
    pub fn compound(display: impl ToString, fields: Vec<(&str, Option<f64>)>) -> Self {
        Self {
            display: display.to_string(),
            kind: CellKind::Compound {
                fields: fields
                    .into_iter()
                    .map(|(label, val)| (label.to_string(), val))
                    .collect(),
            },
        }
    }
}

/// Selection mode of the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SelectionMode {
    /// Contiguous or disjoint row selection.
    Row,
    /// 2D rectangular cell selection.
    Range,
    /// Column selection.
    Column,
}

/// Persistent and interactive state of the grid across frames.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct GridState {
    pub focused_cell: Option<(usize, usize)>,
    pub anchor_cell: Option<(usize, usize)>,
    pub selected_rows: BTreeSet<usize>,
    pub selected_cols: BTreeSet<usize>,
    pub range_start: Option<(usize, usize)>,
    pub range_end: Option<(usize, usize)>,
    pub mode: Option<SelectionMode>,
    pub scroll_target: Option<usize>,
    pub editing_cell: Option<(usize, usize)>,
    pub edit_buffer: String,
    pub dragging: bool,
    pub next_scroll: f64,
    pub active_record: Option<usize>,
    pub is_focused: bool,
}

/// Selection statistics computed over numeric cells.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectionSummary {
    pub total_cells: usize,
    pub row_count: usize,
    pub col_count: usize,
    pub numeric_count: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub common_unit: Option<String>,
}

/// Formats a finite IEEE-754 float as strict ASCII without a leading `+` sign.
pub fn format_raw_numeric(val: f64) -> String {
    if val.is_finite() {
        val.to_string()
    } else {
        String::new()
    }
}

/// Formula injection defense for spreadsheet exports.
/// Prepends `'` if a text field starts with `=`, `+`, `-`, `@`, `\t`, or `\r`.
pub fn defend_formula(s: &str) -> String {
    if s.trim_start().starts_with(['=', '+', '-', '@'])
        || s.starts_with('+')
        || s.starts_with('-')
        || s.starts_with('@')
        || s.starts_with('\t')
        || s.starts_with('\r')
    {
        format!("'{}", s)
    } else {
        s.to_string()
    }
}

/// Keep a single physical field even for multiline protocol and log cells.
pub fn escape_tsv_field(s: &str) -> String {
    s.replace('\0', "\\0")
        .replace('\t', "\\t")
        .replace("\r\n", "\\n")
        .replace(['\r', '\n'], "\\n")
}

/// Serializes grid contents to TSV in human-displayed format without trailing newline.
pub fn serialize_tsv_display<F>(
    rows: &[usize],
    cols: &[usize],
    include_headers: bool,
    headers: &[String],
    cell_fn: &F,
) -> String
where
    F: Fn(usize, usize) -> Cell,
{
    let mut lines = Vec::new();

    if include_headers {
        let header_line = cols
            .iter()
            .map(|&c| {
                let h = headers.get(c).map(|s| s.as_str()).unwrap_or("");
                escape_tsv_field(h)
            })
            .collect::<Vec<_>>()
            .join("\t");
        lines.push(header_line);
    }

    for &r in rows {
        let row_line = cols
            .iter()
            .map(|&c| {
                let cell = cell_fn(r, c);
                escape_tsv_field(&cell.display)
            })
            .collect::<Vec<_>>()
            .join("\t");
        lines.push(row_line);
    }

    lines.join("\n")
}

/// Serializes grid contents to machine-readable TSV format with headers and no trailing newline.
/// Includes formula defense, raw finite ASCII numbers without plus, unit preservation,
/// and compound subfield expansion.
pub fn serialize_tsv_machine<F>(
    rows: &[usize],
    cols: &[usize],
    headers: &[String],
    cell_fn: &F,
) -> String
where
    F: Fn(usize, usize) -> Cell,
{
    // Determine the schema from all selected records, including mixed ranges.
    let mut schema = Vec::new();
    let mut names = Vec::new();
    for &c in cols {
        let mut fields = Vec::new();
        let mut units = BTreeSet::new();
        for &r in rows {
            match cell_fn(r, c).kind {
                CellKind::Number { unit, .. } => {
                    units.insert(unit);
                }
                CellKind::Compound { fields: parts } => {
                    for (k, _) in parts {
                        if !fields.contains(&k) {
                            fields.push(k)
                        }
                    }
                }
                _ => {}
            }
        }
        let mixed = units.len() > 1;
        if fields.is_empty() {
            let h = &headers[c];
            let unit = units.first().map(String::as_str).unwrap_or("");
            names.push(
                if mixed || unit.is_empty() || h.ends_with(&format!("[{unit}]")) {
                    h.clone()
                } else {
                    format!("{h} [{unit}]")
                },
            );
            if mixed {
                names.push(format!("{h} unit"));
            }
        } else {
            names.extend(fields.iter().cloned());
        }
        schema.push((c, mixed, fields));
    }
    let join = |values: Vec<String>| {
        values
            .iter()
            .map(|s| escape_tsv_field(s))
            .collect::<Vec<_>>()
            .join("\t")
    };
    let mut lines = vec![join(names)];
    for &r in rows {
        let mut values = Vec::new();
        for (c, mixed, fields) in &schema {
            let cell = cell_fn(r, *c);
            if !fields.is_empty() {
                for name in fields {
                    let value = match &cell.kind {
                        CellKind::Compound { fields } => {
                            fields.iter().find(|(k, _)| k == name).and_then(|(_, v)| *v)
                        }
                        _ => None,
                    };
                    values.push(value.map(format_raw_numeric).unwrap_or_default());
                }
                continue;
            }
            let (v, u) = match cell.kind {
                CellKind::Number { raw, unit } => (format_raw_numeric(raw), unit),
                CellKind::Text => (defend_formula(&cell.display), String::new()),
                _ => Default::default(),
            };
            values.push(v);
            if *mixed {
                values.push(u);
            }
        }
        lines.push(join(values));
    }
    lines.join("\n")
}

/// Generic, lazy-evaluating high-density table grid.
pub struct Grid<F = fn(usize, usize) -> Cell>
where
    F: Fn(usize, usize) -> Cell,
{
    pub id: Id,
    pub focus_id: Id,
    pub headers: Vec<String>,
    pub ids: Vec<u64>,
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
        let id = ui.make_persistent_id(name);
        let focus_id = id.with("focus_lock");
        let headers: Vec<String> = headers.iter().map(|h| h.as_ref().to_string()).collect();

        let state = ui
            .ctx()
            .data_mut(|d| d.get_temp_mut_or_default::<GridState>(id).clone());

        let mut clean_state = state;
        ui.ctx().data_mut(|d| {
            let previous = d.get_temp_mut_or_default::<Vec<u64>>(id.with("records"));
            if *previous != ids {
                if ids.is_empty() {
                    clean_state = GridState::default();
                } else if !previous.is_empty()
                    && ids.len() > previous.len()
                    && ids[..previous.len()] == previous[..]
                {
                    // O(1) pure append fast-path (e.g. live calibration / sweep points arriving).
                } else if !previous.is_empty()
                    && ids.len() > previous.len()
                    && ids[ids.len() - previous.len()..] == previous[..]
                {
                    // O(|selected|) pure prepend fast-path (e.g. 50,000+ live I/O & activity log frames).
                    let delta = ids.len() - previous.len();
                    clean_state.selected_rows = clean_state
                        .selected_rows
                        .iter()
                        .map(|&r| r + delta)
                        .collect();
                    clean_state.anchor_cell = clean_state.anchor_cell.map(|(r, c)| (r + delta, c));
                    clean_state.focused_cell =
                        clean_state.focused_cell.map(|(r, c)| (r + delta, c));
                    clean_state.editing_cell =
                        clean_state.editing_cell.map(|(r, c)| (r + delta, c));
                    clean_state.range_start = clean_state.range_start.map(|(r, c)| (r + delta, c));
                    clean_state.range_end = clean_state.range_end.map(|(r, c)| (r + delta, c));
                    clean_state.active_record = clean_state.active_record.map(|r| r + delta);
                } else {
                    let mut positions = HashMap::new();
                    if clean_state.mode.is_some()
                        || clean_state.focused_cell.is_some()
                        || clean_state.editing_cell.is_some()
                        || clean_state.active_record.is_some()
                    {
                        positions.extend(ids.iter().enumerate().map(|(i, &k)| (k, i)));
                    }
                    let resolve =
                        |i: usize| previous.get(i).and_then(|k| positions.get(k)).copied();
                    let point =
                        |p: Option<(usize, usize)>| p.and_then(|(r, c)| resolve(r).map(|i| (i, c)));
                    clean_state.selected_rows = clean_state
                        .selected_rows
                        .iter()
                        .filter_map(|&r| resolve(r))
                        .collect();
                    if clean_state.mode == Some(SelectionMode::Row)
                        && clean_state.selected_rows.is_empty()
                    {
                        clean_state.mode = None;
                    }
                    clean_state.anchor_cell = point(clean_state.anchor_cell);
                    clean_state.focused_cell = point(clean_state.focused_cell);
                    clean_state.editing_cell = point(clean_state.editing_cell);
                    clean_state.active_record = clean_state.active_record.and_then(resolve);
                    if let (Some(a), Some(b)) = (clean_state.range_start, clean_state.range_end) {
                        let mut mapped: Vec<_> =
                            (a.0.min(b.0)..=a.0.max(b.0)).filter_map(resolve).collect();
                        mapped.sort_unstable();
                        if let (Some(&lo), Some(&hi)) = (mapped.first(), mapped.last()) {
                            if hi - lo + 1 == mapped.len() {
                                clean_state.range_start = Some((lo, a.1));
                                clean_state.range_end = Some((hi, b.1));
                            } else {
                                clean_state = GridState::default();
                            }
                        } else if clean_state.mode == Some(SelectionMode::Range) {
                            clean_state = GridState::default();
                        }
                    }
                }
                if let Some((er, ec)) = clean_state.editing_cell {
                    if er < ids.len() && ec < headers.len() {
                        clean_state.edit_buffer = cell_fn(er, ec).display;
                    } else {
                        clean_state.editing_cell = None;
                        clean_state.edit_buffer.clear();
                    }
                }
                *previous = ids.clone();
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
        self.state.mode == Some(SelectionMode::Row) && self.state.selected_rows.contains(&r)
    }
    pub fn selected_rows(&self) -> Vec<usize> {
        if self.state.mode == Some(SelectionMode::Row) {
            self.state.selected_rows.iter().copied().collect()
        } else {
            Vec::new()
        }
    }

    /// Disables egui selectable labels inside individual cells to allow uninterrupted
    /// drag selection, row clicks, and custom context menus.
    pub fn column(
        &self,
        row: &mut egui_extras::TableRow<'_, '_>,
        header: bool,
        contents: impl FnOnce(&mut Ui),
    ) -> Response {
        // TableRow::col's child Ui response can refer to last frame's content-sized
        // rectangle. Give the whole allocated cell one stable interaction owner.
        let id = self.id.with((header, row.index(), row.col_index()));
        let mut response = None;
        row.col(|ui| {
            ui.style_mut().interaction.selectable_labels = false;
            response = Some(ui.interact(ui.max_rect(), id, Grid::sense()));
            contents(ui);
        });
        response.expect("table column closure runs synchronously")
    }

    pub fn compute_summary(&self) -> SelectionSummary {
        let (rows, cols) = self.get_selected_row_col_slices();
        let mut summary = SelectionSummary {
            total_cells: rows.len() * cols.len(),
            row_count: rows.len(),
            col_count: cols.len(),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            ..Default::default()
        };

        let mut unit_mismatch = false;
        let mut first_unit: Option<String> = None;

        for &r in &rows {
            for &c in &cols {
                let cell = (self.cell_fn)(r, c);
                if let CellKind::Number { raw, unit } = cell.kind {
                    if raw.is_finite() {
                        summary.numeric_count += 1;
                        summary.sum += raw;
                        if raw < summary.min {
                            summary.min = raw;
                        }
                        if raw > summary.max {
                            summary.max = raw;
                        }

                        if !unit.is_empty() {
                            if let Some(ref u) = first_unit {
                                if u != &unit {
                                    unit_mismatch = true;
                                }
                            } else {
                                first_unit = Some(unit);
                            }
                        }
                    }
                }
            }
        }

        if summary.numeric_count > 0 {
            summary.avg = summary.sum / summary.numeric_count as f64;
            if !unit_mismatch {
                summary.common_unit = first_unit;
            }
        } else {
            summary.min = 0.0;
            summary.max = 0.0;
        }

        summary
    }

    /// Resolves the current row and column index sets represented by the selection.
    fn get_selected_row_col_slices(&self) -> (Vec<usize>, Vec<usize>) {
        let num_rows = self.ids.len();
        let num_cols = self.headers.len();

        match self.state.mode {
            Some(SelectionMode::Row) => {
                let rows: Vec<usize> = self.state.selected_rows.iter().copied().collect();
                let cols: Vec<usize> = (0..num_cols).collect();
                (rows, cols)
            }
            Some(SelectionMode::Column) => {
                let rows: Vec<usize> = (0..num_rows).collect();
                let cols: Vec<usize> = self.state.selected_cols.iter().copied().collect();
                (rows, cols)
            }
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.state.range_start, self.state.range_end) {
                    let min_r = start.0.min(end.0);
                    let max_r = start.0.max(end.0).min(num_rows.saturating_sub(1));
                    let min_c = start.1.min(end.1);
                    let max_c = start.1.max(end.1).min(num_cols.saturating_sub(1));
                    let rows: Vec<usize> = (min_r..=max_r).collect();
                    let cols: Vec<usize> = (min_c..=max_c).collect();
                    (rows, cols)
                } else {
                    (Vec::new(), Vec::new())
                }
            }
            None => {
                if let Some((r, c)) = self.state.focused_cell {
                    (vec![r], vec![c])
                } else {
                    (Vec::new(), Vec::new())
                }
            }
        }
    }

    /// Renders the toolbar containing search, quick copy actions, selection statistics, and reset.
    pub fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let (nr,nc)=match self.state.mode{
                Some(SelectionMode::Row)=>(self.state.selected_rows.len(),self.headers.len()),
                Some(SelectionMode::Column)=>(self.ids.len(),self.state.selected_cols.len()),
                Some(SelectionMode::Range)=>match (self.state.range_start,self.state.range_end){
                    (Some(a),Some(b))=>(a.0.abs_diff(b.0)+1,a.1.abs_diff(b.1)+1),
                    _=>(0,0)
                },
                None=>(0,0)
            };
            let active=nr>0&&nc>0;
            let summary=if !active {"Select cells".into()}else if nr==1 && nc==1{"1 cell".into()}else{format!("{nr} × {nc}")};
            ui.add_sized([92.,18.],egui::Label::new(summary).selectable(false)).on_hover_text("Drag for cells, use the first column for rows, Ctrl/Cmd-click for disjoint rows. Shift extends the selection.");
            ui.add_enabled_ui(active, |ui| {
                for (label, h, m) in [
                    ("Copy", false, false),
                    ("Copy with Headers", true, false),
                    ("Copy Data", true, true),
                ] {
                    if ui.small_button(label).on_hover_text(if m{"Numeric data with units in headers or adjacent columns (Ctrl/Cmd+Shift+D)"}else if h{"As displayed with column names (Ctrl/Cmd+Shift+H)"}else{"As displayed without headers (Ctrl/Cmd+C)"}).clicked() {
                        self.copy_to_clipboard(ui, h, m);
                    }
                }
            });
            if ui.add_enabled(!self.ids.is_empty(),egui::Button::new("Copy Table with Headers").small()).clicked() {
                self.copy_table(ui);
            }
        });
    }

    fn copy_table(&self, ui: &Ui) {
        ui.ctx().copy_text(serialize_tsv_display(
            &(0..self.ids.len()).collect::<Vec<_>>(),
            &(0..self.headers.len()).collect::<Vec<_>>(),
            true,
            &self.headers,
            &self.cell_fn,
        ));
    }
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
    }
    fn press(&mut self, r: usize, c: usize, mods: Modifiers) {
        let anchor = self.state.anchor_cell.unwrap_or((r, c));
        let rows =
            c == 0 || mods.command || (mods.shift && self.state.mode == Some(SelectionMode::Row));
        if rows {
            if mods.shift {
                if !mods.command {
                    self.state.selected_rows.clear();
                }
                self.state
                    .selected_rows
                    .extend(anchor.0.min(r)..=anchor.0.max(r));
            } else if mods.command {
                if self.state.mode == Some(SelectionMode::Range) {
                    self.state.selected_rows.insert(anchor.0);
                }
                if !self.state.selected_rows.insert(r) {
                    self.state.selected_rows.remove(&r);
                }
            } else {
                self.state.selected_rows = BTreeSet::from([r]);
            }
            self.state.mode = Some(SelectionMode::Row);
            self.state.range_start = None;
            self.state.range_end = None;
        } else {
            self.clear_selection();
            self.state.mode = Some(SelectionMode::Range);
            self.state.range_start = Some(if mods.shift { anchor } else { (r, c) });
            self.state.range_end = Some((r, c));
        }
        self.state.anchor_cell = Some(if mods.shift { anchor } else { (r, c) });
        self.state.focused_cell = Some((r, c));
        self.newly_activated = Some(r);
    }
    pub fn cell(&mut self, resp: &Response, r: usize, c: usize) {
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
        if resp.secondary_clicked() && !is_cell_selected {
            self.acquire(&resp.ctx);
            self.press(r, c, Modifiers::NONE);
        }
        if resp.double_clicked() {
            self.newly_activated = Some(r);
            self.state.editing_cell = Some((r, c));
            self.state.edit_buffer = (self.cell_fn)(r, c).display;
        }

        resp.context_menu(|ui| {
            let cell = (self.cell_fn)(r, c);
            if ui.button("Copy Cell").clicked() {
                ui.ctx().copy_text(cell.display.clone());
                ui.close_menu();
            }

            if let CellKind::Number { raw, .. } = cell.kind {
                if ui.button("Copy Numeric Value Only").clicked() {
                    ui.ctx().copy_text(format_raw_numeric(raw));
                    ui.close_menu();
                }
            }
            if ui.button("Copy Row").clicked() {
                ui.ctx().copy_text(serialize_tsv_display(
                    &[r],
                    &(0..self.headers.len()).collect::<Vec<_>>(),
                    false,
                    &self.headers,
                    &self.cell_fn,
                ));
                ui.close_menu();
            }
            if ui.button("Copy Table with Headers").clicked() {
                self.copy_table(ui);
                ui.close_menu();
            }
            if ui.button("Copy Selected (Display)").clicked() {
                self.copy_to_clipboard(ui, false, false);
                ui.close_menu();
            }

            if ui.button("Copy Selected with Headers").clicked() {
                self.copy_to_clipboard(ui, true, false);
                ui.close_menu();
            }

            if ui.button("Copy Machine Raw (TSV)").clicked() {
                self.copy_to_clipboard(ui, true, true);
                ui.close_menu();
            }

            ui.separator();

            if ui.button("Inspect Substring (F2)").clicked() {
                self.state.editing_cell = Some((r, c));
                self.state.edit_buffer = cell.display.clone();
                ui.close_menu();
            }

            if ui.button("Select Row").clicked() {
                self.state.mode = Some(SelectionMode::Row);
                self.state.selected_rows.clear();
                self.state.selected_rows.insert(r);
                ui.close_menu();
            }

            if ui.button("Select Column").clicked() {
                self.state.mode = Some(SelectionMode::Column);
                self.state.selected_cols.clear();
                self.state.selected_cols.insert(c);
                ui.close_menu();
            }

            if ui.button("Select All (Ctrl+A)").clicked() {
                self.select_all();
                ui.close_menu();
            }
        });

        self.paint_cell_highlights(resp, r, c);
    }

    /// Determines if cell `(r, c)` is part of the current active selection.
    pub fn is_cell_selected(&self, r: usize, c: usize) -> bool {
        match self.state.mode {
            Some(SelectionMode::Row) => self.state.selected_rows.contains(&r),
            Some(SelectionMode::Column) => self.state.selected_cols.contains(&c),
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.state.range_start, self.state.range_end) {
                    let min_r = start.0.min(end.0);
                    let max_r = start.0.max(end.0);
                    let min_c = start.1.min(end.1);
                    let max_c = start.1.max(end.1);
                    r >= min_r && r <= max_r && c >= min_c && c <= max_c
                } else {
                    false
                }
            }
            None => self.state.focused_cell == Some((r, c)),
        }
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
        let num_cols = self.headers.len();
        match self.state.mode {
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.state.range_start, self.state.range_end) {
                    let min_r = start.0.min(end.0);
                    let max_r = start.0.max(end.0);
                    let min_c = start.1.min(end.1);
                    let max_c = start.1.max(end.1);

                    (r == min_r, r == max_r, c == min_c, c == max_c)
                } else {
                    (true, true, true, true)
                }
            }
            Some(SelectionMode::Row) => {
                let top = r == 0 || !self.state.selected_rows.contains(&(r - 1));
                let bottom = !self.state.selected_rows.contains(&(r + 1));
                let left = c == 0;
                let right = c + 1 == num_cols;
                (top, bottom, left, right)
            }
            Some(SelectionMode::Column) => {
                let left = c == 0 || !self.state.selected_cols.contains(&(c - 1));
                let right = !self.state.selected_cols.contains(&(c + 1));
                let top = r == 0;
                let bottom = r + 1 == self.ids.len();
                (top, bottom, left, right)
            }
            None => (true, true, true, true),
        }
    }

    /// Selects all rows and cells visible in the table.
    pub fn select_all(&mut self) {
        self.clear_selection();
        let num_rows = self.ids.len();
        let num_cols = self.headers.len();
        if num_rows > 0 && num_cols > 0 {
            self.state.mode = Some(SelectionMode::Range);
            self.state.range_start = Some((0, 0));
            self.state.range_end = Some((num_rows - 1, num_cols - 1));
            self.state.anchor_cell = Some((0, 0));
            self.state.focused_cell = Some((0, 0));
        }
    }

    /// Clears any active selection.
    pub fn clear_selection(&mut self) {
        self.state.focused_cell = None;
        self.state.anchor_cell = None;
        self.state.selected_rows.clear();
        self.state.selected_cols.clear();
        self.state.range_start = None;
        self.state.range_end = None;
        self.state.mode = None;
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
            ui.painter().rect_stroke(
                inner_rect,
                0.,
                Stroke::new(1_f32, ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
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
        let (pointer, down, now, focused) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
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
    fn test_cell_constructors() {
        let text_cell = Cell::text("5700A Calibrator");
        assert_eq!(text_cell.display, "5700A Calibrator");
        assert_eq!(text_cell.kind, CellKind::Text);

        let num_cell = Cell::number("10.000000 V", 10.0, "V");
        assert_eq!(num_cell.display, "10.000000 V");
        match num_cell.kind {
            CellKind::Number { raw, unit } => {
                assert_eq!(raw, 10.0);
                assert_eq!(unit, "V");
            }
            _ => panic!("Expected Number kind"),
        }

        let empty_cell = Cell::empty("--");
        assert_eq!(empty_cell.display, "--");
        assert_eq!(empty_cell.kind, CellKind::Empty);

        let compound_cell = Cell::compound(
            "10 V (+2.5 ppm)",
            vec![("Nominal [V]", Some(10.0)), ("Deviation [ppm]", Some(2.5))],
        );
        assert_eq!(compound_cell.display, "10 V (+2.5 ppm)");
        match compound_cell.kind {
            CellKind::Compound { fields } => {
                assert_eq!(fields.len(), 2);
                assert_eq!(fields[0], ("Nominal [V]".to_string(), Some(10.0)));
                assert_eq!(fields[1], ("Deviation [ppm]".to_string(), Some(2.5)));
            }
            _ => panic!("Expected Compound kind"),
        }
    }

    #[test]
    fn test_format_raw_numeric() {
        assert_eq!(format_raw_numeric(42.0), "42");
        assert_eq!(format_raw_numeric(-0.00125), "-0.00125");
        assert_eq!(format_raw_numeric(f64::NAN), "");
        assert_eq!(format_raw_numeric(f64::INFINITY), "");
        assert_eq!(format_raw_numeric(f64::NEG_INFINITY), "");
    }

    #[test]
    fn test_defend_formula() {
        assert_eq!(defend_formula("Normal Text"), "Normal Text");
        assert_eq!(defend_formula("=SUM(A1:A10)"), "'=SUM(A1:A10)");
        assert_eq!(defend_formula("+12345"), "'+12345");
        assert_eq!(defend_formula("-54321"), "'-54321");
        assert_eq!(defend_formula("@EXEC"), "'@EXEC");
        assert_eq!(defend_formula("\tTabbed"), "'\tTabbed");
        assert_eq!(defend_formula("\rReturn"), "'\rReturn");
    }

    #[test]
    fn test_escape_tsv_field() {
        assert_eq!(escape_tsv_field("standard"), "standard");
        assert_eq!(escape_tsv_field("hello\tworld"), "hello\\tworld");
        assert_eq!(escape_tsv_field("line1\nline2"), "line1\\nline2");
    }

    #[test]
    fn test_serialize_tsv_display_no_headers() {
        let headers = vec![
            "#".to_string(),
            "Instrument".to_string(),
            "Reading".to_string(),
        ];
        let cell_fn = |r: usize, c: usize| -> Cell {
            match (r, c) {
                (0, 0) => Cell::text("1"),
                (0, 1) => Cell::text("Fluke 5720A"),
                (0, 2) => Cell::number("10.000002 V", 10.000002, "V"),
                (1, 0) => Cell::text("2"),
                (1, 1) => Cell::text("HP 3458A"),
                (1, 2) => Cell::number("9.999998 V", 9.999998, "V"),
                _ => Cell::empty(""),
            }
        };

        let tsv = serialize_tsv_display(&[0, 1], &[0, 1, 2], false, &headers, &cell_fn);
        assert!(!tsv.ends_with('\n'));
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "1\tFluke 5720A\t10.000002 V");
        assert_eq!(lines[1], "2\tHP 3458A\t9.999998 V");
    }

    #[test]
    fn test_serialize_tsv_display_with_headers() {
        let headers = vec![
            "#".to_string(),
            "Instrument".to_string(),
            "Status".to_string(),
        ];
        let cell_fn = |r: usize, c: usize| -> Cell {
            match (r, c) {
                (0, 0) => Cell::text("1"),
                (0, 1) => Cell::text("Datron 4708"),
                (0, 2) => Cell::text("LOCKED"),
                _ => Cell::empty(""),
            }
        };

        let tsv = serialize_tsv_display(&[0], &[0, 1, 2], true, &headers, &cell_fn);
        assert!(!tsv.ends_with('\n'));
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "#\tInstrument\tStatus");
        assert_eq!(lines[1], "1\tDatron 4708\tLOCKED");
    }

    #[test]
    fn test_serialize_tsv_machine() {
        let headers = vec![
            "#".to_string(),
            "Standard".to_string(),
            "Output".to_string(),
            "Detail".to_string(),
        ];
        let cell_fn = |r: usize, c: usize| -> Cell {
            match (r, c) {
                (0, 0) => Cell::text("1"),
                (0, 1) => Cell::text("=RiskCommand"),
                (0, 2) => Cell::number("10.000000 V", 10.0, "V"),
                (0, 3) => Cell::compound(
                    "Primary",
                    vec![("Nominal [V]", Some(10.0)), ("Noise [uV]", Some(0.12))],
                ),
                _ => Cell::empty(""),
            }
        };

        let tsv = serialize_tsv_machine(&[0], &[0, 1, 2, 3], &headers, &cell_fn);
        assert!(!tsv.ends_with('\n'));
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "#\tStandard\tOutput [V]\tNominal [V]\tNoise [uV]");
        assert_eq!(lines[1], "1\t'=RiskCommand\t10\t10\t0.12");
    }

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
            ids,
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
    fn test_row_selection_helpers() {
        let headers = vec!["#".to_string(), "Data".to_string()];
        let ids = vec![1, 2, 3, 4, 5];
        let cell_fn = |r: usize, _c: usize| Cell::text(format!("Row {}", r));

        let grid = Grid {
            id: Id::new("test_grid_rows"),
            focus_id: Id::new("test_grid_rows_focus"),
            headers,
            ids,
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
            ids,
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
}
