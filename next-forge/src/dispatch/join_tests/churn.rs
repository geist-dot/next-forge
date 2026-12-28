//! Synchronize real filesystem writes with the two windows of interest.
//! No simulated notifications, sleeps or dependence on thread scheduling.
use super::*;
use crate::dispatch::tests::{sign, signed_parent, stage};
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    During,
    After,
}

struct Writer {
    projects: Vec<PathBuf>,
    phase: Phase,
    writes: usize,
    repair_at: Option<usize>,
}

thread_local! {
    static WRITER: RefCell<Option<Writer>> = const { RefCell::new(None) };
}

struct Active;

impl Drop for Active {
    fn drop(&mut self) {
        WRITER.set(None);
    }
}

fn start(project: &std::path::Path, phase: Phase, repair_at: Option<usize>) -> Active {
    rotate(&[project], phase, repair_at)
}

fn rotate(projects: &[&std::path::Path], phase: Phase, repair_at: Option<usize>) -> Active {
    WRITER.set(Some(Writer {
        projects: projects.iter().map(|p| p.to_path_buf()).collect(),
        phase,
        writes: 0,
        repair_at,
    }));
    Active
}

fn write(phase: Phase) {
    WRITER.with_borrow_mut(|slot| {
        let Some(writer) = slot else { return };
        if writer.phase != phase || writer.repair_at.is_some_and(|at| writer.writes >= at) {
            return;
        }
        let project = &writer.projects[writer.writes % writer.projects.len()];
        writer.writes += 1;
        let (path, data) = if writer.repair_at == Some(writer.writes) {
            (project.join("other"), "v1")
        } else {
            (project.join("target").join(id()), "activity")
        };
        std::thread::spawn(move || fs::write(path, data))
            .join()
            .unwrap()
            .unwrap();
    });
}

pub(in crate::dispatch) fn during_scan() {
    write(Phase::During);
}

pub(in crate::dispatch) fn after_scan() {
    write(Phase::After);
}

fn queue() -> Result<(Connection, Work, PathBuf)> {
    let c = database()?;
    let mut first = job("plain", 0, 0);
    first.status = "done".into();
    store::save(&c, &mut first)?;
    let (second, dir, _) = signed_parent(&c)?;
    let project = dir.join("project");
    assert!(workspace::ignored("target"));
    fs::create_dir(project.join("target"))?;
    configure_join(&c, "high", &first, &second)?;
    store::save(&c, &mut job("low", 200, -2))?;
    assert_eq!(preflight(&c)?.unwrap().work.id, "high");
    Ok((c, second, project))
}

fn claim_once(c: &mut Connection, second: &Work) -> Result<()> {
    claim_join_once(c, "high", second)
}

fn claim_join_once(c: &mut Connection, name: &str, second: &Work) -> Result<()> {
    let claimed = engine::next_on(c)?.expect("stable join");
    assert_eq!(claimed.id, name);
    assert!(!claimed.instance.is_empty());
    assert_eq!(claimed.approved_inputs.len(), 1);
    let receipt = &claimed.approved_inputs[0];
    assert_eq!(receipt.id, second.id);
    assert_eq!(receipt.rev, second.rev);
    assert_eq!(receipt.approval, second.approval_seq);
    assert_eq!(receipt.digest, second.digest);
    let count: i64 = c.query_row(
        "SELECT count(*) FROM events WHERE work=? AND kind='instance.claimed'",
        [name],
        |r| r.get(0),
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn changes_during_every_scan_block_only_the_join_until_repaired() -> Result<()> {
    let (mut c, second, project) = queue()?;
    let file = project.join("other");
    fs::write(&file, "v2")?;
    let active = start(&project, Phase::During, None);
    let row = entry(&c, "high")?;
    assert_eq!(row["inputs"][0]["ready"], true);
    assert_eq!(row["inputs"][1]["ready"], false);
    assert_eq!(row["inputs"][1]["detail"], "unstable_files");
    assert_eq!(row["blocked"], "invalid_release");
    for name in ["low", "independent-2", "independent-3"] {
        if name != "low" {
            store::save(&c, &mut job(name, 201, -2))?;
        }
        assert_eq!(engine::next_on(&mut c)?.expect("independent work").id, name);
        assert_unclaimed(&c, "high")?;
    }
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "high")?;
    drop(active);
    // Board, three claims, and the empty selection each scanned twice.
    assert_eq!(fs::read_dir(project.join("target"))?.count(), 10);
    assert_eq!(entry(&c, "high")?["inputs"][1]["detail"], "invalid_files");
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "high")?;
    fs::write(file, "v1")?;
    claim_once(&mut c, &second)?;
    assert!(engine::next_on(&mut c)?.is_none());
    Ok(())
}

