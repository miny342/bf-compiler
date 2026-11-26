//! Selfhost-style persistent activations. B is the live frame head and
//! F=B-W is a consumed/free dispatch packet. Every activation has one head;
//! resume bits, flat locals/aggregates and the shared outbox live after B.
//! Scratch and route staging borrow F and are zero before writing its PC.
use super::*;

pub(super) fn configure(
    program: &ContinuationProgram,
    layouts: &mut HashMap<FunctionId, FunctionLayout>,
    config: AbiConfig,
    bits: u8,
    options: AbiCodegenOptions,
) -> Result<(AbiConfig, StaticLayout), AbiCodegenError> {
    if crate::backend::layout_plan::has_global_portal(program) {
        return Err(AbiCodegenError::InvalidStackLayout(
            "uniform frames require pooled global accessors",
        ));
    }
    let locals = layouts
        .values()
        .map(|l| l.frame.uniform_local_cells())
        .max()
        .unwrap_or(0);
    let mut outbox = layouts
        .values()
        .map(|l| l.frame.uniform_result_cells())
        .max()
        .unwrap_or(0);
    for f in program.functions() {
        let prefix = layouts[&f.id()].frame.uniform_aggregate_prefix();
        let cells = match f.return_type() {
            ValueType::Cell => 1,
            ValueType::Array(n) | ValueType::Aggregate { cells: n } => n + prefix,
            ValueType::Void => 0,
        };
        outbox = outbox.max(cells).max(f.outbox_cells() + prefix);
    }
    let local_span = program
        .continuations()
        .iter()
        .map(|c| match c.terminator() {
            Terminator::AggregateLoad { cells, .. } | Terminator::AggregateStore { cells, .. } => {
                *cells
            }
            _ => 1,
        })
        .max()
        .unwrap_or(1);
    let width = (usize::from(bits) + 2)
        .checked_add(locals)
        .and_then(|n| n.checked_add(outbox))
        .map(|n| n.max(96).max(49 + local_span.max(2)))
        .ok_or(FrameLayoutError::SizeOverflow)?;
    let config = config
        .with_stack_chunk_cells(width - 1)?
        .with_uniform_frames(true);
    if width.checked_mul(3).is_none_or(|n| n > options.stack_cells) {
        return Err(AbiCodegenError::InvalidStackLayout(
            "uniform main frame and free packet exceed reserved stack",
        ));
    }
    for layout in layouts.values_mut() {
        layout.frame.make_uniform(config, bits, locals);
    }
    let storage = StaticLayout::new_left(
        config,
        program.globals(),
        !options.unlimited_tape,
        options.anchor_bank,
        0,
        options.stack_cells,
    )?;
    Ok((config, storage))
}

