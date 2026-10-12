//! Experimental scalar portals. The backend's private call descriptors keep
//! ordinary return packets and return lanes; they are never exported as CIR.
//! Global array roots reserve PC | index workspace | request header. Local
//! arrays instead borrow the helper's free packet window during the access.
//! Resolvers run after the main dispatch brackets close, preserving the PC.
use super::*;

#[path = "array_portal_local.rs"]
mod local;

#[path = "array_portal_shared.rs"]
mod shared;

const PENDING: isize = 35;
const MODE: isize = 36;
const RESTORE: isize = 37;
const VALUE: isize = 38;
const LOW: isize = 39;
const HIGH: isize = 40;
const PAGE_LOW: isize = 41;
const PAGE_HIGH: isize = 42;
const RETURN_LOW: isize = 43;
const RETURN_HIGH: isize = 44;
const FLAG: isize = 45;
const TEMP: isize = 47;
// MODE is transported numerically; the selected page expands it once.
// The three one-hot flags reuse resolver scratch after routing. Byte payload
// countdown uses BIT_FLAG so it does not overwrite EXCHANGE (the TEMP lane).
const READ: isize = FLAG;
const WRITE: isize = 46;
const EXCHANGE: isize = TEMP;
const BITS: isize = 19;
const BIT_FLAG: isize = 28;
const DIGIT_HIGH_CARRY: &[isize] = &[MODE, RESTORE, LOW, HIGH, PAGE_LOW];
const DIGIT_LOW_CARRY: &[isize] = &[MODE, RESTORE, LOW, PAGE_LOW, RETURN_HIGH];
const BYTE_HIGH_CARRY: &[isize] = &[MODE, RESTORE, LOW, HIGH];
const BYTE_LOW_CARRY: &[isize] = &[MODE, RESTORE, LOW, RETURN_HIGH];
const LOW_RETURN_CARRY: &[isize] = &[VALUE, RETURN_HIGH];
const HIGH_RETURN_CARRY: &[isize] = &[VALUE];

#[derive(Debug, Clone, Copy)]
pub(super) struct Accessor {
    pub function: FunctionId,
    pub entry: ContinuationId,
    pub resume: ContinuationId,
    pub region: AggregateRegion,
    pub owner: Option<FunctionId>,
    pub cells: usize,
}

pub(super) struct Plan {
    pub program: ContinuationProgram,
    pub accessors: Vec<Accessor>,
    pub legacy_locals: HashMap<FunctionId, std::collections::BTreeSet<crate::FrameAggregateId>>,
    pub constants: HashMap<ContinuationId, [Option<u8>; 4]>,
}