#[test]
fn repeated_changes_after_scans_do_not_veto_independent_claims() -> Result<()> {
    for damaged in [true, false] {
        let (mut c, second, project) = queue()?;
        let file = project.join("other");
        if damaged {
            fs::write(&file, "v2")?;
        }
        let active = start(&project, Phase::After, None);
        assert_eq!(
            engine::next_on(&mut c)?.expect("independent work").id,
            "low"
        );
        assert_unclaimed(&c, "high")?;
        drop(active);
        assert_eq!(fs::read_dir(project.join("target"))?.count(), 3);
        if damaged {
            fs::write(file, "v1")?;
        }
        claim_once(&mut c, &second)?;
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn real_repair_during_reselection_restores_priority() -> Result<()> {
    // Including a repair while the fallback ticket is being checked.
    for attempt in [1, 2, 3] {
        let (mut c, second, project) = queue()?;
        fs::write(project.join("other"), "v2")?;
        let active = start(&project, Phase::After, Some(attempt));
        claim_once(&mut c, &second)?;
        drop(active);
        assert_unclaimed(&c, "low")?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn only_the_unstable_binding_is_skipped_and_reapproval_invalidates_the_skip() -> Result<()> {
    for phase in [Phase::During, Phase::After] {
        let (mut c, mut second, project) = queue()?;
        let first = store::load(&c, "plain")?;
        let mut other = job("other", 3, 0);
        other.release_rules = second.release_rules.clone();
        stage(&c, &mut other)?;
        sign(&c, &mut other)?;
        configure_join(&c, "middle", &first, &other)?;
        fs::write(project.join("other"), "v2")?;
        let active = start(&project, phase, None);
        let middle = engine::next_on(&mut c)?.expect("unrelated approved input");
        assert_eq!(middle.id, "middle");
        assert_eq!(middle.approved_inputs.len(), 1);
        assert_eq!(middle.approved_inputs[0].approval, other.approval_seq);
        assert_unclaimed(&c, "high")?;
        assert_unclaimed(&c, "low")?;

        // A new approval during this skip must still cause a fresh selection.
        let choice = preflight(&c)?.unwrap();
        assert_eq!(choice.work.id, "low");
        drop(active);
        let old = second.approval_seq;
        clearance::revoke(&c, &mut second, "recheck")?;
        store::save(&c, &mut second)?;
        fs::write(project.join("other"), "v1")?;
        sign(&c, &mut second)?;
        assert_ne!(second.approval_seq, old);
        assert!(store::tx_on(&mut c, |db| choice.confirm(db))?.is_none());
        assert_unclaimed(&c, "low")?;
        claim_once(&mut c, &second)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

fn add_join(c: &Connection, name: &str, rules_from: &Work) -> Result<(Work, PathBuf)> {
    let first = store::load(c, "plain")?;
    let mut parent = job(&format!("source-{name}"), 3, 0);
    parent.release_rules = rules_from.release_rules.clone();
    let project = stage(c, &mut parent)?.join("project");
    sign(c, &mut parent)?;
    fs::create_dir(project.join("target"))?;
    configure_join(c, name, &first, &parent)?;
    Ok((parent, project))
}

fn claim_independent(c: &mut Connection, name: &str) -> Result<()> {
    let claimed = engine::next_on(c)?.expect("independent ticket must make progress");
    assert_eq!(claimed.id, name);
    assert!(!claimed.instance.is_empty());
    assert!(claimed.approved_inputs.is_empty());
    assert_eq!(store::load(c, name)?.instance, claimed.instance);
    let events: i64 = c.query_row(
        "SELECT count(*) FROM events WHERE work=? AND kind='instance.claimed'",
        [name],
        |r| r.get(0),
    )?;
    assert_eq!(events, 1);
    assert_unclaimed(c, "high")?;
    assert_unclaimed(c, "middle")
}

#[test]
fn alternating_damaged_directories_cannot_starve_independent_work() -> Result<()> {
    let (mut c, b, left) = queue()?;
    let (other, right) = add_join(&c, "middle", &b)?;
    for dir in [&left, &right] {
        fs::write(dir.join("other"), "v2")?;
    }
    assert_eq!(preflight(&c)?.unwrap().work.id, "low");
    let active = rotate(&[&left, &right], Phase::After, None);
    claim_independent(&mut c, "low")?;
    store::save(&c, &mut job("low-2", 201, -2))?;
    claim_independent(&mut c, "low-2")?;
    drop(active);
    for dir in [&left, &right] {
        assert!(fs::read_dir(dir.join("target"))?.count() >= 2);
        assert_eq!(fs::read(dir.join("other"))?, b"v2");
    }
    assert!(engine::next_on(&mut c)?.is_none());
    for dir in [&left, &right] {
        fs::write(dir.join("other"), "v1")?;
    }
    claim_join_once(&mut c, "high", &b)?;
    claim_join_once(&mut c, "middle", &other)?;
    assert!(engine::next_on(&mut c)?.is_none());
    Ok(())
}

#[test]
fn fallback_can_encounter_another_changing_input_before_the_independent_ticket() -> Result<()> {
    for damaged in [true, false] {
        let (mut c, b, left) = queue()?;
        let (other, right) = add_join(&c, "middle", &b)?;
        if damaged {
            fs::write(right.join("other"), "v2")?;
        }
        // The first two scans select high without even reading middle's seal.
        // The first fallback reaches that seal and receives a new signal.
        let active = rotate(&[&left, &left, &right, &right], Phase::After, None);
        claim_independent(&mut c, "low")?;
        drop(active);
        assert!(fs::read_dir(left.join("target"))?.count() >= 2);
        assert!(fs::read_dir(right.join("target"))?.count() >= 1);
        if damaged {
            fs::write(right.join("other"), "v1")?;
        }
        claim_join_once(&mut c, "high", &b)?;
        claim_join_once(&mut c, "middle", &other)?;
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn repairing_either_alternating_directory_during_fallback_restores_priority() -> Result<()> {
    for repair_high in [true, false] {
        let (mut c, b, left) = queue()?;
        let (other, right) = add_join(&c, "middle", &b)?;
        fs::write(left.join("other"), "v2")?;
        fs::write(right.join("other"), "v2")?;
        let (first, second, expected, still_blocked, approval) = if repair_high {
            (&left, &right, "high", "middle", &b)
        } else {
            (&right, &left, "middle", "high", &other)
        };
        // Each damaged input has interrupted confirmation twice. While
        // checking low, restore one input without changing its approval.
        let active = rotate(&[first, second], Phase::After, Some(5));
        claim_join_once(&mut c, expected, approval)?;
        drop(active);
        assert_unclaimed(&c, still_blocked)?;
        assert_unclaimed(&c, "low")?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn multi_directory_retry_does_not_carry_a_skip_over_reapproval() -> Result<()> {
    let (mut c, b, left) = queue()?;
    let (mut other, right) = add_join(&c, "middle", &b)?;
    fs::write(left.join("other"), "v2")?;
    fs::write(right.join("other"), "v2")?;
    let mut attempts = Interruptions::default();
    let active = rotate(&[&left, &right], Phase::After, None);
    for _ in 0..4 {
        let candidate = attempts.select(&c)?.unwrap();
        assert_eq!(candidate.work.id, "low");
        assert!(store::tx_on(&mut c, |db| candidate.confirm_with(db, &mut attempts))?.is_none());
        assert!(attempts.interrupted);
    }
    let old = attempts.select(&c)?.unwrap();
    assert_eq!(old.work.id, "low");
    drop(active);
    let before = other.approval_seq;
    clearance::revoke(&c, &mut other, "recheck")?;
    store::save(&c, &mut other)?;
    fs::write(right.join("other"), "v1")?;
    sign(&c, &mut other)?;
    assert_ne!(before, other.approval_seq);
    assert!(store::tx_on(&mut c, |db| old.confirm_with(db, &mut attempts))?.is_none());
    assert!(!attempts.interrupted);
    let current = attempts.select(&c)?.unwrap();
    let winner = store::tx_on(&mut c, |db| current.confirm_with(db, &mut attempts))?.unwrap();
    assert_eq!(winner.id, "middle");
    assert_eq!(winner.approved_inputs[0].approval, other.approval_seq);
    assert_unclaimed(&c, "high")?;
    assert_unclaimed(&c, "middle")?;
    assert_unclaimed(&c, "low")?;
    claim_join_once(&mut c, "middle", &other)?;
    Ok(())
}

#[test]
fn changing_inputs_discovered_one_by_one_have_a_finite_retry_bound() -> Result<()> {
    let (mut c, first, left) = queue()?;
    let mut dirs = vec![left];
    for id in ["middle", "third", "fourth", "fifth", "sixth"] {
        dirs.push(add_join(&c, id, &first)?.1);
    }
    let order: Vec<_> = dirs.iter().flat_map(|dir| [dir.as_path(); 2]).collect();
    let active = rotate(&order, Phase::After, None);
    claim_independent(&mut c, "low")?;
    drop(active);
    for id in ["third", "fourth", "fifth", "sixth"] {
        assert_unclaimed(&c, id)?;
    }
    let writes = dirs
        .iter()
        .map(|dir| fs::read_dir(dir.join("target")).unwrap().count())
        .sum::<usize>();
    assert_eq!(writes, 2 * dirs.len() + 1);
    claim_once(&mut c, &first)?;
    Ok(())
}