impl AbiEmitter<'_> {
    pub(super) fn initialize_uniform_main(&mut self) -> Result<(), AbiCodegenError> {
        self.initialize_anchor_bank();
        let width = self.config.stride();
        let base = self.static_layout.anchor_head() - width;
        self.set_raw(base as isize, 1);
        let entry = self.function(self.program.main())?.entry();
        self.set_pc_raw(base as isize, entry);
        self.move_to(base as isize - width as isize);
        self.position = 0;
        Ok(())
    }

    pub(super) fn emit_uniform_dispatcher(&mut self) -> Result<(), AbiCodegenError> {
        let entries = self.bit_dispatch_entries();
        let body = self.capture(|e| {
            e.emit_consuming_bit_tree(
                &entries,
                e.dispatch_encoding.bit_width,
                1,
                selection::BitTreeFlag {
                    offset: 0,
                    live: true,
                },
                selection::EmptyBitBranches::Prune,
                &mut |e, entry, remaining| {
                    if let Some((_, entry)) = entry {
                        // The selected packet is F. Enter its persistent B.
                        e.move_to(-e.config.stack_stride());
                        e.position = 0;
                        e.uniform_body = true;
                        e.uniform_landing = UniformLanding::Body;
                        e.pc_packet = PcPacket::KnownZero;
                        e.navigation_origin = NavigationOrigin::Frontier;
                        e.with_profile_site(
                            "abi",
                            format!("abi.dispatch.case.{}", entry.id().get()),
                            "uniform dispatch case",
                            |e| e.emit_dispatch_entry_body(entry),
                        )?;
                        if e.uniform_landing == UniformLanding::Body {
                            e.move_to(e.config.stack_stride());
                        } else {
                            e.move_to(0);
                        }
                        e.position = 0;
                    } else {
                        for bit in 0..remaining {
                            e.clear(1 + isize::from(bit));
                        }
                        e.move_to(0);
                    }
                    // Rebase all old bit/else brackets onto the short zero
                    // window, independent of the activation width.
                    e.move_to(17);
                    e.position = 0;
                    Ok(())
                },
            )?;
            e.move_to(0);
            e.push_move(-17);
            e.position = 0;
            Ok(())
        })?;
        self.emit_loop(body);
        Ok(())
    }

    fn uniform_index_cases(
        &mut self,
        counters: [isize; 3],
        flag: isize,
        maximum: usize,
        level: usize,
        base: usize,
        leaf: &mut impl FnMut(&mut Self, usize) -> Result<(), AbiCodegenError>,
    ) -> Result<(), AbiCodegenError> {
        let shift = level * 8;
        let bound = (maximum >> shift).min(255) as u8;
        self.emit_consuming_countdown(
            counters[level],
            bound,
            0,
            &mut |e| {
                e.reject_countdown_remainder(counters[level], flag);
                Ok(())
            },
            &mut |e, value| {
                e.emit_consuming_case(flag, |e| {
                    let selected = usize::from(value) << shift;
                    if level == 0 {
                        leaf(e, base + selected)
                    } else {
                        e.set(flag, 1);
                        e.uniform_index_cases(
                            counters,
                            flag,
                            (maximum - selected).min((1usize << shift) - 1),
                            level - 1,
                            base + selected,
                            leaf,
                        )
                    }
                })
            },
        )
    }

    fn uniform_advance_offset(
        &mut self,
        offset: LogicalOffset,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let low = self.address_location(offset.low, function)?;
        let high = self.address_location(offset.high, function)?;
        let condition = self.config.stack_stride() + 40;
        let flag = condition + 1;
        let restore = self.function_scratch_offset(function, AbiField::Restore)?;
        self.move_context_to_location(low);
        self.adjust(1);
        self.move_location_to_context(low);
        self.copy_locations_to_zeroed_destination(
            low,
            Location::Relative(condition),
            Location::Relative(restore),
        );
        self.set(flag, 1);
        self.move_to(condition);
        let nonzero = self.capture_infallible(|e| {
            e.clear_current();
            e.clear(flag);
            e.move_to(condition);
        });
        self.emit_loop(nonzero);
        self.emit_consuming_case(flag, |e| {
            e.move_context_to_location(high);
            e.adjust(1);
            e.move_location_to_context(high);
            if let Some(bank) = offset.bank {
                e.copy_locations_to_zeroed_destination(
                    high,
                    Location::Relative(condition),
                    Location::Relative(restore),
                );
                e.set(flag, 1);
                e.move_to(condition);
                let nonzero = e.capture_infallible(|e| {
                    e.clear_current();
                    e.clear(flag);
                    e.move_to(condition);
                });
                e.emit_loop(nonzero);
                e.emit_consuming_case(flag, |e| {
                    let bank = e.address_location(bank, function)?;
                    e.move_context_to_location(bank);
                    e.adjust(1);
                    e.move_location_to_context(bank);
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_uniform_local_access(
        &mut self,
        c: &Continuation,
    ) -> Result<bool, AbiCodegenError> {
        let (region, index, input, output, cells, exchange, return_to) = match *c.terminator() {
            Terminator::ArrayLoad {
                array,
                index,
                destination,
                return_to,
            } => (
                array,
                PortalOffset::Byte(index),
                None,
                Some(ValueOperand::Cell(destination)),
                1,
                false,
                return_to,
            ),
            Terminator::ArrayStore {
                array,
                index,
                value: source,
                return_to,
            } => (
                array,
                PortalOffset::Byte(index),
                Some(ValueOperand::Cell(source)),
                None,
                1,
                false,
                return_to,
            ),
            Terminator::AggregateLoad {
                source,
                offset,
                destination,
                cells,
                return_to,
            } => (
                source,
                PortalOffset::Word(offset),
                None,
                Some(destination),
                cells,
                false,
                return_to,
            ),
            Terminator::AggregateStore {
                destination,
                offset,
                source,
                cells,
                return_to,
            } => (
                destination,
                PortalOffset::Word(offset),
                Some(source),
                None,
                cells,
                false,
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
                PortalOffset::Word(offset),
                Some(ValueOperand::Cell(source)),
                Some(ValueOperand::Cell(destination)),
                1,
                true,
                return_to,
            ),
            _ => return Ok(false),
        };
        let function = c.function();
        let length = match region {
            AggregateRegion::Frame(id) => self
                .function(function)?
                .frame_aggregate(id)
                .unwrap()
                .cells(),
            AggregateRegion::Outbox => self.function(function)?.outbox_cells(),
            AggregateRegion::Global(_) => {
                return Err(AbiCodegenError::InvalidStackLayout(
                    "unlowered uniform global access",
                ));
            }
        };
        let free = self.config.stack_stride();
        let counters = [free + 40, free + 41, free + 42];
        let valid = free + 43;
        let buffer = free + 48;
        let restore =
            Location::Relative(self.function_scratch_offset(function, AbiField::Restore)?);
        let indices = match index {
            PortalOffset::Byte(low) => [Some(low), None, None],
            PortalOffset::Word(offset) => [Some(offset.low), Some(offset.high), offset.bank],
        };
        for (target, source) in counters.into_iter().zip(indices) {
            if let Some(source) = source {
                let src = self.address_location(source, function)?;
                self.copy_locations(src, Location::Relative(target), restore);
            } else {
                self.clear(target);
            }
        }
        for i in 0..cells {
            self.clear(buffer + i as isize);
            if let Some(input) = input {
                let src = self.value_operand_element_location(input, i, function)?;
                self.copy_locations_to_zeroed_destination(
                    src,
                    Location::Relative(buffer + i as isize),
                    restore,
                );
            }
        }
        if exchange {
            self.clear(buffer + 1);
        }
        if length >= cells && cells > 0 {
            self.set(valid, 1);
            self.uniform_index_cases(counters, valid, length - cells, 2, 0, &mut |e, start| {
                for i in 0..cells {
                    let target = e.array_element_location(region, start + i, function)?;
                    if exchange {
                        e.move_location_to_zero(target, Location::Relative(buffer + 1));
                        e.move_location_to_zero(Location::Relative(buffer), target);
                    } else if input.is_some() {
                        e.move_location(Location::Relative(buffer + i as isize), target);
                    } else {
                        e.copy_locations_to_zeroed_destination(
                            target,
                            Location::Relative(buffer + i as isize),
                            restore,
                        );
                    }
                }
                Ok(())
            })?;
        }
        for target in counters.into_iter().chain([valid]) {
            self.clear(target);
        }
        if let Some(output) = output {
            for i in 0..cells {
                let dst = self.value_operand_element_location(output, i, function)?;
                self.move_location(
                    Location::Relative(buffer + isize::from(exchange) + i as isize),
                    dst,
                );
            }
        }
        for i in 0..cells + usize::from(exchange) {
            self.clear(buffer + i as isize);
        }
        if let PortalOffset::Word(offset) = index {
            for _ in 1..cells {
                self.uniform_advance_offset(offset, function)?;
            }
        }
        self.move_to(0);
        self.set_next_pc(return_to)?;
        Ok(true)
    }
}
