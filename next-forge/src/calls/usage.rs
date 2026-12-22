//! Turn-local counters. The cumulative value can include previous turns.
//! Only add a last block when its cumulative successor is consistent.
use super::*;
#[derive(Clone, Default)]
pub(super) struct Usage {
    previous: Option<[u64; 3]>,
    totals: [u64; 3],
    samples: u64,
    repeats: u64,
    issues: u64,
    latest: i64,
    limited: bool,
    slots: u64,
    limit: u64,
}
fn counts(v: &Value) -> Option<[u64; 3]> {
    let a = [
        v["inputTokens"].as_u64()?,
        v["cachedInputTokens"].as_u64()?,
        v["outputTokens"].as_u64()?,
    ];
    (a[1] <= a[0]).then_some(a)
}
impl Usage {
    pub fn push(&mut self, seq: i64, k: &str, v: &Value) {
        if k == "core.generation_slot" {
            self.limit = v["limit"].as_u64().unwrap_or_default();
            self.limited |= v["allowed"] == false;
            self.slots += u64::from(v["allowed"] == true);
            return;
        }
        let x = &v["payload"]["tokenUsage"];
        let (Some(last), Some(total)) = (counts(&x["last"]), counts(&x["total"])) else {
            self.issues += 1;
            return;
        };
        if self.previous == Some(total) {
            self.repeats += 1;
            return;
        }
        let previous = self.previous.replace(total);
        if (0..3).any(|i| {
            last[i] > total[i]
                || previous.is_some_and(|old| old[i].checked_add(last[i]) != Some(total[i]))
        }) {
            self.issues += 1;
            return;
        }
        for (slot, delta) in self.totals.iter_mut().zip(last) {
            *slot = slot.saturating_add(delta);
        }
        self.samples += 1;
        self.latest = seq;
    }
    pub fn summary(&self, completed: usize) -> Value {
        let [input, cached, output] = self.totals;
        json!({"samples":self.samples,"latest":self.latest,"repeats":self.repeats,"uncertain":self.issues,
            "aligned":self.issues==0 && self.samples>0 && self.samples==completed as u64,
            "input":input,"cached":cached,"uncached":input.saturating_sub(cached),"output":output,
            "generationLimit":self.limit,"allowedSlots":self.slots,"limited":self.limited})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_turn_totals_are_not_recharged() {
        let mut u = Usage::default();
        let make = |i| json!({"inputTokens":i,"cachedInputTokens":i/2,"outputTokens":2*i});
        for t in [102, 102, 104, 110] {
            u.push(
                t,
                "thread/tokenUsage/updated",
                &json!({"payload":{"tokenUsage":{"last":make(2),"total":make(t)}}}),
            );
        }
        let v = u.summary(3);
        assert_eq!(v["input"], 4);
        assert_eq!(v["cached"], 2);
        assert_eq!(v["output"], 8);
        assert_eq!(v["repeats"], 1);
        assert_eq!(v["uncertain"], 1);
        assert_eq!(v["aligned"], false);
    }
}
