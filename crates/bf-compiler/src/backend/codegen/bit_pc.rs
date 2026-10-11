//! Experimental bit PCs. Dynamic calls reuse the consumed frontier packet as
//! the callee's bottom resume record; return exposes that record without copying.
//!
//! Bits live in one 16-cell chunk immediately above the ABI context. Its head
//! is the reusable else flag. Old brackets unwind in a zero chunk three strides
//! above the destination context, then a shared tail restores the ABI origin.
//! Dynamic contexts use free tape; fixed contexts reserve their frontier at
//! compile time. Portal headers keep their original one-chunk layout.

use super::dispatch::DispatchEntry;
use super::*;

impl<'a> AbiEmitter<'a> {
    pub(super) fn bit_location_offset(&self, base: Location, offset: usize) -> Location {
        match base {
            Location::Relative(base) => Location::Relative(base + offset as isize),
            Location::Global(base) => Location::Global(base + offset),
        }
    }

    pub(super) fn set_bit_code_location(&mut self, head: Location, id: ContinuationId) {
        self.bit_pc_packet_zero = false;
        let code = self.dispatch_encoding.encode(id);
        for bit in 0..self.dispatch_encoding.bit_width {
            let cell = self.bit_location_offset(head, 1 + usize::from(bit));
            self.set_location(cell, ((code >> bit) & 1) as u8);
        }
    }

    pub(super) fn set_bit_code(&mut self, head: isize, id: ContinuationId) {
        self.set_bit_code_location(Location::Relative(head), id);
    }

    /// A consumed packet or an unused activation is zero; only set bits need
    /// writes. Keep support for a static origin without visiting it per bit.
    pub(super) fn set_bit_code_to_zero(&mut self, head: Location, id: ContinuationId) {
        self.bit_pc_packet_zero = false;
        let code = self.dispatch_encoding.encode(id);
        // A constant packet needs only one global visit. Once at its head,
        // write all one bits locally before restoring the caller context.
        let base = match head {
            Location::Relative(offset) => offset,
            Location::Global(_) => {
                self.move_context_to_location(head);
                0
            }
        };
        for bit in 0..self.dispatch_encoding.bit_width {
            if code & (1_u16 << bit) != 0 {
                self.move_to(base + 1 + isize::from(bit));
                self.adjust(1);
            }
        }
        self.move_to(0);
        if matches!(head, Location::Global(_)) {
            self.move_location_to_context(head);
        }
    }

    pub(super) fn set_bit_code_raw(&mut self, head: isize, id: ContinuationId) {
        self.bit_pc_packet_zero = false;
        let code = self.dispatch_encoding.encode(id);
        for bit in 0..self.dispatch_encoding.bit_width {
            if code & (1_u16 << bit) != 0 {
                self.move_to(head + 1 + isize::from(bit));
                self.adjust(1);
            }
        }
    }

    pub(super) fn emit_bit_global_portal_request(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        // Stage under the real caller origin. The bound accessor shares the
        // expensive transport code across request sites after its dispatch.
        self.stage_global_portal_data(site)?;
        self.push_bit_portal_frames(site)
    }

