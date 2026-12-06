//! Where a host key sits on a keyboard's LED matrix.
//!
//! A per-key keyboard reports its LEDs as a matrix that packs each staggered
//! row of keys into whole columns: the number row sets the columns, and the
//! rows under it line up key by key, with the wide keys at each end taking
//! the first and last column of the block. [`KEY_CELLS`] gives every key of
//! a full-size ANSI 104 board its cell in that grid, 21 columns by 6 rows:
//! 14 for the main block, 3 for the navigation cluster, and 4 for the number
//! pad. Keys are named as [`HOST_KEYS`](crate::host_input::HOST_KEYS) names
//! them, so the table holds on every host platform.
//!
//! [`KeyGrid`] fits that grid to one board's matrix and is the only place the
//! fit is decided:
//!
//! - Columns are cropped, never scaled. A board has the grid's columns from
//!   the left, as many as its matrix holds after the columns its
//!   [`KeyMatrix`] says come before the first key. A key in a column the
//!   board lacks has no position, so a tenkeyless board (17 columns) drops
//!   the number pad and a 60 percent board (14 or 15) drops the navigation
//!   cluster too, and neither squeezes the full table into itself.
//! - A matrix of six or more rows has the function row as its first row. A
//!   matrix of five rows has no function row and starts at the number row,
//!   where Escape takes the first cell: a board that size has it in place
//!   of the backtick key. A matrix with fewer rows is not a key grid.
//!
//! Positions follow the device touch-surface frame of
//! [`TouchPosition`](crate::device_input::TouchPosition): `0` and `1` are the
//! centres of the matrix's first and last LED column, and of its first and
//! last row.

use crate::device::KeyMatrix;

/// Columns in the full-size key grid.
pub const KEY_GRID_COLUMNS: u32 = 21;

/// Rows in the full-size key grid, function row included.
pub const KEY_GRID_ROWS: u32 = 6;

/// One key's cell in the full-size key grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCell {
    /// Canonical key name, as in [`HOST_KEYS`](crate::host_input::HOST_KEYS).
    pub name: &'static str,
    /// Column from the left edge of the board, starting at zero.
    pub column: u8,
    /// Row from the top, where zero is the function row.
    pub row: u8,
}

const fn cell(name: &'static str, column: u8, row: u8) -> KeyCell {
    KeyCell { name, column, row }
}

/// Every key of a full-size ANSI 104 board, by row and then column.
///
/// A key's index in this table identifies it, and never changes while the
/// key is in the table.
pub const KEY_CELLS: &[KeyCell] = &[
    // Function row. The gaps between the F-key groups are not columns: the
    // row packs to the columns under it, and only the cell after Escape
    // stays empty.
    cell("Escape", 0, 0),
    cell("F1", 2, 0),
    cell("F2", 3, 0),
    cell("F3", 4, 0),
    cell("F4", 5, 0),
    cell("F5", 6, 0),
    cell("F6", 7, 0),
    cell("F7", 8, 0),
    cell("F8", 9, 0),
    cell("F9", 10, 0),
    cell("F10", 11, 0),
    cell("F11", 12, 0),
    cell("F12", 13, 0),
    cell("PrintScreen", 14, 0),
    cell("ScrollLock", 15, 0),
    // Number row.
    cell("`", 0, 1),
    cell("1", 1, 1),
    cell("2", 2, 1),
    cell("3", 3, 1),
    cell("4", 4, 1),
    cell("5", 5, 1),
    cell("6", 6, 1),
    cell("7", 7, 1),
    cell("8", 8, 1),
    cell("9", 9, 1),
    cell("0", 10, 1),
    cell("-", 11, 1),
    cell("=", 12, 1),
    cell("Backspace", 13, 1),
    cell("Insert", 14, 1),
    cell("Home", 15, 1),
    cell("PageUp", 16, 1),
    cell("NumLock", 17, 1),
    cell("NumpadDivide", 18, 1),
    cell("NumpadMultiply", 19, 1),
    cell("NumpadSubtract", 20, 1),
    // Tab row.
    cell("Tab", 0, 2),
    cell("q", 1, 2),
    cell("w", 2, 2),
    cell("e", 3, 2),
    cell("r", 4, 2),
    cell("t", 5, 2),
    cell("y", 6, 2),
    cell("u", 7, 2),
    cell("i", 8, 2),
    cell("o", 9, 2),
    cell("p", 10, 2),
    cell("[", 11, 2),
    cell("]", 12, 2),
    cell("\\", 13, 2),
    cell("Delete", 14, 2),
    cell("End", 15, 2),
    cell("PageDown", 16, 2),
    cell("Numpad7", 17, 2),
    cell("Numpad8", 18, 2),
    cell("Numpad9", 19, 2),
    cell("NumpadAdd", 20, 2),
    // Caps Lock row. Column 12 is the ISO key beside Enter.
    cell("CapsLock", 0, 3),
    cell("a", 1, 3),
    cell("s", 2, 3),
    cell("d", 3, 3),
    cell("f", 4, 3),
    cell("g", 5, 3),
    cell("h", 6, 3),
    cell("j", 7, 3),
    cell("k", 8, 3),
    cell("l", 9, 3),
    cell(";", 10, 3),
    cell("'", 11, 3),
    cell("Enter", 13, 3),
    cell("Numpad4", 17, 3),
    cell("Numpad5", 18, 3),
    cell("Numpad6", 19, 3),
    // Shift row. Column 1 is the ISO key beside the left Shift.
    cell("ShiftLeft", 0, 4),
    cell("z", 2, 4),
    cell("x", 3, 4),
    cell("c", 4, 4),
    cell("v", 5, 4),
    cell("b", 6, 4),
    cell("n", 7, 4),
    cell("m", 8, 4),
    cell(",", 9, 4),
    cell(".", 10, 4),
    cell("/", 11, 4),
    cell("ShiftRight", 13, 4),
    cell("ArrowUp", 15, 4),
    cell("Numpad1", 17, 4),
    cell("Numpad2", 18, 4),
    cell("Numpad3", 19, 4),
    cell("NumpadEnter", 20, 4),
    // Bottom row. The space bar lights from the middle of its span.
    cell("ControlLeft", 0, 5),
    cell("MetaLeft", 1, 5),
    cell("AltLeft", 2, 5),
    cell("Space", 6, 5),
    cell("AltRight", 10, 5),
    cell("MetaRight", 11, 5),
    cell("ContextMenu", 12, 5),
    cell("ControlRight", 13, 5),
    cell("ArrowLeft", 14, 5),
    cell("ArrowDown", 15, 5),
    cell("ArrowRight", 16, 5),
    cell("Numpad0", 18, 5),
    cell("NumpadDecimal", 19, 5),
];

