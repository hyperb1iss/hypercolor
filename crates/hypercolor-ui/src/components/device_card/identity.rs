//! What the app calls a device, what the Devices page says the device is,
//! and which group of the page it belongs in.
//!
//! Pure and DOM-free so the rules are unit-testable. A driver's name often
//! ends in the bus address it found the device at, and two of the same fan
//! come back under one name. The page shows neither: an address is detail,
//! and twins need names a person can tell apart.

use std::collections::{HashMap, HashSet};

use hypercolor_types::api::devices::{DeviceConnectionSummary, SegmentTopologySummary};
use hypercolor_types::pairing::DeviceAuthState;
use hypercolor_types::scene::ZoneRole;

use super::{DeviceClass, classify_device, device_class_label};
use crate::api::{DeviceMetrics, DeviceSummary, SceneDocument};
use crate::label_utils::{join_names, natural_cmp};
use crate::layout_utils::device_before_channel;
use crate::vendors::driver_brand;

/// The separator between the facts on a summary line.
const DOT: &str = " \u{b7} ";

// ── Names ───────────────────────────────────────────────────────────────────

/// What the page calls one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTitle {
    /// The name shown, unique on the page.
    pub title: String,
    /// The product name, when `title` does not already say it.
    pub product: Option<String>,
    /// How many devices report the same product name, this one included.
    pub twins: usize,
}

/// One output the live scene holds, by the layout id of its device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneOutput<'a> {
    pub layout_device_id: &'a str,
    pub name: &'a str,
}

/// A device's name without the address its driver put at the end.
///
/// Only a trailing part that repeats the device's own connection goes, so
/// "(SMBus 0x71)" is dropped and "(Gen 3)" stays.
#[must_use]
pub fn plain_name(name: &str, connection: &DeviceConnectionSummary) -> String {
    let name = name.trim();
    let bare = if let Some((head, tail)) = name.rsplit_once(" (")
        && let Some(inside) = tail.strip_suffix(')')
        && inside
            .split_whitespace()
            .next_back()
            .is_some_and(|token| is_address_of(token, connection))
    {
        head
    } else if let Some((head, tail)) = name.rsplit_once(" ip:")
        && !tail.contains(char::is_whitespace)
    {
        head
    } else {
        name
    };
    let bare = bare.trim();
    if bare.is_empty() { name } else { bare }.to_owned()
}

/// What to call a device the registry does not know, from the outputs saved
/// for it, each given as its name and the channel it holds.
///
/// A generated name leads with the device's own, and a chosen one is how its
/// owner knows the light. Outputs that name only what hangs off the device
/// put their first after its brand, so two of one brand still read apart.
/// The raw id is never shown.
#[must_use]
pub fn offline_device_name<'a>(
    layout_device_id: &str,
    outputs: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> String {
    let mut names: Vec<(&str, bool)> = Vec::new();
    for (name, channel) in outputs {
        let name = name.trim();
        if name.is_empty() || name == layout_device_id {
            continue;
        }
        let entry = match channel.and_then(|channel| device_before_channel(name, channel)) {
            Some("") => (name, true),
            Some(device) => return device.to_owned(),
            None => (name, false),
        };
        if !names.contains(&entry) {
            names.push(entry);
        }
    }

    let driver = layout_device_id.split(':').next().unwrap_or_default();
    let brand = Some(driver_brand(driver))
        .filter(|brand| !brand.is_empty())
        .unwrap_or_else(|| "Device".to_owned());
    match names.as_slice() {
        [] => brand,
        [(name, false)] => (*name).to_owned(),
        [(channel, true)] => format!("{brand}: {channel}"),
        [(first, _), rest @ ..] => {
            // A renamed channel no longer matches the one its output holds,
            // but every output of the device still leads with its name.
            let device = first.rsplit_once(DOT).map(|(device, _)| device);
            device
                .filter(|device| {
                    rest.iter()
                        .all(|(name, _)| name.rsplit_once(DOT).is_some_and(|(it, _)| it == *device))
                })
                .map_or_else(
                    || format!("{brand}: {first} and {} more", rest.len()),
                    str::to_owned,
                )
        }
    }
}

/// Whether `token` is an address of `connection`, or the start of one.
fn is_address_of(token: &str, connection: &DeviceConnectionSummary) -> bool {
    let token = token.to_lowercase();
    token.chars().count() >= 4
        && token.chars().any(|c| c.is_ascii_digit())
        && [
            &connection.label,
            &connection.endpoint,
            &connection.ip,
            &connection.hostname,
        ]
        .into_iter()
        .flatten()
        .any(|address| address.to_lowercase().contains(&token))
}

