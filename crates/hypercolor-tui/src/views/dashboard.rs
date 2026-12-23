//! Dashboard view — single-glance overview of the lighting system.

use std::cell::Cell as StdCell;
use std::sync::Arc;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, Wrap};
use tokio::sync::mpsc::UnboundedSender;

use crate::action::Action;
use crate::component::Component;
use crate::state::{
    CanvasPreviewState, ConnectionStatus, DaemonState, DeviceSummary, EffectSummary, SceneDocument,
    ZoneResource, brightness_percent, is_led_zone, preview_zone, primary_zone,
    scene_has_multiple_led_zones, scene_is_multi_zone, scene_zone, zone_effect_id,
};
use crate::theme;
use crate::widgets::{ParamSlider, Split, SplitDirection};

// ── SilkCircuit Neon palette ───────────────────────────────────────────

// ── Dashboard View ─────────────────────────────────────────────────────

/// The landing screen: current effect info, live canvas preview, devices, quick actions.
pub struct DashboardView {
    focused: bool,
    action_tx: Option<UnboundedSender<Action>>,

    // Resizable panel splits
    /// Vertical: top section / devices table (quick actions stays fixed at bottom)
    v_split: Split,
    /// Horizontal: effect panel / preview panel (within top section)
    h_split: Split,

    // Data
    daemon_state: Option<DaemonState>,
    devices: Vec<DeviceSummary>,
    effects: Vec<EffectSummary>,
    favorites: Vec<String>,
    active_scene: Option<Arc<SceneDocument>>,
    focused_zone: Option<String>,
    canvas_frame: Option<CanvasPreviewState>,
    selected_device: usize,
    connection_status: ConnectionStatus,
    disconnect_reason: Option<String>,

    /// Last computed inner area of the preview panel, exposed via the
    /// Component trait so App can overlay the live ratatui-image protocol
    /// (Kitty/Sixel/halfblocks) on top.
    preview_inner: StdCell<Option<Rect>>,
    devices_rect: StdCell<Rect>,
    actions_rect: StdCell<Rect>,
}

impl Default for DashboardView {
    fn default() -> Self {
        Self::new()
    }
}

impl DashboardView {
    #[must_use]
    pub fn new() -> Self {
        Self {
            focused: false,
            action_tx: None,
            v_split: Split::new(SplitDirection::Vertical, 0.4).min_sizes(6, 5),
            h_split: Split::new(SplitDirection::Horizontal, 0.4).min_sizes(15, 15),
            daemon_state: None,
            devices: Vec::new(),
            effects: Vec::new(),
            favorites: Vec::new(),
            active_scene: None,
            focused_zone: None,
            canvas_frame: None,
            selected_device: 0,
            connection_status: ConnectionStatus::default(),
            disconnect_reason: None,
            preview_inner: StdCell::new(None),
            devices_rect: StdCell::new(Rect::default()),
            actions_rect: StdCell::new(Rect::default()),
        }
    }

