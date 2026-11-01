//! Keep existing aggregate result leaves until the unique caller resume drains
//! them. Free heads, dispatcher unwind cells and portal polling guards stay zero.
use super::*;

const MAX_CELLS: usize = 64;

#[derive(Default)]
pub(super) struct Plan {
    pub callees: HashMap<FunctionId, Vec<Option<isize>>>,
    pub resumes: HashMap<ContinuationId, Vec<Option<isize>>>,
}

fn local(a: Address) -> bool {
    matches!(
        a,
        Address::Frame(_)
            | Address::ArrayElement {
                array: AggregateRegion::Frame(_),
                ..
            }
    )
}

fn returned(c: &Continuation) -> Option<ValueOperand> {
    let Terminator::Return { value } = c.terminator() else {
        return None;
    };
    control::immediate_return_source(c)
        .map(|(_, v)| v)
        .or(*value)
}

fn outbox_range(value: ValueOperand, cells: usize) -> Option<std::ops::Range<usize>> {
    match value {
        ValueOperand::Array(AggregateRegion::Outbox) => Some(0..cells),
        ValueOperand::Aggregate {
            region: AggregateRegion::Outbox,
            offset,
            cells,
        } => Some(offset..offset + cells),
        _ => None,
    }
}

/// No scratch is allowed before these leaves are drained. In particular an
/// aggregate Copy is safe only when every source leaf is dead, so its lowering
/// neither clears nor uses Restore. Original instruction identities are kept.
fn consumed_prefix(e: &AbiEmitter<'_>, c: &Continuation, cells: usize) -> Vec<bool> {
    let mut consumed = vec![false; cells];
    for i in &c.body()[..e.return_body_length(c)] {
        match i {
            FrameInstruction::Set {
                dst: Address::Frame(_),
                ..
            } => {}
            FrameInstruction::Copy {
                src:
                    source @ Address::ArrayElement {
                        array: AggregateRegion::Outbox,
                        index,
                    },
                dst,
            } if local(*dst) && e.lifetime.dead(i, *source) && *index < cells => {
                consumed[*index] = true
            }
            FrameInstruction::Transfer {
                src:
                    source @ Address::ArrayElement {
                        array: AggregateRegion::Outbox,
                        index,
                    },
                targets,
            } if targets.iter().all(|t| local(t.dst))
                && e.lifetime.dead(i, *source)
                && *index < cells =>
            {
                consumed[*index] = true
            }
            FrameInstruction::AggregateCopy {
                src: AggregateRegion::Outbox,
                dst: AggregateRegion::Frame(_),
                cells: copied,
            } if *copied <= cells
                && (0..*copied).all(|index| {
                    e.lifetime.dead(
                        i,
                        Address::ArrayElement {
                            array: AggregateRegion::Outbox,
                            index,
                        },
                    )
                }) =>
            {
                consumed[..*copied].fill(true)
            }
            _ => return consumed,
        }
    }
    if let Some(value) = returned(c)
        && let Some(range) = outbox_range(value, cells)
    {
        for index in range.filter(|&i| i < cells) {
            consumed[index] = true;
        }
    }
    consumed
}

