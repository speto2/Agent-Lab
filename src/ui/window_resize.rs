use eframe::egui::{self, CursorIcon, Id, LayerId, Order, Pos2, Rect, Stroke, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeEdge {
    N,
    S,
    E,
    W,
    Nw,
    Ne,
    Sw,
    Se,
}

impl ResizeEdge {
    fn has_left(self) -> bool {
        matches!(self, Self::W | Self::Nw | Self::Sw)
    }

    fn has_right(self) -> bool {
        matches!(self, Self::E | Self::Ne | Self::Se)
    }

    fn has_top(self) -> bool {
        matches!(self, Self::N | Self::Nw | Self::Ne)
    }

    fn has_bottom(self) -> bool {
        matches!(self, Self::S | Self::Sw | Self::Se)
    }

    fn cursor(self) -> CursorIcon {
        match self {
            Self::E | Self::W => CursorIcon::ResizeHorizontal,
            Self::N | Self::S => CursorIcon::ResizeVertical,
            Self::Nw | Self::Se => CursorIcon::ResizeNwSe,
            Self::Ne | Self::Sw => CursorIcon::ResizeNeSw,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ActiveDrag {
    edge: ResizeEdge,
    anchor_rect: Rect,
    grab_offset: Vec2,
}

#[derive(Debug, Clone, Copy)]
struct WindowGeom {
    size: Vec2,
    overhead: Vec2,
    active: Option<ActiveDrag>,
    was_down: bool,
}

pub fn fit_default_size(ctx: &egui::Context, desired: [f32; 2], min: [f32; 2]) -> [f32; 2] {
    let avail = ctx.screen_rect().size();
    let max_w = (avail.x - 40.0).max(min[0]);
    let max_h = (avail.y - 72.0).max(min[1]);
    [desired[0].min(max_w), desired[1].min(max_h)]
}

fn hit_test_window_edge(rect: Rect, pos: Pos2) -> Option<ResizeEdge> {
    const OUT: f32 = 5.0;
    const IN: f32 = 3.0;
    const CORNER: f32 = 10.0;

    if !rect.expand(OUT).contains(pos) {
        return None;
    }
    if pos.x >= rect.right() - 12.0 && pos.y >= rect.bottom() - 12.0 {
        return Some(ResizeEdge::Se);
    }
    let on_left = pos.x <= rect.left() + IN;
    let on_right = pos.x >= rect.right() - IN;
    let on_top = pos.y <= rect.top() + IN;
    let on_bottom = pos.y >= rect.bottom() - IN;

    if (on_left || on_top) && pos.x <= rect.left() + CORNER && pos.y <= rect.top() + CORNER {
        return Some(ResizeEdge::Nw);
    }
    if (on_right || on_top) && pos.x >= rect.right() - CORNER && pos.y <= rect.top() + CORNER {
        return Some(ResizeEdge::Ne);
    }
    if (on_left || on_bottom) && pos.x <= rect.left() + CORNER && pos.y >= rect.bottom() - CORNER {
        return Some(ResizeEdge::Sw);
    }
    if (on_right || on_bottom) && pos.x >= rect.right() - CORNER && pos.y >= rect.bottom() - CORNER
    {
        return Some(ResizeEdge::Se);
    }
    if on_left {
        return Some(ResizeEdge::W);
    }
    if on_right {
        return Some(ResizeEdge::E);
    }
    if on_top {
        return Some(ResizeEdge::N);
    }
    if on_bottom {
        return Some(ResizeEdge::S);
    }
    None
}

fn can_hit_window(ctx: &egui::Context, win_id: Id, pos: Pos2) -> bool {
    match ctx.layer_id_at(pos) {
        None => true,
        Some(layer) => layer == LayerId::new(Order::Middle, win_id),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_resizable_window<R>(
    ctx: &egui::Context,
    id: Id,
    title: impl Into<egui::WidgetText>,
    open: &mut bool,
    collapsible: bool,
    default_size: [f32; 2],
    min_size: [f32; 2],
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<egui::InnerResponse<Option<R>>> {
    let key = id.with("__custom_win_geom");
    let min_v = Vec2::new(min_size[0], min_size[1]);
    let mut geom: WindowGeom = ctx.data(|d| d.get_temp(key)).unwrap_or_else(|| {
        let fitted = fit_default_size(ctx, default_size, min_size);
        WindowGeom {
            size: Vec2::new(fitted[0], fitted[1]),
            overhead: Vec2::new(16.0, 44.0),
            active: None,
            was_down: false,
        }
    });

    let (down, pointer_pos) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()),
        )
    });
    let prev_rect = ctx.memory(|m| m.area_rect(id));
    let is_expanded = prev_rect.is_some_and(|r| r.height() >= min_v.y * 0.5);

    if down && !geom.was_down {
        geom.active = None;
        if is_expanded {
            if let (Some(rect), Some(pos)) = (prev_rect, pointer_pos) {
                if can_hit_window(ctx, id, pos) {
                    if let Some(edge) = hit_test_window_edge(rect, pos) {
                        let gx = if edge.has_left() {
                            pos.x - rect.left()
                        } else if edge.has_right() {
                            pos.x - rect.right()
                        } else {
                            0.0
                        };
                        let gy = if edge.has_top() {
                            pos.y - rect.top()
                        } else if edge.has_bottom() {
                            pos.y - rect.bottom()
                        } else {
                            0.0
                        };
                        geom.active = Some(ActiveDrag {
                            edge,
                            anchor_rect: rect,
                            grab_offset: Vec2::new(gx, gy),
                        });
                        ctx.memory_mut(|m| {
                            m.areas_mut().move_to_top(LayerId::new(Order::Middle, id));
                        });
                    }
                }
            }
        }
    } else if !down {
        geom.active = None;
    }
    geom.was_down = down;

    let mut pos_override: Option<Pos2> = None;
    if let Some(drag) = geom.active {
        ctx.set_cursor_icon(drag.edge.cursor());
        if let Some(pos) = pointer_pos {
            let min_outer = min_v + geom.overhead;
            let screen = ctx.screen_rect();
            let mut r = drag.anchor_rect;

            if drag.edge.has_left() {
                let max_left = r.max.x - min_outer.x;
                r.min.x = (pos.x - drag.grab_offset.x).clamp(screen.left(), max_left);
            } else if drag.edge.has_right() {
                let min_right = r.min.x + min_outer.x;
                r.max.x = (pos.x - drag.grab_offset.x).clamp(min_right, screen.right());
            }

            if drag.edge.has_top() {
                let max_top = r.max.y - min_outer.y;
                r.min.y = (pos.y - drag.grab_offset.y).clamp(screen.top(), max_top);
            } else if drag.edge.has_bottom() {
                let min_bottom = r.min.y + min_outer.y;
                r.max.y = (pos.y - drag.grab_offset.y).clamp(min_bottom, screen.bottom());
            }

            geom.size = (r.size() - geom.overhead).max(min_v);
            pos_override = Some(r.min);
        }
    } else if !down && is_expanded {
        if let (Some(rect), Some(pos)) = (prev_rect, pointer_pos) {
            if can_hit_window(ctx, id, pos) {
                if let Some(edge) = hit_test_window_edge(rect, pos) {
                    ctx.set_cursor_icon(edge.cursor());
                }
            }
        }
    }

    let mut win = egui::Window::new(title)
        .id(id)
        .open(open)
        .collapsible(collapsible)
        .resizable(false)
        .movable(geom.active.is_none())
        .fixed_size(geom.size);
    if let Some(p) = pos_override {
        win = win.current_pos(p);
    }

    let resp = win.show(ctx, |ui| {
        let (content_rect, _) = ui.allocate_exact_size(geom.size, egui::Sense::hover());
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child_ui.set_clip_rect(content_rect.intersect(ui.clip_rect()));
        add_contents(&mut child_ui)
    });

    if let Some(ref inner_resp) = resp {
        if inner_resp.inner.is_some() {
            let outer = inner_resp.response.rect;
            let measured_overhead = outer.size() - geom.size;
            if measured_overhead.x.is_finite()
                && measured_overhead.y.is_finite()
                && measured_overhead.x >= 0.0
                && measured_overhead.y >= 0.0
                && geom.active.is_none()
            {
                geom.overhead = measured_overhead;
            }
            let painter = ctx.layer_painter(inner_resp.response.layer_id);
            let col = ctx.style().visuals.window_stroke.color;
            let br = outer.right_bottom();
            for offset in [4.0_f32, 8.0, 12.0] {
                painter.line_segment(
                    [
                        Pos2::new(br.x - offset, br.y - 2.0),
                        Pos2::new(br.x - 2.0, br.y - offset),
                    ],
                    Stroke::new(1.0_f32, col),
                );
            }
        }
    }

    ctx.data_mut(|d| d.insert_temp(key, geom));
    resp
}
