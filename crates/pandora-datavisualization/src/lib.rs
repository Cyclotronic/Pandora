//! Renderer-independent table model for Pandora data views.
//!
//! Typed cells, selection state and its rules, selection summaries, and the
//! clipboard text builders (display, headered, and machine formats with TSV
//! escaping and formula injection defense). Nothing here depends on a GUI
//! toolkit, so desktop views, web views, and reports share identical semantics.
//!
//! Boundary: this crate depends on `serde` only. It must not depend on any GUI
//! or plotting toolkit, and the tests at the bottom of this file enforce that.

pub mod linked;
pub use linked::{
    row_key, separate_repeated_keys, LinkedSelection, RecordKey, Resolution, RowLink, SampleKey,
};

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
    /// View-only column sort. Never written to any file; `None` shows procedure order.
    #[serde(skip)]
    pub sort: Option<SortSpec>,
}

/// Direction of a view-only column sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// Column and direction of a view-only sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub column: usize,
    pub direction: SortDirection,
}

impl SortSpec {
    /// Next state after a click on the header of `column`: ascending, then descending,
    /// then back to procedure order (`None`). A different column starts at ascending.
    pub fn cycle(current: Option<SortSpec>, column: usize) -> Option<SortSpec> {
        let direction = match current {
            Some(s) if s.column == column => match s.direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => return None,
            },
            _ => SortDirection::Ascending,
        };
        Some(SortSpec { column, direction })
    }

    /// Header indicator for `column` under this sort: a small triangle, or `""`.
    pub fn marker(sort: Option<SortSpec>, column: usize) -> &'static str {
        match sort {
            Some(s) if s.column == column => match s.direction {
                SortDirection::Ascending => " ▲",
                SortDirection::Descending => " ▼",
            },
            _ => "",
        }
    }
}

/// What a cell contributes to a sort.
#[derive(Clone, Debug, PartialEq)]
enum SortKey {
    /// Empty, blank or NaN cells; these always sort last.
    Missing,
    Number(f64),
    Text(String),
}

fn sort_key(cell: &Cell) -> SortKey {
    match &cell.kind {
        CellKind::Number { raw, .. } if !raw.is_nan() => SortKey::Number(*raw),
        CellKind::Compound { fields } => fields
            .iter()
            .find_map(|(_, v)| v.filter(|v| !v.is_nan()))
            .map_or(SortKey::Missing, SortKey::Number),
        CellKind::Text => {
            let text = cell.display.trim();
            if text.is_empty() {
                SortKey::Missing
            } else {
                SortKey::Text(text.to_lowercase())
            }
        }
        CellKind::Number { .. } | CellKind::Empty => SortKey::Missing,
    }
}

fn compare_keys(a: &SortKey, b: &SortKey, direction: SortDirection) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let ordered = match (a, b) {
        (SortKey::Missing, SortKey::Missing) => return Ordering::Equal,
        (SortKey::Missing, _) => return Ordering::Greater,
        (_, SortKey::Missing) => return Ordering::Less,
        (SortKey::Number(x), SortKey::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (SortKey::Text(x), SortKey::Text(y)) => x.cmp(y),
        (SortKey::Number(_), SortKey::Text(_)) => Ordering::Less,
        (SortKey::Text(_), SortKey::Number(_)) => Ordering::Greater,
    };
    match direction {
        SortDirection::Ascending => ordered,
        SortDirection::Descending => ordered.reverse(),
    }
}

/// Orders two cells for a view sort. Numbers compare by raw value, text case-insensitively
/// (numbers before text), and missing values (empty, blank, NaN) are last in both directions.
pub fn compare_cells(a: &Cell, b: &Cell, direction: SortDirection) -> std::cmp::Ordering {
    compare_keys(&sort_key(a), &sort_key(b), direction)
}

/// Builds the display order for `len` rows: `result[display_row] == source_row`.
/// With no sort this is the identity (procedure order). The sort is stable, so ties keep
/// procedure order. `cell_for_row` is called once per row for the sort column.
pub fn sort_permutation<F>(len: usize, sort: Option<SortSpec>, mut cell_for_row: F) -> Vec<usize>
where
    F: FnMut(usize) -> Cell,
{
    let mut order: Vec<usize> = (0..len).collect();
    if let Some(spec) = sort {
        let keys: Vec<SortKey> = (0..len).map(|r| sort_key(&cell_for_row(r))).collect();
        order.sort_by(|&a, &b| compare_keys(&keys[a], &keys[b], spec.direction));
    }
    order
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

/// Formats a finite IEEE-754 float as strict ASCII without a leading `+` sign or `-0`.
pub fn format_raw_numeric(val: f64) -> String {
    if val.is_finite() {
        let clean = if val == 0.0 { 0.0 } else { val };
        clean.to_string()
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
    // Header and unit-column names are text a spreadsheet would parse like any other cell.
    let mut lines = vec![join(names.iter().map(|n| defend_formula(n)).collect())];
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
                values.push(defend_formula(&u));
            }
        }
        lines.push(join(values));
    }
    lines.join("\n")
}