/// The outputs `scene` holds on its zones of lights.
#[must_use]
pub fn scene_outputs(scene: Option<&SceneDocument>) -> Vec<SceneOutput<'_>> {
    scene
        .iter()
        .flat_map(|scene| &scene.zones)
        .filter(|zone| zone.role != ZoneRole::Display)
        .flat_map(|zone| &zone.members)
        .map(|member| SceneOutput {
            layout_device_id: &member.device_id,
            name: &member.name,
        })
        .collect()
}

/// Titles for every device, by device id.
///
/// A device alone under its name keeps it. Twins take the name their one
/// output carries in the scene, which is where people name them, and are
/// numbered in the order of their addresses when the scene has none. A
/// number another device already goes by is passed over.
#[must_use]
pub fn device_titles(
    devices: &[DeviceSummary],
    outputs: &[SceneOutput<'_>],
) -> HashMap<String, DeviceTitle> {
    let mut groups = HashMap::<String, Vec<(&DeviceSummary, String)>>::new();
    for device in devices {
        let name = plain_name(&device.name, &device.connection);
        groups
            .entry(name.to_lowercase())
            .or_default()
            .push((device, name));
    }

    let mut titles = HashMap::with_capacity(devices.len());
    let mut numbered = Vec::new();
    for (key, mut group) in groups {
        let twins = group.len();
        if twins == 1 {
            let (device, title) = group.remove(0);
            titles.insert(
                device.id.clone(),
                DeviceTitle {
                    title,
                    product: None,
                    twins,
                },
            );
            continue;
        }
        group.sort_by(|(left, _), (right, _)| {
            natural_cmp(address(left), address(right)).then_with(|| left.id.cmp(&right.id))
        });
        let Some(mut given) = given_names(&group, outputs) else {
            numbered.push((key, group));
            continue;
        };
        for (device, name) in group {
            if let Some(title) = given.remove(&device.id) {
                titles.insert(
                    device.id.clone(),
                    DeviceTitle {
                        title,
                        product: Some(name),
                        twins,
                    },
                );
            }
        }
    }

    // Numbers come last, so they go around the names already taken.
    let mut taken = titles
        .values()
        .map(|title| title.title.to_lowercase())
        .collect::<HashSet<_>>();
    numbered.sort_by(|(left, _), (right, _)| left.cmp(right));
    for (_, group) in numbered {
        let twins = group.len();
        let mut numbers = 1_usize..;
        for (device, name) in group {
            let title = numbers
                .by_ref()
                .map(|number| format!("{name} {number}"))
                .find(|title| !taken.contains(&title.to_lowercase()))
                .unwrap_or(name);
            taken.insert(title.to_lowercase());
            titles.insert(
                device.id.clone(),
                DeviceTitle {
                    title,
                    product: None,
                    twins,
                },
            );
        }
    }
    titles
}

/// Where a device is attached, for a steady order among twins.
fn address(device: &DeviceSummary) -> &str {
    let connection = &device.connection;
    [&connection.label, &connection.endpoint, &connection.ip]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .next()
        .unwrap_or_default()
}

/// The names the scene gives a set of twins, when it names all of them and
/// no two alike. One missing or repeated name and the set is numbered, so
/// twins never read as two different kinds of thing.
fn given_names(
    group: &[(&DeviceSummary, String)],
    outputs: &[SceneOutput<'_>],
) -> Option<HashMap<String, String>> {
    let mut seen = HashSet::new();
    let mut given = HashMap::with_capacity(group.len());
    for (device, _) in group {
        let mut names = outputs
            .iter()
            .filter(|output| output.layout_device_id == device.layout_device_id)
            .map(|output| output.name.trim());
        let name = names.next()?;
        if names.any(|other| other != name)
            || !is_given_name(name, device)
            || !seen.insert(name.to_lowercase())
        {
            return None;
        }
        given.insert(device.id.clone(), name.to_owned());
    }
    Some(given)
}

/// Whether a person gave this output its name: a generated one starts with
/// the device's own, and one that holds an address is no easier to read
/// than the driver's.
fn is_given_name(name: &str, device: &DeviceSummary) -> bool {
    !name.is_empty()
        && !name
            .to_lowercase()
            .starts_with(&plain_name(&device.name, &device.connection).to_lowercase())
        && !name
            .split_whitespace()
            .any(|token| is_address_of(token, &device.connection))
}

// ── What it is ──────────────────────────────────────────────────────────────

/// A device's own screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub circular: bool,
}

/// The first screen a device carries, if it has one.
#[must_use]
pub fn device_screen(device: &DeviceSummary) -> Option<Screen> {
    device
        .segments
        .iter()
        .find_map(|segment| match segment.topology_hint {
            Some(SegmentTopologySummary::Display {
                width,
                height,
                circular,
            }) => Some(Screen {
                width,
                height,
                circular,
            }),
            _ => None,
        })
}

/// Whether the daemon can flash this device: it must be connected and have
/// LEDs. A screen has none, and the daemon refuses to flash one.
#[must_use]
pub fn can_identify(device: &DeviceSummary) -> bool {
    device.total_leds > 0 && standing(device).group == DeviceGroup::Connected
}

/// What a device is, in a few words: "Round screen · 480 × 480",
/// "Keyboard · 126 LEDs". One of no known kind is told by its channels:
/// "22 channels · 5,348 LEDs".
#[must_use]
pub fn kind_summary(device: &DeviceSummary) -> String {
    let screen = device_screen(device);
    if let Some(screen) = screen
        && device.total_leds == 0
    {
        let shape = if screen.circular {
            "Round screen"
        } else {
            "Screen"
        };
        return format!(
            "{shape}{DOT}{} \u{d7} {}",
            grouped(screen.width),
            grouped(screen.height)
        );
    }

    let mut facts = Vec::new();
    let class = classify_device(device);
    if class != DeviceClass::Other {
        facts.push(device_class_label(&class).to_owned());
    }
    let lit = device.segments.iter().filter(|s| s.led_count > 0).count();
    if device.total_leds > 0 {
        let single_lights = lit > 1 && device.segments.iter().all(|s| s.led_count <= 1);
        if single_lights {
            facts.push(count(device.total_leds, "light", "lights"));
        } else {
            if lit > 1 && facts.is_empty() {
                facts.push(format!("{lit} channels"));
            }
            facts.push(count(device.total_leds, "LED", "LEDs"));
        }
    }
    if screen.is_some() && class != DeviceClass::Display {
        facts.push("screen".to_owned());
    }
    if facts.is_empty() {
        "No lights found yet".to_owned()
    } else {
        facts.join(DOT)
    }
}

fn count(value: u32, one: &str, many: &str) -> String {
    let noun = if value == 1 { one } else { many };
    format!("{} {noun}", grouped(value))
}

/// 5348 as "5,348".
fn grouped(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

// ── Where it stands ─────────────────────────────────────────────────────────

/// The groups of the page, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeviceGroup {
    /// Something a person has to do before this device lights up.
    Attention,
    Connected,
    /// Known from before, and not reachable now.
    Away,
    /// Left out on purpose.
    Off,
}

impl DeviceGroup {
    pub const ALL: [Self; 4] = [Self::Attention, Self::Connected, Self::Away, Self::Off];

    #[must_use]
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Attention => "Needs attention",
            Self::Connected => "Connected",
            Self::Away => "Not connected",
            Self::Off => "Turned off",
        }
    }
}

