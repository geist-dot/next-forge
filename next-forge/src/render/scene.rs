//! Order, not wall time, is the x axis. Sorted per-lane indices permit LOD without rescanning all events.
use super::Camera;
use std::collections::HashMap;
const COLORS: [[f32; 3]; 5] = [
    [0.07, 0.27, 0.68],
    [0.035, 0.44, 0.48],
    [0.43, 0.22, 0.8],
    [0.9, 0.32, 0.05],
    [0.10, 0.45, 0.27],
];
#[derive(Default)]
pub struct Scene {
    lanes: [Vec<usize>; 5],
    class: Vec<usize>,
    active: HashMap<String, (usize, usize)>,
    spans: Vec<(usize, usize, usize)>,
}
impl Scene {
    pub fn len(&self) -> usize {
        self.class.len()
    }
    pub fn push(&mut self, lane: usize, key: &str, start: bool) {
        let n = self.len();
        self.lanes[lane].push(n);
        self.class.push(lane);
        if !key.is_empty() {
            if start {
                self.active.insert(key.to_string(), (n, lane));
            } else if let Some((s, k)) = self.active.remove(key) {
                self.spans.push((s, n, k));
            }
        }
    }
    pub fn nearest(&self, c: Camera, f: f64, lane: usize) -> Option<usize> {
        let t = (c.begin + c.fraction * f) * self.len() as f64 - 0.5;
        let indices = self.lanes.get(lane)?;
        let i = indices.partition_point(|&k| (k as f64) < t);
        let j = [indices.get(i), indices.get(i.wrapping_sub(1))]
            .into_iter()
            .flatten()
            .copied()
            .min_by_key(|k| (((*k as f64) - t).abs() * 1000.) as u64)?;
        (((j as f64) - t).abs() <= (self.len() as f64 * c.fraction * 0.034).max(0.55)).then_some(j)
    }
    pub fn build(
        &self,
        c: Camera,
        width: f32,
        height: f32,
        selected: Option<usize>,
    ) -> Vec<[f32; 12]> {
        let mut out = Vec::with_capacity((width as usize) * 2 + 10);
        let mut rect = |x: f32, y: f32, w: f32, h: f32, r: f32, color: [f32; 3], a: f32| {
            out.push([
                x, y, w, h, color[0], color[1], color[2], a, width, height, r, 0.,
            ]);
        };
        let n = self.len().max(1) as f64;
        let span = n * c.fraction;
        let step = width as f64 / span;
        let x = |i: usize| ((i as f64 + 0.5 - n * c.begin) * step) as f32;
        let y = |k: usize| (k as f32 + 0.5) * height / 5.;
        for (k, color) in COLORS.iter().enumerate() {
            rect(0., y(k) - 0.5, width, 1., 0., *color, 0.20);
        }
        let grid = (span / 12.).max(1.).log2().ceil().exp2() as usize;
        let lo = (n * c.begin) as usize;
        let hi = ((n * c.begin + span).ceil() as usize).min(self.len());
        for i in ((lo / grid) * grid..hi).step_by(grid) {
            rect(x(i), 0., 1., height, 0., [0.28, 0.4, 0.55], 0.13);
        }
        if step > 3. {
            for &(a, b, l) in self
                .spans
                .iter()
                .skip(self.spans.partition_point(|t| t.1 < lo))
                .take_while(|t| t.1 < hi)
            {
                let x0 = x(a).max(0.);
                rect(x0, y(l) - 3., x(b) - x0, 6., 2., COLORS[l], 0.4);
            }
            for (i, &l) in self.class.iter().enumerate().take(hi).skip(lo) {
                let size = (step as f32 * 0.64).clamp(3., 12.);
                rect(
                    x(i) - size / 2.,
                    y(l) - 6.,
                    size,
                    12.,
                    size.min(7.) / 2.,
                    COLORS[l],
                    0.92,
                );
            }
        } else {
            let bins = (width / 3.).ceil().max(1.) as usize;
            for (l, indices) in self.lanes.iter().enumerate() {
                let mut j = indices.partition_point(|k| *k < lo);
                for col in 0..bins {
                    let end = lo + ((hi - lo) * (col + 1)) / bins;
                    let last = indices.partition_point(|k| *k < end);
                    if last > j {
                        let h = (5. + ((last - j) as f32).log2() * 2.4).min(height / 5. - 2.);
                        rect(col as f32 * 3., y(l) - h / 2., 2.5, h, 0.4, COLORS[l], 0.88);
                    }
                    j = last
                }
            }
        }
        if let Some(i) = selected.filter(|&i| i >= lo && i < hi) {
            let l = self.class[i];
            rect(x(i) - 1., 0., 2., height, 0., COLORS[l], 0.45);
            rect(x(i) - 9., y(l) - 9., 18., 18., 9., COLORS[l], 1.);
            rect(x(i) - 4., y(l) - 4., 8., 8., 4., [1.; 3], 1.);
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lod_and_pick() {
        let mut s = Scene::default();
        for i in 0..1_000_000 {
            s.push(i % 5, "", false)
        }
        let start = std::time::Instant::now();
        let mut count = 0;
        for _ in 0..100 {
            count = std::hint::black_box(s.build(Camera::fit(), 1440., 160., None)).len();
        }
        println!(
            "1M events, 100 CPU batches: {:?}, instances: {count}",
            start.elapsed()
        );
        assert!(count < 2500);
        let c = Camera {
            begin: 0.45,
            fraction: 0.00001,
        };
        assert_eq!(s.nearest(c, 0.15, 1), Some(450001));
        assert!(s.build(c, 1200., 160., None).len() < 35)
    }
}
