//! Best-effort directory notifications. They are independent observations, never a claim
//! about which process changed a path. The before/after manifests remain authoritative.
use crate::{
    store::{self, Work},
    *,
};
use notify::{
    EventKind, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use std::{
    path::{Component, Path},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
const MAX_CHANGES: u64 = 50_000;
struct Change {
    when: i64,
    action: &'static str,
    path: String,
}
pub struct Watch {
    watcher: Option<notify::RecommendedWatcher>,
    writer: Option<thread::JoinHandle<()>>,
    done: Arc<std::sync::atomic::AtomicBool>,
}
fn relative(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    if rel.as_os_str().is_empty()
        || rel.components().any(|p| match p {
            Component::Normal(s) => s.to_str().is_none_or(workspace::ignored),
            _ => true,
        })
    {
        return None;
    }
    Some(rel.to_str()?.to_string())
}
fn track(w: &Work, kind: &str, v: Value) -> Result<()> {
    store::record(&store::db()?, w, kind, v)
}
pub fn start(w: &Work) -> Option<Watch> {
    if !w.writable() {
        return None;
    }
    match Watch::open(w) {
        Ok(x) => Some(x),
        Err(_) => {
            let _ = track(
                w,
                "files.watch_end",
                json!({"instance":w.instance,"status":"unavailable"}),
            );
            None
        }
    }
}
pub fn interrupted(w: &Work) {
    if !w.writable() {
        return;
    }
    let _ = store::tx(|c| {
        let open:bool=c.query_row("SELECT count(*)>0 FROM events WHERE work=? AND rev=? AND kind='files.watch_start' AND NOT EXISTS (SELECT 1 FROM events WHERE work=? AND rev=? AND kind='files.watch_end')",rusqlite::params![w.id,w.rev,w.id,w.rev],|r|r.get(0))?;
        if open {
            store::record(
                c,
                w,
                "files.watch_end",
                json!({"instance":w.instance,"status":"interrupted"}),
            )?;
        }
        Ok(())
    });
}
impl Watch {
    fn open(w: &Work) -> Result<Self> {
        let path = PathBuf::from(&w.path);
        let (tx, rx) = mpsc::sync_channel(4096);
        let lost = Arc::new(AtomicU64::new(0));
        let faults = lost.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(e) = event else {
                    faults.fetch_add(1, Ordering::Relaxed);
                    return;
                };
                if e.need_rescan() || e.kind == EventKind::Any {
                    faults.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let when = now();
                for (i, p) in e.paths.iter().enumerate() {
                    let Some(path) = relative(&path, p) else {
                        continue;
                    };
                    let action = match e.kind {
                        EventKind::Create(_) => "created",
                        EventKind::Remove(_) => "removed",
                        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => "renamed_from",
                        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => "renamed_to",
                        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                            if i == 0 {
                                "renamed_from"
                            } else {
                                "renamed_to"
                            }
                        }
                        EventKind::Modify(_) => "modified",
                        _ => continue,
                    };
                    if tx.try_send(Change { when, action, path }).is_err() {
                        faults.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })?;
        watcher.watch(Path::new(&w.path), RecursiveMode::Recursive)?;
        track(
            w,
            "files.watch_start",
            json!({"instance":w.instance,"limit":MAX_CHANGES}),
        )?;
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = done.clone();
        let w = w.clone();
        let writer=thread::Builder::new().name("forge-directory".into()).spawn(move||{
            let mut count=0u64;
            let mut batches=0;
            let mut loss_reported=false;
            let Ok(db)=store::db() else{return;};
            loop{
                if !loss_reported && lost.load(Ordering::Acquire)>0{
                    loss_reported=true;
                    let _=store::record(&db,&w,"files.watch_gap",json!({"instance":w.instance}));
                }
                let first=match rx.recv_timeout(Duration::from_millis(60)){
                    Ok(v)=>v,
                    Err(mpsc::RecvTimeoutError::Timeout) if !stop.load(Ordering::Acquire)=>continue,
                    Err(_)=>break,
                };
                let mut changes=vec![];
                for e in std::iter::once(first).chain(rx.try_iter().take(63)){
                    if count>=MAX_CHANGES{lost.fetch_add(1,Ordering::Relaxed);continue;}
                    count+=1;
                    changes.push(json!({"n":count,"at":e.when,"action":e.action,"path":e.path}));
                }
                if !changes.is_empty(){
                    let len=changes.len();
                    if store::record(&db,&w,"files.activity",json!({"instance":w.instance,"changes":changes})).is_err(){
                        lost.fetch_add(len as u64,Ordering::Relaxed);
                    }else{batches+=1;}
                }
            }
            let losses=lost.load(Ordering::Acquire);
            let _=store::record(&db,&w,"files.watch_end",json!({"instance":w.instance,"status":if losses==0{"stopped"}else{"gap"},"observations":count,"batches":batches,"lossSignals":losses}));
        })?;
        Ok(Self {
            watcher: Some(watcher),
            done,
            writer: Some(writer),
        })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        drop(self.watcher.take());
        self.done.store(true, Ordering::Release);
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_track_the_delegated_namespace() {
        let root = Path::new(r"C:\test");
        for p in [
            r"C:\other\file",
            r"C:\test\.env",
            r"C:\test\..\.git\config",
            r"C:\test\node_modules\a",
        ] {
            assert_eq!(relative(root, Path::new(p)), None);
        }
        assert_eq!(
            relative(root, Path::new(r"C:\test\score.py")).as_deref(),
            Some("score.py")
        );
    }
}
