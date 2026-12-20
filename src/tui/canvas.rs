use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use super::layout::{fit_world, Fit, WorldRect};
use super::theme::{Glyph, Palette, Role};
use super::App;

pub struct CanvasItem {
    pub name: String,
    pub world: WorldRect,
    /// Observed (pre-draft) rectangle, present when the draft changed
    /// position or logical size: drawn as a dashed ghost outline.
    pub ghost: Option<WorldRect>,
    pub selected: bool,
    pub niri_focused: bool,
    pub hovered: bool,
    pub moving: bool,
}

/// The single world<->screen mapping for the canvas. Built from a
/// [`Fit`] plus the canvas inner rect; every rect, ghost, hit-test,
/// drag and origin computation goes through here so the cell aspect
/// is applied exactly once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Projection {
    origin_x: f64,
    origin_y: f64,
    pub px_per_col: f64,
    pub px_per_row: f64,
    inner: Rect,
}

impl Projection {
    pub fn new(fit: &Fit, inner: Rect) -> Self {
        let px_per_col = 1.0 / fit.scale.max(1e-6);
        Self {
            origin_x: fit.origin_x,
            origin_y: fit.origin_y,
            px_per_col,
            px_per_row: px_per_col * fit.aspect.max(1e-6),
            inner,
        }
    }

    /// World point to (fractional) terminal cell coordinates.
    pub fn to_screen(self, world_x: i32, world_y: i32) -> (f64, f64) {
        (
            f64::from(self.inner.x) + (f64::from(world_x) - self.origin_x) / self.px_per_col,
            f64::from(self.inner.y) + (f64::from(world_y) - self.origin_y) / self.px_per_row,
        )
    }

    /// Terminal cell to world point (fractional logical pixels).
    pub fn to_world(self, col: f64, row: f64) -> (f64, f64) {
        (
            self.origin_x + (col - f64::from(self.inner.x)) * self.px_per_col,
            self.origin_y + (row - f64::from(self.inner.y)) * self.px_per_row,
        )
    }

    /// World rect to a terminal rect clipped to the canvas inner area.
    /// Off-canvas rects yield None (never clamped onto the edge).
    pub fn rect_clipped(&self, rect: WorldRect) -> Option<Rect> {
        if self.inner.width == 0 || self.inner.height == 0 {
            return None;
        }
        let (sx, sy) = self.to_screen(rect.x, rect.y);
        let sw = (f64::from(rect.w.max(1)) / self.px_per_col).max(1.0);
        let sh = (f64::from(rect.h.max(1)) / self.px_per_row).max(1.0);
        let x0 = sx.round() as i32;
        let y0 = sy.round() as i32;
        let x1 = ((sx + sw).round() as i32).max(x0 + 1);
        let y1 = ((sy + sh).round() as i32).max(y0 + 1);
        let ix0 = i32::from(self.inner.x);
        let iy0 = i32::from(self.inner.y);
        let ix1 = ix0 + i32::from(self.inner.width);
        let iy1 = iy0 + i32::from(self.inner.height);
        let x = x0.max(ix0);
        let y = y0.max(iy0);
        let r = x1.min(ix1);
        let b = y1.min(iy1);
        if r > x && b > y {
            Some(Rect {
                x: x as u16,
                y: y as u16,
                width: (r - x) as u16,
                height: (b - y) as u16,
            })
        } else {
            None
        }
    }

    /// Topmost (later) named rect containing the cell.
    pub fn hit_test(&self, items: &[(&str, WorldRect)], col: u16, row: u16) -> Option<String> {
        for (name, world) in items.iter().rev() {
            if let Some(r) = self.rect_clipped(*world) {
                if super::layout::contains(r, col, row) {
                    return Some((*name).to_string());
                }
            }
        }
        None
    }
}

/// Terminal cell aspect (cell height px / cell width px) from pixel
/// dimensions when available; 2.0 otherwise. Clamped to [1.5, 3.0].
pub(super) fn detect_cell_aspect() -> f64 {
    if let Ok(ws) = crossterm::terminal::window_size() {
        if ws.width > 0 && ws.height > 0 && ws.columns > 0 && ws.rows > 0 {
            let cell_w = f64::from(ws.width) / f64::from(ws.columns);
            let cell_h = f64::from(ws.height) / f64::from(ws.rows);
            if cell_w > 0.0 {
                return (cell_h / cell_w).clamp(1.5, 3.0);
            }
        }
    }
    2.0
}