    /// Resolve a favorite effect ID to its display name.
    fn favorite_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.effects
            .iter()
            .find(|e| e.id == id)
            .map_or(id, |e| &e.name)
    }

    /// The zone that apply/control actions currently target.
    fn target_zone(&self) -> Option<&ZoneResource> {
        let scene = self.active_scene.as_deref()?;
        self.focused_zone
            .as_deref()
            .and_then(|id| scene_zone(scene, id))
            .or_else(|| primary_zone(scene))
    }

    /// Whether the active scene runs more than one zone.
    fn multi_zone(&self) -> bool {
        self.active_scene
            .as_deref()
            .is_some_and(scene_is_multi_zone)
    }

    /// Whether the active scene has two or more LED zones, the point at
    /// which each zone shows and takes its own brightness.
    fn multi_led_zone(&self) -> bool {
        self.active_scene
            .as_deref()
            .is_some_and(scene_has_multiple_led_zones)
    }

    /// The effect the focused zone runs, falling back to the primary
    /// zone — which is exactly what the deleted singleton described.
    fn active_effect(&self) -> Option<&EffectSummary> {
        let id = zone_effect_id(self.target_zone()?)?;
        self.effects.iter().find(|effect| effect.id == id)
    }

    /// Resolve an effect id to its display name.
    fn effect_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.effects
            .iter()
            .find(|e| e.id == id)
            .map_or(id, |e| &e.name)
    }

    // ── Panel renderers ─────────────────────────────────────────────

    /// Render the "Now Playing" panel — effect info + daemon gauges.
    ///
    /// Layout (top to bottom):
    ///   ▶ Effect Name                               (1 row)
    ///   description text wrapped natively           (0–3 rows)
    ///   author · category                           (0–1 row)
    ///   ─────────────                               (1 row)
    ///   ♫ Audio  ⚙ N ctrl  ★ N pre                  (0–1 row)
    ///   tag tag tag tag                             (0–2 rows, wrapped)
    ///   ─────────────                               (1 row)
    ///   Bright  ████░░░░ 100%                       (1 row)
    ///   FPS     60 / 60                             (1 row)
    ///
    /// Each section is laid out top-down with bounds checks so partial
    /// rendering survives narrow / short panel sizes.
    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    fn render_effect_panel(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .title(Span::styled(
                " Now Playing ",
                Style::default()
                    .fg(theme::accent_primary())
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::border()));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.width < 6 || inner.height < 2 {
            return;
        }

        // 2-cell horizontal padding inside the block for breathing room
        let pad_x = 2_u16;
        let content_w = inner.width.saturating_sub(pad_x * 2);
        let x = inner.x + pad_x;
        let max_y = inner.y + inner.height;

        if self.multi_zone() {
            self.render_multi_zone_panel(frame, x, inner.y + 1, max_y, content_w);
            return;
        }

        let Some(effect) = self.active_effect() else {
            self.render_idle_state(
                frame,
                Rect::new(x, inner.y + 1, content_w, max_y.saturating_sub(inner.y + 1)),
            );
            return;
        };

        let mut y = inner.y + 1; // 1-row top padding

        // ── Effect identity ──────────────────────────
        y = Self::render_effect_header(frame, effect, x, y, max_y, content_w);
        y = Self::render_effect_description(frame, effect, x, y, max_y, content_w);
        y = Self::render_author_category(frame, effect, x, y, max_y, content_w);
        y = Self::render_separator(frame, x, y, max_y, content_w);

        // ── Effect features ──────────────────────────
        y = Self::render_feature_badges(frame, effect, x, y, max_y, content_w);
        y = Self::render_tags(frame, effect, x, y, max_y, content_w);
        y = Self::render_separator(frame, x, y, max_y, content_w);

        // ── Daemon gauges ────────────────────────────
        self.render_daemon_gauges(frame, x, y, max_y, content_w, "Bright");
    }

    /// Effect name with play indicator.
    fn render_effect_header(
        frame: &mut Frame,
        effect: &EffectSummary,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
    ) -> u16 {
        if y >= max_y {
            return y;
        }
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("\u{25B6} ", Style::default().fg(theme::success())),
                Span::styled(
                    truncate_str(&effect.name, w.saturating_sub(2).into()),
                    Style::default()
                        .fg(theme::text_primary())
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            Rect::new(x, y, w, 1),
        );
        y + 1
    }

    /// Description text — natively wrapped via `Wrap { trim: false }`,
    /// capped at 3 rows.
    fn render_effect_description(
        frame: &mut Frame,
        effect: &EffectSummary,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
    ) -> u16 {
        if effect.description.is_empty() || y >= max_y {
            return y;
        }
        let max_h = (max_y - y).min(3);
        if max_h == 0 {
            return y;
        }
        frame.render_widget(
            Paragraph::new(Span::styled(
                effect.description.as_str(),
                Style::default().fg(theme::text_muted()),
            ))
            .wrap(Wrap { trim: false }),
            Rect::new(x, y, w, max_h),
        );
        y + max_h
    }

    /// Author · category meta line.
    fn render_author_category(
        frame: &mut Frame,
        effect: &EffectSummary,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
    ) -> u16 {
        if y >= max_y {
            return y;
        }
        let mut meta: Vec<Span<'_>> = Vec::new();
        if !effect.author.is_empty() {
            meta.push(Span::styled(
                &effect.author,
                Style::default().fg(theme::accent_tertiary()),
            ));
        }
        if !meta.is_empty() {
            meta.push(Span::styled(
                " \u{00B7} ",
                Style::default().fg(theme::text_muted()),
            ));
        }
        meta.push(Span::styled(
            effect.category.as_str(),
            Style::default().fg(theme::text_muted()),
        ));
        frame.render_widget(Paragraph::new(Line::from(meta)), Rect::new(x, y, w, 1));
        y + 1
    }

    /// Thin horizontal separator line.
    fn render_separator(frame: &mut Frame, x: u16, y: u16, max_y: u16, w: u16) -> u16 {
        if y >= max_y {
            return y;
        }
        let sep: String = "\u{2500}".repeat(usize::from(w));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                sep,
                Style::default().fg(theme::border()),
            ))),
            Rect::new(x, y, w, 1),
        );
        y + 1
    }

    /// Audio / control count / preset count badges (no tags).
    fn render_feature_badges(
        frame: &mut Frame,
        effect: &EffectSummary,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
    ) -> u16 {
        if y >= max_y {
            return y;
        }
        let mut badges: Vec<Span<'_>> = Vec::new();
        if effect.audio_reactive {
            badges.push(Span::styled(
                "\u{266B} Audio",
                Style::default().fg(theme::accent_secondary()),
            ));
        }
        if !effect.controls.is_empty() {
            if !badges.is_empty() {
                badges.push(Span::styled("  ", Style::default()));
            }
            badges.push(Span::styled(
                format!("\u{2699} {} ctrl", effect.controls.len()),
                Style::default().fg(theme::warning()),
            ));
        }
        if !effect.presets.is_empty() {
            if !badges.is_empty() {
                badges.push(Span::styled("  ", Style::default()));
            }
            badges.push(Span::styled(
                format!("\u{2605} {} pre", effect.presets.len()),
                Style::default().fg(theme::accent_tertiary()),
            ));
        }
        if badges.is_empty() {
            return y;
        }
        frame.render_widget(Paragraph::new(Line::from(badges)), Rect::new(x, y, w, 1));
        y + 1
    }

    /// Tag list on its own line, natively wrapped, capped at 2 rows.
    fn render_tags(
        frame: &mut Frame,
        effect: &EffectSummary,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
    ) -> u16 {
        if effect.tags.is_empty() || y >= max_y {
            return y;
        }
        let max_h = (max_y - y).min(2);
        if max_h == 0 {
            return y;
        }
        let tag_str = effect.tags.join("  ");
        frame.render_widget(
            Paragraph::new(Span::styled(
                tag_str,
                Style::default().fg(theme::text_muted()),
            ))
            .wrap(Wrap { trim: false }),
            Rect::new(x, y, w, max_h),
        );
        y + max_h
    }

    /// Multi-zone "Now Playing": targeted effect header, one row per zone,
    /// then the daemon gauges.
    ///
    /// With two or more LED zones each LED row carries the zone's own
    /// brightness beside its power dot, in a fixed-width column so names
    /// stay aligned, and the gauge below names itself the whole rig's.
    fn render_multi_zone_panel(&self, frame: &mut Frame, x: u16, y: u16, max_y: u16, w: u16) {
        let Some(scene) = self.active_scene.as_deref() else {
            return;
        };
        let multi_led = self.multi_led_zone();
        let mut y = y;

        if let Some(effect) = self.active_effect() {
            y = Self::render_effect_header(frame, effect, x, y, max_y, w);
        } else if y < max_y {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "\u{25B6} No effect on targeted zone",
                    Style::default().fg(theme::text_muted()),
                ))),
                Rect::new(x, y, w, 1),
            );
            y += 1;
        }
        y = Self::render_separator(frame, x, y, max_y, w);

        let target_id = self.target_zone().map(|zone| zone.id.to_string());
        for zone in &scene.zones {
            if y >= max_y {
                return;
            }
            let focused = target_id
                .as_deref()
                .is_some_and(|id| zone.id.to_string() == id);
            let pointer = if focused { "\u{25B8} " } else { "  " };
            let (dot, dot_color) = if zone.enabled {
                ("\u{25C9} ", theme::success())
            } else {
                ("\u{25CB} ", theme::text_muted())
            };
            let name_style = if focused {
                Style::default()
                    .fg(theme::accent_secondary())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::text_primary())
            };
            let effect_id = zone_effect_id(zone);
            let effect_label = effect_id
                .as_deref()
                .map_or("empty", |id| self.effect_name(id));

            let mut spans = vec![
                Span::styled(pointer, name_style),
                Span::styled(dot, Style::default().fg(dot_color)),
            ];
            if multi_led {
                spans.push(zone_brightness_span(zone));
            }
            spans.extend([
                Span::styled(zone.name.clone(), name_style),
                Span::styled(
                    format!(" \u{2014} {effect_label}"),
                    Style::default().fg(if zone.enabled {
                        theme::accent_tertiary()
                    } else {
                        theme::text_muted()
                    }),
                ),
            ]);
            if !zone.enabled {
                spans.push(Span::styled(
                    " [off]",
                    Style::default().fg(theme::warning()),
                ));
            }
            frame.render_widget(Paragraph::new(Line::from(spans)), Rect::new(x, y, w, 1));
            y += 1;
        }

        y = Self::render_separator(frame, x, y, max_y, w);

        if y < max_y {
            let hint = if multi_led {
                "[/] zone \u{00B7} {/} bright \u{00B7} x on/off"
            } else {
                "[/] cycle zone \u{00B7} x zone on/off"
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    hint,
                    Style::default().fg(theme::text_muted()),
                ))),
                Rect::new(x, y, w, 1),
            );
            y += 1;
        }

        // Beside per-zone brightness, the gauge says it is the whole rig's.
        let gauge_label = if multi_led { "Rig" } else { "Bright" };
        self.render_daemon_gauges(frame, x, y, max_y, w, gauge_label);
    }

    /// Render the whole-rig brightness gauge, labelled `label`, and the FPS
    /// indicator.
    fn render_daemon_gauges(
        &self,
        frame: &mut Frame,
        x: u16,
        y: u16,
        max_y: u16,
        w: u16,
        label: &str,
    ) {
        let Some(ds) = &self.daemon_state else { return };
        let mut y = y;

        if y < max_y {
            let bright_norm = f32::from(ds.brightness) / 100.0;
            let slider = ParamSlider::new(label, bright_norm).accent_color(theme::accent_primary());
            frame.render_widget(slider, Rect::new(x, y, w, 1));
            y += 1;
        }

        if y < max_y {
            let fps_color = if ds.fps_actual >= ds.fps_target * 0.9 {
                theme::success()
            } else if ds.fps_actual >= ds.fps_target * 0.5 {
                theme::warning()
            } else {
                theme::error()
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("FPS     ", Style::default().fg(theme::text_muted())),
                    Span::styled(
                        format!("{:.0}", ds.fps_actual),
                        Style::default().fg(fps_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(" / {:.0}", ds.fps_target),
                        Style::default().fg(theme::text_muted()),
                    ),
                ])),
                Rect::new(x, y, w, 1),
            );
        }
    }

    /// Render idle state when no effect is active.
    fn render_idle_state(&self, frame: &mut Frame, area: Rect) {
        let mut lines: Vec<Line<'_>> = Vec::new();

        if let Some(ds) = &self.daemon_state {
            // Has daemon state — running but no effect active
            let status_color = if ds.running {
                theme::success()
            } else {
                theme::error()
            };
            let status_text = if ds.running { "running" } else { "stopped" };
            lines.push(Line::from(vec![
                Span::styled("\u{25CF} ", Style::default().fg(status_color)),
                Span::styled(
                    format!("Daemon {status_text}"),
                    Style::default().fg(status_color),
                ),
            ]));
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "No effect active",
                Style::default().fg(theme::text_muted()),
            )));
            lines.push(Line::from(Span::styled(
                "Press [e] to browse effects",
                Style::default().fg(theme::text_muted()),
            )));
        } else {
            // No daemon state — show connection status
            match self.connection_status {
                ConnectionStatus::Connecting | ConnectionStatus::Reconnecting => {
                    lines.push(Line::from(vec![
                        Span::styled("\u{25CF} ", Style::default().fg(theme::warning())),
                        Span::styled("Connecting", Style::default().fg(theme::warning())),
                    ]));
                    lines.push(Line::raw(""));
                    lines.push(Line::from(Span::styled(
                        "Trying to reach daemon\u{2026}",
                        Style::default().fg(theme::text_muted()),
                    )));
                }
                _ => {
                    lines.push(Line::from(vec![
                        Span::styled("\u{25CF} ", Style::default().fg(theme::error())),
                        Span::styled("Disconnected", Style::default().fg(theme::error())),
                    ]));
                    lines.push(Line::raw(""));
                    if let Some(reason) = &self.disconnect_reason {
                        lines.push(Line::from(Span::styled(
                            truncate_str(reason, area.width.saturating_sub(2).into()),
                            Style::default().fg(theme::text_muted()),
                        )));
                    } else {
                        lines.push(Line::from(Span::styled(
                            "Waiting for daemon\u{2026}",
                            Style::default().fg(theme::text_muted()),
                        )));
                    }
                }
            }
        }

        frame.render_widget(Paragraph::new(lines), area);
    }

    /// Render the canvas preview panel.
    ///
    /// Renders the bordered block and a placeholder when no canvas data is
    /// available. When data IS available, the actual pixel rendering is done
    /// by App as an overlay using the live ratatui-image protocol — see
    /// `Component::canvas_preview_area()` and `App::render`.
    fn render_preview_panel(&self, frame: &mut Frame, area: Rect) {
        // A scene with several LED zones previews one of them; name it.
        let mut title = vec![Span::styled(
            " Preview ",
            Style::default()
                .fg(theme::accent_primary())
                .add_modifier(Modifier::BOLD),
        )];
        if let Some(zone) = self
            .active_scene
            .as_deref()
            .and_then(|scene| preview_zone(scene, self.focused_zone.as_deref()))
        {
            title.push(Span::styled(
                format!("\u{00B7} {} ", zone.name),
                Style::default()
                    .fg(theme::accent_secondary())
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let block = Block::default()
            .title(Line::from(title))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::border()));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.width < 2 || inner.height < 1 {
            self.preview_inner.set(None);
            return;
        }

        if let Some(cf) = &self.canvas_frame {
            let _ = cf;
            self.preview_inner.set(Some(inner));
        } else {
            // No data yet — clear the cached rect and show a centered hint.
            self.preview_inner.set(None);
            let placeholder = Paragraph::new(Line::from(Span::styled(
                "No canvas data",
                Style::default().fg(theme::text_muted()),
            )));
            let y = inner.y + inner.height / 2;
            let x = inner.x + inner.width.saturating_sub(14) / 2;
            frame.render_widget(placeholder, Rect::new(x, y, 14, 1));
        }
    }

    /// Render the "Connected Devices" table.
    fn render_devices_table(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .title(Span::styled(
                " Connected Devices ",
                Style::default()
                    .fg(theme::accent_primary())
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::border()));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.width < 10 || inner.height < 3 {
            return;
        }

        let header_style = Style::default()
            .fg(theme::text_muted())
            .add_modifier(Modifier::BOLD);
        let header = Row::new(vec![
            Cell::from("Device").style(header_style),
            Cell::from("Type").style(header_style),
            Cell::from("LEDs").style(header_style),
            Cell::from("Status").style(header_style),
            Cell::from("FPS").style(header_style),
        ]);

        let rows: Vec<Row<'_>> = self
            .devices
            .iter()
            .enumerate()
            .map(|(i, dev)| self.build_device_row(i, dev))
            .collect();

        let total_leds: u32 = self.devices.iter().map(|d| d.led_count).sum();
        let footer_text = format!(
            "Total: {total_leds} LEDs across {} devices",
            self.devices.len()
        );

        let widths = [
            Constraint::Percentage(30),
            Constraint::Percentage(20),
            Constraint::Percentage(15),
            Constraint::Percentage(20),
            Constraint::Percentage(15),
        ];

        let table = Table::new(rows, widths)
            .header(header)
            .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));

        frame.render_widget(
            table,
            Rect::new(
                inner.x,
                inner.y,
                inner.width,
                inner.height.saturating_sub(1),
            ),
        );

        // Footer line
        let footer_y = inner.y + inner.height.saturating_sub(1);
        if footer_y < inner.y + inner.height {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    footer_text,
                    Style::default().fg(theme::text_muted()),
                ))),
                Rect::new(inner.x + 1, footer_y, inner.width.saturating_sub(2), 1),
            );
        }
    }

    /// Build a single device row for the table.
    fn build_device_row<'a>(&self, idx: usize, dev: &'a DeviceSummary) -> Row<'a> {
        let is_selected = idx == self.selected_device;
        let name_style = if is_selected {
            Style::default()
                .fg(theme::accent_secondary())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::text_primary())
        };

        let status_style = if dev.state == "ok" || dev.state == "connected" {
            Style::default().fg(theme::success())
        } else {
            Style::default().fg(theme::error())
        };

        let fps_text = dev
            .fps
            .map_or_else(|| "-".to_string(), |f| format!("{f:.0}"));

        Row::new(vec![
            Cell::from(dev.name.clone()).style(name_style),
            Cell::from(dev.family.clone()).style(Style::default().fg(theme::text_muted())),
            Cell::from(dev.led_count.to_string())
                .style(Style::default().fg(theme::accent_tertiary())),
            Cell::from(format!("\u{25CF} {}", dev.state)).style(status_style),
            Cell::from(fps_text).style(Style::default().fg(theme::accent_tertiary())),
        ])
    }

    /// Render the "Quick Actions" row.
    fn render_quick_actions(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .title(Span::styled(
                " Quick Actions ",
                Style::default()
                    .fg(theme::accent_primary())
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme::border()));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.width < 4 || inner.height < 1 {
            return;
        }

        let mut spans: Vec<Span<'_>> = Vec::new();
        for (i, fav_id) in self.favorites.iter().take(5).enumerate() {
            if i > 0 {
                spans.push(Span::raw("  "));
            }
            spans.push(Span::styled(
                format!("[{}]", i + 1),
                Style::default().fg(theme::warning()),
            ));
            spans.push(Span::styled(
                format!(" {}", self.favorite_name(fav_id)),
                Style::default().fg(theme::text_primary()),
            ));
        }

        if spans.is_empty() {
            spans.push(Span::styled(
                "No favorites \u{2014} press [f] in the effect browser to add some",
                Style::default().fg(theme::text_muted()),
            ));
        }

        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), 1),
        );
    }
}

