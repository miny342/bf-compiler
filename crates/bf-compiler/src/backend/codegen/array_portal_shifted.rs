//! Recognize closed scalar address calculations without changing public CIR.
//! All 256 inputs are checked; unknown inputs, observable scratch, aliasing
//! and nonterminating arithmetic keep their original numeric calculation.
use super::*;
use crate::cir::effects::{self, Effect};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug)]
pub(in super::super) struct ShiftedIndex {
    pub source: Address,
    pub shift: usize,
    pub constant: u8,
}

fn read(state: &[Option<u8>], a: Address) -> Option<u8> {
    let Address::Frame(slot) = a else { return None };
    state.get(slot.index()).copied().flatten()
}
fn write(state: &mut [Option<u8>], a: Address, value: u8) -> Option<()> {
    let Address::Frame(slot) = a else { return None };
    *state.get_mut(slot.index())? = Some(value);
    Some(())
}
fn execute(body: &[FrameInstruction], state: &mut [Option<u8>], budget: &mut usize) -> Option<()> {
    use FrameInstruction as I;
    for i in body {
        *budget = budget.checked_sub(1)?;
        match i {
            I::Set { dst, value } => write(state, *dst, *value)?,
            I::AddConst { dst, value } => {
                write(state, *dst, read(state, *dst)?.wrapping_add(*value))?
            }
            I::Nonzero {
                src,
                dst,
                adjustment,
                true_value,
                false_value,
            } => {
                let value = read(state, *src)?.wrapping_add(*adjustment);
                write(
                    state,
                    *dst,
                    if value != 0 {
                        *true_value
                    } else {
                        *false_value
                    },
                )?;
            }
            I::Copy { src, dst } => write(state, *dst, read(state, *src)?)?,
            I::Transfer { src, targets } => {
                let value = read(state, *src)?;
                for t in targets {
                    write(
                        state,
                        t.dst,
                        read(state, t.dst)?.wrapping_add(value.wrapping_mul(t.factor)),
                    )?;
                }
                write(state, *src, 0)?;
            }
            I::Compare {
                left,
                right,
                dst,
                true_value,
                false_value,
            } => {
                let yes = read(state, *left)? < read(state, *right)?;
                write(state, *left, 0)?;
                write(state, *right, 0)?;
                write(state, *dst, if yes { *true_value } else { *false_value })?;
            }
            I::Branch {
                condition,
                then_body,
                else_body,
            } => {
                let yes = read(state, *condition)? != 0;
                write(state, *condition, 0)?;
                execute(if yes { then_body } else { else_body }, state, budget)?;
                write(state, *condition, 0)?;
            }
            I::Loop { condition, body } => {
                while read(state, *condition)? != 0 {
                    *budget = budget.checked_sub(1)?;
                    execute(body, state, budget)?;
                }
            }
            _ => return None,
        }
    }
    Some(())
}

fn written(body: &[FrameInstruction], out: &mut Vec<Address>) {
    for i in body {
        effects::instruction(i, |effect| match effect {
            Effect::Write(ValueOperand::Cell(a)) | Effect::Clobber(a) => out.push(a),
            _ => {}
        });
        match i {
            FrameInstruction::Loop { body, .. } => written(body, out),
            FrameInstruction::Branch {
                then_body,
                else_body,
                ..
            } => {
                written(then_body, out);
                written(else_body, out);
            }
            _ => {}
        }
    }
}

fn fact(state: &mut [Option<u8>], a: Address, value: Option<u8>) {
    if let Address::Frame(s) = a {
        state[s.index()] = value;
    }
}
fn join(a: &mut [Option<u8>], b: &[Option<u8>]) {
    for (a, b) in a.iter_mut().zip(b) {
        if a != b {
            *a = None;
        }
    }
}
/// Conservative byte constants. Unknown loop counts widen to a fixed point;
/// aliasing follows the snapshot/write order of the public CIR interpreter.
fn facts(xs: &[FrameInstruction], state: &mut [Option<u8>]) {
    use FrameInstruction as I;
    for x in xs {
        match x {
            I::Set { dst, value } => fact(state, *dst, Some(*value)),
            I::AddConst { dst, value } => fact(
                state,
                *dst,
                read(state, *dst).map(|v| v.wrapping_add(*value)),
            ),
            I::Nonzero {
                src,
                dst,
                adjustment,
                true_value,
                false_value,
            } => {
                let v = read(state, *src).map(|v| {
                    if v.wrapping_add(*adjustment) != 0 {
                        *true_value
                    } else {
                        *false_value
                    }
                });
                fact(state, *dst, v);
            }
            I::Copy { src, dst } => fact(state, *dst, read(state, *src)),
            I::Input { dst } => fact(state, *dst, None),
            I::Transfer { src, targets } => {
                let v = read(state, *src);
                for t in targets {
                    if t.factor != 0 {
                        let next = read(state, t.dst)
                            .zip(v)
                            .map(|(a, b)| a.wrapping_add(b.wrapping_mul(t.factor)));
                        fact(state, t.dst, next);
                    }
                }
                fact(state, *src, Some(0));
            }
            I::Compare {
                left,
                right,
                dst,
                true_value,
                false_value,
            } => {
                let v = read(state, *left)
                    .zip(read(state, *right))
                    .map(|(a, b)| if a < b { *true_value } else { *false_value });
                fact(state, *left, Some(0));
                fact(state, *right, Some(0));
                fact(state, *dst, v);
            }
            I::SubWithBorrow {
                left,
                right,
                difference,
                borrow,
                true_value,
                false_value,
            } => {
                let v = read(state, *left).zip(read(state, *right));
                fact(state, *left, Some(0));
                fact(state, *right, Some(0));
                fact(state, *difference, v.map(|(a, b)| a.wrapping_sub(b)));
                fact(
                    state,
                    *borrow,
                    v.map(|(a, b)| if a < b { *true_value } else { *false_value }),
                );
            }
            I::Branch {
                condition,
                then_body,
                else_body,
            } => {
                let v = read(state, *condition);
                fact(state, *condition, Some(0));
                if let Some(v) = v {
                    facts(if v == 0 { else_body } else { then_body }, state);
                } else {
                    let mut other = state.to_vec();
                    facts(then_body, state);
                    facts(else_body, &mut other);
                    join(state, &other);
                }
                fact(state, *condition, Some(0));
            }
            I::Loop { condition, body } => {
                if read(state, *condition) == Some(0) {
                    continue;
                }
                let entry = state.to_vec();
                loop {
                    let before = state.to_vec();
                    let mut after = before.clone();
                    facts(body, &mut after);
                    join(&mut after, &entry);
                    join(state, &after);
                    if *state == before {
                        break;
                    }
                }
                fact(state, *condition, Some(0));
            }
            I::AggregateCopy { .. } | I::Output { .. } => {}
        }
    }
}

