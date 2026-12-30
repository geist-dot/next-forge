//! A read-only estimate for a controller looking at the clock.
//! Only actual metered intervals can register an obligation.
use super::*;

// A full observation window avoids extrapolating from the first request.
// When two thirds of a recent window were idle, or the last third was
// entirely idle, withhold the extrapolation rather than magnify the wait.
const WINDOW: i64 = lock::OBSERVE_MS;

pub(super) fn estimate(timing: &Value, deadline: Option<i64>) -> Value {
    let Some((at, left)) = timing["asOf"].as_i64().zip(timing["remainingMs"].as_i64()) else {
        return Value::Null;
    };
    if left <= 0 || timing["partial"] != false {
        return Value::Null;
    }
    let earliest = at.saturating_add(left);
    let mut v = json!({"earliestAt":earliest, "state":"sampling", "deadlineBeforeLock":
        deadline.map(|d| d <= earliest)});
    // Require enough time on the current roster. A newly admitted member's
    // earlier audit or trial cannot contribute to a fresh window.
    if timing["activeMs"].as_i64().unwrap_or_default()
        - timing["baselineMs"].as_i64().unwrap_or_default()
        < WINDOW
    {
        return v;
    }
    let from = at.saturating_sub(WINDOW);
    let mut active = 0;
    let mut latest = from;
    // Already merged across workers. Do not add per-member activeMs.
    for span in timing["intervals"].as_array().into_iter().flatten().rev() {
        let Some((a, b)) = span[0].as_i64().zip(span[1].as_i64()) else {
            return Value::Null;
        };
        if b <= from {
            break;
        }
        latest = latest.max(b.min(at));
        active += (b.min(at) - a.max(from)).max(0);
    }
    v["windowMs"] = json!(WINDOW);
    v["recentActiveMs"] = json!(active);
    v["idleTailMs"] = json!(at - latest);
    if at - latest >= WINDOW / 3 || active < WINDOW / 3 {
        v["state"] = json!("waiting");
        return v;
    }
    let ms = (i128::from(left) * i128::from(WINDOW) + i128::from(active) - 1) / i128::from(active);
    let predicted = at.saturating_add(i64::try_from(ms).unwrap_or(i64::MAX));
    v["state"] = json!("pace");
    v["atCurrentPace"] = json!(predicted);
    v["pacePastDeadline"] = json!(deadline.map(|d| d <= predicted));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_is_based_on_recent_union_and_rounded_up() {
        let data = json!({"asOf":400_000, "remainingMs":300_001,"partial":false,
          "activeMs":300_000,"baselineMs":0,
          "intervals":[[0,160_000],[200_000,300_000],[360_000,400_000]]});
        let v = estimate(&data, Some(800_000));
        assert_eq!(v["recentActiveMs"], 120_000);
        assert_eq!(v["earliestAt"], 700_001);
        assert_eq!(v["atCurrentPace"], 850_002);
        assert_eq!(v["deadlineBeforeLock"], false);
        assert_eq!(v["pacePastDeadline"], true);
        assert_eq!(estimate(&data, Some(700_001))["deadlineBeforeLock"], true);
    }

    #[test]
    fn waiting_new_team_or_uncertain_records_do_not_get_a_pace() {
        let mut d = json!({"asOf":300_000,"remainingMs":10_000,"partial":false,
          "activeMs":240_000,"baselineMs":0,"intervals":[[0,240_000]]});
        assert_eq!(estimate(&d, None)["state"], "waiting");
        assert!(estimate(&d, None)["atCurrentPace"].is_null());
        d["baselineMs"] = json!(120_000);
        assert_eq!(estimate(&d, None)["state"], "sampling");
        d["partial"] = json!(true);
        assert!(estimate(&d, None).is_null());
        d["partial"] = json!(false);
        d["remainingMs"] = json!(0);
        assert!(estimate(&d, None).is_null());
    }
}