impl Component for DashboardView {
    fn init(&mut self, action_tx: UnboundedSender<Action>) -> Result<()> {
        self.action_tx = Some(action_tx);
        Ok(())
    }

    fn handle_key_event(&mut self, key: KeyEvent) -> Result<Option<Action>> {
        match key.code {
            // Number keys 1-5 for quick favorite effects
            KeyCode::Char(c @ '1'..='5') => {
                #[allow(clippy::as_conversions)]
                let idx = (u32::from(c) - u32::from('1')) as usize;
                if let Some(fav_id) = self.favorites.get(idx) {
                    return Ok(Some(Action::ApplyEffect(fav_id.clone())));
                }
                Ok(None)
            }
            // Device navigation
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.devices.is_empty() {
                    self.selected_device =
                        (self.selected_device + 1).min(self.devices.len().saturating_sub(1));
                }
                Ok(None)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected_device = self.selected_device.saturating_sub(1);
                Ok(None)
            }
            KeyCode::Enter => Ok(Some(Action::SwitchScreen(
                crate::screen::ScreenId::DeviceManager,
            ))),
            // Turn the targeted zone on or off (multi-zone scenes only)
            KeyCode::Char('x') => {
                if self.multi_zone()
                    && let Some(zone) = self.target_zone()
                {
                    return Ok(Some(Action::SetZoneEnabled {
                        zone_id: zone.id.to_string(),
                        enabled: !zone.enabled,
                    }));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn handle_mouse_event(&mut self, mouse: MouseEvent) -> Result<Option<Action>> {
        // Resizable splits take priority
        if self.v_split.handle_mouse(&mouse) || self.h_split.handle_mouse(&mouse) {
            return Ok(Some(Action::Render));
        }

        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(action) = self.quick_action_at(col, row) {
                    return Ok(Some(action));
                }

                if let Some(index) = self.device_index_at(col, row)
                    && index != self.selected_device
                {
                    self.selected_device = index;
                    return Ok(Some(Action::Render));
                }
            }
            MouseEventKind::ScrollDown
                if rect_contains(self.devices_rect.get(), col, row) && !self.devices.is_empty() =>
            {
                self.selected_device =
                    (self.selected_device + 1).min(self.devices.len().saturating_sub(1));
                return Ok(Some(Action::Render));
            }
            MouseEventKind::ScrollUp
                if rect_contains(self.devices_rect.get(), col, row) && !self.devices.is_empty() =>
            {
                self.selected_device = self.selected_device.saturating_sub(1);
                return Ok(Some(Action::Render));
            }
            _ => {}
        }

        Ok(None)
    }

    fn update(&mut self, action: &Action) -> Result<Option<Action>> {
        match action {
            Action::DaemonStateUpdated(state) | Action::DaemonConnected(state) => {
                self.daemon_state = Some(*state.clone());
                self.connection_status = ConnectionStatus::Connected;
                self.disconnect_reason = None;
            }
            Action::DaemonDisconnected(reason) => {
                self.daemon_state = None;
                self.canvas_frame = None;
                self.connection_status = ConnectionStatus::Disconnected;
                self.disconnect_reason = Some(reason.clone());
            }
            Action::DaemonReconnecting => {
                self.connection_status = ConnectionStatus::Reconnecting;
            }
            Action::DevicesUpdated(devices) => {
                self.devices.clone_from(devices);
                if self.devices.is_empty() {
                    self.selected_device = 0;
                } else {
                    self.selected_device = self
                        .selected_device
                        .min(self.devices.len().saturating_sub(1));
                }
            }
            Action::EffectsUpdated(effects) => {
                self.effects.clone_from(effects);
            }
            Action::FavoritesUpdated(favs) => {
                self.favorites.clone_from(favs);
            }
            Action::ActiveSceneUpdated(scene) => {
                self.active_scene = Some(scene.clone());
            }
            Action::ZoneFocusChanged(zone) => {
                self.focused_zone.clone_from(zone);
            }
            Action::CanvasFrameReceived(frame) => {
                self.canvas_frame = Some(CanvasPreviewState::from(frame.as_ref()));
            }
            _ => {}
        }
        Ok(None)
    }

    fn render(&self, frame: &mut Frame, area: Rect) {
        if area.width < 4 || area.height < 4 {
            return;
        }

        // Quick actions bar stays fixed at 3 rows; rest is resizable
        let actions_h = 3u16.min(area.height);
        let main_area = Rect::new(
            area.x,
            area.y,
            area.width,
            area.height.saturating_sub(actions_h),
        );
        let actions_area = Rect::new(area.x, area.y + main_area.height, area.width, actions_h);

        // Vertical split: top section / devices table
        let [top_area, devices_area] = self.v_split.layout(main_area);

        // Horizontal split: effect panel / preview panel
        let [effect_area, preview_area] = self.h_split.layout(top_area);

        self.devices_rect.set(devices_area);
        self.actions_rect.set(actions_area);

        self.render_effect_panel(frame, effect_area);
        self.render_preview_panel(frame, preview_area);
        self.render_devices_table(frame, devices_area);
        self.render_quick_actions(frame, actions_area);

        // Split divider overlays
        self.v_split.render_divider(frame);
        self.h_split.render_divider(frame);
    }

    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn id(&self) -> &'static str {
        "dashboard"
    }

