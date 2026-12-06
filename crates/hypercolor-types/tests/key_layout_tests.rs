use hypercolor_types::device::KeyMatrix;
use hypercolor_types::host_input::HOST_KEYS;
use hypercolor_types::key_layout::{
    KEY_CELLS, KEY_GRID_COLUMNS, KEY_GRID_ROWS, KeyCell, KeyGrid, key_cell,
};

const NO_LEADING: KeyMatrix = KeyMatrix { leading_columns: 0 };
const ONE_LEADING: KeyMatrix = KeyMatrix { leading_columns: 1 };

fn cell(name: &str) -> &'static KeyCell {
    key_cell(name).expect("key is in the layout table").1
}

fn grid(key_matrix: KeyMatrix, rows: u32, columns: u32) -> KeyGrid {
    KeyGrid::for_matrix(key_matrix, rows, columns).expect("matrix is a key grid")
}

fn assert_position(actual: Option<(f32, f32)>, expected: (f32, f32)) {
    let (x, y) = actual.expect("key has a position on the board");
    assert!(
        (x - expected.0).abs() < 1e-6 && (y - expected.1).abs() < 1e-6,
        "expected {expected:?}, got {:?}",
        (x, y)
    );
}

#[test]
fn table_names_every_host_key_exactly_once() {
    for row in HOST_KEYS {
        assert!(
            key_cell(row.name).is_some(),
            "{} has no cell in the key grid",
            row.name
        );
    }
    for (index, cell) in KEY_CELLS.iter().enumerate() {
        assert!(
            HOST_KEYS.iter().any(|row| row.name == cell.name),
            "{} is not a canonical host key",
            cell.name
        );
        assert_eq!(key_cell(cell.name).map(|(found, _)| found), Some(index));
    }
}

#[test]
fn cells_are_distinct_and_inside_the_grid() {
    for (index, cell) in KEY_CELLS.iter().enumerate() {
        assert!(u32::from(cell.column) < KEY_GRID_COLUMNS, "{}", cell.name);
        assert!(u32::from(cell.row) < KEY_GRID_ROWS, "{}", cell.name);
        for other in &KEY_CELLS[index + 1..] {
            assert_ne!(
                (cell.column, cell.row),
                (other.column, other.row),
                "{} and {} share a cell",
                cell.name,
                other.name
            );
        }
    }
}

#[test]
fn full_size_board_places_every_key_between_its_corners() {
    let board = grid(NO_LEADING, 6, 21);

    assert_position(board.position(cell("Escape")), (0.0, 0.0));
    assert_position(board.position(cell("a")), (1.0 / 20.0, 3.0 / 5.0));
    assert_position(board.position(cell("F12")), (13.0 / 20.0, 0.0));
    assert_position(board.position(cell("ArrowUp")), (15.0 / 20.0, 4.0 / 5.0));
    assert_position(board.position(cell("NumpadEnter")), (1.0, 4.0 / 5.0));
    assert_position(board.position(cell("ControlLeft")), (0.0, 1.0));
    for cell in KEY_CELLS {
        assert!(board.position(cell).is_some(), "{}", cell.name);
    }
}

#[test]
fn leading_columns_shift_every_key_right() {
    let board = grid(ONE_LEADING, 6, 22);

    assert_position(board.position(cell("Escape")), (1.0 / 21.0, 0.0));
    assert_position(board.position(cell("a")), (2.0 / 21.0, 3.0 / 5.0));
    assert_position(board.position(cell("NumpadEnter")), (1.0, 4.0 / 5.0));
}

#[test]
fn rows_under_the_key_grid_do_not_move_the_keys_up() {
    let board = grid(ONE_LEADING, 9, 22);

    assert_position(board.position(cell("a")), (2.0 / 21.0, 3.0 / 8.0));
    assert_position(board.position(cell("Space")), (7.0 / 21.0, 5.0 / 8.0));
}

#[test]
fn tenkeyless_board_drops_the_number_pad_without_squeezing() {
    let board = grid(NO_LEADING, 6, 17);

    assert_position(board.position(cell("a")), (1.0 / 16.0, 3.0 / 5.0));
    assert_position(board.position(cell("ArrowRight")), (1.0, 1.0));
    assert_eq!(board.position(cell("NumLock")), None);
    assert_eq!(board.position(cell("Numpad7")), None);
    assert_eq!(board.position(cell("NumpadEnter")), None);
}

#[test]
fn sixty_percent_board_has_no_function_row_or_navigation_cluster() {
    let board = grid(ONE_LEADING, 5, 15);

    assert_position(board.position(cell("`")), (1.0 / 14.0, 0.0));
    assert_position(board.position(cell("a")), (2.0 / 14.0, 2.0 / 4.0));
    assert_position(board.position(cell("ControlRight")), (1.0, 1.0));
    assert_eq!(board.position(cell("F1")), None);
    assert_eq!(board.position(cell("F12")), None);
    assert_eq!(board.position(cell("Insert")), None);
    assert_eq!(board.position(cell("ArrowLeft")), None);
}

#[test]
fn a_board_without_a_function_row_keeps_escape_at_the_head_of_its_number_row() {
    // A 60 percent board has Escape where the backtick key would be.
    let sixty = grid(ONE_LEADING, 5, 15);
    assert_position(sixty.position(cell("Escape")), (1.0 / 14.0, 0.0));
    assert_eq!(sixty.position(cell("Escape")), sixty.position(cell("`")));
    assert_position(grid(NO_LEADING, 5, 14).position(cell("Escape")), (0.0, 0.0));

    // With a function row, Escape stays on it, above the backtick key.
    let full = grid(NO_LEADING, 6, 21);
    assert_position(full.position(cell("Escape")), (0.0, 0.0));
    assert_position(full.position(cell("`")), (0.0, 1.0 / 5.0));
}

#[test]
fn matrices_too_small_for_keys_are_not_key_grids() {
    assert_eq!(KeyGrid::for_matrix(NO_LEADING, 1, 12), None);
    assert_eq!(KeyGrid::for_matrix(NO_LEADING, 4, 16), None);
    assert_eq!(KeyGrid::for_matrix(NO_LEADING, 6, 1), None);
    assert_eq!(KeyGrid::for_matrix(ONE_LEADING, 6, 1), None);
    assert!(KeyGrid::for_matrix(NO_LEADING, 5, 15).is_some());
}

#[test]
fn unknown_keys_have_no_cell() {
    assert_eq!(key_cell("AudioVolumeUp"), None);
    assert_eq!(key_cell("KEY_PAUSE"), None);
    assert_eq!(key_cell("A"), None);
}