/// After Return the dispatcher closes its old bit brackets on the next free
/// chunk, then polls portal guards. No other free data is read until resume.
fn safe_leaf(config: AbiConfig, bits: u8, guards: [isize; 2], offset: isize) -> bool {
    let stride = config.stride() as isize;
    let bits = isize::from(bits);
    if offset.rem_euclid(stride) == 0 {
        return false;
    }
    if offset > 0 {
        return offset > bits + 1 && offset <= config.chunk_cells() as isize;
    }
    if (-stride..=-stride + bits).contains(&offset) {
        return false;
    }
    !guards.contains(&offset)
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
            let cells = match f.return_type() {
                ValueType::Array(n) | ValueType::Aggregate { cells: n } => n,
                _ => continue,
            };
            if f.id() == e.program.main()
                || cells == 0
                || cells > MAX_CELLS
                || e.return_buffers
                    .as_ref()
                    .is_some_and(|p| p.portal_functions.contains(&f.id()))
                || e.array_portal
                    .is_some_and(|p| p.accessors.iter().any(|a| a.function == f.id()))
                || e.wide_array
                    .is_some_and(|p| p.accessors.iter().any(|a| a.function == f.id()))
            {
                continue;
            }
            let mut sources = Vec::new();
            let mut valid = true;
            // Prefer an existing incoming result: forwarding functions need no
            // new private outbox and no extra move on that return path.
            for c in e
                .program
                .continuations()
                .iter()
                .filter(|c| c.function() == f.id())
            {
                if !matches!(c.terminator(), Terminator::Return { .. }) {
                    continue;
                }
                let Some(
                    v @ (ValueOperand::Array(AggregateRegion::Frame(_) | AggregateRegion::Outbox)
                    | ValueOperand::Aggregate {
                        region: AggregateRegion::Frame(_) | AggregateRegion::Outbox,
                        ..
                    }),
                ) = returned(c)
                else {
                    valid = false;
                    break;
                };
                let offsets = (0..cells)
                    .map(
                        |i| match e.value_operand_element_location(v, i, f.id()).unwrap() {
                            Location::Relative(offset) => offset,
                            _ => unreachable!(),
                        },
                    )
                    .collect::<Vec<_>>();
                sources.push((outbox_range(v, cells).is_some(), offsets));
            }
            if !valid || sources.is_empty() {
                continue;
            }
            sources.sort_by_key(|(outbox, _)| !*outbox);
            let mut resumes = Vec::new();
            let mut consumed = vec![true; cells];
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
                if entries.contains(return_to) || predecessors.get(return_to) != Some(&1) {
                    valid = false;
                    break;
                }
                let prefix = consumed_prefix(e, e.program.continuation(*return_to).unwrap(), cells);
                for (keep, available) in consumed.iter_mut().zip(prefix) {
                    *keep &= available;
                }
                resumes.push(*return_to);
            }
            if !valid || resumes.is_empty() {
                continue;
            }
            let frame = &e.layouts[&f.id()].frame;
            let caller_delta = -(frame.frame_chunks() as isize * e.config.stack_stride());
            let targets = (0..cells)
                .map(|index| {
                    if !consumed[index] {
                        return None;
                    }
                    sources
                        .iter()
                        .map(|(_, offsets)| offsets[index])
                        .find(|&target| {
                            if !safe_leaf(
                                e.config,
                                e.dispatch_encoding.bit_width,
                                e.array_idle_guard_offsets(),
                                target - caller_delta,
                            ) {
                                return false;
                            }
                            // A return subrange can overlap a different return's
                            // leaves. Never overwrite a not-yet-read source.
                            sources.iter().all(|(_, offsets)| {
                                offsets
                                    .iter()
                                    .enumerate()
                                    .all(|(other, &src)| other == index || src != target)
                            })
                        })
                })
                .collect::<Vec<_>>();
            if targets.iter().all(Option::is_none) {
                continue;
            }
            let relative = targets
                .iter()
                .map(|t| t.map(|o| o - caller_delta))
                .collect::<Vec<_>>();
            for resume in resumes {
                plan.resumes.insert(resume, relative.clone());
            }
            plan.callees.insert(f.id(), targets);
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_data_cannot_trigger_old_bit_brackets_or_portal_polling() {
        let config = AbiConfig::new(16).unwrap();
        let allowed = |offset| safe_leaf(config, 13, [-33, -24], offset);
        for offset in [
            -85, -68, -51, -34, -33, -24, -17, -16, -4, 0, 1, 13, 14, 17, 18,
        ] {
            assert!(!allowed(offset), "protected {offset}");
        }
        // The lane after the unwind bits is never inspected by the
        // dispatcher, unlike the current packet's reserved zero at +14.
        for offset in [-50, -35, -32, -25, -23, -18, -3, -2, -1, 15, 16] {
            assert!(allowed(offset), "available {offset}");
        }
    }
}
