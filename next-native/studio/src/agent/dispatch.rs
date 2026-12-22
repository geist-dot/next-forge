use super::*;
use std::sync::atomic::AtomicUsize;

pub(super) fn phase<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "received_unapplied",
        Err(e) => match e.downcast_ref::<account::BeforeSend>() {
            Some(account::BeforeSend(true)) => "connect_failed",
            Some(_) => "not_sent",
            None => "unknown",
        },
    }
}
// Never retry a response timeout, a partial stream or an unclassified error.
pub(super) fn attempt<T>(
    n: &mut usize,
    check: impl FnOnce() -> Result<()>,
    mut send: impl FnMut() -> Result<T>,
) -> Result<T> {
    *n = 1;
    let first = send();
    if phase(&first) != "connect_failed" {
        return first;
    }
    thread::sleep(Duration::from_millis(80));
    check().map_err(|e| e.context(account::BeforeSend(false)))?;
    *n += 1;
    send()
}
pub(super) fn validate(jobs: &[V]) -> Result<()> {
    ensure!(
        (1..=128).contains(&jobs.len()),
        "expected 1..128 independent jobs"
    );
    let mut sessions = std::collections::BTreeSet::new();
    let mut scopes = std::collections::BTreeSet::new();
    for job in jobs {
        ensure!(
            sessions.insert(field(job, "session")?) && scopes.insert(field(job, "scope")?),
            "queue requires independent sessions and scopes"
        );
        ensure!(
            job.get("trigger").is_none() && job.get("dependsOn").is_none(),
            "schedule dependent work after its prerequisites"
        );
        field(job, "prompt")?;
    }
    Ok(())
}
pub(super) fn fill(jobs: &[V], worker: impl Fn(&V) -> Result<V> + Sync) -> Vec<V> {
    let cursor = AtomicUsize::new(0);
    let results = std::sync::Mutex::new(vec![V::Null; jobs.len()]);
    thread::scope(|s| {
        for _ in 0..4.min(jobs.len()) {
            s.spawn(|| loop{
                let i=cursor.fetch_add(1,Ordering::Relaxed);
                let Some(job)=jobs.get(i)else{break};
                let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||worker(job)))
                    .unwrap_or_else(|_|Err(anyhow::anyhow!("worker panic, check tickets")));
                results.lock().unwrap()[i]=result.unwrap_or_else(|e|json!({"session":job["session"],"scope":job["scope"],"error":format!("{e:#}")}));
            });
        }
    });
    results.into_inner().unwrap()
}
#[test]
fn bounded_retry_and_revocation() {
    let mut n = 0;
    let fail = || Err::<(), _>(anyhow::anyhow!("test").context(account::BeforeSend(true)));
    assert_eq!(phase(&attempt(&mut n, || Ok(()), fail)), "connect_failed");
    assert_eq!(n, 2);
    assert_eq!(
        phase(&attempt(&mut n, || bail!("revoked"), fail)),
        "not_sent"
    );
    assert_eq!(n, 1);
    let generic = attempt::<()>(&mut n, || Ok(()), || bail!("connect timeout during read"));
    assert_eq!(phase(&generic), "unknown");
    assert_eq!(n, 1);
    let mut first = true;
    attempt(
        &mut n,
        || Ok(()),
        || {
            if std::mem::take(&mut first) {
                fail()
            } else {
                Ok(())
            }
        },
    )
    .unwrap();
    assert_eq!(n, 2);
}
#[test]
fn one_missing_job_does_not_block_the_others() {
    let jobs = (0..13)
        .map(|i| json!({"session":i.to_string(),"scope":i.to_string(),"prompt":"check","id":i}))
        .collect::<Vec<_>>();
    validate(&jobs).unwrap();
    assert!(validate(&[jobs[0].clone(), jobs[0].clone()]).is_err());
    let count = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let results = fill(&jobs, |job| {
        peak.fetch_max(count.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(3));
        count.fetch_sub(1, Ordering::Relaxed);
        ensure!(job["id"] != 2, "failed job");
        Ok(job["id"].clone())
    });
    assert!(peak.load(Ordering::Relaxed) <= 4);
    for (i, v) in results.iter().enumerate() {
        if i == 2 {
            assert!(v["error"].is_string())
        } else {
            assert_eq!(*v, i)
        }
    }
}
