//! Per-work, fixed size, multi-reader live state. Subscribers own only a cursor.
//! A slow reader receives a precise gap; no publisher waits for consumer I/O.
use std::sync::{Arc, Mutex};

#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Progress,
    Request,
    Plan,
    Advice,
    Decision,
    Gate,
    Tool,
    Ack,
    Output,
    Verified,
    Released,
    Failure,
}

/// A renderer can fetch details by reference, without copying the underlying bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cue {
    pub kind: Kind,
    pub revision: u64,
    pub tick: u64,
    pub reference: u64,
    pub value: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub seq: u64,
    pub cue: Cue,
}
struct Ring {
    end: u64,
    slots: Box<[Sample]>,
}
pub struct Publisher(Arc<Mutex<Ring>>);
#[derive(Clone)]
pub struct View(Arc<Mutex<Ring>>);
pub struct Reader {
    view: View,
    after: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Batch {
    pub count: usize,
    pub skipped: u64,
    pub pending: u64,
}

pub fn channel(capacity: usize) -> (Publisher, View) {
    assert!((1..=65536).contains(&capacity));
    let ring = Arc::new(Mutex::new(Ring {
        end: 0,
        slots: vec![Sample::default(); capacity].into_boxed_slice(),
    }));
    (Publisher(ring.clone()), View(ring))
}
impl Publisher {
    pub fn emit(&self, cue: Cue) -> u64 {
        let mut r = self.0.lock().unwrap();
        let i = r.end as usize % r.slots.len();
        r.end = r.end.checked_add(1).expect("sequence overflow");
        let seq = r.end;
        r.slots[i] = Sample { seq, cue };
        seq
    }
}
impl View {
    pub fn subscribe(&self) -> Reader {
        Reader {
            view: self.clone(),
            after: 0,
        }
    }
    pub fn latest(&self) -> Option<Sample> {
        let r = self.0.lock().unwrap();
        if r.end == 0 {
            None
        } else {
            Some(r.slots[(r.end - 1) as usize % r.slots.len()])
        }
    }
}
impl Reader {
    pub fn poll(&mut self, out: &mut [Sample]) -> Batch {
        let r = self.view.0.lock().unwrap();
        let n = r.slots.len();
        let floor = r.end.saturating_sub(n as u64);
        let skipped = floor.saturating_sub(self.after);
        self.after += skipped;
        // A renderer may ask for a full history. Hold the publication lock for at most 64 samples.
        let count = out.len().min(64).min((r.end - self.after) as usize);
        let index = self.after as usize % n;
        let first = (n - index).min(count);
        out[..first].copy_from_slice(&r.slots[index..index + first]);
        out[first..count].copy_from_slice(&r.slots[..count - first]);
        self.after += count as u64;
        Batch {
            count,
            skipped,
            pending: r.end - self.after,
        }
    }
}
/// Stable layout for an optional GPU instance buffer. Time is relative to the viewport.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Instance {
    pub x: f32,
    pub lane: u32,
    pub kind: u32,
    pub pick: u32,
}
pub fn project(
    samples: &[Sample],
    lane: u32,
    origin: u64,
    span: u64,
    output: &mut [Instance],
) -> usize {
    if span == 0 {
        return 0;
    }
    let mut used = 0;
    for (index, s) in samples.iter().enumerate() {
        if used >= output.len() {
            break;
        }
        let Some(delta) = s.cue.tick.checked_sub(origin) else {
            continue;
        };
        if delta > span {
            continue;
        }
        output[used] = Instance {
            x: (delta as f64 / span as f64) as f32,
            lane,
            kind: s.cue.kind as u32,
            pick: index as u32,
        };
        used += 1;
    }
    used
}
