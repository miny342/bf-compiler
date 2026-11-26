//! Address resolution, frame/global transport, and primitive BF operations.

use super::*;

impl<'a> AbiEmitter<'a> {
    pub(super) fn array_element_location(
        &self,
        array: AggregateRegion,
        index: usize,
        function: FunctionId,
    ) -> Result<Location, AbiCodegenError> {
        Ok(match array {
            AggregateRegion::Frame(aggregate) => Location::Relative(
                self.layout(function)?
                    .frame
                    .aggregate_element_offset(aggregate, index)?,
            ),
            AggregateRegion::Global(global) => Location::Global(
                self.static_layout
                    .aggregate_element_position(global, index)?,
            ),
            AggregateRegion::Outbox => {
                if let Some((owner, offsets)) = &self.retained_outbox
                    && *owner == function
                    && let Some(Some(offset)) = offsets.get(index)
                {
                    return Ok(Location::Relative(*offset));
                }
                Location::Relative(self.layout(function)?.frame.outbox_offset(index)?)
            }
        })
    }

    pub(super) fn value_operand_element_location(
        &self,
        operand: ValueOperand,
        index: usize,
        function: FunctionId,
    ) -> Result<Location, AbiCodegenError> {
        match operand {
            ValueOperand::Cell(address) => {
                debug_assert_eq!(index, 0);
                self.address_location(address, function)
            }
            ValueOperand::Array(region) => self.array_element_location(region, index, function),
            ValueOperand::Aggregate {
                region,
                offset,
                cells: _,
            } => self.array_element_location(region, offset + index, function),
        }
    }

    /// A callee cannot derive its caller's result prefix from its own route
    /// reservation: transport-free leaves may omit that scratch chunk.
    pub(super) fn common_scalar_result_offset(&self) -> isize {
        self.layout(self.program.main())
            .expect("main layout")
            .frame
            .scalar_result_offset()
    }

    pub(super) fn common_outbox_offset(&self, index: usize) -> isize {
        self.layout(self.program.main())
            .expect("main layout")
            .frame
            .outbox_transport_offset(index)
    }

    pub(super) fn clear_return_scalar(&self, callee: FunctionId) -> bool {
        self.return_buffers
            .as_ref()
            .is_none_or(|plan| plan.zero_callees.contains(&callee))
    }

    pub(super) fn acquire_branch_temporary(
        &mut self,
        function: FunctionId,
    ) -> Result<isize, AbiCodegenError> {
        let layout = self.layout(function)?;
        let start = layout.branch_temporary_start;
        let frame = layout.frame.clone();
        let slot = FrameSlot::new(start + self.branch_temporary_depth);
        self.branch_temporary_depth += 1;
        Ok(frame.frame_offset(slot))
    }

    pub(super) fn address_location(
        &self,
        address: Address,
        function: FunctionId,
    ) -> Result<Location, AbiCodegenError> {
        if address == Address::AbiValue
            && let Some((owner, offset)) = self.retained_value
            && owner == function
        {
            return Ok(Location::Relative(offset));
        }
        if let Some(location) = self.borrowed_location(function, address) {
            return Ok(location);
        }
        let layout = self.layout(function)?;
        Ok(match address {
            Address::Frame(slot) => Location::Relative(layout.frame.frame_offset(slot)),
            Address::Global(global) => {
                Location::Global(self.static_layout.scalar_position(global)?)
            }
            Address::ArrayElement { array, index } => {
                self.array_element_location(array, index, function)?
            }
            Address::AbiValue => Location::Relative(layout.frame.scalar_result_offset()),
        })
    }

    pub(super) fn navigation_context_chunks(&self) -> usize {
        if self.config.uniform_frames() {
            return 1;
        }
        if self.config.frontier() && self.navigation_origin == NavigationOrigin::Frontier {
            0
        } else {
            self.config.context_chunks()
        }
    }

    pub(super) fn current_abi_offset(&self, field: AbiField) -> Result<isize, AbiCodegenError> {
        if self.config.uniform_frames() && self.uniform_body {
            return Ok(self
                .layout(self.program.main())?
                .frame
                .function_scratch_offset(field));
        }
        // Fixed protocol geometry for portals, byte dispatch and the remaining
        // function interface. Ordinary temporary fields use the separate
        // function_scratch_offset even when these old offsets hold locals.
        Ok(self.layout(self.program.main())?.frame.abi_offset(field))
    }

    /// Ordinary-function scratch must never change the portal wire layout.
    pub(super) fn function_scratch_offset(
        &self,
        function: FunctionId,
        field: AbiField,
    ) -> Result<isize, AbiCodegenError> {
        Ok(self.layout(function)?.frame.function_scratch_offset(field))
    }

    pub(super) fn function(&self, id: FunctionId) -> Result<&FunctionDescriptor, AbiCodegenError> {
        self.program
            .function(id)
            .ok_or(AbiCodegenError::MissingFunctionLayout { function: id })
    }

    pub(super) fn layout(&self, id: FunctionId) -> Result<&FunctionLayout, AbiCodegenError> {
        self.layouts
            .get(&id)
            .ok_or(AbiCodegenError::MissingFunctionLayout { function: id })
    }

    pub(super) fn set_abi_field(
        &mut self,
        field: AbiField,
        value: u8,
    ) -> Result<(), AbiCodegenError> {
        let offset = self.current_abi_offset(field)?;
        self.set(offset, value);
        Ok(())
    }