struct BorderSet {
    h: char,
    v: char,
    tl: char,
    tr: char,
    bl: char,
    br: char,
}

const SOLID_DOUBLE: BorderSet = BorderSet {
    h: '═',
    v: '║',
    tl: '╔',
    tr: '╗',
    bl: '╚',
    br: '╝',
};
const SOLID_PLAIN: BorderSet = BorderSet {
    h: '─',
    v: '│',
    tl: '┌',
    tr: '┐',
    bl: '└',
    br: '┘',
};
const DASHED: BorderSet = BorderSet {
    h: '┄',
    v: '┆',
    tl: '┌',
    tr: '┐',
    bl: '└',
    br: '┘',
};

impl App {
    pub(super) fn ensure_viewport(&mut self) {
        if self.interaction.is_moving() {
            return;
        }
        let inner = self.hits.layout_inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        // Refit when unfitted or when the avail rect changed size since the
        // cached fit (covers layout-kind switches that fire no Resize).
        if self.viewport.is_none() || self.viewport_inner != Some((inner.width, inner.height)) {
            self.refit_viewport();
        }
    }

    pub(super) fn refit_viewport(&mut self) {
        let inner = self.hits.layout_inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let worlds: Vec<WorldRect> = self.canvas_items().iter().map(|i| i.world).collect();
        self.viewport = Some(fit_world(
            &worlds,
            inner.width,
            inner.height,
            self.cell_aspect,
        ));
        self.viewport_inner = Some((inner.width, inner.height));
    }

    pub(super) fn canvas_fit(&self) -> super::layout::Fit {
        if let Some(m) = self.interaction.moving() {
            return m.fit;
        }
        if let Some(fit) = self.viewport {
            return fit;
        }
        let inner = self.hits.layout_inner;
        let worlds: Vec<WorldRect> = self.canvas_items().iter().map(|i| i.world).collect();
        fit_world(&worlds, inner.width, inner.height, self.cell_aspect)
    }

    /// Projection for the current fit over `inner` (defaults to the
    /// hit-test inner rect). The frozen moving fit keeps its own aspect.
    pub(super) fn projection(&self, inner: Rect) -> Projection {
        Projection::new(&self.canvas_fit(), inner)
    }

    /// Rows reserved below the canvas drawing area: one overlap strip per
    /// overlapping pair (capped) plus the bottom info strip.
    pub(super) fn canvas_strip_rows(&self, inner_height: u16) -> u16 {
        if inner_height < 6 {
            return 0;
        }
        let overlaps = self.core.layout_overlaps().len().min(2) as u16;
        1 + overlaps
    }

    /// Canvas drawing rect: pane inner minus the bottom strips.
    pub(super) fn canvas_inner_rect(&self, inner: Rect) -> Rect {
        let rows = self.canvas_strip_rows(inner.height);
        Rect {
            height: inner.height.saturating_sub(rows),
            ..inner
        }
    }

    pub(super) fn draw_canvas(&self, f: &mut Frame, area: Rect, theme: &Palette) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let moving = self.interaction.is_moving();
        let active = self.focus == super::focus::Focus::Layout || moving;
        let items = self.canvas_items();
        let fit = self.canvas_fit();
        let overlaps = self.core.layout_overlaps();
        let px_col = fit.world_per_col().round() as i32;
        let px_row = fit.world_per_row().round() as i32;
        let mirror_session = self.interaction.mirror().cloned();
        let title = if mirror_session.is_some() {
            format!(" Layout · mirror preview · 1c≈{px_col}px 1r≈{px_row}px ")
        } else if let Some(m) = self.interaction.moving() {
            let pos = self
                .core
                .draft()
                .map(|d| format!("{},{}", d.position.x, d.position.y))
                .unwrap_or_default();
            format!(
                " Layout · moving {} {pos} · 1c≈{px_col}px 1r≈{px_row}px ",
                m.output_name
            )
        } else if overlaps.is_empty() {
            format!(" Layout · fit monitors · 1c≈{px_col}px 1r≈{px_row}px ")
        } else {
            format!(
                " Layout · fit monitors · 1c≈{px_col}px 1r≈{px_row}px · {} overlap ",
                theme.glyph(Glyph::Error)
            )
        };
        let block = if moving {
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .border_style(theme.style(Role::Pending))
                .title_style(theme.style(Role::Pending))
        } else {
            theme.pane_block(title, active)
        };
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 6 || inner.height < 3 {
            return;
        }
        let canvas = self.canvas_inner_rect(inner);
        if canvas.width < 6 || canvas.height < 3 {
            self.draw_canvas_strips(f, inner, canvas, &overlaps, theme);
            return;
        }

