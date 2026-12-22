//! The order and grouping of a control panel, worked out from the control
//! definitions alone.

use hypercolor_types::effect::{ControlDefinition, ControlType, PreviewSource};

/// The most rows a group keeps in one column. A longer one flows on into
/// the next.
const UNBROKEN_ROWS: usize = 6;

/// A control that needs the panel's whole width: a region picked on a
/// picture, with the address of the page it shows when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct WideControl {
    pub region: ControlDefinition,
    pub url: Option<ControlDefinition>,
}

/// One row of a group.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// The group's colors, side by side.
    Colors(Vec<ControlDefinition>),
    Control(Box<ControlDefinition>),
}

/// Controls the effect put under one name.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// `None` for controls the effect left ungrouped.
    pub name: Option<String>,
    pub rows: Vec<Row>,
}

impl Group {
    /// Whether the group stays whole when the panel flows into columns.
    #[must_use]
    pub fn stays_whole(&self) -> bool {
        self.rows.len() <= UNBROKEN_ROWS
    }
}

/// A panel's controls: the wide ones first, then the groups in the order
/// the effect first mentions them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arrangement {
    pub wide: Vec<WideControl>,
    pub groups: Vec<Group>,
}

/// Arrange an effect's controls.
///
/// The effect's own order holds, with two exceptions. A group's colors
/// gather where its first color stands, because a palette reads as one
/// thing. A region goes to the top of the panel, because its picture
/// needs the width.
#[must_use]
pub fn arrange(controls: Vec<ControlDefinition>) -> Arrangement {
    let shows_page = controls.iter().any(|control| {
        is_region(control) && control.preview_source == Some(PreviewSource::WebViewport)
    });
    let mut url = shows_page
        .then(|| controls.iter().find(|control| is_url(control)).cloned())
        .flatten();
    let paired = url.as_ref().map(|url| url.control_id().to_owned());

    let mut arrangement = Arrangement::default();
    for control in controls {
        if paired.as_deref() == Some(control.control_id()) {
            continue;
        }
        if is_region(&control) {
            let url = (control.preview_source == Some(PreviewSource::WebViewport))
                .then(|| url.take())
                .flatten();
            arrangement.wide.push(WideControl {
                region: control,
                url,
            });
            continue;
        }
        let name = control.group.clone().filter(|name| name != "General");
        let index = arrangement
            .groups
            .iter()
            .position(|group| group.name == name)
            .unwrap_or_else(|| {
                arrangement.groups.push(Group {
                    name,
                    rows: Vec::new(),
                });
                arrangement.groups.len() - 1
            });
        place(&mut arrangement.groups[index].rows, control);
    }
    arrangement
}

fn place(rows: &mut Vec<Row>, control: ControlDefinition) {
    if !matches!(control.control_type, ControlType::ColorPicker) {
        rows.push(Row::Control(Box::new(control)));
        return;
    }
    let colors = rows.iter_mut().find_map(|row| match row {
        Row::Colors(colors) => Some(colors),
        Row::Control(_) => None,
    });
    match colors {
        Some(colors) => colors.push(control),
        None => rows.push(Row::Colors(vec![control])),
    }
}

fn is_region(control: &ControlDefinition) -> bool {
    matches!(control.control_type, ControlType::Rect)
}

fn is_url(control: &ControlDefinition) -> bool {
    matches!(control.control_type, ControlType::TextInput)
        && control.control_id().eq_ignore_ascii_case("url")
}
