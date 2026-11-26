//! Continuation terminators and dynamic call/return emission.

use super::provenance::terminator_kind;
use super::*;

/// A copied local result that is returned immediately needs no intermediate
/// storage. Keep the original body slice so lifetime-plan instruction identities
/// and source paths remain valid. No calls, writes or control edges are crossed.
pub(super) fn immediate_return_source(c: &Continuation) -> Option<(usize, ValueOperand)> {
    if let Terminator::Return {
        value: Some(ValueOperand::Cell(returned)),
    } = *c.terminator()
        && let Some(FrameInstruction::Copy { src, dst }) = c.body().last()
        && *dst == returned
        // Borrowed parameters may need materialization at the omitted Copy.
        // Keep this decision stable between body and terminator emission even
        // if prefix instructions change the experimental binding state.
        && !matches!(
            std::env::var("BFC_EVAL_DIRECT_BINDINGS").as_deref(),
            Ok("1" | "2")
        )
        && matches!(
            dst,
            Address::Frame(_)
                | Address::AbiValue
                | Address::ArrayElement {
                    array: AggregateRegion::Frame(_) | AggregateRegion::Outbox,
                    ..
                }
        )
        && matches!(
            src,
            Address::Frame(_)
                | Address::AbiValue
                | Address::ArrayElement {
                    array: AggregateRegion::Frame(_) | AggregateRegion::Outbox,
                    ..
                }
        )
    {
        return Some((c.body().len() - 1, ValueOperand::Cell(*src)));
    }
    let Terminator::Return {
        value:
            Some(ValueOperand::Aggregate {
                region,
                offset,
                cells,
            }),
    } = *c.terminator()
    else {
        return None;
    };
    if !matches!(region, AggregateRegion::Frame(_)) {
        return None;
    }
    let mut end = c.body().len();
    loop {
        let instruction = c.body().get(end.checked_sub(1)?)?;
        match instruction {
            FrameInstruction::AggregateCopy { src, dst, .. } if src == dst => end -= 1,
            FrameInstruction::Copy { src, dst } if src == dst => end -= 1,
            FrameInstruction::AggregateCopy {
                src,
                dst,
                cells: copied,
            } if *dst == region
                && offset + cells <= *copied
                && matches!(src, AggregateRegion::Frame(_) | AggregateRegion::Outbox) =>
            {
                return Some((
                    end - 1,
                    ValueOperand::Aggregate {
                        region: *src,
                        offset,
                        cells,
                    },
                ));
            }
            _ => break,
        }
    }
    // Imported flat CIR represents the same copy as individual leaves. Only
    // distinct regions with matching contiguous offsets can form this snapshot.
    if cells == 0 || cells > 16 || end < cells {
        return None;
    }
    let mut seen = [false; 16];
    let mut origin = None;
    for instruction in &c.body()[end - cells..end] {
        let FrameInstruction::Copy {
            src:
                Address::ArrayElement {
                    array: src,
                    index: source,
                },
            dst:
                Address::ArrayElement {
                    array: dst,
                    index: destination,
                },
        } = *instruction
        else {
            return None;
        };
        let index = destination.checked_sub(offset)?;
        if dst != region
            || src == region
            || index >= cells
            || seen[index]
            || !matches!(src, AggregateRegion::Frame(_) | AggregateRegion::Outbox)
        {
            return None;
        }
        let source_offset = source.checked_sub(index)?;
        if origin.is_some_and(|origin| origin != (src, source_offset)) {
            return None;
        }
        origin = Some((src, source_offset));
        seen[index] = true;
    }
    let (region, offset) = origin?;
    Some((
        end - cells,
        ValueOperand::Aggregate {
            region,
            offset,
            cells,
        },
    ))
}

impl<'a> AbiEmitter<'a> {
    pub(super) fn return_body_length(&self, c: &Continuation) -> usize {
        immediate_return_source(c).map_or(c.body().len(), |(end, _)| end)
    }
    pub(super) fn emit_terminator(
        &mut self,
        continuation: &Continuation,
    ) -> Result<(), AbiCodegenError> {
        if matches!(
            self.granularity,
            ProfileGranularity::Abi | ProfileGranularity::Continuation
        ) {
            self.emit_terminator_inner(continuation)
        } else {
            self.with_profile_site(
                "terminator",
                format!(
                    "function.{}.terminator.{}",
                    continuation.function().index(),
                    terminator_kind(continuation.terminator())
                ),
                terminator_kind(continuation.terminator()),
                |emitter| emitter.emit_terminator_inner(continuation),
            )
        }
    }

