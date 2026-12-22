use next_native::{live::Kind, work::*};
use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicU32, Ordering},
    },
    thread,
};

fn open() -> (Director, Assignment) {
    Director::open("目标", "受理", Policy::default()).unwrap()
}
fn change(d: &Director, w: &Assignment) -> Assignment {
    d.redirect(&w.announce("局部假设").unwrap().suggest("修订").unwrap())
        .unwrap()
}
fn piece(w: &Assignment, step: Step) -> Piece {
    w.begin(step).unwrap().finish(vec![7]).unwrap()
}
#[test]
fn advice_is_not_authority() {
    let (d, a) = open();
    let obs = a.announce("first").unwrap();
    let note = obs.suggest("change").unwrap();
    assert!(a.current());
    assert_eq!(d.status().revision, 1);
    a.announce("newer").unwrap();
    assert!(matches!(d.redirect(&note), Err(Fault::Stale)));
    assert!(matches!(d.gate(&obs, Gate::Hold), Err(Fault::Stale)));
    assert_eq!(d.status().revision, 1);
}
#[test]
fn work_identity_includes_the_owner() {
    let (d, a) = open();
    let (e, b) = open();
    let plan = b.announce("x").unwrap();
    assert!(matches!(
        d.redirect(&plan.suggest("oops").unwrap()),
        Err(Fault::Foreign)
    ));
    assert!(matches!(
        d.check(&a, piece(&b, Step::Draft), |_, _| true),
        Err(Fault::Foreign)
    ));
    let item = e.check(&b, piece(&b, Step::Draft), |_, _| true).unwrap();
    assert!(matches!(a.using(Step::Request, &item), Err(Fault::Foreign)));
    assert!(matches!(d.release(item), Err(Fault::Foreign)));
    assert_eq!(e.status().reserved_bytes, 0);
}
#[test]
fn uncertainty_and_false_alarm_without_restart() {
    let (d, a) = open();
    let plan = a.announce("inspect only").unwrap();
    let approved = d.check(&a, piece(&a, Step::Draft), |_, _| true).unwrap();
    let hold = d.gate(&plan, Gate::EvidenceOnly).unwrap();
    assert!(matches!(a.begin(Step::Request), Err(Fault::Held)));
    assert!(matches!(a.begin(Step::Draft), Err(Fault::Held)));
    assert!(matches!(d.release(approved), Err(Fault::Held)));
    let inspection = a.begin(Step::Inspect).unwrap();
    let hold = d.gate(&hold, Gate::Hold).unwrap();
    a.announce("new plan cannot clear a hold").unwrap();
    assert!(matches!(a.begin(Step::Inspect), Err(Fault::Held)));
    assert!(matches!(d.gate(&hold, Gate::Open), Err(Fault::Stale)));
    let latest = a.announce("safe").unwrap();
    d.gate(&latest, Gate::Open).unwrap();
    let evidence = inspection.finish(vec![42]).unwrap();
    let c = d.check(&a, evidence, |_, p| p.bytes() == [42]).unwrap();
    let permit = a.using(Step::Draft, &c).unwrap();
    assert!(permit.current());
    assert_eq!(d.status().revision, 1);
}
#[test]
fn atomic_redirect_and_replay() {
    let (d, a) = open();
    let d = Arc::new(d);
    let note = Arc::new(a.announce("x").unwrap().suggest("y").unwrap());
    let barrier = Arc::new(Barrier::new(8));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (d, n, b) = (d.clone(), note.clone(), barrier.clone());
            thread::spawn(move || {
                b.wait();
                d.redirect(&n)
            })
        })
        .collect();
    assert_eq!(
        workers
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|r| r.is_ok())
            .count(),
        1
    );
    assert!(!a.current());
    assert_eq!(d.status().revision, 2);
}
#[test]
fn decision_during_verification_invalidates_result() {
    let (d, a) = open();
    let view = d.view();
    let item = piece(&a, Step::Draft);
    let rejected = d.check(&a, item, |_, _| {
        change(&d, &a);
        true
    });
    assert!(matches!(rejected, Err(Fault::Stale)));
    assert_eq!(d.status().reserved_bytes, 0);
    assert_eq!(view.latest().unwrap().cue.kind, Kind::Decision);
}
#[test]
fn approval_bound_to_plan_and_rev() {
    let (d, a) = open();
    let c = d.check(&a, piece(&a, Step::Draft), |_, _| true).unwrap();
    a.announce("changed").unwrap();
    assert!(matches!(a.using(Step::Draft, &c), Err(Fault::Stale)));
    assert!(matches!(d.release(c), Err(Fault::Stale)));
    let c = d.check(&a, piece(&a, Step::Draft), |_, _| true).unwrap();
    let next = change(&d, &a);
    assert!(matches!(next.using(Step::Draft, &c), Err(Fault::Stale)));
    assert!(matches!(d.release(c), Err(Fault::Stale)));
}
#[test]
fn old_material_can_only_become_an_input() {
    let (d, a) = open();
    let old = a.begin(Step::Draft).unwrap();
    let old2 = a.begin(Step::Inspect).unwrap();
    let b = change(&d, &a);
    assert!(!old.current());
    assert!(matches!(a.begin(Step::Inspect), Err(Fault::Stale)));
    let new = b.begin(Step::Request).unwrap();
    assert_eq!(d.status().running, 3);
    let c = d
        .check(&b, old.finish(vec![0]).unwrap(), |_, _| true)
        .unwrap();
    assert!(matches!(d.release(c), Err(Fault::Rejected)));
    let c = d
        .check(&b, old2.finish(vec![2]).unwrap(), |_, p| p.bytes() == [2])
        .unwrap();
    let work = b.using(Step::Draft, &c).unwrap();
    let draft = work.finish(vec![c.bytes()[0] + 1]).unwrap();
    let decision = d.check(&b, draft, |_, p| p.bytes() == [3]).unwrap();
    let delivery = d.release(decision).unwrap();
    assert_eq!(delivery.bytes(), [3]);
    assert_eq!(d.status().draining, 1);
    assert!(matches!(b.begin(Step::Request), Err(Fault::Closed)));
    drop(new);
    drop(delivery);
    drop(c);
    let status = d.status();
    assert_eq!(
        (
            status.reused,
            status.late,
            status.abandoned,
            status.reserved_bytes,
            status.running,
            status.draining
        ),
        (1, 2, 1, 0, 0, 0)
    );
}
#[test]
fn byte_limits_cancel_and_correction_reserve() {
    let (d, a) = Director::open(
        "x",
        "y",
        Policy {
            max_piece_bytes: 4,
            max_retained_bytes: 8,
            total_steps: 4,
            reserve_steps: 2,
            ..Policy::default()
        },
    )
    .unwrap();
    let p = a.begin(Step::Inspect).unwrap();
    assert!(matches!(a.begin(Step::Inspect), Err(Fault::Busy)));
    assert!(matches!(p.finish(vec![0; 5]), Err(Fault::TooLarge)));
    assert_eq!(d.status().reserved_bytes, 0);
    drop(a.begin(Step::Request).unwrap());
    assert!(matches!(a.begin(Step::Inspect), Err(Fault::Exhausted)));
    let b = change(&d, &a);
    let old = b.begin(Step::Inspect).unwrap();
    drop(b.begin(Step::Request).unwrap());
    let c = change(&d, &b);
    assert!(matches!(c.begin(Step::Request), Err(Fault::Exhausted)));
    assert!(!old.current());
    drop(old);
    assert_eq!(d.status().draining, 0);
}
#[test]
fn redirects_do_not_create_unlimited_capacity() {
    let (d, a) = open();
    let holders = vec![
        a.begin(Step::Inspect).unwrap(),
        a.begin(Step::Draft).unwrap(),
    ];
    let b = change(&d, &a);
    let other = vec![
        b.begin(Step::Inspect).unwrap(),
        b.begin(Step::Draft).unwrap(),
    ];
    let c = change(&d, &b);
    assert!(matches!(c.begin(Step::Inspect), Err(Fault::Busy)));
    drop(holders);
    let last = c.begin(Step::Inspect).unwrap();
    drop(other);
    drop(last);
    assert_eq!(d.status().running, 0);
}
#[test]
fn workers_cannot_reenter_after_redirect_returns() {
    let (d, a) = open();
    let _new = change(&d, &a);
    let count = AtomicU32::new(0);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..1250 {
                    if matches!(a.begin(Step::Request), Err(Fault::Stale)) {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    assert_eq!(count.into_inner(), 10000);
    assert_eq!(d.status().admitted, 0);
}
