use eframe::egui::{self, Id, Pos2, Rect};

#[derive(Debug, Clone, Copy, Default)]
struct ResizeAnchorState {
    anchor_right: Option<f32>,
    anchor_bottom: Option<f32>,
    pending_pos: Option<Pos2>,
    was_down: bool,
}

pub fn fit_default_size(ctx: &egui::Context, desired: [f32; 2], min: [f32; 2]) -> [f32; 2] {
    let avail = ctx.screen_rect().size();
    let max_w = (avail.x - 40.0).max(min[0]);
    let max_h = (avail.y - 72.0).max(min[1]);
    [desired[0].min(max_w), desired[1].min(max_h)]
}

pub fn anchor_window<'a>(
    ctx: &egui::Context,
    win_id: Id,
    window: egui::Window<'a>,
) -> egui::Window<'a> {
    if let Some(pos) = begin_anchored_resize(ctx, win_id) {
        window.current_pos(pos)
    } else {
        window
    }
}

fn begin_anchored_resize(ctx: &egui::Context, win_id: Id) -> Option<Pos2> {
    let key = win_id.with("__resize_anchor");
    let mut state: ResizeAnchorState = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    let (down, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));

    if down && !state.was_down {
        state.anchor_right = None;
        state.anchor_bottom = None;
        state.pending_pos = None;
        if let (Some(p), Some(rect)) = (pos, ctx.memory(|m| m.area_rect(win_id))) {
            let side = ctx.style().interaction.resize_grab_radius_side.max(6.0);
            let corner = ctx.style().interaction.resize_grab_radius_corner.max(10.0);
            let in_y = p.y >= rect.top() - corner && p.y <= rect.bottom() + corner;
            let in_x = p.x >= rect.left() - corner && p.x <= rect.right() + corner;
            let near_nw = (p.x - rect.left()).abs() <= corner && (p.y - rect.top()).abs() <= corner;
            let near_sw =
                (p.x - rect.left()).abs() <= corner && (p.y - rect.bottom()).abs() <= corner;
            let near_ne =
                (p.x - rect.right()).abs() <= corner && (p.y - rect.top()).abs() <= corner;
            let near_left = (in_y && (p.x - rect.left()).abs() <= side) || near_nw || near_sw;
            let near_top = (in_x && (p.y - rect.top()).abs() <= side) || near_nw || near_ne;
            if near_left {
                state.anchor_right = Some(rect.right());
            }
            if near_top {
                state.anchor_bottom = Some(rect.bottom());
            }
        }
    }

    let apply_pos = state.pending_pos.take();
    if !down && !state.was_down {
        state.anchor_right = None;
        state.anchor_bottom = None;
    }
    state.was_down = down;
    ctx.data_mut(|d| d.insert_temp(key, state));
    apply_pos
}

pub fn end_anchored_resize(ctx: &egui::Context, win_id: Id, rendered_rect: Option<Rect>) {
    let key = win_id.with("__resize_anchor");
    let mut state: ResizeAnchorState = ctx.data(|d| d.get_temp(key)).unwrap_or_default();
    if state.anchor_right.is_none() && state.anchor_bottom.is_none() {
        return;
    }
    let Some(rect) = rendered_rect.or_else(|| ctx.memory(|m| m.area_rect(win_id))) else {
        return;
    };
    let mut new_pos = rect.min;
    let mut changed = false;
    if let Some(anchor_r) = state.anchor_right {
        if (rect.right() - anchor_r).abs() > 0.5 {
            new_pos.x = anchor_r - rect.width();
            changed = true;
        }
    }
    if let Some(anchor_b) = state.anchor_bottom {
        if (rect.bottom() - anchor_b).abs() > 0.5 {
            new_pos.y = anchor_b - rect.height();
            changed = true;
        }
    }
    if changed {
        state.pending_pos = Some(new_pos);
        ctx.data_mut(|d| d.insert_temp(key, state));
        ctx.request_repaint();
    }
}
