//! Bounded per-host timing counters. No payload, work title or project path enters this view.
use crate::*;
use std::{
    sync::{LazyLock, Mutex},
    time::Instant,
};
const CEILING: usize = 10_000;
struct Counters {
    hist: Vec<u64>,
    samples: u64,
    peak: u64,
    peak_at: i64,
    slow: u64,
    last_slow: i64,
    window: u64,
}
impl Counters {
    fn add(&mut self, ms: u64) {
        self.samples += 1;
        self.hist[ms.min(CEILING as u64) as usize] += 1;
        if ms > self.peak {
            self.peak = ms;
            self.peak_at = now();
        }
        if ms > 1000 {
            self.slow += 1;
            self.last_slow = now();
        }
        self.window = self.window.max(ms);
    }
    fn quantile(&self, p: u64) -> usize {
        let n = (self.samples * p).div_ceil(100);
        let mut total = 0;
        for (i, count) in self.hist.iter().enumerate() {
            total += count;
            if total >= n {
                return i;
            }
        }
        CEILING
    }
    fn snapshot(&mut self) -> Value {
        let recent = std::mem::take(&mut self.window);
        json!({"count":self.samples,"p95":self.quantile(95),"p99":self.quantile(99),
            "max":self.peak,"peakAt":self.peak_at,"over1s":self.slow,"lastSlow":self.last_slow,"windowMax":recent})
    }
}
pub struct Timer(LazyLock<Mutex<Counters>>);
impl Timer {
    const fn new() -> Self {
        Self(LazyLock::new(|| {
            Mutex::new(Counters {
                hist: vec![0; CEILING + 1],
                samples: 0,
                peak: 0,
                peak_at: 0,
                slow: 0,
                last_slow: 0,
                window: 0,
            })
        }))
    }
    pub fn finish(&self, start: Instant) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add(start.elapsed().as_millis() as u64);
    }
    fn snapshot(&self) -> Value {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).snapshot()
    }
}
pub static INGRESS: Timer = Timer::new();
pub static QUEUE: Timer = Timer::new();
pub static LOCK: Timer = Timer::new();
pub static INSERT: Timer = Timer::new();
pub static COMMIT: Timer = Timer::new();

pub fn snapshot() -> Value {
    json!({"unit":"ms","quantileCeiling":CEILING,"ingress":INGRESS.snapshot(),"queue":QUEUE.snapshot(),"lock":LOCK.snapshot(),
        "insert":INSERT.snapshot(),"commit":COMMIT.snapshot()})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tails_are_counted_and_window_is_independent() {
        let timer = Timer::new();
        {
            let mut c = timer.0.lock().unwrap();
            for i in 1..100 {
                c.add(i);
            }
            c.add(12345);
        }
        let a = timer.snapshot();
        assert_eq!(a["count"], 100);
        assert_eq!(a["p95"], 95);
        assert_eq!(a["p99"], 99);
        assert_eq!(a["max"], 12345);
        assert_eq!(a["over1s"], 1);
        assert_eq!(a["windowMax"], 12345);
        let b = timer.snapshot();
        assert_eq!(b["windowMax"], 0);
        assert_eq!(b["max"], 12345);
    }
}
