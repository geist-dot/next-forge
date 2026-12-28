//! One coalescing snapshot reader per view. Keep full stream integrity checks
//! and decompression off Iced's input/render thread. Superseded work is ignored.
use super::*;
use std::sync::{Arc, Mutex, mpsc};
struct Request {
    generation: u64,
    query: Value,
}
pub(super) struct Reader {
    generation: u64,
    next: Arc<Mutex<Option<Request>>>,
    wake: mpsc::SyncSender<()>,
    reply: mpsc::Receiver<(u64, Value)>,
}
impl Default for Reader {
    fn default() -> Self {
        let next: Arc<Mutex<Option<Request>>> = Arc::new(Mutex::new(None));
        let pending = next.clone();
        let (wake, rx) = mpsc::sync_channel(1);
        let (tx, reply) = mpsc::channel();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let Some(req) = pending.lock().unwrap().take() else {
                    continue;
                };
                let q = req.query;
                let v = call(&q).unwrap_or_else(
                    |e| json!({"id":q["id"],"rev":q["rev"],"readError":e.to_string()}),
                );
                if tx.send((req.generation, v)).is_err() {
                    return;
                }
            }
        });
        Self {
            generation: 0,
            next,
            wake,
            reply,
        }
    }
}
impl Reader {
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        *self.next.lock().unwrap() = None;
    }
    pub fn request(&self, id: &str, rev: u64) {
        self.enqueue(json!({"cmd":"calls","id":id,"rev":rev}));
    }
    pub fn request_board(&self) {
        self.enqueue(json!({"cmd":"board"}));
    }
    pub fn request_state(&self) {
        self.enqueue(json!({"cmd":"state"}));
    }
    fn enqueue(&self, query: Value) {
        *self.next.lock().unwrap() = Some(Request {
            generation: self.generation,
            query,
        });
        let _ = self.wake.try_send(());
    }
    pub fn poll(&self) -> Option<Value> {
        self.reply
            .try_iter()
            .filter(|(g, _)| *g == self.generation)
            .map(|(_, v)| v)
            .last()
    }
}
