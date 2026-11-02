//! Known byte values for redundant BF loop removal, valid on a dirty tape.
//!
//! Loop entry facts must survive every backedge, unless the guard is always
//! drained in one iteration. A moving loop invalidates the old coordinate
//! system; only its exit cell is known zero. The separate compiler initializer
//! helper is the only place allowed to assume a fresh zero tape.

use std::collections::{BTreeMap, BTreeSet};

use crate::{AnnotatedBfInstruction, AnnotatedBfOperation, BfInstruction};

const MAX_LOOP_PROOF_NODES: usize = 128;
const MAX_HEADER_PASSES: usize = 4;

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

/// Interpret one iteration without rewriting nested bodies. A nested balanced
/// loop invalidates its possible writes and leaves its guard zero.
fn after_iteration<T: Node>(body: &[T], mut zero: BTreeSet<isize>) -> Option<BTreeSet<isize>> {
    let mut position = 0isize;
    let mut budget = MAX_LOOP_PROOF_NODES;
    for instruction in body {
        budget = budget.checked_sub(1)?;
        match instruction.op() {
            Op::Move(n) => position = position.checked_add(n)?,
            Op::Add(n) if n != 0 => {
                zero.remove(&position);
            }
            Op::Input => {
                zero.remove(&position);
            }
            Op::Loop(inner) if !zero.contains(&position) => {
                let effect = footprint(inner, position, &mut budget)?;
                for p in effect.writes {
                    zero.remove(&p);
                }
                zero.insert(position);
            }
            _ => {}
        }
    }
    (position == 0).then_some(zero)
}

fn entry_zeros<T: Node>(
    body: &[T],
    effect: &Footprint,
    known: &BTreeMap<isize, u8>,
    position: isize,
) -> BTreeSet<isize> {
    let initial: BTreeSet<_> = effect
        .guards
        .iter()
        .filter_map(|&p| (known.get(&position.checked_add(p)?) == Some(&0)).then_some(p))
        .collect();
    if initial.is_empty() {
        return initial;
    }
    // A body that always drains its guard cannot enter a second iteration.
    if after_iteration(body, BTreeSet::new()).is_some_and(|z| z.contains(&0)) {
        return initial;
    }
    let mut header = initial.clone();
    for _ in 0..MAX_HEADER_PASSES {
        let Some(exit) = after_iteration(body, header.clone()) else {
            break;
        };
        let next: BTreeSet<_> = header.intersection(&exit).copied().collect();
        if next == header {
            return header;
        }
        header = next;
    }
    // If the bounded proof did not converge, keep only unchanged cells.
    initial
        .into_iter()
        .filter(|p| !effect.writes.contains(p))
        .collect()
}

/// Predict a constant-source linear transfer without replacing its native-
/// friendly loop. The same odd source delta also covers ordinary clear loops.
fn transfer_iterations<T: Node>(inner: &[T], value: u8, start: isize) -> Option<u8> {
    if inner.len() > MAX_LOOP_PROOF_NODES {
        return None;
    }
    let mut position = start;
    let mut delta = 0u8;
    for instruction in inner {
        match instruction.op() {
            Op::Move(n) => position = position.checked_add(n)?,
            Op::Add(n) => {
                if position == start {
                    delta = delta.wrapping_add(n);
                }
            }
            _ => return None,
        }
    }
    if position != start || delta.is_multiple_of(2) {
        return None;
    }
    // An odd source delta has an inverse modulo 256. Three Newton steps
    // double the correct low bits from one to eight.
    let mut inverse = 1u8;
    for _ in 0..3 {
        inverse = inverse.wrapping_mul(2u8.wrapping_sub(delta.wrapping_mul(inverse)));
    }
    Some(value.wrapping_neg().wrapping_mul(inverse))
}

