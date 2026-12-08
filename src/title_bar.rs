use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, ResizeDirection, ViewportCommand};

#[derive(Clone, Copy)]
enum Action {
    Minimize,
    ToggleMaximize,
    Close,
}

pub const CONTROLS_WIDTH: f32 = 108.0;
pub fn resize(ctx: &egui::Context) {
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    if !maximized {
        let edge = ctx
            .input(|input| input.pointer.hover_pos())
            .and_then(|point| resize_edge(ctx.content_rect(), point));
        if let Some((direction, cursor)) = edge {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|input| input.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
        }
    }
}

pub fn drag_area(ui: &egui::Ui, rect: Rect) {
    let drag = ui.interact(rect, ui.id().with("drag"), egui::Sense::click_and_drag());
    let ctx = ui.ctx();
    if drag.double_clicked() {
        let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if drag.drag_started() {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

pub fn controls(ui: &egui::Ui, rect: Rect) {
    let ctx = ui.ctx();
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    let width = rect.width() / 3.0;
    for (index, action) in [Action::Minimize, Action::ToggleMaximize, Action::Close]
        .into_iter()
        .enumerate()
    {
        let min = egui::pos2(rect.left() + index as f32 * width, rect.top());
        let hit = Rect::from_min_size(min, egui::vec2(width, rect.height()));
        let response = ui.interact(hit, ui.id().with(index), egui::Sense::click());
        let label = match action {
            Action::Minimize => "Réduire",
            Action::ToggleMaximize if maximized => "Restaurer",
            Action::ToggleMaximize => "Agrandir",
            Action::Close => "Fermer",
        };
        let painter = ui.painter_at(hit);
        if response.hovered() {
            painter.rect_filled(
                hit,
                0,
                Color32::from_gray(if matches!(action, Action::Close) {
                    75
                } else {
                    48
                }),
            );
        }
        let center = hit.center();
        let stroke = egui::Stroke::new(1.15_f32, ui.visuals().text_color());
        let line = |x, y, a, b| {
            painter.line_segment(
                [center + egui::vec2(x, y), center + egui::vec2(a, b)],
                stroke,
            )
        };
        let square = |x, y| {
            painter.rect_stroke(
                Rect::from_min_size(center + egui::vec2(x, y), egui::vec2(9.0, 9.0)),
                1,
                stroke,
                egui::StrokeKind::Inside,
            )
        };
        match action {
            Action::Minimize => {
                line(-5.0, 2.0, 5.0, 2.0);
            }
            Action::ToggleMaximize if maximized => {
                line(-2.0, -6.0, 6.0, -6.0);
                line(6.0, -6.0, 6.0, 2.0);
                square(-5.0, -3.0);
            }
            Action::ToggleMaximize => {
                square(-4.5, -4.5);
            }
            Action::Close => {
                line(-4.5, -4.5, 4.5, 4.5);
                line(4.5, -4.5, -4.5, 4.5);
            }
        }
        if response.on_hover_text(label).clicked() {
            ctx.send_viewport_cmd(match action {
                Action::Minimize => ViewportCommand::Minimized(true),
                Action::ToggleMaximize => ViewportCommand::Maximized(!maximized),
                Action::Close => ViewportCommand::Close,
            });
        }
    }
}

fn resize_edge(rect: Rect, point: Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    use ResizeDirection::*;
    if !rect.contains(point) {
        return None;
    }
    let left = point.x - rect.left() < 5.0;
    let right = rect.right() - point.x < 5.0;
    let top = point.y - rect.top() < 5.0;
    let bottom = rect.bottom() - point.y < 5.0;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some((NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((South, CursorIcon::ResizeVertical)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resize_regions_include_corners_and_exclude_caption_center() {
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0));
        assert!(matches!(
            resize_edge(rect, egui::pos2(2.0, 2.0)),
            Some((ResizeDirection::NorthWest, _))
        ));
        assert!(matches!(
            resize_edge(rect, egui::pos2(98.0, 98.0)),
            Some((ResizeDirection::SouthEast, _))
        ));
        assert!(resize_edge(rect, egui::pos2(40.0, 18.0)).is_none());
    }
}
