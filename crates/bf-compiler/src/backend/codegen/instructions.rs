//! Frame instruction and structured local control-flow emission.

use super::*;

impl<'a> AbiEmitter<'a> {
    pub(super) fn emit_all(
        &mut self,
        instructions: &[FrameInstruction],
        function: FunctionId,
        sources: Option<&[Option<SourceSpan>]>,
    ) -> Result<(), AbiCodegenError> {
        let mut index = 0;
        while index < instructions.len() {
            self.prepare_direct_instruction_bindings(&instructions[index], function)?;
            let source = sources
                .and_then(|sources| sources.get(index))
                .copied()
                .flatten()
                .or(self.current_source);
            let constant_borrow = self.with_source_span(source, |e| {
                e.with_instruction_path(index.to_string(), |e| {
                    e.try_constant_borrow(&instructions[index..], function)
                })
            })?;
            if constant_borrow {
                index += 2;
                continue;
            }
            let FrameInstruction::Set {
                dst:
                    Address::ArrayElement {
                        array,
                        index: first,
                    },
                value: 0,
            } = instructions[index]
            else {
                let source = sources
                    .and_then(|sources| sources.get(index))
                    .copied()
                    .flatten()
                    .or(self.current_source);
                self.with_source_span(source, |emitter| {
                    emitter.with_instruction_path(index.to_string(), |emitter| {
                        if let FrameInstruction::Nonzero {
                            dst,
                            true_value: 1,
                            false_value: 0,
                            ..
                        } = &instructions[index]
                            && matches!(instructions.get(index + 1), Some(FrameInstruction::Branch { condition, .. }) if condition == dst)
                        {
                            emitter.emit_instruction_site(&instructions[index], function, |e| {
                                e.with_profile_site("abi", "abi.frame.nonzero", "nonzero", |e| {
                                    e.emit_nonzero(&instructions[index], function, true)
                                })
                            })
                        } else {
                            emitter.emit_instruction(&instructions[index], function)
                        }
                    })
                })?;
                index += 1;
                continue;
            };
            let mut end = index + 1;
            while let Some(FrameInstruction::Set {
                dst:
                    Address::ArrayElement {
                        array: candidate,
                        index: element,
                    },
                value: 0,
            }) = instructions.get(end)
            {
                if *candidate != array || *element != first + (end - index) {
                    break;
                }
                end += 1;
            }
            if end - index >= 2 && array != AggregateRegion::Outbox {
                self.emit_aggregate_clear_range(
                    array,
                    first,
                    function,
                    &instructions[index..end],
                    index,
                    sources,
                )?;
            } else {
                for (offset, instruction) in instructions[index..end].iter().enumerate() {
                    let source = sources
                        .and_then(|sources| sources.get(index + offset))
                        .copied()
                        .flatten()
                        .or(self.current_source);
                    self.with_source_span(source, |emitter| {
                        emitter.with_instruction_path((index + offset).to_string(), |emitter| {
                            emitter.emit_instruction(instruction, function)
                        })
                    })?;
                }
            }
            index = end;
        }
        Ok(())
    }

    /// Preserve source; flag is one exactly for source=0. Both exits join at
    /// zero, without copying a byte or clearing its value-dependent remainder.
    /// The strides may exceed one when using small aggregate payload padding.
    pub(super) fn emit_preserving_zero_test(&mut self, source: isize, flag: isize, zero: isize) {
        let stride = flag - source;
        debug_assert_eq!(zero - flag, stride);
        debug_assert!(stride > 0);
        self.clear(zero);
        self.set(flag, 1);
        self.move_to(source);
        let test = self.capture_infallible(|emitter| {
            emitter.move_to(flag);
            emitter.clear_current();
        });
        self.emit_loop(test);
        self.push_move(stride);
        let site = self.current_profile_site();
        self.emit_loop(vec![AnnotatedBfInstruction::new(
            site,
            AnnotatedBfOperation::Move(stride),
        )]);
        self.position = zero;
    }