/// The table entry for a canonical key name, with its index in
/// [`KEY_CELLS`].
#[must_use]
pub fn key_cell(name: &str) -> Option<(usize, &'static KeyCell)> {
    KEY_CELLS
        .iter()
        .enumerate()
        .find(|(_, cell)| cell.name == name)
}

/// The full-size key grid fitted to one keyboard's LED matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyGrid {
    rows: u32,
    columns: u32,
    leading_columns: u32,
    /// Grid rows the matrix lacks above its first row.
    missing_rows: u32,
}

impl KeyGrid {
    /// Fit the key grid to a matrix of `rows` by `columns` LEDs.
    ///
    /// `None` when the matrix is too small to be a key grid: fewer than
    /// five rows, or no second column to place a key in after the leading
    /// ones.
    #[must_use]
    pub fn for_matrix(key_matrix: KeyMatrix, rows: u32, columns: u32) -> Option<Self> {
        let leading_columns = u32::from(key_matrix.leading_columns);
        if rows + 1 < KEY_GRID_ROWS || columns < 2 || columns <= leading_columns {
            return None;
        }
        Some(Self {
            rows,
            columns,
            leading_columns,
            missing_rows: KEY_GRID_ROWS.saturating_sub(rows),
        })
    }

    /// Where `cell` sits on the matrix, as `(x, y)` in `[0, 1]`.
    ///
    /// `None` when the board has no such key: its column lies past the
    /// matrix's last, or it is a function key on a board with no function
    /// row.
    #[must_use]
    pub fn position(&self, cell: &KeyCell) -> Option<(f32, f32)> {
        let column = self.leading_columns + u32::from(cell.column);
        let row = match u32::from(cell.row).checked_sub(self.missing_rows) {
            Some(row) => row,
            // Escape, the function row's first cell, moves down a row.
            None if cell.column == 0 => 0,
            None => return None,
        };
        if column >= self.columns || row >= self.rows {
            return None;
        }
        Some((
            index_fraction(column, self.columns),
            index_fraction(row, self.rows),
        ))
    }
}

/// Where the centre of cell `index` sits between the centres of the first
/// and last of `count` cells.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "LED matrix dimensions are far below f32's exact integer range"
)]
fn index_fraction(index: u32, count: u32) -> f32 {
    if count <= 1 {
        return 0.0;
    }
    index as f32 / (count - 1) as f32
}
