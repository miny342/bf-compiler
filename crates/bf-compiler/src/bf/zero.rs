//! Must-be-zero facts for BF, valid even with an arbitrary initial tape.
//!
//! Facts inside a loop exclude every cell that any iteration may write. A
//! moving loop invalidates the old coordinate system; only its exit cell is
//! known zero. No runtime cell is assumed zero without one of these proofs.

use std::collections::BTreeSet;

use crate::{AnnotatedBfInstruction, AnnotatedBfOperation, BfInstruction};

const MAX_LOOP_PROOF_NODES: usize = 128;

pub(super) enum Op<'a, T> {
    Move(isize),
    Add(u8),
    Input,
    Output,
    Loop(&'a [T]),
}

pub(super) trait Node: Clone {
    fn op(&self) -> Op<'_, Self>;
    fn with_body(&self, body: Vec<Self>) -> Self;
}

impl Node for BfInstruction {
    fn op(&self) -> Op<'_, Self> {
        match self {
            Self::Move(n) => Op::Move(*n),
            Self::Add(n) => Op::Add(*n),
            Self::Input => Op::Input,
            Self::Output => Op::Output,
            Self::Loop(body) => Op::Loop(body),
        }
    }
    fn with_body(&self, body: Vec<Self>) -> Self {
        Self::Loop(body)
    }
}

impl Node for AnnotatedBfInstruction {
    fn op(&self) -> Op<'_, Self> {
        match &self.operation {
            AnnotatedBfOperation::Move(n) => Op::Move(*n),
            AnnotatedBfOperation::Add(n) => Op::Add(*n),
            AnnotatedBfOperation::Input => Op::Input,
            AnnotatedBfOperation::Output => Op::Output,
            AnnotatedBfOperation::Loop(body) => Op::Loop(body),
        }
    }
    fn with_body(&self, body: Vec<Self>) -> Self {
        Self::new(self.site, AnnotatedBfOperation::Loop(body))
    }
}

/// A static write footprint exists only when every nested loop returns to its
/// entry pointer. Pointer overflow is treated as an unknown footprint too.
struct Footprint {
    writes: BTreeSet<isize>,
    guards: BTreeSet<isize>,
}

fn footprint<T: Node>(body: &[T], start: isize, budget: &mut usize) -> Option<Footprint> {
    let mut position = start;
    let mut result = Footprint {
        writes: BTreeSet::new(),
        guards: BTreeSet::new(),
    };
    for instruction in body {
        *budget = budget.checked_sub(1)?;
        match instruction.op() {
            Op::Move(n) => position = position.checked_add(n)?,
            Op::Add(n) if n != 0 => {
                result.writes.insert(position);
            }
            Op::Input => {
                result.writes.insert(position);
            }
            Op::Loop(inner) => {
                result.guards.insert(position);
                let nested = footprint(inner, position, budget)?;
                result.writes.extend(nested.writes);
                result.guards.extend(nested.guards);
            }
            _ => {}
        }
    }
    (position == start).then_some(result)
}