        if items.is_empty() {
            f.render_widget(
                Paragraph::new("No enabled outputs").style(theme.style(Role::Muted)),
                canvas,
            );
            self.draw_canvas_strips(f, inner, canvas, &overlaps, theme);
            return;
        }

        let projection = Projection::new(&fit, canvas);
        let buf = f.buffer_mut();
        draw_origin_marker(buf, &projection, theme);

        // Ghost outlines first: the observed rect behind every draft rect
        // that moved or changed logical size. Skipped while mirroring:
        // the preview draws the target's current rect itself.
        for item in &items {
            if mirror_session.is_some() {
                break;
            }
            if let Some(ghost) = item.ghost {
                if let Some(r) = projection.rect_clipped(ghost) {
                    if r.width > 0 && r.height > 0 {
                        draw_border(buf, r, &DASHED, theme.style(Role::Muted), area);
                    }
                }
            }
        }

        let overlapping: std::collections::HashSet<&str> = overlaps
            .iter()
            .flat_map(|o| [o.first.as_str(), o.second.as_str()])
            .collect();
        let mirror = self.interaction.mirror().is_some();
        let mut rects: Vec<(&CanvasItem, Rect)> = Vec::new();
        let mut off_row = canvas.y;
        for item in &items {
            let Some(r) = canvas_rect(item, &projection) else {
                let hint = format!("{} {},{}  off", item.name, item.world.x, item.world.y);
                buf.set_stringn(
                    canvas.x,
                    off_row,
                    &hint,
                    canvas.width as usize,
                    theme.style(Role::Muted),
                );
                off_row = off_row.saturating_add(1);
                if off_row >= canvas.bottom() {
                    break;
                }
                continue;
            };
            if r.width == 0 || r.height == 0 {
                continue;
            }
            rects.push((item, r));
            let in_overlap = !mirror && !item.moving && overlapping.contains(item.name.as_str());
            let style = if in_overlap {
                theme.style(Role::Error)
            } else {
                item_style(item, theme)
            };
            let set = if item.selected || item.moving || in_overlap {
                &SOLID_DOUBLE
            } else {
                &SOLID_PLAIN
            };
            draw_border(buf, r, set, style, area);
            let label = canvas_label(&item.name, item.niri_focused);
            let label_x = r.x.saturating_add(1);
            let label_y = if r.height > 2 {
                r.y.saturating_add(1)
            } else {
                r.y
            };
            let maxw = r.width.saturating_sub(2) as usize;
            buf.set_stringn(label_x, label_y, &label, maxw, style);
            if r.height > 3 && maxw > 0 {
                let coords = format!("{},{}", item.world.x, item.world.y);
                buf.set_stringn(
                    label_x,
                    label_y.saturating_add(1),
                    &coords,
                    maxw,
                    theme.style(Role::Muted),
                );
            }
        }

        // Overlap fill: hatch the intersection of each overlapping pair.
        if !mirror {
            for ov in &overlaps {
                let Some(a) = rects
                    .iter()
                    .find(|(i, _)| i.name == ov.first)
                    .map(|(_, r)| *r)
                else {
                    continue;
                };
                let Some(b) = rects
                    .iter()
                    .find(|(i, _)| i.name == ov.second)
                    .map(|(_, r)| *r)
                else {
                    continue;
                };
                fill_intersection(
                    buf,
                    a,
                    b,
                    theme.style(Role::Error),
                    theme.glyph(Glyph::Hatch),
                );
            }
        }