/// Keyboard modifiers relevant to selection gestures, independent of any GUI toolkit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Extend a range or row span from the anchor.
    pub shift: bool,
    /// Toggle individual rows (Ctrl, or Cmd on macOS).
    pub command: bool,
}

impl Mods {
    /// No modifier held.
    pub const NONE: Mods = Mods {
        shift: false,
        command: false,
    };
    /// Shift held.
    pub const SHIFT: Mods = Mods {
        shift: true,
        command: false,
    };
    /// Command (Ctrl / Cmd) held.
    pub const COMMAND: Mods = Mods {
        shift: false,
        command: true,
    };
}

/// Re-maps a selection after the record identity list changed from `previous` to `ids`.
/// Selection follows record identity: reordered or filtered records keep their selection,
/// pure appends and prepends are handled without hashing, and an unrelated dataset resets it.
pub fn remap_selection(clean_state: &mut GridState, previous: &[u64], ids: &[u64]) {
    if previous == ids {
        return;
    }
    // The sort is a view setting, not a selection: resetting the selection keeps it.
    let sort = clean_state.sort;
    remap_selection_rows(clean_state, previous, ids);
    clean_state.sort = sort;
}

fn remap_selection_rows(clean_state: &mut GridState, previous: &[u64], ids: &[u64]) {
    if ids.is_empty() {
        *clean_state = GridState::default();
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
        clean_state.focused_cell = clean_state.focused_cell.map(|(r, c)| (r + delta, c));
        clean_state.editing_cell = clean_state.editing_cell.map(|(r, c)| (r + delta, c));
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
        let resolve = |i: usize| previous.get(i).and_then(|k| positions.get(k)).copied();
        let point = |p: Option<(usize, usize)>| p.and_then(|(r, c)| resolve(r).map(|i| (i, c)));
        clean_state.selected_rows = clean_state
            .selected_rows
            .iter()
            .filter_map(|&r| resolve(r))
            .collect();
        if clean_state.mode == Some(SelectionMode::Row) && clean_state.selected_rows.is_empty() {
            clean_state.mode = None;
        }
        clean_state.anchor_cell = point(clean_state.anchor_cell);
        clean_state.focused_cell = point(clean_state.focused_cell);
        clean_state.editing_cell = point(clean_state.editing_cell);
        clean_state.active_record = clean_state.active_record.and_then(resolve);
        if let (Some(a), Some(b)) = (clean_state.range_start, clean_state.range_end) {
            let mut mapped: Vec<_> = (a.0.min(b.0)..=a.0.max(b.0)).filter_map(resolve).collect();
            mapped.sort_unstable();
            if let (Some(&lo), Some(&hi)) = (mapped.first(), mapped.last()) {
                if hi - lo + 1 == mapped.len() {
                    clean_state.range_start = Some((lo, a.1));
                    clean_state.range_end = Some((hi, b.1));
                } else {
                    *clean_state = GridState::default();
                }
            } else if clean_state.mode == Some(SelectionMode::Range) {
                *clean_state = GridState::default();
            }
        }
    }
}