fn body<T: Node>(input: &[T], mut zero: BTreeSet<isize>) -> Vec<T> {
    let mut position = 0isize;
    let mut output = Vec::with_capacity(input.len());
    for instruction in input {
        match instruction.op() {
            Op::Move(n) => {
                if let Some(next) = position.checked_add(n) {
                    position = next;
                } else {
                    zero.clear();
                    position = 0;
                }
            }
            Op::Add(n) if n != 0 => {
                zero.remove(&position);
            }
            Op::Input => {
                zero.remove(&position);
            }
            Op::Loop(inner) => {
                if zero.contains(&position) {
                    // This also covers clear and scan loops on a proven zero.
                    continue;
                }
                // Large countdown/selector trees otherwise repeat an
                // unbounded subtree analysis at every nesting level.
                let mut budget = MAX_LOOP_PROOF_NODES;
                let footprint = footprint(inner, 0, &mut budget);
                // Clear and linear-transfer bodies have no nested loop to
                // remove. Avoid copying every preceding zero for each clear
                // in a large frame's cleanup.
                let rewritten = if inner.iter().any(|i| matches!(i.op(), Op::Loop(_))) {
                    let entry = footprint
                        .as_ref()
                        .map(|footprint| {
                            footprint
                                .guards
                                .iter()
                                .filter_map(|&relative| {
                                    let p = position.checked_add(relative)?;
                                    (!footprint.writes.contains(&relative) && zero.contains(&p))
                                        .then_some(relative)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    body(inner, entry)
                } else {
                    inner.to_vec()
                };
                if let Some(footprint) = footprint {
                    for relative in footprint.writes {
                        if let Some(p) = position.checked_add(relative) {
                            zero.remove(&p);
                        } else {
                            zero.clear();
                            break;
                        }
                    }
                } else {
                    // The exit pointer is unknown relative to the old origin.
                    // Start a fresh coordinate system at that zero cell.
                    zero.clear();
                    position = 0;
                }
                zero.insert(position);
                output.push(instruction.with_body(rewritten));
                continue;
            }
            _ => {}
        }
        output.push(instruction.clone());
    }
    output
}

pub(super) fn optimize<T: Node>(instructions: &[T]) -> Vec<T> {
    body(instructions, BTreeSet::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BfProgram, optimize_bf};

    fn parse(s: &str) -> Vec<BfInstruction> {
        let mut stack = vec![Vec::new()];
        for c in s.bytes() {
            let op = match c {
                b'>' => BfInstruction::Move(1),
                b'<' => BfInstruction::Move(-1),
                b'+' => BfInstruction::Add(1),
                b'-' => BfInstruction::Add(255),
                b',' => BfInstruction::Input,
                b'.' => BfInstruction::Output,
                b'[' => {
                    stack.push(Vec::new());
                    continue;
                }
                b']' => {
                    let inner = stack.pop().unwrap();
                    BfInstruction::Loop(inner)
                }
                _ => continue,
            };
            stack.last_mut().unwrap().push(op);
        }
        assert_eq!(stack.len(), 1);
        stack.pop().unwrap()
    }

    fn check(code: &str, input: &[u8]) -> (String, String) {
        let p = BfProgram::new(parse(code));
        let q = optimize_bf(&p);
        // The optimized fragment must also work on a dirty initial tape.
        for prefix in ["", ">+++++>+++<<+++++++"] {
            let original = prefix.to_owned() + &p.to_source();
            let optimized = prefix.to_owned() + &q.to_source();
            assert_eq!(
                bf_interpreter::run(original.as_bytes(), input).unwrap(),
                bf_interpreter::run(optimized.as_bytes(), input).unwrap(),
                "{code} -> {}",
                q.to_source()
            );
        }
        (p.to_source(), q.to_source())
    }

    #[test]
    fn consumed_sources_stay_zero_across_moves_and_other_writes() {
        let (_, q) = check(",>[-]<[->+<]>>+<<[-]>.<.", &[255]);
        assert!(!q.contains("<<[-]"));
        let (_, q) = check("[-]>+<[-].", &[]);
        assert_eq!(q, "[-]>+<.");
    }

    #[test]
    fn every_loop_iteration_invalidates_written_entry_facts() {
        // The first clear is redundant on iteration one, but required on two.
        let (_, q) = check("[-]++>[-]<[>[-]>+<+<-]>.", &[]);
        assert!(q.contains(">[-]"));
        check(",>[-]<[>[-]>+<+<-]>.", &[3]);
    }

    #[test]
    fn drifting_loops_keep_only_the_exit_zero_and_input_kills_it() {
        check(",>[-]>+++++++<<[>]>[-].", &[255]);
        check("[-]>[-]<+[>][-]>[-]<,[-].", &[255]);
        check(",>[-]<[>[-]>+<<-]>>[-]<<[-].", &[17]);
        let (_, q) = check("[-],[-].", &[255]);
        assert_eq!(q, ",[-].");
    }

    #[test]
    fn an_unwritten_zero_remains_valid_on_every_loop_iteration() {
        let (_, q) = check("[-]>++[<[.]>->+<]>.<.", &[]);
        assert!(!q.contains("[.]"));
    }

    #[test]
    fn random_balanced_updates_preserve_dirty_tape_snapshots() {
        let mut seed = 0x5341u32;
        for _ in 0..128 {
            let mut s = String::from(",");
            for _ in 0..32 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let step = (seed as usize >> 16) % 6 + 1;
                s.push_str(&">".repeat(step));
                s.push_str(match seed % 4 {
                    0 => "[-]",
                    1 => "+",
                    2 => "[->+<]",
                    _ => ",",
                });
                s.push('.');
                s.push_str(&"<".repeat(step));
            }
            for n in [0, 1, 127, 255] {
                check(&s, &[n; 33]);
            }
        }
    }
}
