//! Global-only 24-bit portal prototype. One helper per region/operation/width
//! shares bank/page/slot selection; ordinary calls retain their own return PC.
//! The inline helper returns to its caller context before dispatch unwinds.
//! BFC_EVAL_WIDE_PAYLOAD_SLIDE=1 replaces 2..=8-cell payload unrolling with
//! moving loops. It shrinks generated BF at a small execution-counter cost;
//! header geometry and the default unrolled path are unchanged.
use super::*;

const LOW: isize = 51;
const MID: isize = 52;
const BANK: isize = 53;
const PAGE_LOW: isize = 54;
const PAGE_HIGH: isize = 55;
const BANK_LOW: isize = 56;
const BANK_HIGH: isize = 57;
const RETURN_PAGE_LOW: isize = 58;
const RETURN_PAGE_HIGH: isize = 59;
const RETURN_BANK_LOW: isize = 60;
const RETURN_BANK_HIGH: isize = 61;
const FLAG: isize = 62;
const VALID: isize = 63;
const TEST: isize = 64;
const RESTORE: isize = 65;
const BITS: isize = 66;
const BIT_ZERO: isize = 74;
const DATA: isize = 85;
const BANK_FORWARD: isize = 81;
const BANK_BACKWARD: isize = 82;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Load,
    Store,
    Exchange,
}

#[derive(Clone, Copy)]
pub(super) struct Accessor {
    pub entry: ContinuationId,
    pub function: FunctionId,
    region: GlobalId,
    operation: Operation,
    cells: usize,
    width: usize,
}

fn index_bytes(cells: usize, pooled: bool) -> usize {
    // Pooled requests are checked before base addition, or carry an
    // explicit valid-span precondition. Unused high bytes are therefore
    // zero; standalone portals still need all bytes to reject bad input.
    if !pooled || cells > 65536 {
        3
    } else if cells > 256 {
        2
    } else {
        1
    }
}

pub(super) struct Plan {
    pub program: ContinuationProgram,
    pub accessors: Vec<Accessor>,
    scan_banks: bool,
}

