//! The app mark redrawn for small icon sizes. Scaled down from the 1024-pixel
//! artwork its strokes fall between pixels and blur; here the terminal prompt
//! and the serial square wave are placed on the pixel grid of the target size.
use image::{Rgba, RgbaImage};

const TILE: [f32; 3] = [2.0, 8.0, 40.0];
const PROMPT: [f32; 3] = [0.0, 248.0, 255.0];
const WAVE: [f32; 3] = [255.0, 127.0, 0.0];
/// Samples per pixel edge used for anti-aliasing.
const SAMPLES: u32 = 8;

fn distance(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let along = ((point.0 - from.0) * dx + (point.1 - from.1) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    (point.0 - from.0 - along * dx).hypot(point.1 - from.1 - along * dy)
}

/// The icon at `size` pixels (intended for 16 to 24).
pub fn small(size: u32) -> RgbaImage {
    let n = size as f32;
    let grid = |fraction: f32| (n * fraction).round();
    // Square wave: whole-pixel strokes, so every edge is sharp.
    let stroke = (n / 16.0).floor().max(1.0);
    let (left, right) = (grid(6.0 / 16.0), n - grid(1.0 / 16.0).max(1.0));
    let (top, base) = (grid(6.0 / 16.0), grid(10.0 / 16.0));
    let pulse = ((right - left - stroke - 2.0) / 3.0).floor().max(1.0);
    let lead = ((right - left - stroke - 3.0 * pulse) / 2.0).floor();
    let rise = left + lead;
    // (x, y, width, height) of each stroke, left to right.
    let mut bars = vec![(left, base, lead + stroke, stroke)];
    for step in 0..4 {
        let x = rise + step as f32 * pulse;
        bars.push((x, top, stroke, base - top + stroke));
        let y = if step % 2 == 0 { top } else { base };
        let width = if step == 3 { right - x } else { pulse + stroke };
        bars.push((x, y, width, stroke));
    }
    // Prompt: a ">" whose tip stops just before the wave.
    let (tip, half, middle) = (left - 0.5, n * 0.22, n / 2.0);
    let arms = [
        ((tip - half, middle - half), (tip, middle)),
        ((tip - half, middle + half), (tip, middle)),
    ];
    let (thickness, radius) = (n * 0.11, n * 0.19);
    let sample = |x: f32, y: f32| -> Option<[f32; 3]> {
        // Rounded tile: outside its corners the icon is transparent.
        let corner = |v: f32| v.clamp(radius, n - radius);
        if (x - corner(x)).hypot(y - corner(y)) > radius {
            return None;
        }
        if bars
            .iter()
            .any(|(bx, by, w, h)| x >= *bx && x < bx + w && y >= *by && y < by + h)
        {
            return Some(WAVE);
        }
        if arms
            .iter()
            .any(|(from, to)| distance((x, y), *from, *to) <= thickness / 2.0)
        {
            return Some(PROMPT);
        }
        Some(TILE)
    };
    RgbaImage::from_fn(size, size, |px, py| {
        let (mut sum, mut covered) = ([0.0f32; 3], 0.0f32);
        for sy in 0..SAMPLES {
            for sx in 0..SAMPLES {
                let at =
                    |pixel: u32, part: u32| pixel as f32 + (part as f32 + 0.5) / SAMPLES as f32;
                if let Some(color) = sample(at(px, sx), at(py, sy)) {
                    for (total, channel) in sum.iter_mut().zip(color) {
                        *total += channel;
                    }
                    covered += 1.0;
                }
            }
        }
        if covered == 0.0 {
            return Rgba([0, 0, 0, 0]);
        }
        let alpha = covered / (SAMPLES * SAMPLES) as f32 * 255.0;
        let channel = |total: f32| (total / covered).round() as u8;
        Rgba([
            channel(sum[0]),
            channel(sum[1]),
            channel(sum[2]),
            alpha.round() as u8,
        ])
    })
}