    pub(super) fn add_abi_field(
        &mut self,
        field: AbiField,
        value: u8,
    ) -> Result<(), AbiCodegenError> {
        let offset = self.current_abi_offset(field)?;
        self.move_to(offset);
        self.adjust(value);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn clear_abi_field(&mut self, field: AbiField) -> Result<(), AbiCodegenError> {
        let offset = self.current_abi_offset(field)?;
        self.clear(offset);
        Ok(())
    }

    pub(super) fn move_abi_field(&mut self, src: AbiField, dst: AbiField) {
        let src = self.config.logical_offset_from_head(src.index()) as isize;
        let dst = self.config.logical_offset_from_head(dst.index()) as isize;
        self.move_value(src, dst);
    }

    pub(super) fn set_location(&mut self, location: Location, value: u8) {
        self.move_context_to_location(location);
        self.clear_current();
        self.adjust(value);
        self.move_location_to_context(location);
    }

    pub(super) fn clear_location(&mut self, location: Location) {
        self.move_context_to_location(location);
        self.clear_current();
        self.move_location_to_context(location);
    }

    pub(super) fn copy_locations(&mut self, src: Location, dst: Location, restore: Location) {
        if src == dst {
            return;
        }
        self.clear_location(restore);
        self.copy_locations_with_zeroed_restore(src, dst, restore);
    }

    pub(super) fn copy_locations_with_zeroed_restore(
        &mut self,
        src: Location,
        dst: Location,
        restore: Location,
    ) {
        if src == dst {
            return;
        }
        self.clear_location(dst);
        self.copy_locations_to_zeroed_destination(src, dst, restore);
    }

    /// Copy a value when both the destination and restore cells are already
    /// zero. The copy restores `src` and leaves both scratch cells zero.
    /// Callers must establish the destination invariant, typically because a
    /// fresh frame or a freshly cleared aggregate slot is being populated.
    pub(super) fn copy_locations_to_zeroed_destination(
        &mut self,
        src: Location,
        dst: Location,
        restore: Location,
    ) {
        if src == dst {
            return;
        }
        if let Location::Global(source) = src {
            let scratch = self.static_layout.remote_copy_scratch_position(0).unwrap();
            let scratch_end = scratch + 9;
            let source_is_scratch = (scratch..scratch_end).contains(&source);
            let destination_is_scratch =
                matches!(dst, Location::Global(p) if (scratch..scratch_end).contains(&p));
            // Both static endpoints can stay off the stack entirely. For a
            // frame target, keep this byte-copy form to nearby scalar sources;
            // distant fields retain their existing transport selection.
            if !source_is_scratch
                && !destination_is_scratch
                && (matches!(dst, Location::Global(_)) || source.abs_diff(scratch) <= 128)
            {
                self.copy_global_to_zeroed_static_restore(source, dst);
                return;
            }
        }
        self.move_context_to_location(src);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_location_to_context(src);
            emitter.move_context_to_location(dst);
            emitter.adjust(1);
            emitter.move_location_to_context(dst);
            emitter.move_context_to_location(restore);
            emitter.adjust(1);
            emitter.move_location_to_context(restore);
            emitter.move_context_to_location(src);
        });
        self.emit_loop(body);
        self.move_location_to_context(src);
        // The first transfer consumed src, so restoring it never needs a clear.
        self.move_location_to_zero(restore, src);
    }

    /// Copy one static byte into the current frame without crossing the live
    /// stack once per source unit. The existing nine-cell scratch holds a
    /// byte counter and two direct nibble counters; its other lanes stay zero.
    /// Stack crossings are bounded by the digit sum (at most 30).
    pub(super) fn copy_global_to_relative_bits(&mut self, source: usize, destination: isize) {
        self.clear(destination);
        self.emit_context_to_global(source, self.navigation_context_chunks());
        self.global_to_relative_nibbles(source, 0, destination, true);
    }

    /// Keep the preservation half of a scalar copy beside the global source.
    /// Only the destination crosses the dynamic stack; restoring the source
    /// uses static moves and leaves the shared scratch zero again.
    pub(super) fn copy_static_scalar_to_relative(&mut self, source: usize, destination: isize) {
        if self
            .fixed_context
            .is_some_and(|base| base.checked_add_signed(destination) == Some(source))
        {
            return;
        }
        self.clear(destination);
        self.copy_global_to_zeroed_static_restore(source, Location::Relative(destination));
    }

    fn copy_global_to_zeroed_static_restore(&mut self, source: usize, destination: Location) {
        let scratch = self.static_layout.remote_copy_scratch_position(0).unwrap();
        let restore = scratch as isize - source as isize;
        let chunks = self.navigation_context_chunks();
        self.move_to(0);
        self.emit_context_to_global(source, chunks);
        self.clear(restore);
        self.move_to(0);
        let copy = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_to(restore);
            e.adjust(1);
            e.move_to(0);
            match destination {
                Location::Global(destination) => {
                    e.move_to(destination as isize - source as isize);
                    e.adjust(1);
                    e.move_to(0);
                }
                Location::Relative(destination) => {
                    e.emit_global_to_context(source, chunks);
                    e.move_to(destination);
                    e.adjust(1);
                    e.move_to(0);
                    e.emit_context_to_global(source, chunks);
                }
            }
        });
        self.emit_loop(copy);
        self.move_static_value(restore, 0, 1);
        self.emit_global_to_context(source, chunks);
    }

    /// Destructive counterpart for a fixed callee's return payload. Navigation
    /// uses the suspended dynamic caller; the fixed source is left zero.
    pub(super) fn move_global_to_relative_nibbles(
        &mut self,
        source: usize,
        destination: isize,
        scratch: Option<usize>,
    ) {
        self.clear(destination);
        self.emit_context_to_global(source, self.navigation_context_chunks());
        let scratch =
            scratch.unwrap_or_else(|| self.static_layout.remote_copy_scratch_position(0).unwrap());
        self.global_to_relative_nibbles_at(source, 0, destination, false, scratch);
    }

    /// The pointer starts at `base` in static storage and finishes at the
    /// current frame. `source` is relative to that base; the frame destination
    /// must be zero. Destructive portal returns leave the source zero, while
    /// ordinary copies restore it during transport. Shared scratch is zero on
    /// exit in both cases.
    pub(super) fn global_to_relative_nibbles(
        &mut self,
        base: usize,
        source: isize,
        destination: isize,
        restore_source: bool,
    ) {
        let scratch = self
            .static_layout
            .remote_copy_scratch_position(0)
            .expect("D=16 static layout must reserve remote-copy scratch");
        self.global_to_relative_nibbles_at(base, source, destination, restore_source, scratch);
    }

    /// Fixed returns reuse the cleared callee's route scratch next to the
    /// payload. Other global copies retain the shared static scratch.
    pub(super) fn global_to_relative_nibbles_at(
        &mut self,
        base: usize,
        source: isize,
        destination: isize,
        restore_source: bool,
        scratch: usize,
    ) {
        self.global_to_relative_counters_at::<false>(
            base,
            source,
            destination,
            restore_source,
            scratch,
        );
    }

    /// Destructively return a portal response using one crossing per set bit.
    /// The zero flag and eight bit cells must be zero and disjoint from the
    /// source. The destination must also be zero, as for numeric returns.
    pub(super) fn global_to_relative_bits_at(
        &mut self,
        base: usize,
        source: isize,
        destination: isize,
        scratch: usize,
    ) {
        self.global_to_relative_counters_at::<true>(base, source, destination, false, scratch);
    }

    fn global_to_relative_counters_at<const BITWISE: bool>(
        &mut self,
        base: usize,
        source: isize,
        destination: isize,
        restore_source: bool,
        scratch: usize,
    ) {
        debug_assert!(self.config.chunk_cells() >= 9);
        let context_chunks = self.navigation_context_chunks();
        let zero = scratch as isize - base as isize;
        let first = zero + if BITWISE { 0 } else { 1 };
        let bits = std::array::from_fn::<_, 8, _>(|index| first + index as isize);

        // Reuse exactly nine cells. Put the bit-case flag after the vector,
        // toward the response, to avoid long data/flag moves in every static
        // countdown case. Numeric transport retains its original layout.
        // The wide resolver already drained all nine response-workspace
        // cells. Generic numeric copies still establish their own zero entry.
        if !BITWISE {
            for offset in 0..9 {
                self.clear(zero + offset);
            }
        }

        // Numeric digits use the established distance-dependent decomposition.
        // Bitwise responses split at the source directly, avoiding the unary
        // byte bridge into scratch before their bounded crossings.
        if BITWISE {
            debug_assert!(!(zero..zero + 9).contains(&source));
            self.decompose_unrolled_bits(source, bits[0], zero + 8, 8, 6);
        } else {
            self.decompose_transport_nibbles(source, zero, bits[0], bits[4]);
        }

        // Only digit loop bodies contain stack-navigation code. Bitwise
        // responses bound crossings by popcount rather than the digit sum.
        for index in 0..if BITWISE { 8 } else { 2 } {
            let (digit, contribution) = if BITWISE {
                (bits[index], 1_u8 << index)
            } else {
                (bits[4 * index], if index == 0 { 1 } else { 16 })
            };
            self.move_to(digit);
            let transport = self.capture_infallible(|emitter| {
                emitter.adjust(255);
                if restore_source {
                    emitter.move_to(source);
                    emitter.adjust(contribution);
                }
                emitter.move_to(0);
                emitter.emit_global_to_context(base, context_chunks);
                emitter.move_to(destination);
                emitter.adjust(contribution);
                emitter.move_to(0);
                emitter.emit_context_to_global(base, context_chunks);
                emitter.move_to(digit);
            });
            self.emit_loop(transport);
            self.move_to(0);
        }
        self.emit_global_to_context(base, context_chunks);
    }

    /// Destructively move one frame-relative byte into a zero static cell.
    /// The otherwise unused D=16 route lanes hold a byte counter and two
    /// nibbles, bounding live-stack crossings by the digit sum (at most 30)
    /// instead of the source byte (at most 255).
    pub(super) fn move_relative_to_global_nibbles(
        &mut self,
        source: isize,
        destination: usize,
    ) -> Result<(), AbiCodegenError> {
        self.relative_to_global_nibbles(source, destination, false, "abi.portal.route")
    }

    /// A call argument may remain live in its caller. Rebuild it from the two
    /// digits while transporting, rather than copying it through ABI Restore.
    /// The static destination must be zero and must not alias the route scratch.
    pub(super) fn relative_to_global_nibbles(
        &mut self,
        source: isize,
        destination: usize,
        restore_source: bool,
        profile_prefix: &str,
    ) -> Result<(), AbiCodegenError> {
        self.relative_to_global_digits(
            source,
            destination,
            None,
            restore_source,
            profile_prefix,
            false,
        )
    }

    /// With a separate high destination, preserve the two digits instead of
    /// recomposing the byte. Both destinations must be zero and disjoint from
    /// the route scratch; source restoration still rebuilds the original byte.
    /// Small wide-request helpers can prefer bounded direct countdowns;
    /// general copies retain the compact distant-source decomposition.
    pub(super) fn relative_to_global_digits(
        &mut self,
        source: isize,
        destination: usize,
        high_destination: Option<usize>,
        restore_source: bool,
        profile_prefix: &str,
        direct_request: bool,
    ) -> Result<(), AbiCodegenError> {
        debug_assert!(self.config.chunk_cells() >= GLOBAL_ROUTE_NIBBLE_CELLS);
        let Location::Relative(zero) = self.route_location(ROUTE_SCRATCH_START)? else {
            unreachable!("route scratch is frame-relative")
        };
        let bits = std::array::from_fn::<_, 8, _>(|index| zero + 1 + index as isize);

        self.with_profile_site_infallible(
            "abi",
            format!("{profile_prefix}.decompose"),
            "byte decomposition",
            |emitter| {
                emitter.clear(zero);
                for bit in bits {
                    emitter.clear(bit);
                }

                // Larger stack units can put request parameters beyond the
                // ordinary 32-cell cutoff, introducing a unary byte bridge.
                // Bound the static case-table distance and only expand these
                // shared request helpers, rather than every scalar copy site.
                if direct_request && source.abs_diff(zero) <= 256 {
                    emitter.emit_nibble_countdown_level(source, bits[0], bits[4], 0);
                } else {
                    emitter.decompose_transport_nibbles(source, zero, bits[0], bits[4]);
                }
                emitter.move_to(0);
            },
        );
        let context_chunks = self.navigation_context_chunks();
        for (digit, contribution) in [(bits[0], 1_u8), (bits[4], 16_u8)] {
            let target = if contribution == 16 {
                high_destination.unwrap_or(destination)
            } else {
                destination
            };
            let amount = if high_destination.is_some() {
                1
            } else {
                contribution
            };
            self.with_profile_site_infallible(
                "abi",
                format!("{profile_prefix}.transport.nibble.{contribution}"),
                "nibble transport",
                |emitter| {
                    emitter.move_to(digit);
                    let transport = emitter.capture_infallible(|emitter| {
                        emitter.adjust(255);
                        if restore_source {
                            emitter.move_to(source);
                            emitter.adjust(contribution);
                        }
                        emitter.move_to(0);
                        emitter.emit_context_to_global(target, context_chunks);
                        emitter.adjust(amount);
                        emitter.emit_global_to_context(target, context_chunks);
                        emitter.move_to(digit);
                    });
                    emitter.emit_loop(transport);
                    emitter.move_to(0);
                },
            );
        }
        Ok(())
    }

    /// Keep markers next to the source, so the moving loop contains only the
    /// transfer's one distant round trip. Unlike a destination-guarded mover,
    /// reaching/leaving the loop guard needs no additional distant moves.
    pub(super) fn slide_packet_from_markers(
        &mut self,
        source: isize,
        destination: isize,
        marker: isize,
        width: usize,
    ) {
        debug_assert!(source.abs_diff(destination) > width);
        debug_assert!(source.abs_diff(marker) > width);
        debug_assert!(destination.abs_diff(marker) > width);
        for i in 0..width {
            self.move_to(marker + i as isize);
            self.adjust(1);
        }
        self.move_to(marker);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_static_value(source, destination, 1);
            e.move_to(marker + 1);
        });
        self.emit_loop(body);
        self.position = marker + width as isize;
        self.move_to(0);
    }

    pub(super) fn move_static_value(&mut self, source: isize, destination: isize, factor: u8) {
        self.move_to(source);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(destination);
            emitter.adjust(factor);
            emitter.move_to(source);
        });
        self.emit_loop(body);
        self.move_to(0);
    }

    /// Consume a byte into two zero nibble cells. Near sources avoid a byte
    /// bridge; distant sources use the zero lane as a counter so its long
    /// movement appears once rather than at every static countdown level.
    pub(super) fn decompose_transport_nibbles(
        &mut self,
        source: isize,
        zero: isize,
        low: isize,
        high: isize,
    ) {
        // Nearby sources retain the single-pass countdown. Distant left-stack
        // sources already need a byte bridge; reuse its counter with a 64-case
        // table rather than emitting low-digit updates 255 times. The right
        // layout keeps its existing countdown: table guards did not pay there.
        if source.abs_diff(zero) <= 32 {
            self.emit_nibble_countdown_level(source, low, high, 0);
            return;
        }
        self.move_static_value(source, zero, 1);
        if !self.config.left_stack() {
            self.emit_nibble_countdown_level(zero, low, high, 0);
            return;
        }
        let flag = zero + 2;
        debug_assert!(![zero, flag, 2 * flag - zero].contains(&low));
        debug_assert!(![zero, flag, 2 * flag - zero].contains(&high));
        self.move_to(zero);
        let body = self.capture_infallible(|e| {
            e.move_to(flag);
            e.adjust(1);
            e.move_to(zero);
            e.emit_shared_nibble_table(zero, low, high, flag, 0);
            e.position = flag;
            e.move_to(zero);
        });
        self.emit_loop(body);
    }

    /// Each complete group of 64 consumes its selector and adds four to high.
    /// The last partial group writes both digits once. Equally spaced zero guards
    /// merge the selected/nonselected countdown exits without restoring data.
    fn emit_shared_nibble_table(
        &mut self,
        data: isize,
        low: isize,
        high: isize,
        flag: isize,
        value: u8,
    ) {
        self.move_to(data);
        let child = self.capture_infallible(|e| {
            e.adjust(255);
            if value < 63 {
                e.emit_shared_nibble_table(data, low, high, flag, value + 1);
            } else {
                e.move_to(flag);
                e.adjust(255);
                e.move_to(high);
                e.adjust(4);
                e.move_to(flag);
            }
        });
        self.emit_loop(child);
        if value == 0 {
            return;
        }
        self.position = data;
        self.move_to(flag);
        let selected = self.capture_infallible(|e| {
            e.adjust(255);
            if !value.is_multiple_of(16) {
                e.move_to(low);
                e.adjust(value % 16);
            }
            if value >= 16 {
                e.move_to(high);
                e.adjust(value / 16);
            }
            e.move_to(2 * flag - data);
        });
        self.emit_loop(selected);
        self.position = 2 * flag - data;
        self.move_to(flag);
    }

    #[cfg(test)]
    pub(super) fn decompose_zeroed_nibbles(&mut self, source: isize, low: isize, high: isize) {
        self.emit_nibble_countdown_level(source, low, high, 0);
    }

    fn emit_nibble_countdown_level(&mut self, source: isize, low: isize, high: isize, level: u8) {
        self.move_to(source);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            let next = level + 1;
            // Numeric digit updates commute modulo 256 and are not observed
            // until decomposition finishes. Keep the decrement/child prefix
            // intact for native Countdown recognition in both portal paths.
            if next < u8::MAX {
                e.emit_nibble_countdown_level(source, low, high, next);
            }
            e.move_to(low);
            e.adjust(if next.is_multiple_of(16) { 241 } else { 1 });
            if next.is_multiple_of(16) {
                e.move_to(high);
                e.adjust(1);
            }
            e.move_to(source);
        });
        self.emit_loop(body);
    }

    /// Consume a bounded value into initially-zero little-endian Boolean cells.
    /// Each countdown depth implies its exact bit flips, avoiding runtime carry
    /// scans. The 2^width - 1 nested levels trade emitted size for fewer RLE ops.
    /// Source must be disjoint from the destination and below 2^width.
    #[cfg(test)]
    pub(super) fn decompose_zeroed_bits(&mut self, source: isize, first: isize, width: usize) {
        debug_assert!((1..=8).contains(&width));
        self.emit_bit_countdown_level(source, first, width, 0);
    }

    #[cfg(test)]
    fn emit_bit_countdown_level(&mut self, source: isize, first: isize, width: usize, level: u16) {
        self.move_to(source);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            let next = level + 1;
            // Apply commuting bit updates while unwinding. Keeping the nested
            // decrement prefix intact lets native Countdown recognition fold
            // it; logical RLE and the final Boolean vector are unchanged.
            if next < (1 << width) - 1 {
                e.emit_bit_countdown_level(source, first, width, next);
            }
            for i in 0..=level.trailing_ones() {
                e.move_to(first + i as isize);
                e.adjust(if next & (1 << i) == 0 { 255 } else { 1 });
            }
            e.move_to(source);
        });
        self.emit_loop(body);
    }

    /// Consume data with unrolled lower-bit case tables and a single zero
    /// flag. Unlike shared tables, every branch returns to data, so there is
    /// no second flag whose position depends on the source's distance.
    /// Upper-bit updates are known from the static block boundary and commute;
    /// no runtime carry scan or extra guard between the nibbles is needed.
    pub(super) fn decompose_unrolled_bits(
        &mut self,
        data: isize,
        first: isize,
        flag: isize,
        width: usize,
        block_bits: usize,
    ) {
        debug_assert!((1..=8).contains(&width));
        debug_assert!((1..=width).contains(&block_bits));
        self.move_to(data);
        let body = self.capture_infallible(|e| {
            e.move_to(flag);
            e.adjust(1);
            e.move_to(data);
            e.emit_unrolled_bit_table(data, first, flag, width, block_bits, 0);
        });
        self.emit_loop(body);
    }

    fn emit_unrolled_bit_table(
        &mut self,
        data: isize,
        first: isize,
        flag: isize,
        width: usize,
        block_bits: usize,
        value: usize,
    ) {
        let block = 1 << block_bits;
        if value < (1 << width) - 1 {
            let child = self.capture_infallible(|e| {
                e.adjust(255);
                e.emit_unrolled_bit_table(data, first, flag, width, block_bits, value + 1);
            });
            self.emit_loop(child);
        }
        if value == 0 {
            return;
        }
        self.move_to(flag);
        let selected = self.capture_infallible(|e| {
            e.adjust(255);
            for bit in 0..block_bits {
                if value & (1 << bit) != 0 {
                    e.move_to(first + bit as isize);
                    e.adjust(1);
                }
            }
            e.move_to(flag);
        });
        self.emit_loop(selected);
        if value.is_multiple_of(block) {
            let upper = value / block;
            for bit in 0..=(upper - 1).trailing_ones() {
                self.move_to(first + block_bits as isize + bit as isize);
                self.adjust(if upper & (1 << bit) == 0 { 255 } else { 1 });
            }
        }
        self.move_to(data);
    }

    /// Consume a bounded value using a shared table for its lower bits.
    /// Data, two equally spaced flags, and contiguous bits are disjoint.
    /// Flags/bits must be zero; data is below 2^width. Each pass consumes at
    /// most 2^block_bits; a short carry
    /// scan increments the upper bits before the selected lower case is set.
    /// Both flags and data are zero on exit, with the pointer at data.
    pub(super) fn decompose_shared_bits(
        &mut self,
        data: isize,
        first: isize,
        flag: isize,
        width: usize,
        block_bits: usize,
    ) {
        debug_assert!((1..=8).contains(&width));
        debug_assert!((1..=width).contains(&block_bits));
        debug_assert!(flag > data);
        self.move_to(data);
        let body = self.capture_infallible(|e| {
            e.move_to(flag);
            e.adjust(1);
            e.move_to(data);
            e.emit_shared_bit_table(data, first, flag, width, block_bits, 0);
            // A positive input always selects a case, ending on zero flag0.
            e.position = flag;
            e.move_to(data);
        });
        self.emit_loop(body);
    }

    fn emit_shared_bit_table(
        &mut self,
        data: isize,
        first: isize,
        flag: isize,
        width: usize,
        block_bits: usize,
        value: usize,
    ) {
        let last = (1 << block_bits) - 1;
        self.move_to(data);
        if value < last {
            let child = self.capture_infallible(|e| {
                e.adjust(255);
                e.emit_shared_bit_table(data, first, flag, width, block_bits, value + 1);
            });
            self.emit_loop(child);
        } else if block_bits < width {
            let upper = self.capture_infallible(|e| {
                e.adjust(255);
                e.move_to(flag);
                e.adjust(255);
                let first = first + block_bits as isize;
                e.move_to(first);
                if block_bits + 1 == width {
                    e.adjust(1);
                } else {
                    // Lower bits are still zero here, providing the carry
                    // scan's left guard. Bounded data cannot overflow width.
                    e.navigation_scan(1);
                    e.adjust(2);
                    e.emit_loop(vec![
                        AnnotatedBfInstruction::new(
                            e.current_profile_site(),
                            AnnotatedBfOperation::Add(255),
                        ),
                        AnnotatedBfInstruction::new(
                            e.current_profile_site(),
                            AnnotatedBfOperation::Move(-1),
                        ),
                    ]);
                    e.position = first - 1;
                }
                e.move_to(flag);
            });
            self.emit_loop(upper);
        }
        if value == 0 {
            return;
        }
        // The preceding loop lands on either data (case not selected yet)
        // or flag0 (already selected). Moving by flag0-data then tests either
        // flag0 or zero flag1, whose spacing is the same.
        self.position = data;
        self.move_to(flag);
        let selected = self.capture_infallible(|e| {
            e.adjust(255);
            for bit in 0..block_bits {
                if value & (1 << bit) != 0 {
                    e.move_to(first + bit as isize);
                    e.adjust(1);
                }
            }
            e.move_to(2 * flag - data);
        });
        self.emit_loop(selected);
        // Executed and skipped branches now both point at zero flag1.
        self.position = 2 * flag - data;
        self.move_to(flag);
    }

    /// Consume contiguous 0/1 cells into a disjoint zero destination vector.
    /// The cell just after the source must also be zero. Biasing each source
    /// by one lets the outer loop advance over zero bits; a 255 sentinel wraps
    /// to zero at the end. Both the source and sentinel are zero on exit.
    /// Short transfers use individual loops: zero bits skip immediately and
    /// native transfer folding stays available. Long transfers share one pair
    /// of moves regardless of vector length to bound emitted BF size.
    pub(super) fn move_boolean_vector(&mut self, first: isize, len: usize, delta: isize) {
        debug_assert!(len > 0 && delta.unsigned_abs() > len);
        // The 4K/16K experiments saved nearly the same RLE; 16K also covers
        // short high-page jumps without multiplying distant caller moves.
        if delta.unsigned_abs() <= 16_384 {
            for i in 0..len as isize {
                self.move_static_value(first + i, first + i + delta, 1);
            }
            self.move_to(0);
            return;
        }
        let sentinel = first + len as isize;
        self.move_to(sentinel);
        self.adjust(255);
        self.move_to(first);
        self.adjust(1);
        let site = self.current_profile_site();
        let instruction = |op| AnnotatedBfInstruction::new(site, op);
        self.emit_loop(vec![
            instruction(AnnotatedBfOperation::Add(255)),
            instruction(AnnotatedBfOperation::Loop(vec![
                instruction(AnnotatedBfOperation::Add(255)),
                instruction(AnnotatedBfOperation::Move(delta)),
                instruction(AnnotatedBfOperation::Add(1)),
                instruction(AnnotatedBfOperation::Move(-delta)),
            ])),
            instruction(AnnotatedBfOperation::Move(1)),
            instruction(AnnotatedBfOperation::Add(1)),
        ]);
        self.position = sentinel;
        self.move_to(0);
    }

    /// Increment contiguous little-endian Boolean bits. The caller proves
    /// that at least one bit is zero, so `[>]` stays inside the vector.
    /// `++[-<]` sets that bit and clears the trailing ones, exiting at the
    /// zero guard immediately before bit zero. No carry cell is needed.
    pub(super) fn increment_contiguous_bits(
        &mut self,
        first: isize,
        zero: isize,
        return_to: isize,
    ) {
        debug_assert_eq!(first, zero + 1);
        self.move_to(first);
        self.navigation_scan(1);
        self.adjust(2);
        let site = self.current_profile_site();
        self.emit_loop(vec![
            AnnotatedBfInstruction::new(site, AnnotatedBfOperation::Add(255)),
            AnnotatedBfInstruction::new(site, AnnotatedBfOperation::Move(-1)),
        ]);
        self.position = zero;
        self.move_to(return_to);
    }

    #[cfg(test)]
    pub(super) fn increment_contiguous_byte_bits(
        &mut self,
        bits: &[isize; 8],
        zero: isize,
        return_to: isize,
    ) {
        debug_assert!(bits.windows(2).all(|pair| pair[1] == pair[0] + 1));
        self.increment_contiguous_bits(bits[0], zero, return_to);
    }

    /// Increment a little-endian Boolean bit vector. The temporary is zero on
    /// entry and exit; `return_to` is the pointer offset required by the
    /// surrounding BF loop.
    #[cfg(test)]
    pub(super) fn increment_bits(
        &mut self,
        bits: &[isize; 8],
        temporary: isize,
        index: usize,
        return_to: isize,
    ) {
        let bit = bits[index];
        self.move_to(bit);
        let was_set = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(temporary);
            emitter.adjust(1);
            emitter.move_to(bit);
        });
        self.emit_loop(was_set);
        self.adjust(1);

        self.move_to(temporary);
        let carry = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(bit);
            emitter.adjust(255);
            if index + 1 < bits.len() {
                emitter.increment_bits(bits, temporary, index + 1, temporary);
            } else {
                emitter.move_to(temporary);
            }
        });
        self.emit_loop(carry);
        self.move_to(return_to);
    }

    pub(super) fn move_location(&mut self, src: Location, dst: Location) {
        if src == dst {
            return;
        }
        self.clear_location(dst);
        self.move_context_to_location(src);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_location_to_context(src);
            emitter.move_context_to_location(dst);
            emitter.adjust(1);
            emitter.move_location_to_context(dst);
            emitter.move_context_to_location(src);
        });
        self.emit_loop(body);
        self.move_location_to_context(src);
    }

    pub(super) fn move_location_to_zero(&mut self, src: Location, dst: Location) {
        if src == dst {
            return;
        }
        self.move_context_to_location(src);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_location_to_context(src);
            emitter.move_context_to_location(dst);
            emitter.adjust(1);
            emitter.move_location_to_context(dst);
            emitter.move_context_to_location(src);
        });
        self.emit_loop(body);
        self.move_location_to_context(src);
    }

    pub(super) fn move_context_to_location(&mut self, location: Location) {
        match location {
            Location::Relative(offset) => self.move_to(offset),
            Location::Global(position) => {
                if let Some(base) = self.fixed_context {
                    self.move_to(position as isize - base as isize);
                    return;
                }
                debug_assert_eq!(self.position, 0);
                self.emit_context_to_global(position, self.navigation_context_chunks());
            }
        }
    }

    pub(super) fn move_location_to_context(&mut self, location: Location) {
        match location {
            Location::Relative(_) => self.move_to(0),
            Location::Global(position) => {
                if self.fixed_context.is_some() {
                    self.move_to(0);
                    return;
                }
                debug_assert_eq!(self.position, 0);
                self.emit_global_to_context(position, self.navigation_context_chunks());
            }
        }
    }

    /// Move from a function context base to one absolute static cell and
    /// rebase the compile-time origin at that cell. Stack flags are preserved.
    pub(super) fn emit_context_to_global(&mut self, position: usize, context_chunks: usize) {
        if let Some(base) = self.fixed_context {
            self.migrate_context(position as isize - base as isize);
            return;
        }
        self.with_profile_site_infallible(
            "abi",
            "abi.navigation.global",
            "context to global",
            |emitter| emitter.emit_context_to_global_inner(position, context_chunks),
        );
    }

    pub(super) fn emit_context_to_global_inner(&mut self, position: usize, context_chunks: usize) {
        debug_assert_eq!(self.position, 0);
        let stride = self.config.stack_stride();
        let (canonical, group) = self.static_layout.anchor_bank();
        if group == 1 {
            // Keep the legacy sequence, including profile transitions on
            // moves that cancel, when the anchor bank is disabled.
            self.push_move(-stride);
            self.push_move(context_chunks as isize * stride);
            self.navigation_scan(-stride);
        } else {
            self.push_move((context_chunks as isize - 1) * stride);
            // Allocated stack heads are one. A coarse scan reaches the zero
            // bank head on this phase lane without adding headers to frames.
            self.navigation_scan(-(group as isize * stride));
            let mut offset = 0;
            for level in self.anchor_levels.clone() {
                self.push_move(level.breadcrumb - offset);
                self.adjust(255);
                self.push_move(level.guide - level.breadcrumb);
                self.navigation_scan(-((level.step * self.config.stride()) as isize));
                offset = level.guide;
            }
            self.push_move(-offset);
        }
        self.push_move(position as isize - canonical as isize);
        self.position = 0;
    }

    pub(super) fn navigation_scan(&mut self, distance: isize) {
        self.emit_loop(vec![AnnotatedBfInstruction::new(
            self.current_profile_site(),
            AnnotatedBfOperation::Move(distance),
        )]);
    }

    /// Move from one absolute static cell through the anchor to the current
    /// frame context and rebase the compile-time origin there.
    pub(super) fn emit_global_to_context(&mut self, position: usize, context_chunks: usize) {
        if let Some(base) = self.fixed_context {
            self.migrate_context(base as isize - position as isize);
            return;
        }
        self.with_profile_site_infallible(
            "abi",
            "abi.navigation.global",
            "global to context",
            |emitter| emitter.emit_global_to_context_inner(position, context_chunks),
        );
    }

    pub(super) fn emit_global_to_context_inner(&mut self, position: usize, context_chunks: usize) {
        debug_assert_eq!(self.position, 0);
        let stride = self.config.stack_stride();
        let (canonical, group) = self.static_layout.anchor_bank();
        self.push_move(canonical as isize - position as isize);
        if group == 1 {
            self.push_move(stride);
            self.navigation_scan(stride);
            self.push_move(-(context_chunks as isize * stride));
        } else {
            // Recover the phase from high digits to low digits. Each short
            // scan consumes the breadcrumb left before that digit was erased.
            let mut offset = 0;
            for level in self.anchor_levels.clone().into_iter().rev() {
                self.push_move(level.breadcrumb - offset);
                self.navigation_scan((level.step * self.config.stride()) as isize);
                self.adjust(1);
                offset = level.breadcrumb;
            }
            self.push_move(-offset);
            let coarse = group as isize * stride;
            self.push_move(coarse);
            self.navigation_scan(coarse);
            self.push_move(-coarse - (context_chunks as isize - 1) * stride);
        }
        self.position = 0;
    }

    pub(super) fn push_move(&mut self, distance: isize) {
        if distance != 0 {
            self.emit_operation(AnnotatedBfOperation::Move(distance));
        }
    }

    pub(super) fn copy(&mut self, src: isize, dst: isize, restore: isize) {
        self.clear(dst);
        self.clear(restore);
        self.copy_to_zeroed(src, dst, restore);
    }

    /// Copy into zero destination/scratch cells and consume the scratch again.
    /// The first transfer empties src, so its restoration needs no clear.
    pub(super) fn copy_to_zeroed(&mut self, src: isize, dst: isize, restore: isize) {
        self.move_to(src);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(dst);
            emitter.adjust(1);
            emitter.move_to(restore);
            emitter.adjust(1);
            emitter.move_to(src);
        });
        self.emit_loop(body);
        self.move_static_value(restore, src, 1);
        self.move_to(0);
    }

    pub(super) fn move_value(&mut self, src: isize, dst: isize) {
        self.clear(dst);
        self.move_to(src);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(dst);
            emitter.adjust(1);
            emitter.move_to(src);
        });
        self.emit_loop(body);
        self.move_to(0);
    }

    pub(super) fn set(&mut self, offset: isize, value: u8) {
        self.move_to(offset);
        self.clear_current();
        self.adjust(value);
        self.move_to(0);
    }

    pub(super) fn set_raw(&mut self, offset: isize, value: u8) {
        self.move_to(offset);
        self.clear_current();
        self.adjust(value);
    }

    pub(super) fn clear(&mut self, offset: isize) {
        self.move_to(offset);
        self.clear_current();
        self.move_to(0);
    }

    pub(super) fn clear_current(&mut self) {
        let site = self.current_profile_site();
        self.emit_loop(vec![AnnotatedBfInstruction::new(
            site,
            AnnotatedBfOperation::Add(255),
        )]);
    }

    pub(super) fn adjust(&mut self, value: u8) {
        self.emit_operation(AnnotatedBfOperation::Add(value));
    }

    pub(super) fn move_to(&mut self, destination: isize) {
        self.emit_operation(AnnotatedBfOperation::Move(destination - self.position));
        self.position = destination;
    }

    /// Move to another frame's context base and make it the new offset origin.
    pub(super) fn migrate_context(&mut self, delta: isize) {
        self.move_to(delta);
        self.position = 0;
    }

    pub(super) fn capture<T>(
        &mut self,
        emit: impl FnOnce(&mut Self) -> Result<T, AbiCodegenError>,
    ) -> Result<Vec<AnnotatedBfInstruction>, AbiCodegenError> {
        let outer = std::mem::take(&mut self.output);
        emit(self)?;
        Ok(std::mem::replace(&mut self.output, outer))
    }

    pub(super) fn capture_infallible(
        &mut self,
        emit: impl FnOnce(&mut Self),
    ) -> Vec<AnnotatedBfInstruction> {
        let outer = std::mem::take(&mut self.output);
        emit(self);
        std::mem::replace(&mut self.output, outer)
    }
}
