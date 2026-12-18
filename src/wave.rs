use eframe::egui::{self, Align2, Color32, FontId, Pos2, Stroke};
use std::collections::VecDeque;

pub struct History {
    bytes: VecDeque<u8>,
    pub end: u64,
    capacity: usize,
}

impl History {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0);
        Self {
            bytes: VecDeque::new(),
            end: 0,
            capacity,
        }
    }
    pub fn start(&self) -> u64 {
        self.end - self.bytes.len() as u64
    }
    pub fn add(&mut self, data: &[u8]) {
        for &b in data {
            if self.bytes.len() == self.capacity {
                self.bytes.pop_front();
            }
            self.bytes.push_back(b);
            self.end += 1;
        }
    }
    pub fn page(&self, first: u64, count: usize) -> Vec<u8> {
        self.bytes
            .iter()
            .skip((first.clamp(self.start(), self.end) - self.start()) as usize)
            .take(count)
            .copied()
            .collect()
    }
}

pub struct Wave {
    pub history: History,
    first: u64,
    live: bool,
    signed: bool,
}

impl Default for Wave {
    fn default() -> Self {
        Self {
            history: History::new(100_000),
            first: 0,
            live: true,
            signed: false,
        }
    }
}

impl Wave {
    pub fn clear(&mut self) {
        self.history = History::new(100_000);
        self.first = 0;
    }
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let latest = self
            .history
            .end
            .saturating_sub(500)
            .max(self.history.start());
        ui.horizontal_wrapped(|ui| {
            if ui.button("上一頁").clicked() {
                self.live = false;
                self.first = self.first.saturating_sub(500);
            }
            if ui.button("下一頁").clicked() {
                self.live = false;
                self.first = self.first.saturating_add(500);
            }
            if ui.button("最新 500 筆").clicked() {
                self.first = latest;
            }
            ui.checkbox(&mut self.live, "即時更新");
            ui.checkbox(&mut self.signed, "有號數值");
        });
        if self.live {
            self.first = latest;
        }
        self.first = self.first.clamp(self.history.start(), latest);
        let bytes = self.history.page(self.first, 500);
        if bytes.is_empty() {
            ui.label("等待接收資料");
        } else {
            ui.label(format!(
                "樣本 {}–{}／{}",
                self.first + 1,
                self.first + bytes.len() as u64,
                self.history.end
            ));
        }
        let (response, painter) = ui.allocate_painter(
            ui.available_size().max(egui::vec2(100.0, 100.0)),
            egui::Sense::hover(),
        );
        let mut rect = response.rect.shrink2(egui::vec2(16.0, 22.0));
        rect.min.x += 38.0;
        let grid = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        let color = ui.visuals().text_color();
        for i in 0..=4 {
            let y = rect.top() + rect.height() * i as f32 / 4.0;
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                grid,
            );
            let value = (if self.signed { 127 } else { 255 }) - (i * 255 + 2) / 4;
            painter.text(
                Pos2::new(rect.left() - 8.0, y),
                Align2::RIGHT_CENTER,
                value.to_string(),
                FontId::monospace(13.0),
                color,
            );
        }
        for i in 0..=5 {
            let x = rect.left() + rect.width() * i as f32 / 5.0;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                grid,
            );
        }
        let points: Vec<Pos2> = bytes
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let value = if self.signed {
                    (*b as i8 as i32 + 128) as f32
                } else {
                    *b as f32
                };
                Pos2::new(
                    rect.left()
                        + rect.width() * i as f32 / bytes.len().saturating_sub(1).max(1) as f32,
                    rect.bottom() - rect.height() * value / 255.0,
                )
            })
            .collect();
        let stroke = Stroke::new(1.7, Color32::from_rgb(50, 165, 230));
        if points.len() == 1 {
            painter.circle_filled(points[0], 3.0, stroke.color);
        } else if !points.is_empty() {
            painter.add(egui::Shape::line(points, stroke));
        }
        if !bytes.is_empty() {
            painter.text(
                rect.left_bottom() + egui::vec2(0.0, 6.0),
                Align2::LEFT_TOP,
                (self.first + 1).to_string(),
                FontId::monospace(13.0),
                color,
            );
            painter.text(
                rect.right_bottom() + egui::vec2(0.0, 6.0),
                Align2::RIGHT_TOP,
                (self.first + bytes.len() as u64).to_string(),
                FontId::monospace(13.0),
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wraps_and_pages_without_reordering() {
        let mut h = History::new(4);
        h.add(&[0, 1, 2]);
        h.add(&[3, 4, 255]);
        assert_eq!(h.start(), 2);
        assert_eq!(h.page(0, 4), [2, 3, 4, 255]);
        assert_eq!(h.page(4, 500), [4, 255]);
        assert!(h.page(999, 500).is_empty());
    }
}