    pub(super) fn emit_terminator_inner(
        &mut self,
        continuation: &Continuation,
    ) -> Result<(), AbiCodegenError> {
        if self.config.uniform_frames() && self.emit_uniform_local_access(continuation)? {
            return Ok(());
        }
        match continuation.terminator() {
            Terminator::Goto { target } => self.set_next_pc(*target)?,
            Terminator::Branch {
                condition,
                then_target,
                else_target,
            } => {
                self.set_next_pc(*else_target)?;
                let condition = self.address_location(*condition, continuation.function())?;
                self.move_context_to_location(condition);
                let body = self.capture(|emitter| {
                    emitter.clear_current();
                    emitter.move_location_to_context(condition);
                    emitter.set_next_pc(*then_target)?;
                    emitter.move_context_to_location(condition);
                    Ok(())
                })?;
                self.emit_loop(body);
                self.move_location_to_context(condition);
            }
            Terminator::Call {
                callee,
                arguments,
                return_to,
            } => self.emit_call(
                continuation.id(),
                continuation.function(),
                *callee,
                arguments,
                *return_to,
            )?,
            Terminator::Return { value } => {
                let immediate = immediate_return_source(continuation);
                let previous = self.zero_return;
                self.zero_return = self
                    .exit_zeros
                    .usable(continuation, immediate.is_some())
                    .then_some(continuation.id());
                let result = self.emit_return(
                    continuation.function(),
                    immediate.map(|(_, v)| v).or(*value),
                );
                self.zero_return = previous;
                result?;
            }
            Terminator::ArrayLoad {
                array: _,
                index: _,
                destination: _,
                return_to: _,
            }
            | Terminator::ArrayStore { .. }
            | Terminator::AggregateLoad { .. }
            | Terminator::AggregateStore { .. }
            | Terminator::AggregateExchange { .. } => self.emit_portal_start(
                *self
                    .portal
                    .sites
                    .get(&continuation.id())
                    .expect("every validated portal terminator has a portal site"),
            )?,
            Terminator::Abort | Terminator::Halt => {
                if self.head_active {
                    self.clear(0);
                } else {
                    self.clear_abi_field(AbiField::Active)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn emit_call(
        &mut self,
        call: ContinuationId,
        caller: FunctionId,
        callee: FunctionId,
        arguments: &[ValueOperand],
        return_to: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        if self.array_portal.is_some_and(|p| {
            p.dedicated
                && p.accessors
                    .iter()
                    .any(|a| a.function == callee && a.owner.is_none())
        }) {
            return self.emit_dedicated_array_call(call, caller, callee, arguments, return_to);
        }
        let attributes = if self.config.frontier() {
            BTreeMap::from([
                ("caller".into(), caller.index().to_string()),
                ("callee".into(), callee.index().to_string()),
                (
                    "caller_name".into(),
                    self.function(caller)?.name().unwrap_or("").to_owned(),
                ),
                (
                    "callee_name".into(),
                    self.function(callee)?.name().unwrap_or("").to_owned(),
                ),
                (
                    "caller_frame_chunks".into(),
                    self.layout(caller)?.frame.frame_chunks().to_string(),
                ),
                (
                    "callee_frame_chunks".into(),
                    self.layout(callee)?.frame.frame_chunks().to_string(),
                ),
                (
                    "array_portal".into(),
                    self.array_portal
                        .is_some_and(|p| p.accessors.iter().any(|a| a.function == callee))
                        .to_string(),
                ),
            ])
        } else {
            BTreeMap::new()
        };
        self.with_profile_attributes("abi", "abi.call", "ABI call", attributes, |emitter| {
            if emitter.array_portal_caller_bits(callee) {
                emitter.materialize_direct_bindings(caller)?;
                emitter.emit_array_portal_caller_bits(call, caller, callee, arguments)?;
            }
            let direct =
                emitter.plan_direct_call_entry(call, caller, callee, arguments, return_to)?;
            let setup = direct.as_ref().map(|p| &p.setup);
            if emitter
                .fixed
                .is_some_and(|plan| plan.contexts.contains_key(&callee))
            {
                emitter.emit_fixed_call(call, caller, callee, arguments, return_to, setup)?;
            } else {
                emitter.emit_call_inner(Some(call), caller, callee, arguments, return_to, setup)?;
            }
            if let Some(direct) = direct {
                // A bit-PC prologue can end at the saved return packet. The
                // detached direct body was emitted at the callee body origin.
                emitter.move_to(0);
                emitter.output.extend(direct.body);
                emitter.position = direct.position;
                emitter.navigation_origin = direct.navigation_origin;
            }
            Ok(())
        })
    }

    pub(super) fn emit_call_inner(
        &mut self,
        call: Option<ContinuationId>,
        caller: FunctionId,
        callee: FunctionId,
        arguments: &[ValueOperand],
        return_to: ContinuationId,
        direct: Option<&DirectCallSetup>,
    ) -> Result<(), AbiCodegenError> {
        let callee_function = self.function(callee)?;
        let parameters = callee_function
            .parameter_locations()
            .iter()
            .map(|parameter| {
                let cells = match parameter {
                    ParameterLocation::Cell(_) | ParameterLocation::AggregateElement { .. } => None,
                    ParameterLocation::Array(array) | ParameterLocation::Aggregate(array) => Some(
                        callee_function
                            .frame_aggregate(*array)
                            .expect("validated aggregate parameter")
                            .cells(),
                    ),
                };
                (*parameter, cells)
            })
            .collect::<Vec<_>>();
        let entry = callee_function.entry();
        let callee_frame = self.layout(callee)?.frame.clone();
        let caller_context_chunks = self.layout(caller)?.frame.context_chunks();
        let callee_context_delta =
            callee_frame.frame_chunks() as isize * self.config.stack_stride();
        let caller_frontier = caller_context_chunks as isize * self.config.stack_stride();

        // Repeated/overlapping sources are consumed only at their final use,
        // and only if they are dead after resume. This retains the snapshot
        // semantics of the already-evaluated, left-to-right argument list.
        // Copy before marking callee heads: while a global source is visited,
        // anchor-to-frontier normalization must still return to the caller.
        // Returned frame data is zero, so writing the future parameter region
        // before allocation is safe.
        let restore = Location::Relative(if self.config.frontier() {
            // Arguments may occupy padding in the consumed caller packet.
            // Borrow the future callee's free packet instead, beyond all params.
            callee_context_delta + if self.config.uniform_frames() { 1 } else { 5 }
        } else {
            self.function_scratch_offset(caller, AbiField::Restore)?
        });
        if !arguments.is_empty() {
            self.clear_location(restore);
        }
        // An aggregate parameter can overlap a later scalar parameter (or
        // vice versa). Only the first write is guaranteed to see a zero cell.
        let mut copies = Vec::new();
        let constants = call.and_then(|call| self.array_portal?.constants.get(&call).copied());
        let mut constant_parameters = Vec::new();
        let mut remaining = HashMap::<Location, usize>::new();
        for (parameter_index, (&argument, &(parameter, parameter_cells))) in
            arguments.iter().zip(&parameters).enumerate()
        {
            if parameter_index < 2 && self.array_portal_caller_bits(callee) {
                continue;
            }
            if let Some(value) = constants.and_then(|c| c[parameter_index]) {
                let ParameterLocation::Cell(slot) = parameter else {
                    unreachable!("private portal constants are scalar parameters")
                };
                constant_parameters.push((
                    callee_context_delta + callee_frame.frame_offset(slot),
                    value,
                ));
                continue;
            }
            for index in 0..parameter_cells.unwrap_or(1) {
                let address = match argument {
                    ValueOperand::Cell(address) => address,
                    ValueOperand::Array(array) => Address::ArrayElement { array, index },
                    ValueOperand::Aggregate {
                        region: array,
                        offset,
                        ..
                    } => Address::ArrayElement {
                        array,
                        index: offset + index,
                    },
                };
                let src = self.address_location(address, caller)?;
                let offset = match parameter {
                    ParameterLocation::Cell(slot) => callee_frame.frame_offset(slot),
                    ParameterLocation::AggregateElement { aggregate, index } => {
                        callee_frame.aggregate_element_offset(aggregate, index)?
                    }
                    ParameterLocation::Array(aggregate)
                    | ParameterLocation::Aggregate(aggregate) => {
                        callee_frame.aggregate_element_offset(aggregate, index)?
                    }
                };
                let dst = Location::Relative(callee_context_delta + offset);
                *remaining.entry(src).or_default() += 1;
                copies.push((address, src, dst));
            }
        }
        let mut written_parameters = HashSet::new();
        for (address, src, dst) in copies {
            if !written_parameters.insert(dst) {
                self.clear_location(dst);
            }
            let left = remaining.get_mut(&src).unwrap();
            *left -= 1;
            if *left == 0 && call.is_some_and(|call| self.lifetime.terminal_dead(call, address)) {
                self.move_location_to_zero(src, dst);
            } else {
                self.copy_locations_to_zeroed_destination(src, dst, restore);
            }
        }
        // Portal mode and absent operands are compile-time constants. Write
        // them after snapshots, without allocating permanent caller locals.
        for (offset, value) in constant_parameters {
            if value != 0 {
                self.move_to(offset);
                self.adjust(value);
            }
        }

        // Resume drained any retained leaves before reaching this call; the
        // returned frames are all-zero, so allocation only marks their heads.
        // The first callee head is the caller's current frontier.
        for chunk in 0..callee_frame.frame_chunks() {
            self.set(
                caller_frontier + chunk as isize * self.config.stack_stride(),
                1,
            );
        }

        // Initialize protocol fields without erasing parameters transported
        // into the ordinary context's newly packed scalar lanes.
        let frontier = self.config.frontier();
        for field in AbiField::ALL.into_iter().filter(|_| !frontier) {
            if callee_frame.context_local_field(field)
                || callee_frame.function_field_relocated(field)
            {
                continue; // Argument transport may already have filled this local.
            }
            self.clear(callee_context_delta + callee_frame.abi_offset(field));
        }
        if !self.head_active {
            self.set(
                callee_context_delta + callee_frame.abi_offset(AbiField::Active),
                1,
            );
        }
        if direct.is_none() {
            self.set_pc_at(
                callee_context_delta,
                AbiField::NextPcLow,
                AbiField::NextPcHigh,
                entry,
            );
        }
        if self.config.bit_pc() && direct.is_none_or(|p| p.preserve_return_pc) {
            // The consumed caller packet becomes the callee's bottom resume
            // record. Return can expose it again without any PC transfer.
            self.set_bit_code_to_zero(Location::Relative(caller_frontier), return_to);
        } else if direct.is_none_or(|p| p.preserve_return_pc) {
            self.set_pc_at(
                callee_context_delta,
                AbiField::ReturnPcLow,
                AbiField::ReturnPcHigh,
                return_to,
            );
        }

        self.migrate_context(callee_context_delta);
        Ok(())
    }

    pub(super) fn emit_return(
        &mut self,
        callee: FunctionId,
        value: Option<ValueOperand>,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site("abi", "abi.return", "ABI return", |emitter| {
            let direct = emitter.plan_direct_return_resume(callee)?;
            if emitter.fixed.is_some() {
                emitter.emit_fixed_return(
                    callee,
                    value,
                    direct.as_ref().is_some_and(|r| r.delivered),
                )?;
            } else {
                emitter.emit_return_inner(callee, value)?;
            }
            if let Some(direct) = direct {
                emitter.move_to(0);
                emitter.output.extend(direct.body);
                emitter.position = direct.position;
                emitter.navigation_origin = direct.navigation_origin;
            } else {
                emitter.set_known_return_pc(callee)?;
            }
            Ok(())
        })
    }

    pub(super) fn emit_return_inner(
        &mut self,
        callee: FunctionId,
        value: Option<ValueOperand>,
    ) -> Result<(), AbiCodegenError> {
        let callee_frame = self.layout(callee)?.frame.clone();
        let caller_delta = -(callee_frame.frame_chunks() as isize * self.config.stack_stride());
        let caller_value = Location::Relative(caller_delta + self.common_scalar_result_offset());
        let restore = Location::Relative(callee_frame.function_scratch_offset(AbiField::Restore));

        match value {
            Some(ValueOperand::Cell(value)) => {
                let value = self.address_location(value, callee)?;
                let callee_value = Location::Relative(callee_frame.abi_offset(AbiField::Value));
                // The callee frame dies here; local results need no restore
                // or staging through its ABI Value. Globals remain preserved.
                if self.retained_results.callees.contains_key(&callee) {
                    debug_assert_eq!(
                        value,
                        Location::Relative(self.retained_results.callees[&callee])
                    );
                } else if matches!(value, Location::Relative(_)) {
                    self.move_location(value, caller_value);
                } else if callee_frame.unified_returns() {
                    self.copy_locations(value, caller_value, restore);
                } else {
                    self.copy_locations(value, callee_value, restore);
                    self.move_location(callee_value, caller_value);
                }
            }
            Some(operand @ (ValueOperand::Array(_) | ValueOperand::Aggregate { .. })) => {
                let cells = match self.function(callee)?.return_type() {
                    ValueType::Array(cells) | ValueType::Aggregate { cells } => cells,
                    _ => unreachable!("validated aggregate return type"),
                };
                let mut restore_to_clear = Some(restore);
                for index in 0..cells {
                    let src = self.value_operand_element_location(operand, index, callee)?;
                    let retained = self
                        .retained_aggregates
                        .callees
                        .get(&callee)
                        .and_then(|targets| targets[index]);
                    let dst = Location::Relative(
                        retained.unwrap_or_else(|| caller_delta + self.common_outbox_offset(index)),
                    );
                    if matches!(src, Location::Relative(_)) {
                        self.move_location(src, dst);
                    } else {
                        if let Some(cell) = restore_to_clear.take() {
                            self.clear_location(cell);
                        }
                        self.copy_locations_with_zeroed_restore(src, dst, restore);
                    }
                }
                if self.clear_return_scalar(callee) {
                    self.clear_location(caller_value);
                }
            }
            None => {
                if self.clear_return_scalar(callee) {
                    self.clear_location(caller_value);
                }
            }
        }

        self.emit_dynamic_return_cleanup(callee, true)
    }

    /// A private portal consumed every parameter and its route scratch. Any
    /// response is already in the suspended caller's ordinary return lanes;
    /// callee payload cells remain zero. Only heads and resume control need
    /// cleanup, without a callee result or another value-dependent move.
    pub(super) fn emit_drained_portal_return(
        &mut self,
        callee: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        debug_assert!(self.config.frontier());
        debug_assert!(self.fixed_context.is_none() && !self.has_direct_return(callee));
        self.with_profile_site("abi", "abi.return", "ABI return", |e| {
            if !matches!(e.function(callee)?.return_type(), ValueType::Cell)
                && e.clear_return_scalar(callee)
            {
                let frame = &e.layout(callee)?.frame;
                let caller_delta = -(frame.frame_chunks() as isize * e.config.stack_stride());
                e.clear(caller_delta + e.common_scalar_result_offset());
            }
            e.emit_dynamic_return_cleanup(callee, false)?;
            e.set_known_return_pc(callee)
        })
    }

    fn emit_dynamic_return_cleanup(
        &mut self,
        callee: FunctionId,
        clear_payload: bool,
    ) -> Result<(), AbiCodegenError> {
        let callee_frame = self.layout(callee)?.frame.clone();
        let caller_delta = -(callee_frame.frame_chunks() as isize * self.config.stack_stride());
        if !self.config.bit_pc() && !self.has_direct_return(callee) {
            self.move_value(
                callee_frame.abi_offset(AbiField::ReturnPcLow),
                caller_delta + callee_frame.abi_offset(AbiField::NextPcLow),
            );
            self.move_value(
                callee_frame.abi_offset(AbiField::ReturnPcHigh),
                caller_delta + callee_frame.abi_offset(AbiField::NextPcHigh),
            );
        }

        if self.config.uniform_frames() {
            if clear_payload {
                for offset in callee_frame.uniform_cleanup_offsets() {
                    self.clear(offset);
                }
            }
            self.move_to(0);
            self.uniform_landing = UniformLanding::Packet;
            return Ok(());
        }

        // The bottom head is below the context by every non-context chunk.
        // Clearing data as well as flags establishes the allocation invariant
        // needed by the next activation, including recursive calls. A drained
        // private portal has already established the zero-data invariant.
        let owned_data = callee_frame.frontier_cleanup_offsets()?;
        let exit_zeros = self
            .zero_return
            .map(|id| self.exit_zeros.offsets(id, callee, &callee_frame))
            .unwrap_or_default();
        for chunk in 0..callee_frame.frame_chunks() {
            let head = callee_frame.allocated_head_offset(chunk);
            if !(self.config.frontier() && chunk == 0 && !self.has_direct_return(callee)) {
                self.clear(head);
            }
            if !clear_payload {
                continue;
            }
            for data in 0..self.config.chunk_cells() {
                if self.config.frontier() && chunk < callee_frame.resume_chunks() {
                    let logical = chunk * self.config.chunk_cells() + data;
                    if logical >= usize::from(self.dispatch_encoding.bit_width)
                        && !callee_frame.resume_local_data(logical)
                    {
                        continue; // Reserved zero and unused padding are always zero.
                    }
                }
                if self.config.bit_pc()
                    && chunk == 0
                    && data >= usize::from(self.dispatch_encoding.bit_width)
                    && !callee_frame.resume_local_data(data)
                {
                    continue; // Unused resume bits are always zero.
                }
                if self.config.bit_pc()
                    && chunk == 0
                    && data < usize::from(self.dispatch_encoding.bit_width)
                    && !self.has_direct_return(callee)
                {
                    continue; // Leave the resume packet for the next dispatch.
                }
                let offset = head + 1 + data as isize;
                if exit_zeros.contains(&offset) {
                    continue;
                }
                if self.retained_results.callees.get(&callee) == Some(&offset) {
                    continue;
                }
                if self
                    .retained_aggregates
                    .callees
                    .get(&callee)
                    .is_some_and(|targets| targets.contains(&Some(offset)))
                {
                    continue;
                }
                if owned_data
                    .as_ref()
                    .is_none_or(|owned| owned.contains(&offset))
                {
                    self.clear(offset);
                }
            }
        }

        self.migrate_context(caller_delta);
        Ok(())
    }

    pub(super) fn set_next_pc(&mut self, id: ContinuationId) -> Result<(), AbiCodegenError> {
        if self.config.uniform_frames() {
            let head = self.config.stack_stride();
            // Scratch is drained before publishing the first PC. A Branch
            // first writes its else PC and then overwrites it on the true arm.
            if self.pc_packet == PcPacket::KnownZero {
                self.set_bit_code_to_zero(Location::Relative(head), id);
                self.move_to(head);
                self.adjust(1);
            } else {
                self.set_bit_code(head, id);
                self.set(head, 1);
            }
            self.move_to(0);
            return Ok(());
        }
        if self.config.bit_pc() {
            let packet_zero = self.pc_packet == PcPacket::KnownZero;
            let head = if self.config.frontier() {
                0
            } else {
                self.config.stride() as isize
            };
            if self.pc_packet == PcPacket::KnownZero {
                self.set_bit_code_raw(head, id);
                self.move_to(0);
            } else {
                self.set_bit_code(head, id);
            }
            if self.config.frontier() {
                if packet_zero {
                    self.move_to(0);
                    self.adjust(1);
                } else {
                    self.set(0, 1);
                }
            }
            return Ok(());
        }
        let id = self.dispatch_encoding.encode(id);
        self.set_abi_field(AbiField::NextPcLow, id as u8)?;
        self.set_abi_field(AbiField::NextPcHigh, (id >> 8) as u8)
    }

    pub(super) fn set_pc_raw(&mut self, context_base: isize, id: ContinuationId) {
        let config = self.config;
        if config.uniform_frames() {
            self.set_bit_code_raw(context_base + config.stack_stride(), id);
            self.set_raw(context_base + config.stack_stride(), 1);
            return;
        }
        if config.bit_pc() {
            let head = context_base
                + if config.frontier() {
                    0
                } else {
                    config.stride() as isize
                };
            self.set_bit_code_raw(head, id);
            if config.frontier() {
                self.set_raw(head, 1);
            }
            return;
        }
        let id = self.dispatch_encoding.encode(id);
        self.set_raw(
            context_base + config.logical_offset_from_head(AbiField::PcLow.index()) as isize,
            id as u8,
        );
        self.set_raw(
            context_base + config.logical_offset_from_head(AbiField::PcHigh.index()) as isize,
            (id >> 8) as u8,
        );
    }

    pub(super) fn set_pc_at(
        &mut self,
        context_base: isize,
        low: AbiField,
        high: AbiField,
        id: ContinuationId,
    ) {
        if self.config.uniform_frames() && low == AbiField::NextPcLow {
            let head = context_base + self.config.stack_stride();
            self.set_bit_code_to_zero(Location::Relative(head), id);
            self.move_to(head);
            self.adjust(1);
            self.move_to(0);
            return;
        }
        if self.config.bit_pc() && low == AbiField::NextPcLow {
            self.set_bit_code_to_zero(
                Location::Relative(
                    context_base
                        + if self.config.frontier() {
                            0
                        } else {
                            self.config.stride() as isize
                        },
                ),
                id,
            );
            if self.config.frontier() {
                self.move_to(context_base);
                self.adjust(1);
                self.move_to(0);
            }
            return;
        }
        let id = self.dispatch_encoding.encode(id);
        let low = context_base + self.config.logical_offset_from_head(low.index()) as isize;
        let high = context_base + self.config.logical_offset_from_head(high.index()) as isize;
        self.set(low, id as u8);
        self.set(high, (id >> 8) as u8);
    }
}