/// What a person can do about a device's state from the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    Pair,
    PairAgain,
    TurnOn,
}

impl Remedy {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pair => "Pair",
            Self::PairAgain => "Pair again",
            Self::TurnOn => "Turn on",
        }
    }
}

/// How a device is doing, in the page's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub group: DeviceGroup,
    /// The state in a few words, for the card.
    pub label: String,
    /// What it means and what to do about it. `None` when all is well.
    pub help: Option<String>,
    pub remedy: Option<Remedy>,
}

impl Standing {
    fn new(group: DeviceGroup, label: &str, help: &str, remedy: Option<Remedy>) -> Self {
        Self {
            group,
            label: label.to_owned(),
            help: Some(help.to_owned()),
            remedy,
        }
    }
}

/// The daemon's reason for silencing a bridge route whose device a native
/// driver already lights starts with this.
const NATIVE_OWNER: &str = "native driver owns";

/// Read a device's state off its summary.
#[must_use]
pub fn standing(device: &DeviceSummary) -> Standing {
    let status = device.status.to_lowercase();
    if status == "disabled" {
        return Standing::new(
            DeviceGroup::Off,
            "Turned off",
            "Hypercolor leaves this device alone until you turn it back on.",
            Some(Remedy::TurnOn),
        );
    }
    if let Some(auth) = &device.auth {
        let pairable = |remedy: Remedy| auth.can_pair.then_some(remedy);
        match auth.state {
            DeviceAuthState::Required => {
                return Standing::new(
                    DeviceGroup::Attention,
                    "Needs pairing",
                    "Pair it once and Hypercolor can light it.",
                    pairable(Remedy::Pair),
                );
            }
            DeviceAuthState::Error => {
                return Standing::new(
                    DeviceGroup::Attention,
                    "Pairing stopped working",
                    auth.last_error
                        .as_deref()
                        .unwrap_or("The device no longer accepts the saved pairing."),
                    pairable(Remedy::PairAgain),
                );
            }
            DeviceAuthState::Open | DeviceAuthState::Configured => {}
        }
    }
    if let Some(bridge) = &device.bridge
        && !bridge.output_enabled
    {
        let reason = bridge.disabled_reason.as_deref().unwrap_or_default();
        if reason.starts_with(NATIVE_OWNER) {
            return Standing::new(
                DeviceGroup::Off,
                "Lit directly instead",
                "Hypercolor already drives this hardware itself, so its OpenRGB copy stays off.",
                None,
            );
        }
        let help = if reason.is_empty() {
            "OpenRGB lists this device but will not let Hypercolor light it."
        } else {
            reason
        };
        return Standing::new(DeviceGroup::Attention, "Cannot be lit yet", help, None);
    }
    match status.as_str() {
        "active" | "connected" => Standing {
            group: DeviceGroup::Connected,
            label: "Connected".to_owned(),
            help: None,
            remedy: None,
        },
        "reconnecting" => Standing::new(DeviceGroup::Away, "Reconnecting", away_help(device), None),
        _ => Standing::new(DeviceGroup::Away, "Not connected", away_help(device), None),
    }
}