/// A greatest fixed point of nonparameter zero slots. They start at zero,
/// and every continuation preserves zero at its boundary. This proves the
/// implicit zero restore lane of generic carry loops even after slot reuse.
pub(super) fn stable_zeros(p: &ContinuationProgram) -> HashMap<FunctionId, BTreeSet<FrameSlot>> {
    p.functions()
        .iter()
        .map(|f| {
            let mut zero = (0..f.frame_slots())
                .map(FrameSlot::new)
                .collect::<BTreeSet<_>>();
            for parameter in f.parameter_locations() {
                if let ParameterLocation::Cell(s) = parameter {
                    zero.remove(s);
                }
            }
            loop {
                let before = zero.clone();
                for c in p.continuations().iter().filter(|c| c.function() == f.id()) {
                    let mut state = (0..f.frame_slots())
                        .map(|s| before.contains(&FrameSlot::new(s)).then_some(0))
                        .collect::<Vec<_>>();
                    facts(c.body(), &mut state);
                    effects::terminator(c.terminator(), |effect| match effect {
                        Effect::Write(ValueOperand::Cell(a)) => fact(&mut state, a, None),
                        Effect::Clobber(a) => fact(&mut state, a, Some(0)),
                        _ => {}
                    });
                    zero.retain(|s| state[s.index()] == Some(0));
                }
                if zero == before {
                    break;
                }
            }
            (f.id(), zero)
        })
        .collect()
}

pub(super) fn match_shifted_index(
    c: &Continuation,
    r: &Request,
    slots: usize,
    live: &lifetime::Plan<'_>,
    zero: &BTreeSet<FrameSlot>,
) -> Option<ShiftedIndex> {
    if !matches!(r.region, AggregateRegion::Global(_)) {
        return None;
    }
    let high = r.high?;
    if !matches!(r.low, Address::Frame(_)) || !matches!(high, Address::Frame(_)) {
        return None;
    }
    let (last, prefix) = c.body().split_last()?;
    let source = match last {
        FrameInstruction::Loop { condition, .. } => *condition,
        FrameInstruction::Transfer { src, .. } => *src,
        _ => return None,
    };
    if source == r.low || source == high {
        return None;
    }
    let mut initial = (0..slots)
        .map(|s| zero.contains(&FrameSlot::new(s)).then_some(0))
        .collect::<Vec<_>>();
    facts(prefix, &mut initial);
    if read(&initial, high)? != 0 {
        return None;
    }
    let constant = read(&initial, r.low)?;
    let mut arithmetic = true;
    crate::cir::operands::map_body(&mut [last.clone()], &mut |a| {
        arithmetic &= matches!(a, Address::Frame(_));
    });
    if !arithmetic {
        return None;
    }
    let mut writes = vec![r.low, high, source];
    written(std::slice::from_ref(last), &mut writes);
    if [r.low, high, source]
        .into_iter()
        .any(|a| !live.terminal_dead(c.id(), a))
        || r.input.is_some_and(|a| writes.contains(&a))
    {
        return None;
    }
    // A restore lane can be live solely because later arithmetic expects its
    // known zero. Removing the kernel is safe if every input leaves it intact.
    let preserved = writes
        .into_iter()
        .filter(|&a| !live.terminal_dead(c.id(), a))
        .collect::<Vec<_>>();
    let value = |input| {
        let mut state = initial.clone();
        write(&mut state, source, input)?;
        execute(std::slice::from_ref(last), &mut state, &mut 16_384)?;
        if read(&state, source)? != 0 {
            return None;
        }
        for &a in &preserved {
            if read(&state, a)? != read(&initial, a)? {
                return None;
            }
        }
        Some(u16::from(read(&state, r.low)?) | (u16::from(read(&state, high)?) << 8))
    };
    if value(0)? != u16::from(constant) {
        return None;
    }
    let stride = value(1)?.checked_sub(u16::from(constant))?;
    if !(2..=256).contains(&stride) || !stride.is_power_of_two() || u16::from(constant) >= stride {
        return None;
    }
    for i in 2..=255u16 {
        if value(i as u8)? != i * stride + u16::from(constant) {
            return None;
        }
    }
    Some(ShiftedIndex {
        source,
        shift: stride.trailing_zeros() as usize,
        constant,
    })
}

#[cfg(test)]
#[path = "tests/portal_shifted.rs"]
mod tests;