        if let Some(session) = &mirror_session {
            self.draw_mirror_preview(f, session, &projection, area, theme);
        }

        self.draw_canvas_strips(f, inner, canvas, &overlaps, theme);
    }

    /// Mirror preview: target dashed Accent stacked at the source's
    /// position, a dim dashed outline where the target is now.
    fn draw_mirror_preview(
        &self,
        f: &mut Frame,
        session: &super::interact::MirrorSession,
        projection: &Projection,
        area: Rect,
        theme: &Palette,
    ) {
        let Some(target) = self.core.outputs().get(session.target_idx) else {
            return;
        };
        let Some(source) = self.core.get(&session.source) else {
            return;
        };
        let Some((tpos, tsize)) = crate::domain::preview_rect(target, None) else {
            return;
        };
        let Some((spos, _)) = crate::domain::preview_rect(source, None) else {
            return;
        };
        let buf = f.buffer_mut();
        let current = WorldRect {
            x: tpos.x,
            y: tpos.y,
            w: tsize.width as i32,
            h: tsize.height as i32,
        };
        if let Some(r) = projection.rect_clipped(current) {
            draw_border(buf, r, &DASHED, theme.style(Role::Muted), area);
        }
        let preview_world = WorldRect {
            x: spos.x,
            y: spos.y,
            w: tsize.width as i32,
            h: tsize.height as i32,
        };
        if let Some(r) = projection.rect_clipped(preview_world) {
            if r.width > 0 && r.height > 0 {
                draw_border(buf, r, &DASHED, theme.style(Role::Accent), area);
                let label = format!(
                    "{} {} {}×{}",
                    theme.glyph(Glyph::Mirror),
                    target.name.as_str(),
                    tsize.width,
                    tsize.height
                );
                let lx = r.x.saturating_add(1);
                let ly = if r.height > 2 {
                    r.y.saturating_add(1)
                } else {
                    r.y
                };
                buf.set_stringn(
                    lx,
                    ly,
                    &label,
                    r.width.saturating_sub(2) as usize,
                    theme.style(Role::Accent),
                );
            }
        }
    }

    fn draw_canvas_strips(
        &self,
        f: &mut Frame,
        inner: Rect,
        canvas: Rect,
        overlaps: &[crate::domain::LayoutOverlap],
        theme: &Palette,
    ) {
        let strip_rows = self.canvas_strip_rows(inner.height);
        if strip_rows == 0 {
            return;
        }
        let info_y = inner.bottom().saturating_sub(1);
        let showed = inner.height - canvas.height;
        if overlaps.is_empty() || self.interaction.mirror().is_some() {
            let _ = showed;
        } else {
            let mut y = canvas.bottom();
            for ov in overlaps.iter().take(2) {
                if y >= info_y {
                    break;
                }
                let line = format!(
                    "{} {} ∩ {}  {}×{} px",
                    theme.glyph(Glyph::Error),
                    ov.first,
                    ov.second,
                    ov.overlap.x_overlap,
                    ov.overlap.y_overlap
                );
                f.buffer_mut().set_stringn(
                    inner.x,
                    y,
                    &line,
                    inner.width as usize,
                    theme.style(Role::Error),
                );
                y = y.saturating_add(1);
            }
        }
        let Some(name) = self.core.selected_name() else {
            return;
        };
        let Some(output) = self.core.selected() else {
            return;
        };
        let draft = self.core.draft_for(name);
        let mode = draft
            .and_then(|d| d.mode)
            .or(output.current)
            .map(|m| format!("{}x{}", m.width, m.height))
            .unwrap_or_else(|| "off".into());
        let position = draft.map(|d| d.position).unwrap_or(output.position);
        let scale = draft.map(|d| d.scale.0).unwrap_or(output.scale.0);
        let line = format!(
            "{name}  {mode}  {},{}  scale {scale:.2}",
            position.x, position.y
        );
        f.buffer_mut().set_stringn(
            inner.x,
            info_y,
            &line,
            inner.width as usize,
            theme.style(Role::Muted),
        );
    }

    pub(super) fn canvas_items(&self) -> Vec<CanvasItem> {
        let selected = self.core.selected_name().map(str::to_string);
        let niri_focus = self.core.focused().map(str::to_string);
        let moving = self
            .interaction
            .moving()
            .map(|m| m.output_name.as_str().to_string());
        let hovered = self.hovered.as_deref();
        self.core
            .outputs()
            .iter()
            .filter_map(|output| {
                let name = output.name.as_str();
                let draft = self.core.draft_for(name);
                let (crate::domain::Position { x, y }, size) =
                    crate::domain::preview_rect(output, draft)?;
                let world = WorldRect {
                    x,
                    y,
                    w: size.width as i32,
                    h: size.height as i32,
                };
                // Ghost = observed rect when the draft moved/resized.
                let ghost = crate::domain::preview_rect(output, None).and_then(|(p, s)| {
                    let observed = WorldRect {
                        x: p.x,
                        y: p.y,
                        w: s.width as i32,
                        h: s.height as i32,
                    };
                    (observed != world).then_some(observed)
                });
                Some(CanvasItem {
                    name: name.to_string(),
                    world,
                    ghost,
                    selected: selected.as_deref() == Some(name),
                    niri_focused: niri_focus.as_deref() == Some(name),
                    hovered: hovered == Some(name) && moving.as_deref() != Some(name),
                    moving: moving.as_deref() == Some(name),
                })
            })
            .collect()
    }
}