/// Computes selection statistics over the numeric cells of `rows` x `cols`.
pub fn summarize<F>(rows: &[usize], cols: &[usize], cell_fn: &F) -> SelectionSummary
where
    F: Fn(usize, usize) -> Cell,
{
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

    for &r in rows {
        for &c in cols {
            let cell = cell_fn(r, c);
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

impl GridState {
    /// Tests whether view row index `r` is selected in row mode.
    pub fn is_row_selected(&self, r: usize) -> bool {
        self.mode == Some(SelectionMode::Row) && self.selected_rows.contains(&r)
    }

    /// Selected view row indices in ascending order (row mode only).
    pub fn selected_rows(&self) -> Vec<usize> {
        if self.mode == Some(SelectionMode::Row) {
            self.selected_rows.iter().copied().collect()
        } else {
            Vec::new()
        }
    }

    /// Resolves the current row and column index sets represented by the selection.
    pub fn selected_row_col_slices(
        &self,
        num_rows: usize,
        num_cols: usize,
    ) -> (Vec<usize>, Vec<usize>) {
        match self.mode {
            Some(SelectionMode::Row) => {
                let rows: Vec<usize> = self.selected_rows.iter().copied().collect();
                let cols: Vec<usize> = (0..num_cols).collect();
                (rows, cols)
            }
            Some(SelectionMode::Column) => {
                let rows: Vec<usize> = (0..num_rows).collect();
                let cols: Vec<usize> = self.selected_cols.iter().copied().collect();
                (rows, cols)
            }
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.range_start, self.range_end) {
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
                if let Some((r, c)) = self.focused_cell {
                    (vec![r], vec![c])
                } else {
                    (Vec::new(), Vec::new())
                }
            }
        }
    }

    /// Applies a press (click or keyboard move) on cell `(r, c)` with the given modifiers.
    /// The caller records `r` as the newly activated row.
    pub fn press(&mut self, r: usize, c: usize, mods: Mods) {
        let anchor = self.anchor_cell.unwrap_or((r, c));
        let rows = c == 0 || mods.command || (mods.shift && self.mode == Some(SelectionMode::Row));
        if rows {
            if mods.shift {
                if !mods.command {
                    self.selected_rows.clear();
                }
                self.selected_rows.extend(anchor.0.min(r)..=anchor.0.max(r));
            } else if mods.command {
                if self.mode == Some(SelectionMode::Range) {
                    self.selected_rows.insert(anchor.0);
                }
                if !self.selected_rows.insert(r) {
                    self.selected_rows.remove(&r);
                }
            } else {
                self.selected_rows = BTreeSet::from([r]);
            }
            self.mode = Some(SelectionMode::Row);
            self.range_start = None;
            self.range_end = None;
        } else {
            self.clear_selection();
            self.mode = Some(SelectionMode::Range);
            self.range_start = Some(if mods.shift { anchor } else { (r, c) });
            self.range_end = Some((r, c));
        }
        self.anchor_cell = Some(if mods.shift { anchor } else { (r, c) });
        self.focused_cell = Some((r, c));
    }

    /// Determines if cell `(r, c)` is part of the current active selection.
    pub fn is_cell_selected(&self, r: usize, c: usize) -> bool {
        match self.mode {
            Some(SelectionMode::Row) => self.selected_rows.contains(&r),
            Some(SelectionMode::Column) => self.selected_cols.contains(&c),
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.range_start, self.range_end) {
                    let min_r = start.0.min(end.0);
                    let max_r = start.0.max(end.0);
                    let min_c = start.1.min(end.1);
                    let max_c = start.1.max(end.1);
                    r >= min_r && r <= max_r && c >= min_c && c <= max_c
                } else {
                    false
                }
            }
            None => self.focused_cell == Some((r, c)),
        }
    }

    /// Computes which borders (top, bottom, left, right) of cell `(r, c)` form the outer
    /// perimeter of the selection.
    pub fn selection_boundary_flags(
        &self,
        r: usize,
        c: usize,
        num_rows: usize,
        num_cols: usize,
    ) -> (bool, bool, bool, bool) {
        match self.mode {
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.range_start, self.range_end) {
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
                let top = r == 0 || !self.selected_rows.contains(&(r - 1));
                let bottom = !self.selected_rows.contains(&(r + 1));
                let left = c == 0;
                let right = c + 1 == num_cols;
                (top, bottom, left, right)
            }
            Some(SelectionMode::Column) => {
                let left = c == 0 || !self.selected_cols.contains(&(c - 1));
                let right = !self.selected_cols.contains(&(c + 1));
                let top = r == 0;
                let bottom = r + 1 == num_rows;
                (top, bottom, left, right)
            }
            None => (true, true, true, true),
        }
    }

    /// Selects all rows and cells of a table with the given dimensions.
    pub fn select_all(&mut self, num_rows: usize, num_cols: usize) {
        self.clear_selection();
        if num_rows > 0 && num_cols > 0 {
            self.mode = Some(SelectionMode::Range);
            self.range_start = Some((0, 0));
            self.range_end = Some((num_rows - 1, num_cols - 1));
            self.anchor_cell = Some((0, 0));
            self.focused_cell = Some((0, 0));
        }
    }

    /// Returns `true` when every row and column of a non-empty table is selected.
    pub fn is_all_selected(&self, num_rows: usize, num_cols: usize) -> bool {
        if num_rows == 0 || num_cols == 0 {
            return false;
        }
        match self.mode {
            Some(SelectionMode::Range) => {
                if let (Some(start), Some(end)) = (self.range_start, self.range_end) {
                    let min_r = start.0.min(end.0);
                    let max_r = start.0.max(end.0);
                    let min_c = start.1.min(end.1);
                    let max_c = start.1.max(end.1);
                    min_r == 0 && max_r + 1 >= num_rows && min_c == 0 && max_c + 1 >= num_cols
                } else {
                    false
                }
            }
            Some(SelectionMode::Row) => (0..num_rows).all(|r| self.selected_rows.contains(&r)),
            Some(SelectionMode::Column) => (0..num_cols).all(|c| self.selected_cols.contains(&c)),
            None => false,
        }
    }

    /// Clears any active selection.
    pub fn clear_selection(&mut self) {
        self.focused_cell = None;
        self.anchor_cell = None;
        self.selected_rows.clear();
        self.selected_cols.clear();
        self.range_start = None;
        self.range_end = None;
        self.mode = None;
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
        assert_eq!(format_raw_numeric(-0.0), "0");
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
    fn machine_copy_defends_header_cells() {
        for lead in ["=", "+", "-", "@"] {
            let hostile = format!("{lead}cmd|' /C calc'!A0");
            let headers = vec!["#".to_string(), hostile.clone(), "Plain".to_string()];
            let cell_fn = |_: usize, c: usize| match c {
                0 => Cell::text("1"),
                1 => Cell::number("1 V", 1.0, "V"),
                _ => Cell::text("ok"),
            };
            let tsv = serialize_tsv_machine(&[0], &[0, 1, 2], &headers, &cell_fn);
            let header_line = tsv.lines().next().unwrap();
            assert_eq!(header_line, format!("#\t'{hostile} [V]\tPlain"));
        }
        // A defended header keeps its tab and newline escaping.
        let headers = vec!["=a\tb\nc".to_string()];
        let tsv = serialize_tsv_machine(&[0], &[0], &headers, &|_, _| Cell::text("x"));
        assert_eq!(tsv, "'=a\\tb\\nc\nx");
    }

    #[test]
    fn machine_copy_defends_unit_cells_and_compound_labels() {
        let headers = vec!["Reading".to_string(), "Detail".to_string()];
        let cell_fn = |r: usize, c: usize| match (r, c) {
            (0, 0) => Cell::number("1", 1.0, "=HYPERLINK(\"x\")"),
            (1, 0) => Cell::number("2", -2.0, "A"),
            (_, 0) => Cell::empty(""),
            _ => Cell::compound(
                "d",
                vec![("+Gain", Some(-1.5)), ("-Offset [uV]", Some(2.0))],
            ),
        };
        let tsv = serialize_tsv_machine(&[0, 1], &[0, 1], &headers, &cell_fn);
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines[0], "Reading\tReading unit\t'+Gain\t'-Offset [uV]");
        // Numbers are never altered, even when negative; the hostile unit is defended.
        assert_eq!(lines[1], "1\t'=HYPERLINK(\"x\")\t-1.5\t2");
        assert_eq!(lines[2], "-2\tA\t-1.5\t2");
    }

    #[test]
    fn machine_copy_leaves_ordinary_headers_and_units_untouched() {
        let headers = vec!["#".to_string(), "Reading".to_string(), "Mixed".to_string()];
        let cell_fn = |r: usize, c: usize| match (r, c) {
            (_, 0) => Cell::text("1"),
            (_, 1) => Cell::number("10 V", 10.0, "V"),
            (0, _) => Cell::number("1", 1.0, "V"),
            _ => Cell::number("2", -2.0, "A"),
        };
        let tsv = serialize_tsv_machine(&[0, 1], &[0, 1, 2], &headers, &cell_fn);
        assert_eq!(
            tsv,
            "#\tReading [V]\tMixed\tMixed unit\n1\t10\t1\tV\n1\t10\t-2\tA"
        );
        // The display copy never defends anything.
        let hostile = vec!["=H".to_string()];
        assert_eq!(
            serialize_tsv_display(&[0], &[0], true, &hostile, &|_, _| Cell::text("=x")),
            "=H\n=x"
        );
    }

    fn row_press(state: &mut GridState, r: usize, mods: Mods) {
        state.press(r, 0, mods);
    }

    #[test]
    fn plain_summary_calculation() {
        let cell_fn = |r: usize, c: usize| -> Cell {
            match (r, c) {
                (0, 1) => Cell::number("10.0 V", 10.0, "V"),
                (1, 1) => Cell::number("20.0 V", 20.0, "V"),
                (2, 1) => Cell::number("30.0 V", 30.0, "V"),
                _ => Cell::text(format!("{}", r + 1)),
            }
        };
        let state = GridState {
            mode: Some(SelectionMode::Range),
            range_start: Some((0, 1)),
            range_end: Some((2, 1)),
            ..Default::default()
        };
        let (rows, cols) = state.selected_row_col_slices(3, 2);
        let summary = summarize(&rows, &cols, &cell_fn);
        assert_eq!(summary.total_cells, 3);
        assert_eq!(summary.numeric_count, 3);
        assert_eq!(summary.sum, 60.0);
        assert_eq!(summary.min, 10.0);
        assert_eq!(summary.max, 30.0);
        assert_eq!(summary.avg, 20.0);
        assert_eq!(summary.common_unit, Some("V".to_string()));
    }

    #[test]
    fn plain_summary_of_mixed_units_has_no_common_unit() {
        let cell_fn =
            |r: usize, _c: usize| Cell::number("x", r as f64 + 1.0, if r == 0 { "V" } else { "A" });
        let summary = summarize(&[0, 1], &[0], &cell_fn);
        assert_eq!(summary.numeric_count, 2);
        assert_eq!(summary.common_unit, None);
        let none = summarize(&[], &[], &cell_fn);
        assert_eq!((none.numeric_count, none.min, none.max), (0, 0.0, 0.0));
    }

    #[test]
    fn plain_row_selection_helpers() {
        let state = GridState {
            mode: Some(SelectionMode::Row),
            selected_rows: [1, 3].into_iter().collect(),
            ..Default::default()
        };
        assert!(!state.is_row_selected(0));
        assert!(state.is_row_selected(1));
        assert!(!state.is_row_selected(2));
        assert!(state.is_row_selected(3));
        assert_eq!(state.selected_rows(), vec![1, 3]);
        assert!(GridState::default().selected_rows().is_empty());
    }

    #[test]
    fn plain_ctrl_click_selects_disjoint_rows() {
        let ids = [9u64, 7, 4, 2];
        let cell_fn = |r: usize, _: usize| {
            Cell::number("display", ids[r] as f64, if r == 0 { "V" } else { "A" })
        };
        let headers = vec!["#".to_string(), "Reading".to_string()];
        let mut state = GridState::default();
        state.press(0, 1, Mods::NONE);
        state.press(3, 1, Mods::COMMAND);
        assert_eq!(state.selected_rows(), [0, 3]);
        assert_eq!(
            serialize_tsv_machine(&state.selected_rows(), &[1], &headers, &cell_fn),
            "Reading\tReading unit\n9\tV\n2\tA"
        );
        // Ctrl-click on a selected row toggles it off.
        state.press(0, 1, Mods::COMMAND);
        assert_eq!(state.selected_rows(), [3]);
        // Shift-click extends from the anchor (the row just toggled).
        state.press(2, 1, Mods::SHIFT);
        assert_eq!(state.selected_rows(), [0, 1, 2]);
    }

    #[test]
    fn plain_shift_click_selects_ranges() {
        let mut state = GridState::default();
        // A body-cell click starts a rectangle; shift-click extends it from the anchor.
        state.press(1, 2, Mods::NONE);
        assert_eq!(state.mode, Some(SelectionMode::Range));
        state.press(3, 4, Mods::SHIFT);
        assert_eq!(state.range_start, Some((1, 2)));
        assert_eq!(state.range_end, Some((3, 4)));
        assert!(state.is_cell_selected(2, 3));
        assert!(!state.is_cell_selected(0, 3));
        assert!(!state.is_cell_selected(2, 5));
        // Column-zero shift-click switches to a row span from the anchor row.
        state.press(5, 0, Mods::SHIFT);
        assert_eq!(state.mode, Some(SelectionMode::Row));
        assert_eq!(state.selected_rows(), [1, 2, 3, 4, 5]);
        // Plain click on column zero selects just that row.
        row_press(&mut state, 2, Mods::NONE);
        assert_eq!(state.selected_rows(), [2]);
    }

    #[test]
    fn plain_select_all_and_clear() {
        let mut state = GridState::default();
        state.select_all(0, 3);
        assert_eq!(state.mode, None);
        state.select_all(4, 3);
        assert_eq!(state.mode, Some(SelectionMode::Range));
        assert_eq!(
            state.selected_row_col_slices(4, 3),
            (vec![0, 1, 2, 3], vec![0, 1, 2])
        );
        state.clear_selection();
        assert_eq!(state.mode, None);
        assert!(state.focused_cell.is_none() && state.range_start.is_none());
    }

    #[test]
    fn plain_selection_boundary_flags() {
        let mut state = GridState {
            mode: Some(SelectionMode::Row),
            selected_rows: [0, 1].into_iter().collect(),
            ..Default::default()
        };
        assert_eq!(
            state.selection_boundary_flags(0, 0, 3, 3),
            (true, false, true, false)
        );
        assert_eq!(
            state.selection_boundary_flags(1, 2, 3, 3),
            (false, true, false, true)
        );
        state.mode = Some(SelectionMode::Column);
        state.selected_cols = [0, 1].into_iter().collect();
        assert_eq!(
            state.selection_boundary_flags(0, 0, 3, 3),
            (true, false, true, false)
        );
        assert_eq!(
            state.selection_boundary_flags(2, 1, 3, 3),
            (false, true, false, true)
        );
    }

    #[test]
    fn remap_reordered_ids_keep_the_same_records_selected() {
        let previous = [10u64, 20, 30, 40];
        let mut state = GridState::default();
        row_press(&mut state, 1, Mods::NONE);
        row_press(&mut state, 3, Mods::COMMAND);
        state.active_record = Some(1);
        let reordered = [40u64, 30, 20, 10];
        remap_selection(&mut state, &previous, &reordered);
        assert_eq!(state.selected_rows(), [0, 2]);
        assert_eq!(state.active_record, Some(2));
        assert_eq!(state.focused_cell, Some((0, 0)));
        assert_eq!(state.mode, Some(SelectionMode::Row));
    }

    #[test]
    fn remap_drops_selected_records_that_disappear() {
        let previous = [10u64, 20, 30];
        let mut state = GridState::default();
        row_press(&mut state, 1, Mods::NONE);
        remap_selection(&mut state, &previous, &[10, 30, 50]);
        assert!(state.selected_rows().is_empty());
        assert_eq!(state.mode, None);
        assert_eq!(state.focused_cell, None);
    }

    #[test]
    fn remap_prepend_and_append_keep_selection() {
        let base: Vec<u64> = (0..50_000).collect();
        let mut state = GridState::default();
        row_press(&mut state, 2, Mods::NONE);
        row_press(&mut state, 10, Mods::COMMAND);
        state.active_record = Some(2);

        let mut prepended: Vec<u64> = (50_000..50_005).rev().collect();
        prepended.extend_from_slice(&base);
        remap_selection(&mut state, &base, &prepended);
        assert_eq!(state.selected_rows(), vec![7, 15]);
        assert_eq!(state.active_record, Some(7));
        assert_eq!(state.anchor_cell, Some((15, 0)));

        let mut appended = prepended.clone();
        appended.extend([90_001, 90_002, 90_003]);
        remap_selection(&mut state, &prepended, &appended);
        assert_eq!(state.selected_rows(), vec![7, 15]);
        assert_eq!(state.active_record, Some(7));
    }

    #[test]
    fn remap_different_dataset_resets_selection() {
        let base: Vec<u64> = (0..100).collect();
        let mut state = GridState::default();
        row_press(&mut state, 2, Mods::NONE);
        state.active_record = Some(2);
        let other: Vec<u64> = (500_000..500_020).collect();
        remap_selection(&mut state, &base, &other);
        assert!(state.selected_rows().is_empty());
        assert_eq!(state.mode, None);
        assert_eq!(state.active_record, None);

        let mut state = GridState::default();
        row_press(&mut state, 2, Mods::NONE);
        remap_selection(&mut state, &base, &[]);
        assert_eq!(state.mode, None);
        assert!(state.selected_rows.is_empty());
    }

    #[test]
    fn remap_range_stays_only_when_it_remains_contiguous() {
        let previous = [1u64, 2, 3, 4];
        let mut state = GridState::default();
        state.press(1, 1, Mods::NONE);
        state.press(2, 1, Mods::SHIFT);
        // Rows 1..=2 are records 2 and 3; reversing keeps them adjacent.
        remap_selection(&mut state, &previous, &[4, 3, 2, 1]);
        assert_eq!(state.range_start, Some((1, 1)));
        assert_eq!(state.range_end, Some((2, 1)));
        // Interleaving another record between them breaks the rectangle and resets.
        let mut state = GridState::default();
        state.press(1, 1, Mods::NONE);
        state.press(2, 1, Mods::SHIFT);
        remap_selection(&mut state, &previous, &[2, 9, 3, 1, 4]);
        assert_eq!(state.mode, None);
        assert_eq!(state.range_start, None);
    }

    fn spec(column: usize, direction: SortDirection) -> Option<SortSpec> {
        Some(SortSpec { column, direction })
    }

    #[test]
    fn sort_numbers_compare_by_raw_value_not_display_text() {
        // As text "10 V" < "9 V" and "-1" sorts oddly; raw values decide.
        let cells = [
            Cell::number("10 V", 10.0, "V"),
            Cell::number("9 V", 9.0, "V"),
            Cell::number("-1 V", -1.0, "V"),
            Cell::number("0.5 V", 0.5, "V"),
        ];
        let asc = sort_permutation(4, spec(0, SortDirection::Ascending), |r| cells[r].clone());
        assert_eq!(asc, [2, 3, 1, 0]);
        let desc = sort_permutation(4, spec(0, SortDirection::Descending), |r| cells[r].clone());
        assert_eq!(desc, [0, 1, 3, 2]);
    }

    #[test]
    fn sort_text_is_case_insensitive() {
        let cells = [
            Cell::text("pass"),
            Cell::text("Fail"),
            Cell::text("PASS"),
            Cell::text("apple"),
        ];
        let asc = sort_permutation(4, spec(0, SortDirection::Ascending), |r| cells[r].clone());
        // "pass" and "PASS" tie, so they keep procedure order (0 before 2).
        assert_eq!(asc, [3, 1, 0, 2]);
        let desc = sort_permutation(4, spec(0, SortDirection::Descending), |r| cells[r].clone());
        assert_eq!(desc, [0, 2, 1, 3]);
    }

    #[test]
    fn sort_puts_missing_values_last_in_both_directions() {
        let cells = [
            Cell::empty("—"),
            Cell::number("2", 2.0, ""),
            Cell::text("   "),
            Cell::number("nan", f64::NAN, ""),
            Cell::number("1", 1.0, ""),
            Cell::compound("c", vec![("a", None)]),
        ];
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            let order = sort_permutation(6, spec(0, direction), |r| cells[r].clone());
            let (present, missing) = order.split_at(2);
            let expected: &[usize] = if direction == SortDirection::Ascending {
                &[4, 1]
            } else {
                &[1, 4]
            };
            assert_eq!(present, expected);
            // Missing rows keep procedure order behind the present ones.
            assert_eq!(missing, [0, 2, 3, 5]);
        }
    }

    #[test]
    fn sort_ties_keep_procedure_order_and_no_sort_is_identity() {
        let cells = [
            Cell::number("a", 1.0, ""),
            Cell::number("b", 0.0, ""),
            Cell::number("c", 1.0, ""),
            Cell::number("d", -0.0, ""),
            Cell::number("e", 1.0, ""),
        ];
        let asc = sort_permutation(5, spec(0, SortDirection::Ascending), |r| cells[r].clone());
        // 0.0 and -0.0 are equal; the three 1.0 values stay in procedure order.
        assert_eq!(asc, [1, 3, 0, 2, 4]);
        let desc = sort_permutation(5, spec(0, SortDirection::Descending), |r| cells[r].clone());
        assert_eq!(desc, [0, 2, 4, 1, 3]);
        let mut calls = 0;
        let none = sort_permutation(5, None, |r| {
            calls += 1;
            cells[r].clone()
        });
        assert_eq!(none, [0, 1, 2, 3, 4]);
        assert_eq!(calls, 0, "no sort reads no cells");
        assert!(
            sort_permutation(0, spec(0, SortDirection::Ascending), |_| Cell::empty("")).is_empty()
        );
    }

    #[test]
    fn sort_handles_nan_infinity_mixed_kinds_and_compound_without_panic() {
        let cells = [
            Cell::text("b"),
            Cell::number("inf", f64::INFINITY, ""),
            Cell::number("nan", f64::NAN, ""),
            Cell::number("1", 1.0, ""),
            Cell::compound("c", vec![("a", None), ("b", Some(0.5))]),
            Cell::number("-inf", f64::NEG_INFINITY, ""),
            Cell::text("A"),
        ];
        let asc = sort_permutation(7, spec(0, SortDirection::Ascending), |r| cells[r].clone());
        // Numbers (including the compound's first value) before text, NaN last.
        assert_eq!(asc, [5, 4, 3, 1, 6, 0, 2]);
        let desc = sort_permutation(7, spec(0, SortDirection::Descending), |r| cells[r].clone());
        assert_eq!(desc, [0, 6, 1, 3, 4, 5, 2]);
        assert_eq!(
            compare_cells(
                &Cell::number("nan", f64::NAN, ""),
                &Cell::number("nan", f64::NAN, ""),
                SortDirection::Ascending
            ),
            std::cmp::Ordering::Equal
        );
    }

    #[test]
    fn sort_permutation_is_a_permutation_for_every_input() {
        let cells: Vec<Cell> = (0..200)
            .map(|i| match i % 5 {
                0 => Cell::number("n", (i % 7) as f64, ""),
                1 => Cell::text(["x", "Y", "z", ""][i % 4]),
                2 => Cell::empty(""),
                3 => Cell::number("nan", f64::NAN, ""),
                _ => Cell::compound("c", vec![("a", Some(i as f64))]),
            })
            .collect();
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            let mut order = sort_permutation(200, spec(0, direction), |r| cells[r].clone());
            order.sort_unstable();
            assert_eq!(order, (0..200).collect::<Vec<_>>());
        }
    }

    #[test]
    fn sort_click_cycles_ascending_descending_procedure_order() {
        let a = SortSpec::cycle(None, 3);
        assert_eq!(a, spec(3, SortDirection::Ascending));
        let d = SortSpec::cycle(a, 3);
        assert_eq!(d, spec(3, SortDirection::Descending));
        assert_eq!(
            SortSpec::cycle(d, 3),
            None,
            "third click restores procedure order"
        );
        // Another column starts again at ascending.
        assert_eq!(SortSpec::cycle(d, 1), spec(1, SortDirection::Ascending));
        assert_eq!(SortSpec::marker(a, 3), " ▲");
        assert_eq!(SortSpec::marker(d, 3), " ▼");
        assert_eq!(SortSpec::marker(d, 2), "");
        assert_eq!(SortSpec::marker(None, 3), "");
    }

    #[test]
    fn sort_survives_selection_resets() {
        let mut state = GridState {
            sort: spec(2, SortDirection::Descending),
            ..Default::default()
        };
        row_press(&mut state, 1, Mods::NONE);
        // An unrelated dataset resets the selection but not the view's sort.
        remap_selection(&mut state, &[1, 2, 3], &[7, 8, 9]);
        assert_eq!(state.mode, None);
        assert_eq!(state.sort, spec(2, SortDirection::Descending));
        remap_selection(&mut state, &[7, 8, 9], &[]);
        assert_eq!(state.sort, spec(2, SortDirection::Descending));
        assert_eq!(GridState::default().sort, None);
    }

    #[test]
    fn selection_follows_rows_when_the_display_order_is_a_sort() {
        // Row ids in procedure order, then in a sorted display order.
        let procedure = [10u64, 20, 30, 40];
        let mut state = GridState::default();
        row_press(&mut state, 1, Mods::NONE);
        row_press(&mut state, 3, Mods::COMMAND);
        state.active_record = Some(1);
        let sorted = [40u64, 20, 30, 10];
        remap_selection(&mut state, &procedure, &sorted);
        assert_eq!(state.selected_rows(), [0, 1]);
        assert_eq!(state.active_record, Some(1));
        // Back to procedure order: the same two rows are selected.
        remap_selection(&mut state, &sorted, &procedure);
        assert_eq!(state.selected_rows(), [1, 3]);
    }

    #[test]
    fn crate_source_does_not_name_a_gui_toolkit() {
        let source = include_str!("lib.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        for line in production.lines() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            for token in ["egui", "eframe"] {
                assert!(!code.contains(token), "toolkit reference in: {line}");
            }
        }
    }

    #[test]
    fn manifest_does_not_name_a_gui_toolkit() {
        let manifest = include_str!("../Cargo.toml");
        for line in manifest.lines() {
            let code = line.trim_start();
            if code.starts_with('#') {
                continue;
            }
            for token in ["egui", "eframe"] {
                assert!(!code.contains(token), "toolkit reference in: {line}");
            }
        }
    }
}
