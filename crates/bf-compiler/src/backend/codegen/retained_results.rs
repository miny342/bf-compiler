//! A scalar result may survive in the spare tail of its saved resume packet.
//! The unique resume consumes it before scratch use. No negative/free packet
//! may retain data: dispatcher and portal polling use those cells as guards.
use super::*;

pub(super) fn preferred_source(
    program: &ContinuationProgram,
    function: FunctionId,
) -> Option<FrameSlot> {
    if function == program.main() || program.function(function)?.return_type() != ValueType::Cell {
        return None;
    }
    let mut source = None;
    for c in program
        .continuations()
        .iter()
        .filter(|c| c.function() == function)
    {
        let Terminator::Return { value } = c.terminator() else {
            continue;
        };
        let value = control::immediate_return_source(c)
            .map(|(_, v)| v)
            .or(*value);
        let Some(ValueOperand::Cell(Address::Frame(slot))) = value else {
            return None;
        };
        if source.is_some_and(|s| s != slot) {
            return None;
        }
        source = Some(slot);
    }
    source
}

#[derive(Default)]
pub(super) struct Plan {
    pub callees: HashMap<FunctionId, isize>,
    pub resumes: HashMap<ContinuationId, isize>,
}

impl Plan {
    pub(super) fn new(e: &AbiEmitter<'_>) -> Self {
        let mut plan = Self::default();
        let mut predecessors = HashMap::<ContinuationId, usize>::new();
        for c in e.program.continuations() {
            for (id, _) in c.terminator().edges() {
                *predecessors.entry(id).or_default() += 1;
            }
        }
        let entries: HashSet<_> = e.program.functions().iter().map(|f| f.entry()).collect();
        for f in e.program.functions() {
            if f.id() == e.program.main() || f.return_type() != ValueType::Cell {
                continue;
            }
            if e.return_buffers
                .as_ref()
                .is_some_and(|p| p.portal_functions.contains(&f.id()))
                || e.array_portal
                    .is_some_and(|p| p.accessors.iter().any(|a| a.function == f.id()))
                || e.wide_array
                    .is_some_and(|p| p.accessors.iter().any(|a| a.function == f.id()))
            {
                continue;
            }
            let frame = &e.layouts[&f.id()].frame;
            let caller_delta = -(frame.frame_chunks() as isize * e.config.stack_stride());
            let Some(slot) = preferred_source(e.program, f.id()) else {
                continue;
            };
            let offset = frame.frame_offset(slot);
            let relative = offset - caller_delta;
            // These are unused dispatch bits, not the portal's free-packet
            // workspace. The reserved zero itself is never a named scalar.
            if relative <= isize::from(e.dispatch_encoding.bit_width)
                || relative > e.config.chunk_cells() as isize
            {
                continue;
            }
            let mut valid = true;
            let mut resumes = Vec::new();
            for c in e.program.continuations() {
                let Terminator::Call {
                    callee, return_to, ..
                } = c.terminator()
                else {
                    continue;
                };
                if *callee != f.id() {
                    continue;
                }
                let resume = e.program.continuation(*return_to).unwrap();
                let first_use = resume.body().iter().find(|i| {
                    !matches!(
                        i,
                        FrameInstruction::Set {
                            dst: Address::Frame(_),
                            ..
                        }
                    )
                });
                let consumed = match first_use {
                    Some(
                        i @ FrameInstruction::Copy {
                            src: Address::AbiValue,
                            dst,
                        },
                    ) => {
                        matches!(
                            dst,
                            Address::Frame(_)
                                | Address::ArrayElement {
                                    array: AggregateRegion::Frame(_),
                                    ..
                                }
                        ) && e.lifetime.dead(i, Address::AbiValue)
                    }
                    Some(
                        i @ FrameInstruction::Transfer {
                            src: Address::AbiValue,
                            targets,
                        },
                    ) => {
                        targets.iter().all(|t| {
                            matches!(
                                t.dst,
                                Address::Frame(_)
                                    | Address::ArrayElement {
                                        array: AggregateRegion::Frame(_),
                                        ..
                                    }
                            )
                        }) && e.lifetime.dead(i, Address::AbiValue)
                    }
                    None => matches!(
                        resume.terminator(),
                        Terminator::Return {
                            value: Some(ValueOperand::Cell(Address::AbiValue))
                        }
                    ),
                    _ => false,
                };
                if entries.contains(return_to)
                    || predecessors.get(return_to) != Some(&1)
                    || !consumed
                {
                    valid = false;
                    break;
                }
                resumes.push(*return_to);
            }
            if valid && !resumes.is_empty() {
                plan.callees.insert(f.id(), offset);
                for resume in resumes {
                    plan.resumes.insert(resume, offset - caller_delta);
                }
            }
        }
        plan
    }
}
