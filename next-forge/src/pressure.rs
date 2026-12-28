//! Account the bytes actually held by IPC and delivery queues independently.
//! Keeping separate budgets avoids a reader waiting on space held by its own writer.
use crate::*;
use std::{
    os::windows::ffi::OsStrExt,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
#[derive(Default)]
struct Stats {
    used: usize,
    peak: usize,
    waited: u64,
    first: u64,
    next: u64,
}
pub struct Budget {
    limit: usize,
    stats: Mutex<Stats>,
    wake: Condvar,
}
pub struct Lease<'a> {
    pool: &'a Budget,
    bytes: usize,
}
impl Budget {
    const fn new(limit: usize) -> Self {
        Self {
            limit,
            stats: Mutex::new(Stats {
                used: 0,
                peak: 0,
                waited: 0,
                first: 0,
                next: 0,
            }),
            wake: Condvar::new(),
        }
    }
    pub fn claim(&self, bytes: usize) -> Result<Lease<'_>> {
        ensure!(bytes <= self.limit, "单条记录超过队列字节上限");
        let mut s = self.stats.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = s.next;
        s.next += 1;
        if ticket != s.first || bytes > self.limit - s.used {
            s.waited += 1;
            while ticket != s.first || bytes > self.limit - s.used {
                s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        }
        s.first += 1;
        s.used += bytes;
        s.peak = s.peak.max(s.used);
        if s.next != s.first {
            self.wake.notify_all();
        }
        Ok(Lease { pool: self, bytes })
    }
    fn sample(&self) -> Value {
        let s = self.stats.lock().unwrap_or_else(|e| e.into_inner());
        json!({"used":s.used,"peak":s.peak,"waited":s.waited,"limit":self.limit})
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut s = self.pool.stats.lock().unwrap_or_else(|e| e.into_inner());
        s.used -= self.bytes;
        if s.first != s.next {
            self.pool.wake.notify_all();
        }
    }
}
pub static INPUT: Budget = Budget::new(64 << 20);
pub static OUTPUT: Budget = Budget::new(32 << 20);
pub fn free(dir: &std::path::Path) -> Option<u64> {
    let mut drive = dir.as_os_str().encode_wide().collect::<Vec<_>>();
    drive.push(0);
    let mut free = 0;
    // SAFETY: a live null-terminated path and a valid out parameter.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            drive.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}
pub fn latest() -> Value {
    let Ok(bytes) = fs::read(root().join("host-health.json")) else {
        return Value::Null;
    };
    let Ok(mut health) = serde_json::from_slice::<Value>(&bytes) else {
        return Value::Null;
    };
    if !health.is_object() {
        return Value::Null;
    }
    let age = now().saturating_sub(health["sampled"].as_i64().unwrap_or(0));
    health["fresh"] = json!((0..=4000).contains(&age));
    health
}
pub struct Watch {
    next: Instant,
    threshold: u64,
    warned: std::collections::HashSet<(String, u64, String)>,
    run: String,
}
impl Watch {
    pub fn new() -> Self {
        let threshold = env::var("NEXT_FORGE_WARN_MIB")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| (1..=16777216).contains(n))
            .unwrap_or(1024)
            << 20;
        Self {
            next: Instant::now(),
            threshold,
            warned: Default::default(),
            run: id(),
        }
    }
    pub fn tick(&mut self, jobs: usize) {
        if Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + Duration::from_secs(1);
        let space = free(&root());
        let low = space.map(|n| n < self.threshold);
        let v = json!({"sampled":now(),"run":self.run,"jobs":jobs,"free":space,"warningThreshold":self.threshold,"low":low,
            "inbound":INPUT.sample(),"delivery":OUTPUT.sample(),"timing":timing::snapshot(),"wal":delivery_stream::wal_metrics()});
        let file = root().join(format!(".health-{}", self.run));
        if fs::write(&file, v.to_string()).is_ok() {
            let _ = fs::rename(file, root().join("host-health.json"));
        }
        if let Some(warning) = low
            && (warning || !self.warned.is_empty())
            && jobs > 0
        {
            // Advisory only. A failed sample must not stop existing work.
            if let Ok(next) = self.emit(&v, warning) {
                self.warned = next;
            }
        }
        if jobs == 0 {
            self.warned.clear();
        }
    }
    fn emit(
        &self,
        metrics: &Value,
        warning: bool,
    ) -> Result<std::collections::HashSet<(String, u64, String)>> {
        let db = store::db()?;
        let mut st=db.prepare("SELECT id,json_extract(body,'$.rev'),json_extract(body,'$.instance') FROM works WHERE status IN ('starting','running','stopping','publishing')")?;
        let active = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(String, u64, String)>>>()?;
        let mut next = std::collections::HashSet::new();
        for item in active {
            if self.warned.contains(&item) != warning {
                let kind = if warning {
                    "storage.warning"
                } else {
                    "storage.normal"
                };
                db.execute("INSERT INTO events(work,rev,at,kind,body) SELECT id,?,?,?,? FROM works WHERE id=? AND status IN ('starting','running','stopping','publishing') AND json_extract(body,'$.rev')=? AND json_extract(body,'$.instance')=?",
                  rusqlite::params![item.1,now(),kind,metrics.to_string(),item.0,item.1,item.2])?;
            }
            if warning {
                next.insert(item);
            }
        }
        Ok(next)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saturated_queue_releases_waiters_and_retains_peak() {
        let pool = Budget::new(64);
        assert!(pool.claim(65).is_err());
        std::thread::scope(|s| {
            let held = pool.claim(56).unwrap();
            let waiter = s.spawn(|| {
                let _lease = pool.claim(64).unwrap();
            });
            let start = Instant::now();
            while pool.sample()["waited"] == 0 {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::yield_now();
            }
            assert_eq!(pool.sample()["used"], 56);
            drop(held);
            waiter.join().unwrap();
        });
        assert_eq!(
            pool.sample(),
            json!({"used":0,"peak":64,"waited":1,"limit":64})
        );
        assert!(free(&std::env::temp_dir()).is_some());
    }
}