struct Request {
    region: AggregateRegion,
    low: Address,
    high: Option<Address>,
    input: Option<Address>,
    output: Option<Address>,
    mode: u8,
    return_to: ContinuationId,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SharedRequest {
    caller: FunctionId,
    mode: u8,
    sources: [Option<Address>; 4],
    consume: [bool; 4],
}

fn cell(operand: ValueOperand) -> Address {
    match operand {
        ValueOperand::Cell(a) => a,
        ValueOperand::Array(array) => Address::ArrayElement { array, index: 0 },
        ValueOperand::Aggregate {
            region: array,
            offset: index,
            ..
        } => Address::ArrayElement { array, index },
    }
}

fn request(t: &Terminator) -> Option<Request> {
    let (region, low, high, input, output, mode, return_to) = match *t {
        Terminator::ArrayLoad {
            array,
            index,
            destination,
            return_to,
        } => (array, index, None, None, Some(destination), 0, return_to),
        Terminator::ArrayStore {
            array,
            index,
            value,
            return_to,
        } => (array, index, None, Some(value), None, 1, return_to),
        Terminator::AggregateLoad {
            source,
            offset,
            destination,
            cells: 1,
            return_to,
        } => (
            source,
            offset.low,
            Some(offset.high),
            None,
            Some(cell(destination)),
            0,
            return_to,
        ),
        Terminator::AggregateStore {
            destination,
            offset,
            source,
            cells: 1,
            return_to,
        } => (
            destination,
            offset.low,
            Some(offset.high),
            Some(cell(source)),
            None,
            1,
            return_to,
        ),
        Terminator::AggregateExchange {
            region,
            offset,
            source,
            destination,
            return_to,
        } => (
            region,
            offset.low,
            Some(offset.high),
            Some(source),
            Some(destination),
            2,
            return_to,
        ),
        _ => return None,
    };
    Some(Request {
        region,
        low,
        high,
        input,
        output,
        mode,
        return_to,
    })
}

impl Plan {
    pub fn new(original: &ContinuationProgram) -> Result<Self, AbiCodegenError> {
        let mut legacy_locals = HashMap::<_, std::collections::BTreeSet<_>>::new();
        for c in original.continuations() {
            if request(c.terminator()).is_some() {
                continue;
            }
            let region = match *c.terminator() {
                Terminator::ArrayLoad { array, .. } | Terminator::ArrayStore { array, .. } => array,
                Terminator::AggregateLoad { source, .. } => source,
                Terminator::AggregateStore { destination, .. } => destination,
                Terminator::AggregateExchange { region, .. } => region,
                _ => continue,
            };
            if let AggregateRegion::Frame(a) = region {
                legacy_locals.entry(c.function()).or_default().insert(a);
            }
        }
        let mut functions = original.functions().to_vec();
        let mut continuations = Vec::new();
        let mut accessors = Vec::<Accessor>::new();
        let mut constants = HashMap::new();
        let mut saved_values = HashMap::new();
        let lifetime = lifetime::Plan::new(original);
        let mut slots = functions
            .iter()
            .map(|f| (f.id(), f.frame_slots()))
            .collect::<HashMap<_, _>>();
        let mut next_id = u32::from(
            original
                .continuations()
                .iter()
                .map(|c| c.id().get())
                .max()
                .unwrap_or(0),
        ) + 1;
        let mut used_ids = original
            .continuations()
            .iter()
            .map(|c| c.id().get())
            .collect::<HashSet<_>>();
        let mut allocate = || {
            if next_id > u32::from(u16::MAX) {
                return allocate_hidden_id(&mut used_ids);
            }
            let id = u16::try_from(next_id)
                .ok()
                .and_then(ContinuationId::new)
                .ok_or(AbiCodegenError::ContinuationIdsExhausted)?;
            next_id += 1;
            used_ids.insert(id.get());
            Ok::<_, AbiCodegenError>(id)
        };
        let mut next_function = functions.iter().map(|f| f.id().index()).max().unwrap_or(0) + 1;
        for c in original.continuations() {
            let Some(r) = request(c.terminator()) else {
                continuations.push(c.clone());
                continue;
            };
            let cells = match r.region {
                AggregateRegion::Global(g) => match original.global(g).unwrap().value_type() {
                    ValueType::Array(n) | ValueType::Aggregate { cells: n } => n,
                    _ => unreachable!(),
                },
                AggregateRegion::Frame(a) => original
                    .function(c.function())
                    .unwrap()
                    .frame_aggregate(a)
                    .unwrap()
                    .cells(),
                AggregateRegion::Outbox => {
                    continuations.push(c.clone());
                    continue;
                }
            };
            if cells == 0 {
                continuations.push(c.clone());
                continue;
            }
            let owner = matches!(r.region, AggregateRegion::Frame(_)).then_some(c.function());
            let accessor = if let Some(a) = accessors
                .iter()
                .find(|a| a.region == r.region && a.owner == owner)
            {
                *a
            } else {
                let function = FunctionId::new(next_function);
                next_function += 1;
                let entry = allocate()?;
                let resume = allocate()?;
                let a = Accessor {
                    function,
                    entry,
                    resume,
                    region: r.region,
                    owner,
                    cells,
                };
                accessors.push(a);
                functions.push(
                    FunctionDescriptor::new(
                        function,
                        (0..4).map(FrameSlot::new).collect(),
                        4,
                        ValueType::Cell,
                        entry,
                    )
                    .with_name(format!(
                        "array_portal_{:?}_{}",
                        r.region,
                        c.function().index()
                    )),
                );
                // A global read marks this helper's global-context eligibility
                // for the ordinary call graph planner. These private bodies
                // are replaced by the native portal emitter, never interpreted.
                let body = if let AggregateRegion::Global(array) = r.region {
                    vec![FrameInstruction::Copy {
                        src: Address::ArrayElement {
                            array: AggregateRegion::Global(array),
                            index: 0,
                        },
                        dst: Address::AbiValue,
                    }]
                } else {
                    vec![]
                };
                continuations.push(Continuation::new(
                    entry,
                    function,
                    body,
                    Terminator::Goto { target: resume },
                ));
                continuations.push(Continuation::new(
                    resume,
                    function,
                    vec![],
                    Terminator::Return {
                        value: Some(ValueOperand::Cell(Address::AbiValue)),
                    },
                ));
                a
            };
            let preserve_value = r.output != Some(Address::AbiValue)
                && !lifetime.terminal_dead(c.id(), Address::AbiValue);
            let saved = preserve_value.then(|| {
                *saved_values.entry(c.function()).or_insert_with(|| {
                    let count = slots.get_mut(&c.function()).unwrap();
                    let address = Address::Frame(FrameSlot::new(*count));
                    *count += 1;
                    address
                })
            });
            let mut body = c.body().to_vec();
            if let Some(saved) = saved {
                body.push(FrameInstruction::Copy {
                    src: Address::AbiValue,
                    dst: saved,
                });
            }
            constants.insert(
                c.id(),
                [
                    None,
                    r.high.is_none().then_some(0),
                    Some(r.mode),
                    r.input.is_none().then_some(0),
                ],
            );
            let resume = allocate()?;
            // Private CIR needs typed operands, while native call emission
            // writes these constant parameters directly into the callee.
            let args = [
                r.low,
                r.high.unwrap_or(r.low),
                r.low,
                r.input.unwrap_or(r.low),
            ]
            .map(ValueOperand::Cell)
            .to_vec();
            continuations.push(
                Continuation::new(
                    c.id(),
                    c.function(),
                    body,
                    Terminator::Call {
                        callee: accessor.function,
                        arguments: args,
                        return_to: resume,
                    },
                )
                .with_source_spans(c.body_sources().to_vec(), c.terminator_source()),
            );
            let mut resume_body = r
                .output
                .map(|dst| FrameInstruction::Copy {
                    src: Address::AbiValue,
                    dst,
                })
                .into_iter()
                .collect::<Vec<_>>();
            if let Some(saved) = saved {
                resume_body.push(FrameInstruction::Copy {
                    src: saved,
                    dst: Address::AbiValue,
                });
            }
            continuations.push(
                Continuation::new(
                    resume,
                    c.function(),
                    resume_body,
                    Terminator::Goto {
                        target: r.return_to,
                    },
                )
                .with_source_spans(vec![], c.terminator_source()),
            );
        }
        for f in &mut functions {
            if let Some(&n) = slots.get(&f.id()) {
                *f = f.clone().with_frame_slots(n);
            }
        }
        let program = ContinuationProgram::new_with_globals(
            original.main(),
            original.globals().to_vec(),
            functions,
            continuations,
        )
        .expect("backend private portal calls must be valid")
        .with_source_files(original.source_files().to_vec());
        Ok(Self {
            program,
            accessors,
            legacy_locals,
            constants,
        })
    }
}

impl AbiEmitter<'_> {
    fn array_portal_base(&self, a: Accessor) -> Result<Location, AbiCodegenError> {
        Ok(match a.region {
            AggregateRegion::Global(g) => {
                Location::Global(self.static_layout.aggregate_base_head(g)?)
            }
            AggregateRegion::Frame(_) => {
                unreachable!("local portals use transient helper workspace")
            }
            AggregateRegion::Outbox => unreachable!(),
        })
    }