fn body<T: Node>(input: &[T], mut known: BTreeMap<isize, u8>) -> Vec<T> {
    let mut position = 0isize;
    let mut output = Vec::with_capacity(input.len());
    for instruction in input {
        match instruction.op() {
            Op::Move(n) => {
                if let Some(next) = position.checked_add(n) {
                    position = next;
                } else {
                    known.clear();
                    position = 0;
                }
            }
            Op::Add(n) if n != 0 => {
                if let Some(value) = known.get_mut(&position) {
                    *value = value.wrapping_add(n);
                }
            }
            Op::Input => {
                known.remove(&position);
            }
            Op::Loop(inner) => {
                if known.get(&position) == Some(&0) {
                    // This also covers clear and scan loops on a proven zero.
                    continue;
                }
                if let Some(&value) = known.get(&position)
                    && let Some(iterations) = transfer_iterations(inner, value, position)
                {
                    for instruction in inner {
                        match instruction.op() {
                            Op::Move(n) => position += n, // Checked above.
                            Op::Add(n) => {
                                if let Some(value) = known.get_mut(&position) {
                                    *value = value.wrapping_add(n.wrapping_mul(iterations));
                                }
                            }
                            _ => unreachable!(),
                        }
                    }
                    output.push(instruction.clone());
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
                        .map(|effect| {
                            entry_zeros(inner, effect, &known, position)
                                .into_iter()
                                .map(|p| (p, 0))
                                .collect()
                        })
                        .unwrap_or_default();
                    body(inner, entry)
                } else {
                    inner.to_vec()
                };
                // A zero proved after any executed iteration must also hold
                // on the zero-iteration path, unless entry is known nonzero.
                let exit_zeros = if footprint.is_some() {
                    let definitely_entered = known.get(&position).is_some_and(|&v| v != 0);
                    after_iteration(inner, BTreeSet::new())
                        .map(|exit| {
                            exit.into_iter()
                                .filter_map(|p| {
                                    let absolute = position.checked_add(p)?;
                                    (definitely_entered || known.get(&absolute) == Some(&0))
                                        .then_some(absolute)
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if let Some(footprint) = footprint {
                    for relative in footprint.writes {
                        if let Some(p) = position.checked_add(relative) {
                            known.remove(&p);
                        } else {
                            known.clear();
                            break;
                        }
                    }
                } else {
                    // The exit pointer is unknown relative to the old origin.
                    // Start a fresh coordinate system at that zero cell.
                    known.clear();
                    position = 0;
                }
                for p in exit_zeros {
                    known.insert(p, 0);
                }
                known.insert(position, 0);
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
    body(instructions, BTreeMap::new())
}

/// Compiler initialization starts on a fresh zero tape. Collect just its
/// statically addressed cells; overlapping writes still invalidate their zero
/// facts normally. Unexpected initialization control falls back unchanged.
pub(super) fn initialization<T: Node>(instructions: &[T]) -> Vec<T> {
    let mut position = 0isize;
    let mut cells = BTreeSet::new();
    for instruction in instructions {
        match instruction.op() {
            Op::Move(n) => {
                let Some(next) = position.checked_add(n) else {
                    return instructions.to_vec();
                };
                position = next;
            }
            Op::Add(_) => {
                cells.insert(position);
            }
            Op::Loop([op]) if matches!(op.op(), Op::Add(n) if n % 2 == 1) => {
                cells.insert(position);
            }
            _ => return instructions.to_vec(),
        }
    }
    // Retain standalone zero stores: the whole-program pass can use those
    // facts in later loop proofs even though it accepts an arbitrary tape.
    // An immediate nonzero write would invalidate that fact anyway.
    let mut output = Vec::with_capacity(instructions.len());
    position = 0;
    for (i, instruction) in instructions.iter().enumerate() {
        match instruction.op() {
            Op::Move(n) => position += n, // Checked by the collection pass.
            Op::Add(n) if n != 0 => {
                cells.remove(&position);
            }
            Op::Loop(_) => {
                let skip = cells.contains(&position)
                    && matches!(instructions.get(i+1).map(Node::op), Some(Op::Add(n)) if n != 0);
                cells.insert(position);
                if skip {
                    continue;
                }
            }
            _ => {}
        }
        output.push(instruction.clone());
    }
    output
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
    fn a_zero_restored_on_each_backedge_needs_no_repeated_clear() {
        for value in 0..=255u8 {
            let (_, q) = check(",>[-]<[>[-]+[-]<-]>.", &[value]);
            assert!(!q.contains("[>[-]"));
        }
    }

    #[test]
    fn one_shot_loops_can_use_written_entry_zeros_but_input_allows_reentry() {
        for value in 0..=255u8 {
            let (_, q) = check(">[-]<,[[-]>[-]+<]>.", &[value]);
            assert!(!q.contains(">[-]+"));
        }
        let (_, q) = check(">[-]<,[[-]>[-]+<,]>.", &[3, 2, 1, 0]);
        assert!(q.contains(">[-]+"));
    }

    #[test]
    fn an_unconverged_header_proof_falls_back_before_a_long_shift_chain() {
        // A nonzero value reaches the first cell after more than four passes.
        // Keeping an unproven entry zero would then skip a required clear.
        let code = ",>>[-]>[-]>[-]>[-]>[-]>[-]<7[>>[-]>[-<+>]>[-<+>]>[-<+>]>[-<+>]>[-<+>]+<7-]>>.";
        // parse() consumes raw BF, so spell the counted moves out explicitly.
        let code = code.replace("<7", "<<<<<<<");
        for value in [0, 1, 4, 5, 6, 7, 8, 17, 255] {
            check(&code, &[value]);
        }
    }

    #[test]
    fn compiled_line_reader_keeps_last_byte_for_every_input_value() {
        let p = crate::lower_source(
            "void main(){cell a=input();cell b=input();while(b!='\\n'){a=b;b=input();}output(a);}",
        )
        .unwrap();
        for left_stack in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &p,
                crate::AbiCodegenOptions {
                    left_stack,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            crate::optimize_bf(&bf)
                .write_compressed_source(&mut source)
                .unwrap();
            for a in [0, 255] {
                for b in 0..=255u8 {
                    let input = [
                        a,
                        b,
                        b.wrapping_add(1),
                        b.wrapping_add(2),
                        b.wrapping_add(3),
                        10,
                    ];
                    let mut expected = a;
                    for &c in &input[1..] {
                        if c == 10 {
                            break;
                        }
                        expected = c;
                    }
                    assert_eq!(bf_interpreter::run(&source, &input).unwrap(), [expected]);
                }
            }
        }
    }

    #[test]
    fn fresh_tape_initialization_keeps_clears_after_an_overlapping_write() {
        let p = parse(">>[-]+>[-]+++++++<[-]+");
        let q = initialization(&p);
        let mut expected = p.clone();
        expected.extend(parse(".>."));
        let mut actual = q.clone();
        actual.extend(parse(".>."));
        assert_eq!(
            bf_interpreter::run(BfProgram::new(expected).to_source().as_bytes(), &[]).unwrap(),
            [1, 7]
        );
        assert_eq!(
            bf_interpreter::run(BfProgram::new(actual).to_source().as_bytes(), &[]).unwrap(),
            [1, 7]
        );
        assert_eq!(BfProgram::new(q).to_source().matches("[-]").count(), 1);
        let moving = parse("+[>]");
        assert_eq!(initialization(&moving), moving);
        // Generic fragment optimization keeps an arbitrary initial tape.
        assert_eq!(optimize(&parse("[-]")), parse("[-]"));
    }

    #[test]
    fn constant_transfers_preserve_all_bytes_odd_deltas_fanout_and_dirty_targets() {
        for value in 0..=255u8 {
            for delta in [1u8, 3, 5, 253, 255] {
                for factor in [0u8, 1, 2, 255] {
                    let iterations = (0..=255u8)
                        .find(|&i| value.wrapping_add(delta.wrapping_mul(i)) == 0)
                        .unwrap();
                    let code = format!(
                        "[-]{}>,>[-]<<[{}>{}>-<<].>.>{}.[-].",
                        "+".repeat(usize::from(value)),
                        "+".repeat(usize::from(delta)),
                        "+".repeat(usize::from(factor)),
                        "+".repeat(usize::from(iterations)),
                    );
                    let (_, q) = check(&code, &[value.wrapping_mul(17)]);
                    assert!(
                        !q.ends_with("[-]."),
                        "value={value}, delta={delta}, factor={factor}: {q}"
                    );
                }
            }
        }
    }

    #[test]
    fn constant_transfer_facts_chain_but_input_and_unknown_writes_invalidate_them() {
        let (_, q) = check("[-]->[-]<[->+<]>+[-].<.", &[]);
        assert!(!q.contains("+[-]"));
        for value in [0, 1, 2, 127, 255] {
            let (_, q) = check("[-]+,[->+<]>.<.", &[value]);
            assert!(q.contains("[->+<]"));
            let (_, q) = check("[-]>[-]+<,[->+<]>[->+<]>.<.", &[value]);
            assert_eq!(q.matches("[->+<]").count(), 2);
        }
    }

    #[test]
    fn transfer_summary_rejects_even_deltas_and_unknown_coordinates() {
        assert_eq!(transfer_iterations(&parse("->+<"), 128, 0), Some(128));
        assert!(transfer_iterations(&parse("--"), 2, 0).is_none());
        assert!(transfer_iterations(&parse("->+<"), 1, isize::MAX).is_none());
        for inner in ["->+", "-.,", "-[->+<]"] {
            assert!(transfer_iterations(&parse(inner), 1, 0).is_none());
        }
    }

    #[test]
    fn transfer_scratch_zero_survives_loops_without_assuming_a_first_iteration() {
        for value in [0, 1, 2, 127, 255] {
            let (_, q) = check(",>[-]<[->[->+<]<]>[-].", &[value]);
            assert!(!q.ends_with("[-]."));
            let (_, q) = check(",>,<[->[->+<]<]>[-].", &[value, 255]);
            assert!(q.ends_with("[-]."));
        }
        let (_, q) = check("[-]+>,<[->[->+<]<]>[-].", &[255]);
        assert!(!q.ends_with("[-]."));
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
