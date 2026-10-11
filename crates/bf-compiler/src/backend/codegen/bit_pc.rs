//! Experimental bit PCs. Dynamic calls reuse the consumed frontier packet as
//! the callee's bottom resume record; return exposes that record without copying.
//!
//! Bits live in one 16-cell chunk immediately above the ABI context. Its head
//! is the reusable else flag. Old brackets unwind in a zero chunk three strides
//! above the destination context, then a shared tail restores the ABI origin.
//! This chunk is free tape for dynamic frames and reserved portal metadata.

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
        let code = self.dispatch_encoding.encode(id);
        for bit in 0..self.dispatch_encoding.bit_width {
            let cell = self.bit_location_offset(head, 1 + usize::from(bit));
            self.set_location(cell, ((code >> bit) & 1) as u8);
        }
    }

    pub(super) fn set_bit_code(&mut self, head: isize, id: ContinuationId) {
        self.set_bit_code_location(Location::Relative(head), id);
    }

    /// A consumed packet or an unused activation is zero. In particular,
    /// skip zero bits at portals instead of making a global round trip for
    /// each zero constant.
    pub(super) fn set_bit_code_to_zero(&mut self, head: Location, id: ContinuationId) {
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
        let code = self.dispatch_encoding.encode(id);
        for bit in 0..self.dispatch_encoding.bit_width {
            if code & (1_u16 << bit) != 0 {
                self.move_to(head + 1 + isize::from(bit));
                self.adjust(1);
            }
        }
    }

    pub(super) fn set_bit_portal_codes(
        &mut self,
        base: Location,
        accessor: ContinuationId,
        resume: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        let offset = match base {
            Location::Relative(offset) => offset,
            Location::Global(_) => {
                self.move_context_to_location(base);
                0
            }
        };
        let stride = self.config.stride() as isize;
        let active = self.current_abi_offset(AbiField::Active)?;
        self.set(offset + active, 1);
        // Local aggregate heads are allocated scan flags. Temporarily lend
        // these two heads to the dispatch gate and its zero landing area.
        self.clear(offset + stride);
        self.clear(offset + 3 * stride);
        self.set_bit_code_raw(offset + stride, accessor);
        self.set_bit_code_raw(offset + 2 * stride, resume);
        self.move_to(0);
        if matches!(base, Location::Global(_)) {
            self.move_location_to_context(base);
        }
        Ok(())
    }

    pub(super) fn move_bit_portal_resume(&mut self) {
        let stride = self.config.stride() as isize;
        for bit in 0..self.dispatch_encoding.bit_width {
            let cell = 1 + isize::from(bit);
            self.move_value(2 * stride + cell, stride + cell);
        }
    }

    pub(super) fn clear_bit_portal_context(&mut self, base: Location) {
        let offset = match base {
            Location::Relative(offset) => offset,
            Location::Global(_) => {
                self.move_context_to_location(base);
                0
            }
        };
        for field in AbiField::ALL {
            self.clear(offset + self.config.logical_offset_from_head(field.index()) as isize);
        }
        self.move_to(0);
        if matches!(base, Location::Global(_)) {
            self.move_location_to_context(base);
        }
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
            .collect::<Vec<_>>();
        entries.sort_unstable_by_key(|entry| self.dispatch_encoding.encode(entry.id()));
        entries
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
