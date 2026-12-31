//! Shortcuts carry no icon of their own, so Windows shows the launcher's.

#![cfg(windows)]

const LAUNCHER: &str = env!("CARGO_BIN_EXE_hypercolor-launcher");
const ICON: &[u8] = include_bytes!("../../hypercolor-app/icons/icon.ico");

fn contains(program: &[u8], part: &[u8]) -> bool {
    program.windows(part.len()).any(|window| window == part)
}

#[test]
fn the_launcher_carries_every_size_of_the_app_icon() {
    let program = std::fs::read(LAUNCHER).expect("read the launcher");
    let count = usize::from(u16::from_le_bytes([ICON[4], ICON[5]]));
    assert!(count > 0);
    for entry in ICON[6..].as_chunks::<16>().0.iter().take(count) {
        let field = |at: usize| {
            let bytes = [entry[at], entry[at + 1], entry[at + 2], entry[at + 3]];
            usize::try_from(u32::from_le_bytes(bytes)).expect("icon offset")
        };
        let (size, offset) = (field(8), field(12));
        assert!(
            contains(&program, &ICON[offset..offset + size]),
            "the {} pixel icon is missing",
            entry[0]
        );
    }
}

#[test]
fn windows_calls_the_launcher_hypercolor() {
    let program = std::fs::read(LAUNCHER).expect("read the launcher");
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    // The second null pads the value to a 32-bit boundary.
    assert!(contains(
        &program,
        &utf16("FileDescription\0\0Hypercolor\0")
    ));
}