fn draw_border(buf: &mut Buffer, r: Rect, set: &BorderSet, style: Style, area: Rect) {
    let x1 = r.x;
    let y1 = r.y;
    let x2 = r.x.saturating_add(r.width.saturating_sub(1));
    let y2 = r.y.saturating_add(r.height.saturating_sub(1));
    for cx in x1..=x2 {
        if cx < area.right() && y1 < area.bottom() {
            let c = &mut buf[(cx, y1)];
            c.set_char(set.h);
            c.set_style(style);
        }
        if y2 < area.bottom() && y2 != y1 {
            let c = &mut buf[(cx, y2)];
            c.set_char(set.h);
            c.set_style(style);
        }
    }
    for cy in y1..=y2 {
        if x1 < area.right() && cy < area.bottom() {
            let c = &mut buf[(x1, cy)];
            c.set_char(set.v);
            c.set_style(style);
        }
        if x2 < area.right() && x2 != x1 && cy < area.bottom() {
            let c = &mut buf[(x2, cy)];
            c.set_char(set.v);
            c.set_style(style);
        }
    }
    for &(cx, cy, ch) in &[
        (x1, y1, set.tl),
        (x2, y1, set.tr),
        (x1, y2, set.bl),
        (x2, y2, set.br),
    ] {
        if cx < area.right() && cy < area.bottom() {
            let c = &mut buf[(cx, cy)];
            c.set_char(ch);
            c.set_style(style);
        }
    }
}

fn fill_intersection(buf: &mut Buffer, a: Rect, b: Rect, style: Style, hatch: &str) {
    let hatch = hatch.chars().next().unwrap_or('#');
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.x.saturating_add(a.width).min(b.x.saturating_add(b.width));
    let y1 =
        a.y.saturating_add(a.height)
            .min(b.y.saturating_add(b.height));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let mut filled = false;
    // Strictly inside both rects first.
    for cy in y0..y1 {
        for cx in x0..x1 {
            let inside_a =
                cx > a.x && cx + 1 < a.x + a.width && cy > a.y && cy + 1 < a.y + a.height;
            let inside_b =
                cx > b.x && cx + 1 < b.x + b.width && cy > b.y && cy + 1 < b.y + b.height;
            if inside_a && inside_b {
                let c = &mut buf[(cx, cy)];
                c.set_char(hatch);
                c.set_style(style);
                filled = true;
            }
        }
    }
    if !filled {
        for cy in y0..y1 {
            for cx in x0..x1 {
                let c = &mut buf[(cx, cy)];
                c.set_char(hatch);
                c.set_style(style);
            }
        }
    }
}

/// Where the world origin is shown: `+0,0` inside the view, otherwise an
/// edge hint whose arrow points toward it.
pub(super) enum OriginMark {
    Inside(u16, u16),
    Hint(String, u16, u16),
}