impl Plan {
    pub fn new(original: &ContinuationProgram, scan_banks: bool) -> Result<Self, AbiCodegenError> {
        let mut functions = original.functions().to_vec();
        let lifetime = lifetime::Plan::new(original);
        let mut nodes = Vec::new();
        let mut helpers = Vec::<Continuation>::new();
        let mut accessors = Vec::<Accessor>::new();
        let mut used = original
            .continuations()
            .iter()
            .map(|c| c.id().get())
            .collect::<HashSet<_>>();
        let mut next_function = functions.iter().map(|f| f.id().index()).max().unwrap_or(0) + 1;
        for c in original.continuations() {
            let (region, offset, operation, width, input, output, return_to) = match *c.terminator()
            {
                Terminator::AggregateLoad {
                    source: AggregateRegion::Global(g),
                    offset,
                    destination,
                    cells,
                    return_to,
                } if offset.bank.is_some() => (
                    g,
                    offset,
                    Operation::Load,
                    cells,
                    None,
                    Some(destination),
                    return_to,
                ),
                Terminator::AggregateStore {
                    destination: AggregateRegion::Global(g),
                    offset,
                    source,
                    cells,
                    return_to,
                } if offset.bank.is_some() => (
                    g,
                    offset,
                    Operation::Store,
                    cells,
                    Some(source),
                    None,
                    return_to,
                ),
                Terminator::AggregateExchange {
                    region: AggregateRegion::Global(g),
                    offset,
                    source,
                    destination,
                    return_to,
                } if offset.bank.is_some() => (
                    g,
                    offset,
                    Operation::Exchange,
                    1,
                    Some(ValueOperand::Cell(source)),
                    Some(ValueOperand::Cell(destination)),
                    return_to,
                ),
                _ => {
                    nodes.push(c.clone());
                    continue;
                }
            };
            let cells = match original.global(region).unwrap().value_type() {
                ValueType::Aggregate { cells } => cells,
                _ => unreachable!(),
            };
            let a = if let Some(&a) = accessors
                .iter()
                .find(|a| a.region == region && a.operation == operation && a.width == width)
            {
                a
            } else {
                let entry = allocate_hidden_id(&mut used)?;
                let function = FunctionId::new(next_function);
                next_function += 1;
                let has_input = input.is_some();
                let has_output = output.is_some();
                let aggregates = if width > 1 {
                    vec![crate::FrameAggregateDescriptor::new(
                        crate::FrameAggregateId::new(0),
                        width,
                    )]
                } else {
                    vec![]
                };
                let mut parameters = (0..index_bytes(cells, scan_banks))
                    .map(|n| ParameterLocation::Cell(FrameSlot::new(n)))
                    .collect::<Vec<_>>();
                if has_input {
                    parameters.push(if width == 1 {
                        ParameterLocation::Cell(FrameSlot::new(3))
                    } else {
                        ParameterLocation::Aggregate(crate::FrameAggregateId::new(0))
                    });
                }
                let result = if !has_output {
                    ValueType::Void
                } else if width == 1 {
                    ValueType::Cell
                } else {
                    ValueType::Aggregate { cells: width }
                };
                functions.push(
                    FunctionDescriptor::new_aggregates(
                        function, parameters, 4, aggregates, 0, result, entry,
                    )
                    .with_name(format!(
                        "wide_portal_{}_{}_{}",
                        region.index(),
                        match operation {
                            Operation::Load => "read",
                            Operation::Store => "write",
                            Operation::Exchange => "exchange",
                        },
                        width
                    )),
                );
                let value = if !has_output {
                    None
                } else if width == 1 {
                    Some(ValueOperand::Cell(Address::AbiValue))
                } else {
                    Some(ValueOperand::aggregate(
                        AggregateRegion::Frame(crate::FrameAggregateId::new(0)),
                        width,
                    ))
                };
                // Expose the global edge to the static-context planner. Native
                // emission replaces this private helper; the original IR VM
                // executes the original wide terminator instead.
                helpers.push(Continuation::new(
                    entry,
                    function,
                    vec![FrameInstruction::Copy {
                        src: Address::ArrayElement {
                            array: AggregateRegion::Global(region),
                            index: 0,
                        },
                        dst: Address::AbiValue,
                    }],
                    Terminator::Return { value },
                ));
                let a = Accessor {
                    entry,
                    function,
                    region,
                    operation,
                    cells,
                    width,
                };
                accessors.push(a);
                a
            };
            let resume = allocate_hidden_id(&mut used)?;
            let mut arguments = offset
                .addresses()
                .take(index_bytes(a.cells, scan_banks))
                .map(ValueOperand::Cell)
                .collect::<Vec<_>>();
            if let Some(source) = input {
                // A one-leaf aggregate is a valid public portal input, but
                // this specialized helper takes a scalar value parameter.
                let source = if width == 1 {
                    match source {
                        ValueOperand::Array(array) => {
                            ValueOperand::Cell(Address::ArrayElement { array, index: 0 })
                        }
                        ValueOperand::Aggregate {
                            region: array,
                            offset: index,
                            ..
                        } => ValueOperand::Cell(Address::ArrayElement { array, index }),
                        cell => cell,
                    }
                } else {
                    source
                };
                arguments.push(source);
            }
            let mut call_body = c.body().to_vec();
            let mut restored = Vec::new();
            let f = functions
                .iter_mut()
                .find(|f| f.id() == c.function())
                .unwrap();
            let mut slots = f.frame_slots();
            let mut save = |address: Address| {
                let scratch = Address::Frame(FrameSlot::new(slots));
                slots += 1;
                call_body.push(FrameInstruction::Copy {
                    src: address,
                    dst: scratch,
                });
                restored.push(FrameInstruction::Copy {
                    src: scratch,
                    dst: address,
                });
            };
            if output != Some(ValueOperand::Cell(Address::AbiValue))
                && !lifetime.terminal_dead(c.id(), Address::AbiValue)
            {
                save(Address::AbiValue);
            }
            if width > 1 && output.is_some() {
                for i in 0..f.outbox_cells() {
                    let address = Address::ArrayElement {
                        array: AggregateRegion::Outbox,
                        index: i,
                    };
                    let overwritten = match output {
                        Some(ValueOperand::Array(AggregateRegion::Outbox)) => i < width,
                        Some(ValueOperand::Aggregate {
                            region: AggregateRegion::Outbox,
                            offset,
                            ..
                        }) => (offset..offset + width).contains(&i),
                        _ => false,
                    };
                    if !overwritten && !lifetime.terminal_dead(c.id(), address) {
                        save(address);
                    }
                }
                *f = f.clone().with_outbox_cells(f.outbox_cells().max(width));
            }
            // Aggregate CIR advances the original index after writing output.
            // Private pool indices and other dead local offsets have no observer;
            // do not manufacture a resume-side carry chain just to discard it.
            let advance_offset = width > 1
                && offset
                    .addresses()
                    .any(|address| !lifetime.terminal_dead(c.id(), address));
            let offset_test = slots;
            if advance_offset {
                slots += 1;
            }
            let result_scratch = slots;
            // Stage only when restoring a caller outbox would overwrite the
            // result, or when an overlapping shifted destination needs snapshots.
            let restores_result = restored.iter().any(|i| {
                matches!(i,
                    FrameInstruction::Copy { dst: Address::ArrayElement {
                        array: AggregateRegion::Outbox, index }, .. } if *index < width)
            });
            let overlaps_result = matches!(output, Some(ValueOperand::Aggregate {
                region: AggregateRegion::Outbox, offset, ..
            }) if offset > 0 && offset < width);
            let stage_result =
                width > 1 && output.is_some() && (restores_result || overlaps_result);
            if stage_result {
                slots += width;
            }
            *f = f.clone().with_frame_slots(slots);
            let source_spans = vec![None; call_body.len()];
            nodes.push(
                Continuation::new(
                    c.id(),
                    c.function(),
                    call_body,
                    Terminator::Call {
                        callee: a.function,
                        arguments,
                        return_to: resume,
                    },
                )
                .with_source_spans(source_spans, c.terminator_source()),
            );
            let mut body = Vec::new();
            if stage_result {
                for i in 0..width {
                    body.push(FrameInstruction::Copy {
                        src: Address::ArrayElement {
                            array: AggregateRegion::Outbox,
                            index: i,
                        },
                        dst: Address::Frame(FrameSlot::new(result_scratch + i)),
                    });
                }
            }
            if width > 1 {
                body.extend(restored.clone());
            }
            if let Some(destination) = output {
                for i in 0..width {
                    let dst = match destination {
                        ValueOperand::Cell(a) => a,
                        ValueOperand::Array(array) => Address::ArrayElement { array, index: i },
                        ValueOperand::Aggregate { region, offset, .. } => Address::ArrayElement {
                            array: region,
                            index: offset + i,
                        },
                    };
                    let src = if width == 1 {
                        Address::AbiValue
                    } else if stage_result {
                        Address::Frame(FrameSlot::new(result_scratch + i))
                    } else {
                        Address::ArrayElement {
                            array: AggregateRegion::Outbox,
                            index: i,
                        }
                    };
                    body.push(FrameInstruction::Copy { src, dst });
                }
            }
            if width == 1 {
                body.extend(restored);
            }
            if advance_offset {
                let test = Address::Frame(FrameSlot::new(offset_test));
                for _ in 1..width {
                    let bank = offset.bank.unwrap();
                    body.push(FrameInstruction::AddConst {
                        dst: offset.low,
                        value: 1,
                    });
                    body.push(FrameInstruction::Copy {
                        src: offset.low,
                        dst: test,
                    });
                    body.push(FrameInstruction::Branch {
                        condition: test,
                        then_body: vec![],
                        else_body: vec![
                            FrameInstruction::AddConst {
                                dst: offset.high,
                                value: 1,
                            },
                            FrameInstruction::Copy {
                                src: offset.high,
                                dst: test,
                            },
                            FrameInstruction::Branch {
                                condition: test,
                                then_body: vec![],
                                else_body: vec![FrameInstruction::AddConst {
                                    dst: bank,
                                    value: 1,
                                }],
                            },
                        ],
                    });
                }
            }
            // A terminal portal often resumes into an empty Return. Keep
            // the generated result copy and Return in one continuation so
            // immediate-return forwarding can bypass the intermediate local.
            // Live offset updates must still run after writing the destination.
            let tail_return = original.continuation(return_to).filter(|next| {
                next.function() == c.function()
                    && next.body().is_empty()
                    && !advance_offset
                    && matches!(next.terminator(), Terminator::Return { value } if *value == output)
            });
            let terminator = tail_return.map_or(Terminator::Goto { target: return_to }, |next| {
                next.terminator().clone()
            });
            nodes.push(Continuation::new(resume, c.function(), body, terminator));
        }
        nodes.extend(helpers);
        let program = ContinuationProgram::new_with_globals(
            original.main(),
            original.globals().to_vec(),
            functions,
            nodes,
        )
        .expect("private wide portal calls must be valid")
        .with_source_files(original.source_files().to_vec());
        Ok(Self {
            program,
            accessors,
            scan_banks,
        })
    }
    pub fn buffer_cells(&self, config: AbiConfig) -> usize {
        // Wide metadata uses physical cells, including internal header heads.
        // The left-stack header already covers LOW..DATA; adding the old
        // right-header gap again would waste two chunks on every global page.
        let end = self
            .accessors
            .iter()
            .map(|a| (DATA - config.wide_portal_bias()) as usize + 2 * a.width)
            .max()
            .unwrap_or(0);
        let extra = end.saturating_sub(config.array_header_chunks() * config.stride());
        extra.div_ceil(config.stride()) * config.chunk_cells()
    }
}

