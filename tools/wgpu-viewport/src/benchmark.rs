use web_time::Instant;

use ibis_wgpu_viewport::scene::View;

// web-time uses performance.now() in the browser and std::time on native.
#[allow(clippy::disallowed_methods)]
pub fn now() -> Instant {
    Instant::now()
}

const WARMUP: usize = 30;
const SAMPLES: usize = 120;

pub struct Benchmark {
    frame: usize,
    previous: Option<Instant>,
    interval_ms: Vec<f64>,
    draw_ms: Vec<f64>,
}

impl Default for Benchmark {
    fn default() -> Self {
        Self {
            frame: 0,
            previous: None,
            interval_ms: Vec::with_capacity(SAMPLES),
            draw_ms: Vec::with_capacity(SAMPLES),
        }
    }
}

impl Benchmark {
    pub fn advance(&self, view: &mut View) {
        view.orbit(5.0, 0.0);
        view.section =
            (self.frame >= WARMUP + SAMPLES / 2).then(|| (self.frame as f32 * 0.1).sin() * 0.5);
    }

    pub fn presented(&mut self, started: Instant) -> Option<String> {
        if self.frame >= WARMUP {
            let previous = self.previous.expect("warmup includes presented frames");
            self.interval_ms
                .push((started - previous).as_secs_f64() * 1000.0);
            self.draw_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        self.previous = Some(started);
        self.frame += 1;
        if self.draw_ms.len() != SAMPLES {
            return None;
        }
        let (frame_p50, frame_p95) = percentiles(&mut self.interval_ms);
        let (draw_p50, draw_p95) = percentiles(&mut self.draw_ms);
        Some(format!(
            "frame interval p50/p95 {frame_p50:.2}/{frame_p95:.2} ms | draw call wall time p50/p95 {draw_p50:.2}/{draw_p95:.2} ms ({SAMPLES} frames)"
        ))
    }
}

fn percentiles(samples: &mut [f64]) -> (f64, f64) {
    samples.sort_by(f64::total_cmp);
    (
        samples[(samples.len() * 50).div_ceil(100) - 1],
        samples[(samples.len() * 95).div_ceil(100) - 1],
    )
}