pub(super) fn origin_mark(projection: &Projection) -> Option<OriginMark> {
    let inner = projection.inner;
    let (cx, cy) = projection.to_screen(0, 0);
    let x = cx.round() as i32;
    let y = cy.round() as i32;
    let left = i32::from(inner.x);
    let top = i32::from(inner.y);
    let right = left + i32::from(inner.width) - 1;
    let bottom = top + i32::from(inner.height) - 1;
    if (left..=right).contains(&x) && (top..=bottom).contains(&y) {
        return Some(OriginMark::Inside(x as u16, y as u16));
    }
    let vertical = if y < top {
        "↑"
    } else if y > bottom {
        "↓"
    } else {
        ""
    };
    let horizontal = if x < left {
        "←"
    } else if x > right {
        "→"
    } else {
        ""
    };
    let arrow = match (vertical, horizontal) {
        ("↑", "←") => "↖",
        ("↑", "→") => "↗",
        ("↓", "←") => "↙",
        ("↓", "→") => "↘",
        ("↑", "") => "↑",
        ("↓", "") => "↓",
        ("", "←") => "←",
        ("", "→") => "→",
        _ => "·",
    };
    let text = format!("{arrow} origin 0,0");
    let tw = text.chars().count() as i32;
    let hx = if x < left {
        left
    } else if x > right {
        (right - tw + 1).max(left)
    } else {
        left
    };
    let hy = if y < top {
        top
    } else if y > bottom {
        bottom
    } else {
        top
    };
    Some(OriginMark::Hint(text, hx as u16, hy as u16))
}

fn draw_origin_marker(buf: &mut Buffer, projection: &Projection, theme: &Palette) {
    let inner = projection.inner;
    let Some(mark) = origin_mark(projection) else {
        return;
    };
    match mark {
        OriginMark::Inside(ux, uy) => {
            let cell = &mut buf[(ux, uy)];
            cell.set_char('+');
            cell.set_style(theme.style(Role::Muted));
            if ux + 1 < inner.x.saturating_add(inner.width) {
                buf.set_stringn(ux.saturating_add(1), uy, "0,0", 3, theme.style(Role::Muted));
            }
        }
        OriginMark::Hint(text, hx, hy) => {
            buf.set_stringn(
                hx,
                hy,
                &text,
                inner.width as usize,
                theme.style(Role::Muted),
            );
        }
    }
}

fn item_style(item: &CanvasItem, theme: &Palette) -> Style {
    theme.canvas_style(item.selected, item.niri_focused, item.moving, item.hovered)
}

/// Canvas monitor label. Pure: state changes styling only, so there is no
/// cursor prefix and the label x-offset never moves. The focused suffix
/// (`●`, the niri-focused output) is a fixed trailing marker clipped
/// inside the rectangle.
fn canvas_label(name: &str, niri_focused: bool) -> String {
    if niri_focused {
        format!("{name} {}", super::theme::FOCUSED)
    } else {
        name.to_string()
    }
}

/// Terminal rectangle for a monitor. Pure function of world geometry, fit,
/// and pane inner area — selection/focus/hover/moving state must never
/// change it. The draw path routes through here so regressions fail tests.
fn canvas_rect(item: &CanvasItem, projection: &Projection) -> Option<Rect> {
    projection.rect_clipped(item.world)
}

#[cfg(test)]
mod tests {
    use super::super::layout::{fit_world, Fit, WorldRect};
    use super::{canvas_label, canvas_rect, origin_mark, CanvasItem, OriginMark, Projection};
    use ratatui::layout::Rect;

    fn item_with_flags(selected: bool, focused: bool, hovered: bool, moving: bool) -> CanvasItem {
        CanvasItem {
            name: "eDP-1".into(),
            world: WorldRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            ghost: None,
            selected,
            niri_focused: focused,
            hovered,
            moving,
        }
    }