fn away_help(device: &DeviceSummary) -> &'static str {
    match device.connection.transport.as_str() {
        "network" => "Check that it has power and is on the same network, then scan.",
        "bridge" => "Check that the hardware is on and its bridge is running, then scan.",
        _ => "Check that it is plugged in and has power, then scan.",
    }
}

/// Whether the newest update sent to a device failed. Errors it has since
/// recovered from do not count, nor does a device with nothing to send.
#[must_use]
pub fn updates_failing(metrics: &DeviceMetrics) -> bool {
    metrics.last_transport_failed_sequence > metrics.last_transport_completed_sequence
}

// ── The page's list ─────────────────────────────────────────────────────────

/// One device as the page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceEntry {
    pub device: DeviceSummary,
    pub title: DeviceTitle,
    pub standing: Standing,
    /// The brand, as a person would say it: "Lian Li".
    pub brand: Option<String>,
    /// Names of the scene zones that hold its outputs, in scene order.
    /// `None` while the scene has not been read.
    pub zones: Option<Vec<String>>,
}

impl DeviceEntry {
    /// The zones as one phrase, or `None` when no zone holds the device.
    #[must_use]
    pub fn zone_phrase(&self) -> Option<String> {
        let names = self
            .zones
            .iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>();
        (!names.is_empty()).then(|| join_names(&names))
    }

    /// Whether the device has lights that no zone holds, so nothing plays
    /// on them. A screen plays its own face and needs no zone.
    #[must_use]
    pub fn is_unplaced(&self) -> bool {
        self.device.total_leds > 0 && self.zones.as_ref().is_some_and(Vec::is_empty)
    }

    /// Whether every word of `query` appears in something the card or the
    /// detail says about the device.
    #[must_use]
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let mut text = [
            self.title.title.as_str(),
            self.title.product.as_deref().unwrap_or_default(),
            self.device.name.as_str(),
            self.brand.as_deref().unwrap_or_default(),
            self.standing.label.as_str(),
            self.device.origin.driver_id.as_str(),
            self.device.origin.backend_id.as_str(),
        ]
        .join("\n");
        text.push('\n');
        text.push_str(&kind_summary(&self.device));
        for zone in self.zones.iter().flatten() {
            text.push('\n');
            text.push_str(zone);
        }
        for address in [
            &self.device.connection.label,
            &self.device.connection.endpoint,
            &self.device.connection.ip,
            &self.device.connection.hostname,
        ]
        .into_iter()
        .flatten()
        {
            text.push('\n');
            text.push_str(address);
        }
        let text = text.to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    }
}

/// Entries by group, in page order, each group sorted by title. A group
/// with nothing in it is left out.
#[must_use]
pub fn grouped_entries(entries: Vec<DeviceEntry>) -> Vec<(DeviceGroup, Vec<DeviceEntry>)> {
    let mut by_group = HashMap::<DeviceGroup, Vec<DeviceEntry>>::new();
    for entry in entries {
        by_group
            .entry(entry.standing.group)
            .or_default()
            .push(entry);
    }
    DeviceGroup::ALL
        .into_iter()
        .filter_map(|group| {
            let mut entries = by_group.remove(&group)?;
            entries.sort_by(|left, right| {
                natural_cmp(&left.title.title, &right.title.title)
                    .then_with(|| left.device.id.cmp(&right.device.id))
            });
            Some((group, entries))
        })
        .collect()
}
