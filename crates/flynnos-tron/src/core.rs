//! The decision under the writer lock, as a pure function.
//!
//! Everything TRON decides between "the batch is ready" and "append it" is
//! here, over small `Copy` types with no maps, no serde and no allocation, so
//! a model checker can run it (kernel spec §6, K-4). The journal and the
//! interim engine gather the facts under the lock and call [`decide`].
//!
//! Order: the idempotency key first (a replay appends nothing), then, unless
//! the batch is a USER RIGHT, holds and versions, then loops, then rules
//! (refused only if the batch *creates* a violation; a right is never refused
//! by a rule).

/// What the idempotency index knows about the batch's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// Never used.
    Fresh,
    /// Used before for the same request: return the first receipt.
    Same,
    /// Used before for another request.
    Other,
}

/// One version the plan relied on, as it stands now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadCheck {
    /// The version the plan read.
    pub expected: u32,
    /// The version now; `None` when the target is gone.
    pub current: Option<u32>,
    /// Every change since `expected` is merge-safe (F-012 #2).
    pub merge_safe_only: bool,
}

/// One target the batch writes, against the live holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceCheck {
    /// Nobody holds it and no fence was presented.
    Free,
    /// A fence was presented but the caller's hold lapsed.
    Lapsed,
    /// The caller holds it and presented its current fence.
    Mine,
    /// Someone else holds it, the fence is not the current one, or a claim
    /// the engine cannot open (an interim claim) covers it.
    Other,
}

/// One rule on one seed: is it violated before and after the batch?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub before: bool,
    pub after: bool,
}

/// The facts [`decide`] needs.
#[derive(Clone, Copy, Debug)]
pub struct Batch<'a> {
    pub key: KeyState,
    pub fences: &'a [FenceCheck],
    pub reads: &'a [ReadCheck],
    /// The batch would close a parent or acyclic-link loop.
    pub cycle: bool,
    pub verdicts: &'a [Verdict],
    /// A USER RIGHT (owner cancel): skips holds, versions and rules.
    pub rights: bool,
}

/// Why a batch is refused; indices point into the [`Batch`] slices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    KeyReused,
    Fenced(usize),
    Conflict(usize),
    Cycle,
    Rule(usize),
}

/// What happens to the batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Append it, as one DISC batch with one seal.
    Commit,
    /// The key was used for this request: return the first receipt, append
    /// nothing.
    Replay,
    /// Append nothing.
    Refuse(Refusal),
}

/// The decision under the lock. Pure: same facts, same answer.
pub fn decide(b: &Batch<'_>) -> Decision {
    match b.key {
        KeyState::Same => return Decision::Replay,
        KeyState::Other => return Decision::Refuse(Refusal::KeyReused),
        KeyState::Fresh => {}
    }
    if !b.rights {
        for (i, f) in b.fences.iter().enumerate() {
            if matches!(f, FenceCheck::Lapsed | FenceCheck::Other) {
                return Decision::Refuse(Refusal::Fenced(i));
            }
        }
        for (i, r) in b.reads.iter().enumerate() {
            let same = r.current == Some(r.expected);
            if !same && !(r.current.is_some() && r.merge_safe_only) {
                return Decision::Refuse(Refusal::Conflict(i));
            }
        }
    }
    if b.cycle {
        return Decision::Refuse(Refusal::Cycle);
    }
    if !b.rights {
        for (i, v) in b.verdicts.iter().enumerate() {
            if v.after && !v.before {
                return Decision::Refuse(Refusal::Rule(i));
            }
        }
    }
    Decision::Commit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base<'a>() -> Batch<'a> {
        Batch {
            key: KeyState::Fresh,
            fences: &[],
            reads: &[],
            cycle: false,
            verdicts: &[],
            rights: false,
        }
    }

    #[test]
    fn keys_first() {
        let b = Batch {
            key: KeyState::Same,
            cycle: true,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Replay);
        let b = Batch {
            key: KeyState::Other,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Refuse(Refusal::KeyReused));
    }

    #[test]
    fn fences_then_versions_then_loops_then_rules() {
        let reads = [ReadCheck {
            expected: 2,
            current: Some(3),
            merge_safe_only: false,
        }];
        let fences = [FenceCheck::Mine, FenceCheck::Other];
        let b = Batch {
            fences: &fences,
            reads: &reads,
            cycle: true,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Refuse(Refusal::Fenced(1)));
        let b = Batch {
            reads: &reads,
            cycle: true,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Refuse(Refusal::Conflict(0)));
        let b = Batch {
            cycle: true,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Refuse(Refusal::Cycle));
        let v = [
            Verdict {
                before: true,
                after: true,
            },
            Verdict {
                before: false,
                after: true,
            },
        ];
        let b = Batch {
            verdicts: &v,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Refuse(Refusal::Rule(1)));
    }

    #[test]
    fn merge_safe_drift_passes_and_a_gone_target_does_not() {
        let ok = [ReadCheck {
            expected: 2,
            current: Some(5),
            merge_safe_only: true,
        }];
        assert_eq!(
            decide(&Batch {
                reads: &ok,
                ..base()
            }),
            Decision::Commit
        );
        let gone = [ReadCheck {
            expected: 2,
            current: None,
            merge_safe_only: true,
        }];
        assert_eq!(
            decide(&Batch {
                reads: &gone,
                ..base()
            }),
            Decision::Refuse(Refusal::Conflict(0))
        );
    }

    #[test]
    fn a_right_skips_holds_versions_and_rules() {
        let reads = [ReadCheck {
            expected: 1,
            current: Some(9),
            merge_safe_only: false,
        }];
        let fences = [FenceCheck::Other];
        let v = [Verdict {
            before: false,
            after: true,
        }];
        let b = Batch {
            fences: &fences,
            reads: &reads,
            verdicts: &v,
            rights: true,
            ..base()
        };
        assert_eq!(decide(&b), Decision::Commit);
    }
}