    pub(super) fn emit_aggregate_clear_range(
        &mut self,
        region: AggregateRegion,
        first: usize,
        function: FunctionId,
        instructions: &[FrameInstruction],
        instruction_start: usize,
        sources: Option<&[Option<SourceSpan>]>,
    ) -> Result<(), AbiCodegenError> {
        let base = self.portal_base_location(region, function)?;
        self.move_context_to_location(base);
        for (instruction_offset, instruction) in instructions.iter().enumerate() {
            let index = first + instruction_offset;
            let mut offset = match region {
                AggregateRegion::Frame(aggregate) => {
                    let frame = &self.layout(function)?.frame;
                    frame.aggregate_element_offset(aggregate, index)?
                        - frame.aggregate_base_offset(aggregate)?
                }
                _ => {
                    aggregate_element_physical_offset(index, self.config.global_storage())? as isize
                }
            };
            // Dynamic-to-global navigation rebases at the aggregate head.
            // Relative and fixed-to-global moves retain the function origin.
            if let Location::Relative(base) = base {
                offset += base;
            } else if let (Location::Global(base), Some(context)) = (base, self.fixed_context) {
                offset += base as isize - context as isize;
            }
            let source = sources
                .and_then(|sources| sources.get(instruction_start + instruction_offset))
                .copied()
                .flatten()
                .or(self.current_source);
            self.with_source_span(source, |emitter| {
                emitter.with_instruction_path(
                    (instruction_start + instruction_offset).to_string(),
                    |emitter| {
                        emitter.emit_instruction_site(instruction, function, |emitter| {
                            emitter.with_profile_site(
                                "abi",
                                "abi.frame.set",
                                "frame set",
                                |emitter| {
                                    emitter.clear(offset);
                                    Ok(())
                                },
                            )
                        })
                    },
                )
            })?;
        }
        self.move_location_to_context(base);
        Ok(())
    }

    pub(super) fn emit_instruction(
        &mut self,
        instruction: &FrameInstruction,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        self.emit_instruction_site(instruction, function, |emitter| {
            emitter.emit_instruction_with_abi_site(instruction, function)
        })
    }

    pub(super) fn emit_instruction_inner(
        &mut self,
        instruction: &FrameInstruction,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        match instruction {
            FrameInstruction::SubWithBorrow {
                left,
                right,
                difference,
                borrow,
                true_value,
                false_value,
            } => {
                self.emit_compare(
                    *left,
                    *right,
                    *borrow,
                    *true_value,
                    *false_value,
                    Some(*difference),
                    function,
                )?;
            }
            FrameInstruction::Compare {
                left,
                right,
                dst,
                true_value,
                false_value,
            } => {
                self.emit_compare(
                    *left,
                    *right,
                    *dst,
                    *true_value,
                    *false_value,
                    None,
                    function,
                )?;
            }
            FrameInstruction::Set { dst, value } => {
                let dst = self.address_location(*dst, function)?;
                self.set_location(dst, *value);
            }
            FrameInstruction::AddConst { dst, value } => {
                let dst = self.address_location(*dst, function)?;
                self.move_context_to_location(dst);
                self.adjust(*value);
                self.move_location_to_context(dst);
            }
            FrameInstruction::Nonzero { .. } => self.emit_nonzero(instruction, function, false)?,
            FrameInstruction::Copy { src, dst } => {
                let dst = self.address_location(*dst, function)?;
                let restore =
                    Location::Relative(self.function_scratch_offset(function, AbiField::Restore)?);
                self.copy_operand(instruction, *src, dst, restore, function)?;
            }
            FrameInstruction::Transfer { src, targets } => {
                self.transfer(*src, targets, function)?;
            }
            FrameInstruction::AggregateCopy { src, dst, cells } => {
                self.aggregate_copy(instruction, *src, *dst, *cells, function)?;
            }
            FrameInstruction::Input { dst } => {
                let dst = self.address_location(*dst, function)?;
                self.move_context_to_location(dst);
                self.emit_operation(AnnotatedBfOperation::Input);
                self.move_location_to_context(dst);
            }
            FrameInstruction::Output { src } => {
                let src = self.address_location(*src, function)?;
                self.move_context_to_location(src);
                self.emit_operation(AnnotatedBfOperation::Output);
                self.move_location_to_context(src);
            }
            FrameInstruction::Loop { condition, body } => {
                let condition = self.address_location(*condition, function)?;
                self.move_context_to_location(condition);
                let body = self.capture(|emitter| {
                    emitter.move_location_to_context(condition);
                    emitter.with_instruction_path("loop", |emitter| {
                        emitter.emit_all(body, function, None)
                    })?;
                    emitter.move_context_to_location(condition);
                    Ok(())
                })?;
                self.emit_loop(body);
                self.move_location_to_context(condition);
            }
            FrameInstruction::Branch {
                condition,
                then_body,
                else_body,
            } => self.emit_structured_branch(*condition, then_body, else_body, function)?,
        }
        Ok(())
    }