    pub(super) fn push_bit_portal_frames(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stride() as isize;
        let active = self.current_abi_offset(AbiField::Active)?;
        // The consumed caller packet becomes a saved resume chunk. A second
        // chunk supplies the accessor ABI/zero return-value cell, followed by
        // its disposable current PC packet on otherwise free tape.
        self.move_to(stride);
        self.adjust(1);
        self.set_bit_code_raw(stride, site.resume);
        self.move_to(2 * stride);
        self.adjust(1);
        self.move_to(2 * stride + active);
        self.adjust(1);
        self.migrate_context(2 * stride);
        self.set_bit_code_raw(stride, site.accessor);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_bit_portal_accessor(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        let (region, function) = accessor.bit_context.expect("bit portal origin");
        self.fixed_context = self.bit_portal_fixed_context(accessor);
        let stride = self.config.stride() as isize;
        if matches!(region, AggregateRegion::Global(_)) {
            let previous = self.bit_route_bias;
            self.bit_route_bias = -2 * stride;
            let digits = self.use_bit_portal_digits(accessor);
            let result = self.move_global_portal_request_fields_with_digits(region, false, digits);
            self.bit_route_bias = previous;
            result?;
        }
        if self.stage_shared_bit_portal(accessor)? {
            return Ok(());
        }
        let location = self.portal_base_location(region, function)?;
        let portal = match location {
            Location::Relative(offset) => Location::Relative(offset - 2 * stride),
            global => global,
        };
        match portal {
            Location::Global(base) => {
                self.emit_context_to_global(base, self.config.context_chunks())
            }
            Location::Relative(offset) => self.migrate_context(offset),
        }
        let cells = self.bit_portal_region_cells(accessor)?;
        let previous = self.bit_portal_cells.replace(cells);
        let result = if self.use_bit_portal_digits(accessor) {
            self.prepare_bit_portal_digits()?;
            self.emit_aggregate_digit_accessor(accessor)
        } else {
            self.emit_aggregate_accessor(accessor)
        };
        self.bit_portal_cells = previous;
        result?;
        let load = accessor.kind == PortalAccessKind::Load;
        match portal {
            Location::Global(base) => {
                if load {
                    self.move_bit_portal_value_to_stack(base)?;
                } else {
                    self.emit_global_to_context(base, self.config.context_chunks());
                }
            }
            Location::Relative(offset) => {
                let value = self.current_abi_offset(AbiField::Value)?;
                if load {
                    self.move_value(value, value - offset);
                }
                self.migrate_context(-offset);
            }
        }
        self.pop_bit_portal_frame(load)
    }

    pub(super) fn move_bit_portal_value_to_stack(
        &mut self,
        base: usize,
    ) -> Result<(), AbiCodegenError> {
        let value = self.current_abi_offset(AbiField::Value)?;
        let chunks = self.config.context_chunks();
        if let Some(target) = self.fixed_context {
            // A fixed origin has no scan per unit. Use a constant-distance
            // transfer instead of decomposing/recomposing the return byte.
            let displacement = target as isize - base as isize;
            self.move_value(value, displacement + value);
            self.migrate_context(displacement);
        } else if self.nibble_transfer {
            // The stack-top value cell was freshly allocated and is zero.
            // Avoid the old extra trip that established destination=0.
            self.global_to_relative_nibbles(base, value, value, false);
        } else {
            self.move_to(value);
            let body = self.capture(|emitter| {
                emitter.adjust(255);
                emitter.move_to(0);
                emitter.emit_global_to_context(base, chunks);
                emitter.move_to(value);
                emitter.adjust(1);
                emitter.move_to(0);
                emitter.emit_context_to_global(base, chunks);
                emitter.move_to(value);
                Ok(())
            })?;
            self.emit_loop(body);
            self.move_to(0);
            self.emit_global_to_context(base, chunks);
        }
        Ok(())
    }

    pub(super) fn pop_bit_portal_frame(&mut self, load: bool) -> Result<(), AbiCodegenError> {
        let stride = self.config.stride() as isize;
        let value = self.current_abi_offset(AbiField::Value)?;
        if load {
            self.clear(value - 2 * stride);
            self.move_value(value, value - 2 * stride);
        }
        self.clear(self.current_abi_offset(AbiField::Active)?);
        self.clear(0);
        self.clear(-stride); // Saved PC head becomes the dispatch else flag.
        self.migrate_context(-2 * stride);
        Ok(())
    }

    pub(super) fn emit_bit_dispatcher(&mut self) -> Result<(), AbiCodegenError> {
        let entries = self.bit_dispatch_entries();
        let body = self.capture(|emitter| {
            emitter.move_to(0);
            emitter.with_profile_attributes(
                "abi",
                "abi.dispatch.bits",
                "destructive bit PC dispatch",
                BTreeMap::from([
                    (
                        "pc_bits".into(),
                        emitter.dispatch_encoding.bit_width.to_string(),
                    ),
                    ("dispatch_entries".into(), entries.len().to_string()),
                ]),
                |emitter| emitter.emit_bit_tree(&entries, emitter.dispatch_encoding.bit_width),
            )?;
            // Leaves switched bookkeeping to the zero landing origin. Restore
            // the destination ABI only after all old bit/else loops have closed.
            emitter.move_to(0);
            emitter.push_move(-((2 * emitter.config.stride()) as isize));
            emitter.position = 0;
            emitter.emit_shared_bit_portals()?;
            let active = emitter.current_abi_offset(AbiField::Active)?;
            emitter.move_to(active);
            Ok(())
        })?;
        self.emit_loop(body);
        Ok(())
    }

    fn bit_dispatch_entries(&self) -> Vec<DispatchEntry<'a>> {
        let mut entries = self
            .program
            .continuations()
            .iter()
            .filter(|c| self.regions.is_none_or(|p| p.entries.contains(&c.id())))
            .map(DispatchEntry::Continuation)
            .chain(
                self.portal
                    .accessors
                    .iter()
                    .copied()
                    .map(DispatchEntry::PortalAccessor),
            )
            .chain(
                self.portal
                    .ordered_sites
                    .iter()
                    .copied()
                    .map(DispatchEntry::PortalResume),
            )
            .chain(self.fixed.into_iter().flat_map(|fixed| {
                fixed
                    .extra_resumes
                    .iter()
                    .copied()
                    .map(DispatchEntry::StaticResume)
            }))
            .collect::<Vec<_>>();
        entries.sort_unstable_by_key(|entry| self.dispatch_encoding.encode(entry.id()));
        entries
    }

    pub(super) fn bit_portal_fixed_context(&self, accessor: PortalAccessor) -> Option<usize> {
        accessor
            .bit_origin
            .map(|function| self.fixed.unwrap().contexts[&function] + 2 * self.config.stride())
    }

    fn emit_bit_tree(
        &mut self,
        entries: &[DispatchEntry<'a>],
        remaining: u8,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stride() as isize;
        if entries.is_empty() || remaining == 0 {
            if let Some(&entry) = entries.first() {
                self.move_to(0);
                self.bit_pc_packet_zero = true;
                self.with_profile_site(
                    "abi",
                    format!("abi.dispatch.case.{}", entry.id().get()),
                    "bit dispatch case",
                    |emitter| emitter.emit_dispatch_entry_body(entry),
                )?;
            } else {
                // Invalid codes retain no-match semantics. Consume remaining
                // bits as well so every leaf has the same zero landing contract.
                for bit in 0..remaining {
                    self.clear(stride + 1 + isize::from(bit));
                }
            }
            self.move_to(2 * stride);
            self.position = 0;
            return Ok(());
        }
        let bit = remaining - 1;
        let mask = 1_u16 << bit;
        let split =
            entries.partition_point(|entry| self.dispatch_encoding.encode(entry.id()) & mask == 0);
        let (zero, one) = entries.split_at(split);
        let pc = stride + 1 + isize::from(bit);
        let flag = stride;

        self.move_to(flag);
        self.adjust(1);
        self.move_to(pc);
        let yes = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(flag);
            emitter.adjust(255);
            emitter.emit_bit_tree(one, bit)?;
            emitter.move_to(pc);
            Ok(())
        })?;
        self.emit_loop(yes);
        self.move_to(flag);
        let no = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.emit_bit_tree(zero, bit)?;
            emitter.move_to(flag);
            Ok(())
        })?;
        self.emit_loop(no);
        Ok(())
    }
}
