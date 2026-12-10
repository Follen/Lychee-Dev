use crate::UiSize;
use crate::layout::{anchor_position, apply_scroll_offsets, compute_frame_rect};
use crate::widget::{AnchorPoint, Frame, LineAnchor, WidgetRegistry};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineGeometry {
    start: [f32; 2],
    end: [f32; 2],
    thickness: f32,
}

impl LineGeometry {
    pub(super) fn read(frame: &Frame) -> Option<Self> {
        let start = frame.line_start.as_ref()?;
        let end = frame.line_end.as_ref()?;
        Some(Self {
            start: [start.x_offset, start.y_offset],
            end: [end.x_offset, end.y_offset],
            thickness: frame.line_thickness,
        })
    }

    pub(super) fn write(self, frame: &mut Frame) {
        if let (Some(start), Some(end)) = (&mut frame.line_start, &mut frame.line_end) {
            [start.x_offset, start.y_offset] = self.start;
            [end.x_offset, end.y_offset] = self.end;
            frame.line_thickness = self.thickness;
        }
    }

    pub(super) fn translate(&mut self, [dx, dy]: [f32; 2]) {
        for point in [&mut self.start, &mut self.end] {
            point[0] += dx;
            point[1] += dy;
        }
    }

    pub(super) fn scale(
        &mut self,
        widgets: &WidgetRegistry,
        viewport: UiSize,
        frame: &Frame,
        [length, thickness]: [f32; 2],
        origin: &str,
        offset: [f64; 2],
    ) {
        self.thickness *= thickness.abs();
        if length == 1. {
            return;
        }
        let position = |anchor: &LineAnchor, [dx, dy]: [f32; 2]| {
            let id = anchor.target_id?;
            let rect = compute_frame_rect(widgets, id, viewport.width, viewport.height);
            let rect = apply_scroll_offsets(widgets, id, rect);
            let (x, y) = anchor_position(anchor.point, rect.x, rect.y, rect.width, rect.height);
            Some([x + dx, y - dy])
        };
        let Some([x1, y1]) = frame
            .line_start
            .as_ref()
            .and_then(|a| position(a, self.start))
        else {
            return;
        };
        let Some([x2, y2]) = frame.line_end.as_ref().and_then(|a| position(a, self.end)) else {
            return;
        };
        let (px, py) = anchor_position(
            AnchorPoint::from_str(origin).unwrap_or_default(),
            x1.min(x2),
            y1.min(y2),
            (x1 - x2).abs(),
            (y1 - y2).abs(),
        );
        let pivot = [px + offset[0] as f32, py - offset[1] as f32];
        for (point, x, y) in [(&mut self.start, x1, y1), (&mut self.end, x2, y2)] {
            point[0] += (x - pivot[0]) * (length - 1.);
            point[1] -= (y - pivot[1]) * (length - 1.);
        }
    }
}