    #[test]
    fn label_has_no_state_prefix() {
        for flags in [
            (false, false, false, false),
            (true, false, false, false),
            (false, true, false, false),
            (true, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let (sel, foc, hov, mov) = flags;
            let item = item_with_flags(sel, foc, hov, mov);
            let label = canvas_label(&item.name, item.niri_focused);
            assert!(!label.starts_with('>'), "{flags:?}: {label:?}");
            assert!(!label.starts_with('~'), "{flags:?}: {label:?}");
            assert!(label.starts_with("eDP-1"), "{flags:?}: {label:?}");
        }
        assert_eq!(canvas_label("eDP-1", false), "eDP-1");
        assert_eq!(canvas_label("eDP-1", true), "eDP-1 ●");
    }

    #[test]
    fn rectangle_geometry_ignores_state() {
        let inner = Rect::new(0, 0, 80, 24);
        let fit = fit_world(
            &[WorldRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
            inner.width,
            inner.height,
            2.0,
        );
        let projection = Projection::new(&fit, inner);
        let baseline = canvas_rect(&item_with_flags(false, false, false, false), &projection);
        for flags in [
            (true, false, false, false),
            (false, true, false, false),
            (true, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let (sel, foc, hov, mov) = flags;
            assert_eq!(
                canvas_rect(&item_with_flags(sel, foc, hov, mov), &projection),
                baseline,
                "{flags:?}"
            );
        }
    }

    #[test]
    fn origin_inside_view_is_marked() {
        let inner = Rect::new(0, 0, 40, 10);
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.01,
            aspect: 2.0,
        };
        match origin_mark(&Projection::new(&fit, inner)) {
            Some(OriginMark::Inside(x, y)) => assert_eq!((x, y), (0, 0)),
            _ => panic!("origin at corner should be inside"),
        }
    }

    #[test]
    fn origin_outside_view_gets_arrow_hint_toward_it() {
        let inner = Rect::new(0, 0, 40, 10);
        // Monitors far from origin: fit starts at 7011,1247, so (0,0) is
        // up-left of the view.
        let fit = Fit {
            origin_x: 7011.0,
            origin_y: 1247.0,
            scale: 0.01,
            aspect: 2.0,
        };
        match origin_mark(&Projection::new(&fit, inner)) {
            Some(OriginMark::Hint(text, x, y)) => {
                assert!(text.starts_with('↖'), "{text}");
                assert!(text.contains("origin 0,0"), "{text}");
                assert_eq!((x, y), (0, 0), "hint pinned to the toward-origin corner");
            }
            _ => panic!("origin outside should produce a hint"),
        }
        // Below-right origin points down-right.
        let fit = Fit {
            origin_x: -5000.0,
            origin_y: -5000.0,
            scale: 0.01,
            aspect: 2.0,
        };
        match origin_mark(&Projection::new(&fit, inner)) {
            Some(OriginMark::Hint(text, _, y)) => {
                assert!(text.starts_with('↘'), "{text}");
                assert_eq!(y, 9);
            }
            _ => panic!("expected hint"),
        }
    }

    #[test]
    fn aspect_2_renders_1920x1080_at_visual_16_to_9() {
        let inner = Rect::new(0, 0, 80, 24);
        let world = WorldRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let fit = fit_world(&[world], inner.width, inner.height, 2.0);
        let projection = Projection::new(&fit, inner);
        let r = projection.rect_clipped(world).unwrap();
        // Visual size uses each axis' own px-per-cell, so cells (taller
        // than wide) do not stretch the panel portrait.
        let visual_w = f64::from(r.width) * projection.px_per_col;
        let visual_h = f64::from(r.height) * projection.px_per_row;
        let ratio = visual_w / visual_h;
        let expect = 16.0 / 9.0;
        assert!(
            (ratio - expect).abs() / expect < 0.08,
            "visual ratio {ratio} vs {expect} (rect {r:?}, px/col {}, px/row {})",
            projection.px_per_col,
            projection.px_per_row
        );
        assert!(r.height < r.width, "panel must not render portrait: {r:?}");
    }

    #[test]
    fn aspect_1_square_cells_still_work() {
        let inner = Rect::new(0, 0, 80, 24);
        let world = WorldRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let fit = fit_world(&[world], inner.width, inner.height, 1.0);
        let projection = Projection::new(&fit, inner);
        assert_eq!(projection.px_per_col, projection.px_per_row);
        let r = projection.rect_clipped(world).unwrap();
        let ratio = f64::from(r.width) / f64::from(r.height);
        let expect = 16.0 / 9.0;
        assert!(
            (ratio - expect).abs() / expect < 0.08,
            "{ratio} vs {expect}"
        );
    }

    #[test]
    fn to_world_round_trips_to_screen_within_one_cell() {
        let inner = Rect::new(3, 2, 50, 18);
        let fit = Fit {
            origin_x: -200.0,
            origin_y: 10.0,
            scale: 0.0125,
            aspect: 2.0,
        };
        let projection = Projection::new(&fit, inner);
        for (x, y) in [
            (0, 0),
            (1920, 1080),
            (-200, -50),
            (11463, -181),
            (10_000, 0),
        ] {
            let (c, r) = projection.to_screen(x, y);
            let (wx, wy) = projection.to_world(c, r);
            assert!(
                (wx - f64::from(x)).abs() <= projection.px_per_col,
                "{wx} vs {x} exceeds one column"
            );
            assert!(
                (wy - f64::from(y)).abs() <= projection.px_per_row,
                "{wy} vs {y} exceeds one row"
            );
        }
    }

    #[test]
    fn click_inside_projected_rect_hits_right_output() {
        let inner = Rect::new(0, 0, 80, 24);
        let a = WorldRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let b = WorldRect {
            x: 1920,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let fit = fit_world(&[a, b], inner.width, inner.height, 2.0);
        let projection = Projection::new(&fit, inner);
        let items = [("A", a), ("B", b)];
        let ra = projection.rect_clipped(a).unwrap();
        let rb = projection.rect_clipped(b).unwrap();
        assert_eq!(
            projection.hit_test(&items, ra.x + 1, ra.y + 1).as_deref(),
            Some("A")
        );
        assert_eq!(
            projection.hit_test(&items, rb.x + 1, rb.y + 1).as_deref(),
            Some("B")
        );
        assert!(projection.hit_test(&items, 0, 23).is_none());
    }

    #[test]
    fn two_monitor_bbox_fills_and_centers_in_118x40() {
        // Two-monitor fixture at a 118x40 inner rect: the projected union
        // must span >=90% of at least one axis and be centered within
        // 1 cell on both axes (not anchored top-left, not SCALE_MAX-capped).
        let inner = Rect::new(0, 0, 118, 40);
        let a = WorldRect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let b = WorldRect {
            x: 1920,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let fit = fit_world(&[a, b], inner.width, inner.height, 2.0);
        let projection = Projection::new(&fit, inner);
        let ra = projection.rect_clipped(a).unwrap();
        let rb = projection.rect_clipped(b).unwrap();
        let (x0, y0) = (ra.x.min(rb.x), ra.y.min(rb.y));
        let (x1, y1) = (
            (ra.x + ra.width).max(rb.x + rb.width),
            (ra.y + ra.height).max(rb.y + rb.height),
        );
        let span_w = x1 - x0;
        let span_h = y1 - y0;
        assert!(
            u32::from(span_w) * 10 >= 9 * u32::from(inner.width)
                || u32::from(span_h) * 10 >= 9 * u32::from(inner.height),
            "bbox {span_w}x{span_h} does not fill 90% of either axis of {inner:?}"
        );
        let center_x = f64::from(x0) + f64::from(span_w) / 2.0;
        let center_y = f64::from(y0) + f64::from(span_h) / 2.0;
        assert!(
            (center_x - f64::from(inner.width) / 2.0).abs() <= 1.0,
            "bbox center x {center_x} vs pane center {}",
            f64::from(inner.width) / 2.0
        );
        assert!(
            (center_y - f64::from(inner.height) / 2.0).abs() <= 1.0,
            "bbox center y {center_y} vs pane center {}",
            f64::from(inner.height) / 2.0
        );
    }

    #[test]
    fn off_canvas_rect_is_clipped_not_stuck_to_edge() {
        let inner = Rect::new(0, 0, 40, 10);
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 1.0,
            aspect: 2.0,
        };
        let projection = Projection::new(&fit, inner);
        assert!(projection
            .rect_clipped(WorldRect {
                x: -400,
                y: 0,
                w: 10,
                h: 10,
            })
            .is_none());
    }
}