impl AbiEmitter<'_> {
    pub(super) fn emit_wide_array(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.navigation_origin = NavigationOrigin::Frontier;
        self.uniform_body = self.config.uniform_frames();
        let root = self.static_layout.aggregate_base_head(a.region)?
            - self.config.wide_portal_bias() as usize;
        // Pool bounds are established before base addition (or assumed by the
        // explicit unchecked option). Keep page digits produced for transport
        // instead of repacking and splitting them again at the root. Standalone
        // portals still validate raw bytes and preserve their return digits.
        let page_digits = self.nibble_transfer
            && self.fixed_context.is_none()
            && self.wide_array.is_some_and(|plan| plan.scan_banks);
        let index_bytes = index_bytes(a.cells, self.wide_array.is_some_and(|plan| plan.scan_banks));
        for (n, target) in [LOW, MID, BANK].into_iter().take(index_bytes).enumerate() {
            let source = self
                .layout(a.function)?
                .frame
                .frame_offset(FrameSlot::new(n));
            if page_digits && target == MID {
                self.relative_to_global_digits(
                    source,
                    root + PAGE_LOW as usize,
                    Some(root + PAGE_HIGH as usize),
                    false,
                    "abi.portal.wide.index",
                    true,
                )?;
            } else if self.nibble_transfer && self.fixed_context.is_none() {
                self.relative_to_global_digits(
                    source,
                    root + target as usize,
                    None,
                    false,
                    "abi.portal.wide.index",
                    true,
                )?;
            } else {
                self.move_location_to_zero(
                    Location::Relative(source),
                    Location::Global(root + target as usize),
                );
            }
        }
        if a.operation != Operation::Load {
            for i in 0..a.width {
                let source = if a.width == 1 {
                    ValueOperand::Cell(Address::Frame(FrameSlot::new(3)))
                } else {
                    ValueOperand::aggregate(
                        AggregateRegion::Frame(crate::FrameAggregateId::new(0)),
                        a.width,
                    )
                };
                let source = self.value_operand_element_location(source, i, a.function)?;
                let target = Location::Global(root + DATA as usize + i);
                if self.nibble_transfer
                    && self.fixed_context.is_none()
                    && let Location::Relative(src) = source
                {
                    self.relative_to_global_digits(
                        src,
                        root + DATA as usize + i,
                        None,
                        false,
                        "abi.portal.wide.input",
                        true,
                    )?;
                } else {
                    self.move_location_to_zero(source, target);
                }
            }
        }
        let drained_return = self.config.frontier()
            && self.fixed_context.is_none()
            && !self.has_direct_return(a.function);
        let deliver_to_caller = drained_return && a.operation != Operation::Store;
        let caller_delta =
            -(self.layout(a.function)?.frame.frame_chunks() as isize * self.config.stack_stride());
        if deliver_to_caller {
            // Input parameters are already consumed. Caller outbox contents
            // remain live until then (including aliased aggregate inputs).
            for i in 0..a.width {
                let offset = if a.width == 1 {
                    self.common_scalar_result_offset()
                } else {
                    self.common_outbox_offset(i)
                };
                self.clear(caller_delta + offset);
            }
        }
        self.emit_context_to_global(root, self.navigation_context_chunks());
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.uniform_body = false;
        if self.wide_array.is_some_and(|p| p.scan_banks) {
            // Pool lowering validated the original slice before adding base.
            self.set(VALID, 1);
        } else {
            self.wide_validate(a.cells.saturating_sub(a.width))?;
        }
        self.emit_consuming_case(VALID, |e| e.wide_resolve(a, page_digits))?;
        // Only standalone portals can reject a request here. Pooled requests
        // are already valid (checked or assumed); their consuming selector and
        // payload drain all request lanes, including write/exchange inputs.
        if !self.wide_array.is_some_and(|plan| plan.scan_banks) {
            for field in LOW..DATA {
                self.clear(field);
            }
            if a.operation != Operation::Load {
                for i in 0..a.width {
                    self.clear(DATA + i as isize);
                }
            }
        }
        self.move_to(0);
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        let value = if a.operation == Operation::Store {
            None
        } else if a.width == 1 {
            Some(ValueOperand::Cell(Address::AbiValue))
        } else {
            Some(ValueOperand::aggregate(
                AggregateRegion::Frame(crate::FrameAggregateId::new(0)),
                a.width,
            ))
        };
        let return_from_root =
            self.nibble_transfer && self.fixed_context.is_none() && value.is_some();
        if !return_from_root {
            self.emit_global_to_context(root, self.navigation_context_chunks());
        }
        if let Some(value) = value {
            for i in 0..a.width {
                let destination = if deliver_to_caller {
                    Location::Relative(
                        caller_delta
                            + if a.width == 1 {
                                self.common_scalar_result_offset()
                            } else {
                                self.common_outbox_offset(i)
                            },
                    )
                } else {
                    self.value_operand_element_location(value, i, a.function)?
                };
                let src = root + DATA as usize + a.width + i;
                if return_from_root && let Location::Relative(dst) = destination {
                    if i != 0 {
                        self.emit_context_to_global(root, self.navigation_context_chunks());
                    }
                    // The resolver drained its header scratch (or invalid
                    // request cleanup cleared it).
                    // Decompose beside the response, then return directly;
                    // no caller/root round trip or anchor-side byte bridge.
                    self.with_profile_site_infallible(
                        "abi",
                        "abi.portal.wide.response.bits",
                        "bitwise portal response",
                        |e| {
                            e.global_to_relative_bits_at(
                                root,
                                (DATA as usize + a.width + i) as isize,
                                dst,
                                root + LOW as usize,
                            )
                        },
                    );
                } else {
                    self.move_location_to_zero(Location::Global(src), destination);
                }
            }
        }
        self.uniform_body = self.config.uniform_frames();
        self.move_to(0);
        if drained_return {
            self.emit_drained_portal_return(a.function)
        } else {
            self.emit_return(a.function, value)
        }
    }

    fn wide_validate(&mut self, maximum: usize) -> Result<(), AbiCodegenError> {
        self.set(VALID, 1);
        for (n, source) in [LOW, MID, BANK].into_iter().enumerate() {
            self.copy_locations_to_zeroed_destination(
                Location::Relative(source),
                Location::Relative(TEST),
                Location::Relative(RESTORE),
            );
            let bound = ((maximum >> (8 * n)) & 255) as u8;
            self.set(FLAG, 1);
            self.emit_consuming_countdown(
                TEST,
                bound,
                0,
                &mut |e| {
                    e.emit_consuming_case(TEST, |e| {
                        e.clear(TEST);
                        e.clear(FLAG);
                        e.clear(VALID);
                        Ok(())
                    })
                },
                &mut |e, v| {
                    e.emit_consuming_case(FLAG, |e| {
                        if v < bound {
                            e.set(VALID, 1);
                        }
                        Ok(())
                    })
                },
            )?;
        }
        Ok(())
    }

    fn wide_split(
        &mut self,
        source: isize,
        lo: isize,
        hi: isize,
        back: Option<(isize, isize)>,
    ) -> Result<(), AbiCodegenError> {
        self.set(FLAG, 1);
        self.emit_consuming_countdown(
            source,
            255,
            0,
            &mut |e| {
                e.reject_countdown_remainder(source, FLAG);
                Ok(())
            },
            &mut |e, v| {
                e.emit_consuming_case(FLAG, |e| {
                    for (dst, value) in [(lo, v % 16), (hi, v / 16)].into_iter().chain(
                        back.into_iter()
                            .flat_map(|(low, high)| [(low, v % 16), (high, v / 16)]),
                    ) {
                        if value != 0 {
                            e.move_to(dst);
                            e.adjust(value);
                        }
                    }
                    Ok(())
                })
            },
        )
    }

    fn wide_jump(
        &mut self,
        counter: isize,
        maximum: u8,
        stride: isize,
        carried: &[isize],
        saved_digit: Option<isize>,
    ) -> Result<(), AbiCodegenError> {
        self.set(FLAG, 1);
        self.emit_consuming_countdown(
            counter,
            maximum,
            0,
            &mut |e| {
                e.reject_countdown_remainder(counter, FLAG);
                Ok(())
            },
            &mut |e, v| {
                e.emit_consuming_case(FLAG, |e| {
                    let delta = isize::from(v) * stride;
                    if delta != 0 {
                        let slide =
                            e.nibble_transfer && e.wide_array.is_some_and(|plan| plan.scan_banks);
                        if slide {
                            let mut fields = carried
                                .iter()
                                .copied()
                                .filter(|&field| field != counter)
                                .collect::<Vec<_>>();
                            fields.sort_unstable();
                            fields.dedup();
                            let mut index = 0;
                            while index < fields.len() {
                                let first = fields[index];
                                let mut end = index + 1;
                                while end < fields.len() && fields[end] == fields[end - 1] + 1 {
                                    end += 1;
                                }
                                let width = end - index;
                                // Slide existing contiguous lanes directly. A
                                // separate byte-valued packing buffer would add
                                // two full transfers per byte. The consumed bit
                                // workspace supplies only local loop markers.
                                if slide
                                    && (2..=8).contains(&width)
                                    && (first + width as isize <= BITS
                                        || first >= BITS + width as isize)
                                {
                                    e.slide_packet_from_markers(first, first + delta, BITS, width);
                                } else {
                                    for &field in &fields[index..end] {
                                        e.move_static_value(field, field + delta, 1);
                                    }
                                }
                                index = end;
                            }
                        } else {
                            for &field in carried {
                                e.move_static_value(field, field + delta, 1);
                            }
                        }
                        e.migrate_context(delta);
                    }
                    if let Some(saved) = saved_digit
                        && v != 0
                    {
                        e.move_to(saved);
                        e.adjust(v);
                        e.move_to(0);
                    }
                    Ok(())
                })
            },
        )
    }

    fn wide_resolve(&mut self, a: Accessor, page_digits: bool) -> Result<(), AbiCodegenError> {
        let scan = self.wide_array.is_some_and(|p| p.scan_banks);
        if !scan {
            self.wide_split(
                BANK,
                BANK_LOW,
                BANK_HIGH,
                Some((RETURN_BANK_LOW, RETURN_BANK_HIGH)),
            )?;
        }
        if !page_digits {
            self.wide_split(
                MID,
                PAGE_LOW,
                PAGE_HIGH,
                (!scan).then_some((RETURN_PAGE_LOW, RETURN_PAGE_HIGH)),
            )?;
        }
        let page = aggregate_page_portal_offset(1, self.config.global_storage())? as isize;
        let bank = page * 256;
        let mut fields = vec![LOW, PAGE_LOW, PAGE_HIGH];
        if !scan {
            fields.extend([
                RETURN_PAGE_LOW,
                RETURN_PAGE_HIGH,
                RETURN_BANK_LOW,
                RETURN_BANK_HIGH,
            ]);
        }
        if a.operation != Operation::Load {
            fields.extend((0..a.width).map(|i| DATA + i as isize));
        }
        if scan {
            if a.cells > 65536 {
                self.wide_scan_out(bank, &fields);
            }
        } else {
            let mut high_fields = fields.clone();
            high_fields.push(BANK_LOW);
            self.wide_jump(
                BANK_HIGH,
                ((a.cells - 1) / 1048576) as u8,
                16 * bank,
                &high_fields,
                None,
            )?;
            self.wide_jump(
                BANK_LOW,
                ((a.cells - 1) / 65536).min(15) as u8,
                bank,
                &fields,
                None,
            )?;
        }
        fields.retain(|&v| v != PAGE_HIGH);
        self.wide_jump(
            PAGE_HIGH,
            ((a.cells - 1) / 4096).min(15) as u8,
            16 * page,
            &fields,
            scan.then_some(RETURN_PAGE_HIGH),
        )?;
        fields.retain(|&v| v != PAGE_LOW);
        // The high return digit remains at this 16-page block. The low-page
        // return visits the block again before consuming that high digit.
        self.wide_jump(
            PAGE_LOW,
            ((a.cells - 1) / 256).min(15) as u8,
            page,
            &fields,
            scan.then_some(RETURN_PAGE_LOW),
        )?;
        if self.nibble_transfer {
            self.decompose_unrolled_bits(LOW, BITS, BIT_ZERO, 8, 6);
            let entries = (0..256u16).map(|n| (n, n)).collect::<Vec<_>>();
            self.emit_consuming_bit_tree(
                &entries,
                8,
                BITS,
                selection::BitTreeFlag {
                    offset: FLAG,
                    live: false,
                },
                selection::EmptyBitBranches::PreserveDepth,
                &mut |e, entry, _| {
                    if let Some((_, slot)) = entry {
                        e.wide_payload(a, usize::from(slot))?;
                    }
                    Ok(())
                },
            )?;
        } else {
            self.set(FLAG, 1);
            self.emit_consuming_countdown(
                LOW,
                255,
                0,
                &mut |e| {
                    e.reject_countdown_remainder(LOW, FLAG);
                    Ok(())
                },
                &mut |e, v| e.emit_consuming_case(FLAG, |e| e.wide_payload(a, usize::from(v))),
            )?;
        }
        let result = (0..a.width)
            .map(|i| DATA + a.width as isize + i as isize)
            .collect::<Vec<_>>();
        let mut back = result.clone();
        if !scan {
            back.extend([RETURN_PAGE_HIGH, RETURN_BANK_LOW, RETURN_BANK_HIGH]);
        }
        self.wide_jump(
            RETURN_PAGE_LOW,
            ((a.cells - 1) / 256).min(15) as u8,
            -page,
            &back,
            None,
        )?;
        back.retain(|&v| v != RETURN_PAGE_HIGH);
        self.wide_jump(
            RETURN_PAGE_HIGH,
            ((a.cells - 1) / 4096).min(15) as u8,
            -16 * page,
            &back,
            None,
        )?;
        if scan {
            if a.cells > 65536 {
                self.wide_scan_back(bank, &result);
            }
        } else {
            let mut back = result.clone();
            back.push(RETURN_BANK_HIGH);
            // The return index came from a valid outgoing bank. Do not emit
            // unreachable long-distance branches up to the full 24-bit limit.
            self.wide_jump(
                RETURN_BANK_LOW,
                ((a.cells - 1) / 65536).min(15) as u8,
                -bank,
                &back,
                None,
            )?;
            self.wide_jump(
                RETURN_BANK_HIGH,
                ((a.cells - 1) / 1048576) as u8,
                -16 * bank,
                &result,
                None,
            )?;
        }
        self.move_to(0);
        Ok(())
    }

    /// Two marker lanes delimit [root, selected) and (root, selected]. Neither
    /// scan visits a bank beyond the target, including bank 255.
    fn wide_scan_route(&mut self, stride: isize, reverse: bool) {
        self.move_to(if reverse { BANK_BACKWARD } else { BANK_FORWARD });
        self.navigation_scan(if reverse { -stride } else { stride });
    }

    fn wide_scan_field(&mut self, field: isize, stride: isize, reverse: bool) {
        if self.nibble_transfer {
            let width = if [PAGE_LOW, PAGE_HIGH, RETURN_PAGE_LOW, RETURN_PAGE_HIGH].contains(&field)
            {
                4
            } else {
                8
            };
            // A zero field needs neither decomposition nor eight empty bit
            // tests. Consuming the source also closes this outer guard.
            self.move_to(field);
            let nonzero = self.capture_infallible(|e| {
                e.decompose_unrolled_bits(field, BITS, BIT_ZERO, width, width.min(6));
                for bit in 0..width {
                    e.move_to(BITS + bit as isize);
                    let body = e.capture_infallible(|e| {
                        e.adjust(255);
                        e.wide_scan_route(stride, reverse);
                        e.move_to(field);
                        e.adjust(1 << bit);
                        e.wide_scan_route(stride, !reverse);
                        e.move_to(BITS + bit as isize);
                    });
                    e.emit_loop(body);
                }
                e.move_to(field);
            });
            self.emit_loop(nonzero);
        } else {
            self.move_to(field);
            let body = self.capture_infallible(|e| {
                e.adjust(255);
                e.wide_scan_route(stride, reverse);
                e.move_to(field);
                e.adjust(1);
                e.wide_scan_route(stride, !reverse);
                e.move_to(field);
            });
            self.emit_loop(body);
        }
        self.move_to(0);
    }

    fn wide_scan_out(&mut self, stride: isize, fields: &[isize]) {
        self.move_to(BANK);
        let nonzero = self.capture_infallible(|e| {
            let extend = e.capture_infallible(|e| {
                e.adjust(255);
                e.wide_scan_route(stride, false);
                e.adjust(1);
                e.push_move(stride + 1);
                e.position = BANK_BACKWARD;
                e.adjust(1);
                e.navigation_scan(-stride);
                e.move_to(BANK);
            });
            e.emit_loop(extend);
            for &field in fields {
                e.wide_scan_field(field, stride, false);
            }
            e.wide_scan_route(stride, false);
            e.move_to(BANK);
        });
        self.emit_loop(nonzero);
        self.move_to(0);
    }

    fn wide_scan_back(&mut self, stride: isize, fields: &[isize]) {
        self.move_to(BANK_BACKWARD);
        let nonzero = self.capture_infallible(|e| {
            for &field in fields {
                e.wide_scan_field(field, stride, true);
            }
            e.move_to(BANK_BACKWARD);
            let cleanup = e.capture_infallible(|e| {
                e.adjust(255);
                e.push_move(-stride - 1);
                e.adjust(255);
                e.push_move(1);
                e.position = BANK_BACKWARD;
            });
            e.emit_loop(cleanup);
        });
        self.emit_loop(nonzero);
        self.move_to(0);
    }

    fn wide_payload(&mut self, a: Accessor, slot: usize) -> Result<(), AbiCodegenError> {
        if self.wide_payload_slide && (2..=8).contains(&a.width) {
            // Slot selection has consumed all BITS. Borrow them as moving
            // one-shot markers, with BIT_ZERO as the final zero sentinel.
            // Physical payloads may have page/chunk headers between cells:
            // only slide across runs whose two cursors advance together.
            let read = a.operation == Operation::Load;
            let data = DATA + if read { a.width as isize } else { 0 };
            let mut field = 0;
            while field < a.width {
                let offset =
                    aggregate_element_physical_offset(slot + field, self.config.global_storage())?;
                let mut end = field + 1;
                while end < a.width
                    && aggregate_element_physical_offset(slot + end, self.config.global_storage())?
                        == offset + end - field
                {
                    end += 1;
                }
                self.array_slide_segment(
                    BITS + field as isize,
                    data + field as isize,
                    offset as isize + self.config.wide_portal_bias(),
                    end - field,
                    read,
                );
                field = end;
            }
            self.move_to(0);
            return Ok(());
        }
        for i in 0..a.width {
            let target = aggregate_element_physical_offset(slot + i, self.config.global_storage())?
                as isize
                + self.config.wide_portal_bias();
            let input = DATA + i as isize;
            let output = DATA + a.width as isize + i as isize;
            match a.operation {
                Operation::Load => self.copy_locations_to_zeroed_destination(
                    Location::Relative(target),
                    Location::Relative(output),
                    Location::Relative(RESTORE),
                ),
                Operation::Store => self.clear(target),
                Operation::Exchange => self.move_static_value(target, output, 1),
            }
            if a.operation != Operation::Load {
                self.move_static_value(input, target, 1);
            }
        }
        self.move_to(0);
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/wide_return_constants.rs"]
mod return_constant_tests;

#[cfg(test)]
#[path = "tests/wide_payload_slide.rs"]
mod slide_tests;