    fn copy_operand(
        &mut self,
        instruction: &FrameInstruction,
        source: Address,
        dst: Location,
        restore: Location,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let source_address = source;
        let src = self.address_location(source_address, function)?;
        if (self.borrowed_location(function, source_address).is_none()
            || self.can_consume_borrowed(function, source_address))
            && self.lifetime.dead(instruction, source_address)
        {
            self.move_location(src, dst);
            self.forget_direct_binding(function, source_address);
        } else if self.nibble_transfer
            && self.fixed_context.is_none()
            && let (Location::Global(source), Location::Relative(destination)) = (src, dst)
        {
            self.copy_global_to_relative_bits(source, destination);
        } else if matches!(source_address, Address::Global(_))
            && let (Location::Global(source), Location::Relative(destination)) = (src, dst)
            && source.abs_diff(self.static_layout.remote_copy_scratch_position(0).unwrap()) <= 128
        {
            self.copy_static_scalar_to_relative(source, destination);
        } else {
            self.copy_locations(src, dst, restore);
        }
        Ok(())
    }

    fn emit_nonzero(
        &mut self,
        instruction: &FrameInstruction,
        function: FunctionId,
        defer: bool,
    ) -> Result<(), AbiCodegenError> {
        let FrameInstruction::Nonzero {
            src: source,
            dst: target,
            adjustment,
            true_value,
            false_value,
        } = *instruction
        else {
            unreachable!()
        };
        let src = self.address_location(source, function)?;
        let dst = self.address_location(target, function)?;
        let guards = if self.inplace_compare
            && src != dst
            && self.borrowed_location(function, source).is_none()
            && !self.lifetime.dead(instruction, source)
        {
            let frame = &self.layout(function)?.frame;
            match source {
                Address::Frame(s) => frame
                    .truth_guards(s)
                    .map(|(flag, zero)| (frame.frame_offset(s), flag, zero)),
                Address::ArrayElement {
                    array: AggregateRegion::Frame(a),
                    index,
                } if !self.portal.ordered_sites.iter().any(|site| {
                    site.function == function && site.region == AggregateRegion::Frame(a)
                }) =>
                {
                    frame.aggregate_truth_guards(a, index)?.map(|(flag, zero)| {
                        (
                            frame
                                .aggregate_element_offset(a, index)
                                .expect("validated field"),
                            flag,
                            zero,
                        )
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some((source, flag, zero)) = guards
            && let Location::Relative(destination) = dst
        {
            self.with_profile_site_infallible(
                "abi",
                if adjustment == 0 {
                    "abi.nonzero.guarded"
                } else {
                    "abi.nonzero.guarded.adjusted"
                },
                "non-destructive nonzero test",
                |e| {
                    e.move_to(source);
                    e.adjust(adjustment);
                    e.set(destination, true_value);
                    e.emit_preserving_zero_test(source, flag, zero);
                    e.move_to(flag);
                    let was_zero = e.capture_infallible(|e| {
                        e.adjust(255);
                        e.set(destination, false_value);
                        e.move_to(flag);
                    });
                    e.emit_loop(was_zero);
                    e.move_to(source);
                    e.adjust(adjustment.wrapping_neg());
                    e.move_to(0);
                },
            );
            return Ok(());
        }
        let scratch =
            Location::Relative(self.function_scratch_offset(function, AbiField::Restore)?);
        if defer {
            debug_assert_eq!((true_value, false_value), (1, 0));
            self.copy_operand(instruction, source, dst, scratch, function)?;
            self.move_context_to_location(dst);
            self.adjust(adjustment);
            self.move_location_to_context(dst);
            return Ok(());
        }
        if src == dst {
            // In-place booleanization needs only a zero/nonzero flag. Drain
            // the input at its own cell, then write the selected constant;
            // transporting the byte into scratch would add a needless loop.
            self.set_location(scratch, 1);
            self.move_context_to_location(src);
            self.adjust(adjustment);
            let nonzero = self.capture_infallible(|e| {
                e.clear_current();
                e.move_location_to_context(src);
                e.clear_location(scratch);
                e.move_context_to_location(src);
            });
            self.emit_loop(nonzero);
            self.move_location_to_context(src);
            self.set_location(dst, true_value);
            self.move_context_to_location(scratch);
            let was_zero = self.capture_infallible(|e| {
                e.adjust(255);
                e.move_location_to_context(scratch);
                e.set_location(dst, false_value);
                e.move_context_to_location(scratch);
            });
            self.emit_loop(was_zero);
            self.move_location_to_context(scratch);
            self.forget_direct_binding(function, source);
            return Ok(());
        }
        if (self.borrowed_location(function, source).is_none()
            || self.can_consume_borrowed(function, source))
            && self.lifetime.dead(instruction, source)
        {
            // A last-use input already is a suitable branch guard. Testing
            // it in place avoids transporting the complete byte to scratch.
            self.move_context_to_location(src);
            self.adjust(adjustment);
            self.move_location_to_context(src);
            self.set_location(dst, false_value);
            self.move_context_to_location(src);
            let nonzero = self.capture_infallible(|e| {
                e.clear_current();
                e.move_location_to_context(src);
                e.set_location(dst, true_value);
                e.move_context_to_location(src);
            });
            self.emit_loop(nonzero);
            self.move_location_to_context(src);
            self.forget_direct_binding(function, source);
            return Ok(());
        }
        // The result cell is available as the preserving copy's restoration lane.
        self.copy_operand(instruction, source, scratch, dst, function)?;
        self.move_context_to_location(scratch);
        self.adjust(adjustment);
        self.move_location_to_context(scratch);
        self.set_location(dst, false_value);
        self.move_context_to_location(scratch);
        let nonzero = self.capture_infallible(|e| {
            e.clear_current();
            e.move_location_to_context(scratch);
            e.set_location(dst, true_value);
            e.move_context_to_location(scratch);
        });
        self.emit_loop(nonzero);
        self.move_location_to_context(scratch);
        Ok(())
    }

    /// Destructive unsigned comparison. Default emission stages operands in
    /// Scratch0..3 (or a consumed bit-PC packet when locals occupy the scratch);
    /// opt-in emission uses private guards beside frame operands.
    /// Both layouts satisfy flag-right = zero-flag = left-left_zero = 1.
    /// The countdown exits at right for right <= left, or at flag otherwise;
    /// result processing joins at zero and clears both operands and the flag.
    /// Restore retains the optional wrapping difference, separate from branch
    /// temporaries. Equal or non-frame operands use the default staging path.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_compare(
        &mut self,
        left: Address,
        right: Address,
        dst: Address,
        true_value: u8,
        false_value: u8,
        difference: Option<Address>,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let inplace = self.inplace_compare
            && matches!((left, right), (Address::Frame(_), Address::Frame(_)))
            && left != right;
        let left = self.address_location(left, function)?;
        let right = self.address_location(right, function)?;
        let dst = self.address_location(dst, function)?;
        let difference = difference
            .map(|address| self.address_location(address, function))
            .transpose()?;
        // Restore is private function scratch, separate from structured flags.
        // Retain the countdown remainder here when both outputs are requested.
        let remainder = self.function_scratch_offset(function, AbiField::Restore)?;
        let (right_cell, flag, zero, left_cell, left_zero) = if inplace {
            let (Location::Relative(left), Location::Relative(right)) = (left, right) else {
                unreachable!("in-place comparison uses frame operands");
            };
            // Each operand has [zero, value, flag, zero]; neighboring banks may
            // share an immutable boundary zero. The flag stays private and is
            // consumed by result delivery below.
            (right, right + 1, right + 2, left, left - 1)
        } else {
            // The current PC packet is consumed before function instructions
            // execute. Borrow its data, leaving its scan/else head untouched,
            // and return all four cells to zero before setting any next PC.
            // The saved resume PC lives below the frame and is not touched.
            let right_cell = if self.config.bit_pc()
                && (self.config.frontier()
                    || self
                        .layout(function)?
                        .frame
                        .context_local_field(AbiField::Scratch0)
                    || std::env::var("BFC_EVAL_TRANSIENT_COMPARE").as_deref() == Ok("1"))
            {
                if self.config.uniform_frames() {
                    self.config.stack_stride() + 1
                } else if self.config.frontier() {
                    1
                } else {
                    self.config.stride() as isize + 1
                }
            } else {
                self.current_abi_offset(AbiField::Scratch0)?
            };
            let flag = right_cell + 1;
            let zero = right_cell + 2;
            let left_cell = right_cell + 3;
            if left == right {
                self.copy_locations(
                    right,
                    Location::Relative(right_cell),
                    Location::Relative(flag),
                );
            } else {
                self.move_location_to_zero(right, Location::Relative(right_cell));
            }
            self.move_location_to_zero(left, Location::Relative(left_cell));
            (right_cell, flag, zero, left_cell, zero)
        };
        debug_assert_eq!(
            [flag - right_cell, zero - flag, left_cell - left_zero],
            [1, 1, 1]
        );
        if difference.is_some() {
            self.clear(remainder);
        }
        self.move_to(flag);
        self.adjust(1);
        self.move_to(right_cell);
        let countdown = self.capture_infallible(|emitter| {
            emitter.move_to(left_cell);
            let nonzero = emitter.capture_infallible(|emitter| {
                emitter.adjust(255);
                emitter.move_to(left_zero);
            });
            emitter.emit_loop(nonzero);
            // Nonzero left exits at its zero guard; zero left stays at its
            // operand. The same move maps these to right or its flag.
            emitter.push_move(right_cell - left_zero);
            emitter.position = right_cell;
            emitter.adjust(255);
        });
        self.emit_loop(countdown);
        // Exit at right=0 for right <= left, otherwise flag=0 with right-left remaining.
        self.push_move(1);
        self.position = flag;
        let not_greater = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            if false_value != 0 {
                emitter.adjust(false_value);
            }
            emitter.move_to(left_cell);
            if difference.is_some() {
                emitter.move_value(left_cell, remainder);
            } else {
                emitter.clear_current();
            }
            emitter.move_to(zero);
        });
        self.emit_loop(not_greater);
        self.position = zero;
        self.move_to(right_cell);
        let greater = self.capture_infallible(|emitter| {
            if difference.is_some() {
                let subtract = emitter.capture_infallible(|emitter| {
                    emitter.adjust(255);
                    emitter.move_to(remainder);
                    emitter.adjust(255);
                    emitter.move_to(right_cell);
                });
                emitter.emit_loop(subtract);
            } else {
                emitter.clear_current();
            }
            if true_value != 0 {
                emitter.move_to(flag);
                emitter.adjust(true_value);
            }
            emitter.move_to(right_cell);
        });
        self.emit_loop(greater);
        self.move_to(0);
        if let Some(difference) = difference {
            self.move_location(Location::Relative(remainder), difference);
        }
        self.move_location(Location::Relative(flag), dst);
        Ok(())
    }

    pub(super) fn emit_structured_branch(
        &mut self,
        condition: Address,
        then_body: &[FrameInstruction],
        else_body: &[FrameInstruction],
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let condition = self.address_location(condition, function)?;

        // A missing else arm needs no flag: the condition cell itself gates
        // the then arm.  Clearing it before and after the body preserves the
        // destructive Branch contract even when the body writes it again.
        if else_body.is_empty() {
            self.move_context_to_location(condition);
            let then_loop = self.capture(|emitter| {
                emitter.clear_current();
                emitter.move_location_to_context(condition);
                emitter.with_instruction_path("then", |emitter| {
                    emitter.emit_all(then_body, function, None)
                })?;
                emitter.clear_location(condition);
                emitter.move_context_to_location(condition);
                Ok(())
            })?;
            self.emit_loop(then_loop);
            self.move_location_to_context(condition);
            return Ok(());
        }

        let flag = Location::Relative(self.acquire_branch_temporary(function)?);
        self.set_location(flag, 1);

        self.move_context_to_location(condition);
        let then_loop = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(condition);
            emitter.with_instruction_path("then", |emitter| {
                emitter.emit_all(then_body, function, None)
            })?;
            emitter.clear_location(condition);
            emitter.clear_location(flag);
            emitter.move_context_to_location(condition);
            Ok(())
        })?;
        self.emit_loop(then_loop);
        self.move_location_to_context(condition);

        self.move_context_to_location(flag);
        let else_loop = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(flag);
            emitter.with_instruction_path("else", |emitter| {
                emitter.emit_all(else_body, function, None)
            })?;
            emitter.clear_location(condition);
            emitter.clear_location(flag);
            emitter.move_context_to_location(flag);
            Ok(())
        })?;
        self.emit_loop(else_loop);
        self.move_location_to_context(flag);
        self.branch_temporary_depth -= 1;
        Ok(())
    }

    pub(super) fn transfer(
        &mut self,
        src: Address,
        targets: &[FrameTransferTarget],
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let src = self.address_location(src, function)?;
        if targets.is_empty() {
            self.clear_location(src);
            return Ok(());
        }
        let targets = targets
            .iter()
            .map(|target| Ok((self.address_location(target.dst, function)?, target.factor)))
            .collect::<Result<Vec<_>, AbiCodegenError>>()?;
        self.move_context_to_location(src);
        let body = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_location_to_context(src);
            for &(dst, factor) in &targets {
                emitter.move_context_to_location(dst);
                emitter.adjust(factor);
                emitter.move_location_to_context(dst);
            }
            emitter.move_context_to_location(src);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_location_to_context(src);
        Ok(())
    }

    pub(super) fn aggregate_copy(
        &mut self,
        instruction: &FrameInstruction,
        src: ArrayRegion,
        dst: ArrayRegion,
        cells: usize,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        if src == dst {
            return Ok(());
        }
        let restore =
            Location::Relative(self.function_scratch_offset(function, AbiField::Restore)?);
        let mut restore_ready = false;
        for index in 0..cells {
            let source = Address::ArrayElement { array: src, index };
            let src = self.array_element_location(src, index, function)?;
            let dst = self.array_element_location(dst, index, function)?;
            if self.lifetime.dead(instruction, source) {
                self.move_location(src, dst);
            } else {
                if !restore_ready {
                    self.clear_location(restore);
                    restore_ready = true;
                }
                self.copy_locations_with_zeroed_restore(src, dst, restore);
            }
        }
        Ok(())
    }
}
