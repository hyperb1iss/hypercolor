//! Dashboard layout state — per-panel visibility, width, and order.
//!
//! Every panel in the stats section below the hero row is represented by
//! a [`PanelConfig`] in [`DashboardLayout`]. The layout is loaded from
//! `localStorage` on mount, rendered as a 6-column CSS grid with
//! per-panel column spans, and written back whenever the user drags a
//! panel to a new position, cycles its width, or hides it from view.
//!
//! The layout is forward-compatible: when a newer build adds a panel,
//! [`DashboardLayout::load`] gives it its default place in the saved
//! layout, so nobody has to reset to find it.

use serde::{Deserialize, Serialize};

use crate::storage;

const STORAGE_KEY: &str = "hc-dashboard-layout";

/// One of the panels below the hero row. Closed set — adding a panel
/// means adding a variant here and updating [`PanelId::ALL`] plus the
/// render match in `mod.rs`. Serialised in snake_case to keep the
/// localStorage blob human-readable.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PanelId {
    Rig,
    HeroGauges,
    Pipeline,
    RendererHardware,
    FrameTimeline,
    Distribution,
    Pacing,
    ReuseRates,
    MemoryAndDevices,
    Throughput,
    LatestFrame,
}

impl PanelId {
    /// All panel IDs in their default display order.
    pub const ALL: [PanelId; 11] = [
        PanelId::Rig,
        PanelId::HeroGauges,
        PanelId::Pipeline,
        PanelId::RendererHardware,
        PanelId::FrameTimeline,
        PanelId::Distribution,
        PanelId::Pacing,
        PanelId::ReuseRates,
        PanelId::MemoryAndDevices,
        PanelId::Throughput,
        PanelId::LatestFrame,
    ];

    /// Short, human-readable label for menus and drag tooltips.
    pub fn label(self) -> &'static str {
        match self {
            PanelId::Rig => "Zones and devices",
            PanelId::HeroGauges => "Performance",
            PanelId::Pipeline => "Frame steps",
            PanelId::RendererHardware => "Renderer and hardware",
            PanelId::FrameTimeline => "Frame history",
            PanelId::Distribution => "Frame times",
            PanelId::Pacing => "Timing",
            PanelId::ReuseRates => "Reused work",
            PanelId::MemoryAndDevices => "Memory and output",
            PanelId::Throughput => "Network traffic",
            PanelId::LatestFrame => "Latest frame",
        }
    }
}

/// Column width a panel occupies on the dashboard's 6-column grid.
/// Full spans all 6 columns (one panel per row), Half spans 3 (two per
/// row), Third spans 2 (three per row). In a narrow grid every panel is
/// full width.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PanelWidth {
    Full,
    Half,
    Third,
}

impl PanelWidth {
    /// The panel's column span once the grid itself is wide enough for
    /// more than one panel in a row.
    pub fn col_span_class(self) -> &'static str {
        match self {
            PanelWidth::Full => "@3xl:col-span-6",
            PanelWidth::Half => "@3xl:col-span-3",
            PanelWidth::Third => "@3xl:col-span-2",
        }
    }

    /// Cycle through Full → Half → Third → Full for the width toggle
    /// button in each panel's floating control bar.
    pub fn next(self) -> PanelWidth {
        match self {
            PanelWidth::Full => PanelWidth::Half,
            PanelWidth::Half => PanelWidth::Third,
            PanelWidth::Third => PanelWidth::Full,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelWidth::Full => "Full width",
            PanelWidth::Half => "Half width",
            PanelWidth::Third => "Third width",
        }
    }
}

fn default_visible() -> bool {
    true
}

fn default_width() -> PanelWidth {
    PanelWidth::Full
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PanelConfig {
    pub id: PanelId,
    #[serde(default = "default_visible")]
    pub visible: bool,
    #[serde(default = "default_width")]
    pub width: PanelWidth,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DashboardLayout {
    pub panels: Vec<PanelConfig>,
}

impl DashboardLayout {
    /// A fresh dashboard shows the preview, Favorites, and the rig panel.
    /// Telemetry is opt-in.
    pub fn default_layout() -> Self {
        Self {
            panels: PanelId::ALL
                .into_iter()
                .map(|id| PanelConfig {
                    id,
                    visible: id == PanelId::Rig,
                    width: match id {
                        PanelId::Distribution
                        | PanelId::Pacing
                        | PanelId::ReuseRates
                        | PanelId::MemoryAndDevices => PanelWidth::Half,
                        _ => PanelWidth::Full,
                    },
                })
                .collect(),
        }
    }

    /// Loads the saved layout from `localStorage`, falling back to the
    /// default on missing or malformed data. A panel the saved layout does
    /// not know takes its default place, width, and visibility among the
    /// saved ones, whose own order and settings stay as they were.
    pub fn load() -> Self {
        let parsed = storage::get(STORAGE_KEY)
            .and_then(|raw| serde_json::from_str::<DashboardLayout>(&raw).ok());
        let Some(mut layout) = parsed else {
            return Self::default_layout();
        };

        for (index, panel) in Self::default_layout().panels.into_iter().enumerate() {
            if !layout.panels.iter().any(|saved| saved.id == panel.id) {
                layout.panels.insert(index.min(layout.panels.len()), panel);
            }
        }
        layout
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string(self) {
            storage::set(STORAGE_KEY, &json);
        }
    }

    /// Moves the panel at `from` to land immediately before the panel
    /// at `target`. Handles the shift-after-removal dance so dragging
    /// forward and dragging backward both land where the user expects.
    pub fn move_panel(&mut self, from: usize, target: usize) {
        if from >= self.panels.len() || target >= self.panels.len() || from == target {
            return;
        }
        let panel = self.panels.remove(from);
        // When moving forward, the items after the source have all
        // shifted down by one, so subtract one from the target to
        // keep "drop before target" semantics.
        let insert_at = if from < target {
            target.saturating_sub(1)
        } else {
            target
        };
        self.panels.insert(insert_at.min(self.panels.len()), panel);
    }

    pub fn set_visible(&mut self, id: PanelId, visible: bool) {
        if let Some(p) = self.panels.iter_mut().find(|p| p.id == id) {
            p.visible = visible;
        }
    }

    pub fn cycle_width(&mut self, id: PanelId) {
        if let Some(p) = self.panels.iter_mut().find(|p| p.id == id) {
            p.width = p.width.next();
        }
    }
}

impl Default for DashboardLayout {
    fn default() -> Self {
        Self::default_layout()
    }
}