    fn canvas_preview_area(&self) -> Option<Rect> {
        self.preview_inner.get()
    }
}

impl DashboardView {
    fn quick_action_at(&self, col: u16, row: u16) -> Option<Action> {
        let area = self.actions_rect.get();
        if !rect_contains(area, col, row) || row != area.y.saturating_add(1) {
            return None;
        }

        let mut cursor = area.x.saturating_add(2);
        for fav_id in self.favorites.iter().take(5) {
            let label_width = u16::try_from(4 + self.favorite_name(fav_id).chars().count()).ok()?;
            if col >= cursor && col < cursor.saturating_add(label_width) {
                return Some(Action::ApplyEffect(fav_id.clone()));
            }
            cursor = cursor.saturating_add(label_width).saturating_add(2);
        }
        None
    }

    fn device_index_at(&self, col: u16, row: u16) -> Option<usize> {
        let area = self.devices_rect.get();
        if !rect_contains(area, col, row) {
            return None;
        }

        let first_row = area.y.saturating_add(2);
        if row < first_row {
            return None;
        }
        let index = usize::from(row - first_row);
        (index < self.devices.len()).then_some(index)
    }
}

/// A zone's own brightness beside its power dot: a fixed four-column
/// percent for an LED zone, blank for a screen's zone, which keeps the
/// screen's own brightness.
fn zone_brightness_span(zone: &ZoneResource) -> Span<'static> {
    if !is_led_zone(zone) {
        return Span::raw("     ");
    }
    let color = if zone.enabled {
        theme::accent_primary()
    } else {
        theme::text_muted()
    };
    Span::styled(
        format!("{:>3}% ", brightness_percent(zone.brightness)),
        Style::default().fg(color),
    )
}

/// Truncate a string to fit within `max_len` characters, appending `…` if needed.
fn truncate_str(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else if max_len > 1 {
        format!("{}\u{2026}", &s[..max_len - 1])
    } else {
        "\u{2026}".to_string()
    }
}

fn rect_contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
}