    pub(super) fn emit_array_portal_enter(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.frontier_origin = true;
        if a.owner.is_some() {
            return self.array_local_enter(a);
        }
        let root = self.array_portal_base(a)?;
        let shared = self.shared_array_portal_requests(a.function)?;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.enter",
            "array-local request",
            |e| {
                let params = std::array::from_fn::<_, 4, _>(|i| {
                    e.layout(a.function)
                        .unwrap()
                        .frame
                        .frame_offset(FrameSlot::new(i))
                });
                // Only global crossings already doing nibble transport retain the
                // digits. Local accesses and fixed direct bytes avoid decomposition.
                let digits = e.nibble_transfer
                    && e.fixed_context.is_none()
                    && matches!(a.region, AggregateRegion::Global(_));
                if let Some(requests) = &shared {
                    let Location::Global(root) = root else {
                        unreachable!()
                    };
                    e.emit_shared_array_portal_request(a, requests, root)?;
                } else {
                    for (i, dst) in [(0, LOW), (1, HIGH)] {
                        let target = match root {
                            Location::Global(p) => Location::Global(p + dst as usize),
                            Location::Relative(p) => Location::Relative(p + dst),
                        };
                        if digits && let Location::Global(p) = target {
                            let high = if i == 0 { PAGE_LOW } else { PAGE_HIGH };
                            // LOW/PAGE_LOW hold low-byte low/high digits; HIGH/PAGE_HIGH
                            // hold the page byte's low/high digits.
                            e.relative_to_global_digits(
                                params[i],
                                p,
                                Some(p - dst as usize + high as usize),
                                false,
                                "abi.portal.scalar.index",
                            )?;
                        } else {
                            e.move_location_to_zero(Location::Relative(params[i]), target);
                        }
                    }
                    for (i, dst) in [(2, MODE), (3, RESTORE)] {
                        let target = match root {
                            Location::Global(p) => Location::Global(p + dst as usize),
                            Location::Relative(p) => Location::Relative(p + dst),
                        };
                        if i == 3
                            && e.nibble_transfer
                            && e.fixed_context.is_none()
                            && let Location::Global(p) = target
                        {
                            e.relative_to_global_nibbles(
                                params[i],
                                p,
                                false,
                                "abi.portal.scalar.input",
                            )?;
                        } else {
                            e.move_location_to_zero(Location::Relative(params[i]), target);
                        }
                    }
                }
                match root {
                    Location::Global(p) => e.emit_context_to_global(p, 0),
                    Location::Relative(p) => e.migrate_context(p),
                }
                e.fixed_context = None;
                e.move_to(0);
                e.adjust(1);
                e.set_bit_code_to_zero(Location::Relative(0), a.resume);
                e.set(PENDING, if digits { 2 } else { 1 });
                e.move_to(0);
                Ok(())
            },
        )
    }

    pub(super) fn emit_array_portal_resume(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        if a.owner.is_some() {
            return self.array_local_resume(a);
        }
        let context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.frontier_origin = true;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.resume",
            "array-local return",
            |e| {
                let root = e.array_portal_base(a)?;
                // The global root PC and its head were consumed by dispatch.
                e.fixed_context = context;
                // Land directly in the ordinary outgoing lane. Staging through
                // a fifth helper local would only move this same byte again.
                let dst = e.layout(a.function)?.frame.scalar_result_offset();
                match root {
                    Location::Relative(p) => {
                        e.move_value(VALUE, dst - p);
                        e.migrate_context(-p);
                    }
                    Location::Global(p) => {
                        // Generic destructive transport uses ordinary navigation
                        // and its two-nibble option, with the normal callee origin.
                        e.emit_global_to_context(p, 0);
                        if e.nibble_transfer && context.is_none() {
                            e.move_global_to_relative_nibbles(p + VALUE as usize, dst, None);
                        } else {
                            e.move_location_to_zero(
                                Location::Global(p + VALUE as usize),
                                Location::Relative(dst),
                            );
                        }
                    }
                }
                e.move_to(0);
                e.emit_return(a.function, Some(ValueOperand::Cell(Address::AbiValue)))
            },
        )
    }

    fn array_portal_max_cells(&self, digits: bool) -> Option<usize> {
        self.array_portal?
            .accessors
            .iter()
            .filter(|a| a.owner.is_none())
            .filter(|a| {
                (self.nibble_transfer
                    && matches!(a.region, AggregateRegion::Global(_))
                    && !self
                        .fixed
                        .is_some_and(|p| p.contexts.contains_key(&a.function)))
                    == digits
            })
            .map(|a| a.cells)
            .max()
    }

    pub(super) fn emit_array_portal_kernel(&mut self) -> Result<(), AbiCodegenError> {
        let has_bytes = self.array_portal_max_cells(false).is_some();
        let has_digits = self.array_portal_max_cells(true).is_some();
        if !has_bytes && !has_digits {
            return self.emit_array_local_kernel();
        }
        self.fixed_context = None;
        self.frontier_origin = true;
        self.move_to(PENDING);
        let body = self.capture(|e| {
            e.adjust(255);
            if has_bytes && has_digits {
                e.move_to(PENDING);
                let digits = e.capture(|e| {
                    e.adjust(255);
                    e.move_to(0);
                    e.emit_array_portal_resolver(true)?;
                    e.set(TEMP, 1);
                    e.move_to(PENDING);
                    Ok(())
                })?;
                e.emit_loop(digits);
                e.set(FLAG, 1);
                e.move_to(TEMP);
                let skip = e.capture_infallible(|e| {
                    e.adjust(255);
                    e.clear(FLAG);
                    e.move_to(TEMP);
                });
                e.emit_loop(skip);
                e.emit_consuming_case(FLAG, |e| e.emit_array_portal_resolver(false))?;
            } else {
                if has_digits {
                    e.adjust(255);
                }
                e.move_to(0);
                e.emit_array_portal_resolver(has_digits)?;
            }
            e.move_to(PENDING);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.emit_array_local_kernel()
    }

    fn emit_array_portal_resolver(&mut self, digits: bool) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            if digits {
                "abi.portal.scalar.nibbles"
            } else {
                "abi.portal.scalar.bytes"
            },
            if digits {
                "page and payload binary selection"
            } else {
                "byte page and payload countdown"
            },
            |e| {
                if digits {
                    e.array_portal_digits()
                } else {
                    e.array_portal_bytes()
                }
            },
        )
    }

    fn array_portal_carry(&mut self, delta: isize, carried: &[isize]) {
        for &cell in carried {
            self.move_value(cell, cell + delta);
        }
        self.migrate_context(delta);
    }

    fn array_portal_decode(&mut self, source: isize) {
        let bits = std::array::from_fn(|i| BITS + i as isize);
        self.move_to(source);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            e.increment_contiguous_byte_bits(&bits, BITS - 1, source);
        });
        self.emit_loop(body);
        self.move_to(0);
    }

    fn array_portal_page_tree(
        &mut self,
        source: isize,
        maximum: u8,
        multiplier: isize,
        save: Option<isize>,
        carried: &[isize],
    ) -> Result<(), AbiCodegenError> {
        self.array_portal_decode(source);
        let entries = (0..=u16::from(maximum)).map(|i| (i, i)).collect::<Vec<_>>();
        self.emit_consuming_bit_tree(
            &entries,
            4,
            BITS,
            selection::BitTreeFlag {
                offset: BIT_FLAG,
                live: false,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                let Some((_, n)) = entry else {
                    return Ok(());
                };
                if n != 0 {
                    e.array_portal_carry(isize::try_from(n).unwrap() * multiplier, carried);
                }
                if let Some(save) = save {
                    e.set(save, n as u8);
                }
                e.move_to(0);
                Ok(())
            },
        )?;
        self.move_to(0);
        Ok(())
    }

    fn array_portal_digits(&mut self) -> Result<(), AbiCodegenError> {
        let page = aggregate_page_portal_offset(1, self.config)? as isize;
        let maximum_page = (self.array_portal_max_cells(true).unwrap() - 1) / 256;
        if maximum_page >= 16 {
            self.array_portal_page_tree(
                PAGE_HIGH,
                (maximum_page / 16) as u8,
                16 * page,
                Some(RETURN_HIGH),
                DIGIT_HIGH_CARRY,
            )?;
        }
        if maximum_page > 0 {
            self.array_portal_page_tree(
                HIGH,
                maximum_page.min(15) as u8,
                page,
                Some(RETURN_LOW),
                DIGIT_LOW_CARRY,
            )?;
        }
        self.array_portal_operation_flags()?;
        // Decode the low payload digit, stage it outside the byte decoder,
        // then decode the high digit into the same contiguous workspace.
        self.array_portal_decode(LOW);
        for i in 0..4 {
            self.move_value(BITS + i, 29 + i);
        }
        self.array_portal_decode(PAGE_LOW);
        for i in (0..4).rev() {
            self.move_value(BITS + i, BITS + 4 + i);
        }
        for i in 0..4 {
            self.move_value(29 + i, BITS + i);
        }
        let max_cells = self.array_portal_max_cells(true).unwrap().min(256);
        let entries = (0..max_cells as u16).map(|i| (i, i)).collect::<Vec<_>>();
        self.emit_consuming_bit_tree(
            &entries,
            8,
            BITS,
            selection::BitTreeFlag {
                offset: BIT_FLAG,
                live: false,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                if let Some((_, index)) = entry {
                    e.array_portal_payload(index as usize)?;
                }
                Ok(())
            },
        )?;
        self.move_to(0);
        if maximum_page > 0 {
            self.array_portal_page_tree(
                RETURN_LOW,
                maximum_page.min(15) as u8,
                -page,
                None,
                LOW_RETURN_CARRY,
            )?;
        }
        if maximum_page >= 16 {
            self.array_portal_page_tree(
                RETURN_HIGH,
                (maximum_page / 16) as u8,
                -16 * page,
                None,
                HIGH_RETURN_CARRY,
            )?;
        }
        Ok(())
    }

    fn array_portal_page_countdown(
        &mut self,
        source: isize,
        maximum: u8,
        multiplier: isize,
        save: Option<isize>,
        carried: &[isize],
    ) -> Result<(), AbiCodegenError> {
        self.set(BIT_FLAG, 1);
        self.emit_consuming_countdown(source, maximum, 0, &mut |_| Ok(()), &mut |e, n| {
            e.emit_consuming_case(BIT_FLAG, |e| {
                if n != 0 {
                    e.array_portal_carry(isize::from(n) * multiplier, carried);
                }
                if let Some(save) = save {
                    e.set(save, n);
                }
                Ok(())
            })
        })
    }

    fn array_portal_bytes(&mut self) -> Result<(), AbiCodegenError> {
        let maximum_cells = self.array_portal_max_cells(false).unwrap();
        let maximum_page = (maximum_cells - 1) / 256;
        let page = aggregate_page_portal_offset(1, self.config)? as isize;
        if maximum_page > 0 {
            // Split the byte once; jump to a page in at most two selections.
            // Walking while carrying the remaining byte and return counter
            // would introduce quadratic transfer work in the page number.
            self.set(TEMP, 1);
            self.emit_consuming_countdown(
                HIGH,
                maximum_page as u8,
                0,
                &mut |_| Ok(()),
                &mut |e, n| {
                    e.emit_consuming_case(TEMP, |e| {
                        e.set(PAGE_LOW, n % 16);
                        e.set(PAGE_HIGH, n / 16);
                        Ok(())
                    })
                },
            )?;
            self.move_value(PAGE_LOW, HIGH);
            if maximum_page >= 16 {
                self.array_portal_page_countdown(
                    PAGE_HIGH,
                    (maximum_page / 16) as u8,
                    16 * page,
                    Some(RETURN_HIGH),
                    BYTE_HIGH_CARRY,
                )?;
            }
            self.array_portal_page_countdown(
                HIGH,
                maximum_page.min(15) as u8,
                page,
                Some(RETURN_LOW),
                BYTE_LOW_CARRY,
            )?;
        }
        self.array_portal_operation_flags()?;
        self.set(BIT_FLAG, 1);
        let maximum = maximum_cells.min(256) - 1;
        self.emit_consuming_countdown(LOW, maximum as u8, 0, &mut |_| Ok(()), &mut |e, index| {
            e.emit_consuming_case(BIT_FLAG, |e| e.array_portal_payload(usize::from(index)))
        })?;
        if maximum_page > 0 {
            self.array_portal_page_countdown(
                RETURN_LOW,
                maximum_page.min(15) as u8,
                -page,
                None,
                LOW_RETURN_CARRY,
            )?;
            if maximum_page >= 16 {
                self.array_portal_page_countdown(
                    RETURN_HIGH,
                    (maximum_page / 16) as u8,
                    -16 * page,
                    None,
                    HIGH_RETURN_CARRY,
                )?;
            }
        }
        self.move_to(0);
        Ok(())
    }

    fn array_portal_operation_flags(&mut self) -> Result<(), AbiCodegenError> {
        // All operation flags are zero here. Carry MODE alone until after
        // page selection, then decode once outside the duplicated leaves.
        self.move_to(READ);
        self.adjust(1);
        self.move_to(MODE);
        let nonread = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_to(READ);
            e.adjust(255);
            e.move_to(WRITE);
            e.adjust(1);
            e.move_to(MODE);
            let exchange = e.capture_infallible(|e| {
                e.adjust(255);
                e.move_to(WRITE);
                e.adjust(255);
                e.move_to(EXCHANGE);
                e.adjust(1);
                e.move_to(MODE);
            });
            e.emit_loop(exchange);
            e.move_to(MODE);
        });
        self.emit_loop(nonread);
        self.move_to(0);
        Ok(())
    }

    fn array_portal_payload(&mut self, index: usize) -> Result<(), AbiCodegenError> {
        let target = aggregate_element_physical_offset(index, self.config)? as isize;
        // Exactly one flag is 1. Each destructive if consumes its flag; all
        // operation lanes are zero before page return and the next request.
        self.emit_consuming_case(READ, |e| {
            e.move_to(target);
            let read = e.capture_infallible(|e| {
                e.adjust(255);
                e.move_to(VALUE);
                e.adjust(1);
                e.move_to(RESTORE);
                e.adjust(1);
                e.move_to(target);
            });
            e.emit_loop(read);
            Ok(())
        })?;
        self.emit_consuming_case(WRITE, |e| {
            e.clear(target);
            Ok(())
        })?;
        self.emit_consuming_case(EXCHANGE, |e| {
            // VALUE was drained by the previous array-return entry.
            e.move_static_value(target, VALUE, 1);
            Ok(())
        })?;
        // Every selected operation leaves target zero: read/exchange consume
        // it, write clears it. No second destination clear is necessary.
        self.move_static_value(RESTORE, target, 1);
        self.move_to(0);
        Ok(())
    }
}
