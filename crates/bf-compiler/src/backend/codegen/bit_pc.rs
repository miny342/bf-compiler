//! Experimental bit PCs. Ordinary bodies execute at the first free chunk
//! head F, with no persistent context chunk. A goto writes an allocated PC
//! packet at F; dispatch consumes its bits and allocation head, restoring F.
//! Calls reuse F as the callee's saved resume record. Return clears callee
//! locals and exposes that record without copying its PC.
//!
//! The selector uses q = packet head + stride as its bookkeeping origin.
//! Leaves rebase onto packet head + 2 * stride so old bit/else brackets close
//! in the free chunk following the outgoing packet. The shared tail restores
//! its head. Fixed activations reserve this free window at compile time.
//! Portal requests retain an independent allocated metadata header, one
//! chunk above their saved resume record. Their current PC follows that header.
//! BFC_EVAL_FRONTIER_ABI=0 retains the older context-based experiment.

use super::dispatch::DispatchEntry;
use super::*;

impl<'a> AbiEmitter<'a> {
    pub(super) fn direct_bit_portal_request(
        &self,
        function: FunctionId,
        region: AggregateRegion,
    ) -> bool {
        self.direct_fixed_portal_requests
            && self.config.bit_pc()
            && !self.fixed_nibble_portals
            && matches!(region, AggregateRegion::Global(_))
            && self
                .fixed
                .is_some_and(|plan| plan.contexts.contains_key(&function))
    }

    pub(super) fn bit_location_offset(&self, base: Location, offset: usize) -> Location {
        match base {
            Location::Relative(base) => Location::Relative(base + offset as isize),
            Location::Global(base) => Location::Global(base + offset),
        }
    }

    pub(super) fn set_bit_code_location(&mut self, head: Location, id: ContinuationId) {
        self.pc_packet = PcPacket::Unknown;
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
        self.pc_packet = PcPacket::Unknown;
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
        self.pc_packet = PcPacket::Unknown;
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
        // Dynamic origins stage under the real caller before dispatch. A
        // uniform fixed-origin recipe instead pulls the original cells in
        // its bound accessor, without an intermediate request copy.
        if self.shared_fixed_portal_requests
            && self.config.frontier()
            && !self.fixed_nibble_portals
            && self
                .fixed
                .is_some_and(|plan| plan.contexts.contains_key(&site.function))
        {
            // Direct call regions can borrow a caller's parameters. A shared
            // accessor runs after dispatch, so materialize them before taking
            // a recipe tied to this function's reserved physical frame.
            self.materialize_direct_bindings(site.function)?;
        }
        if self.shared_bit_portal_request(site.accessor)?.is_none() {
            self.stage_global_portal_data(site)?;
        }
        self.push_bit_portal_frames(site)
    }

    pub(super) fn push_bit_portal_frames(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stack_stride();
        // The consumed caller packet becomes a saved resume chunk. A second
        // chunk supplies the accessor ABI/zero return-value cell, followed by
        // its disposable current PC packet on otherwise free tape.
        let resume_head = if self.config.frontier() { 0 } else { stride };
        self.move_to(resume_head);
        self.adjust(1);
        self.set_bit_code_raw(resume_head, site.resume);
        let portal_head = resume_head + stride;
        self.move_to(portal_head);
        self.adjust(1);
        if !self.head_active {
            let active = self.current_abi_offset(AbiField::Active)?;
            self.move_to(portal_head + active);
            self.adjust(1);
        }
        self.migrate_context(portal_head);
        self.navigation_origin = NavigationOrigin::ContextHead;
        self.set_bit_code_raw(stride, site.accessor);
        if self.config.frontier() {
            self.move_to(stride);
            self.adjust(1);
        }
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_bit_portal_accessor(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        let (region, function) = accessor.bit_context.expect("bit portal origin");
        self.fixed_context = self.bit_portal_fixed_context(accessor);
        if let Some(site) = self.shared_bit_portal_request(accessor.id)? {
            let delta = self.bit_portal_context_delta();
            let previous = self.fixed_context;
            self.fixed_context = previous.map(|base| base.checked_add_signed(-delta).unwrap());
            self.migrate_context(-delta);
            // The caller's former scratch packet now holds its saved PC.
            // Use the independent portal header's zero restore field instead.
            let restore = Location::Relative(delta + self.current_abi_offset(AbiField::Restore)?);
            self.stage_global_portal_data_with_restore(site, restore, true)?;
            self.migrate_context(delta);
            self.fixed_context = previous;
        } else if matches!(region, AggregateRegion::Global(_))
            && !self.direct_bit_portal_request(function, region)
        {
            let previous = self.bit_route_bias;
            self.bit_route_bias = -self.bit_portal_context_delta();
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
            Location::Relative(offset) => {
                Location::Relative(offset - self.bit_portal_context_delta())
            }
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
        let original_config = self.config;
        if self.array_portal.is_some() && matches!(region, AggregateRegion::Frame(_)) {
            // Local multi-cell fallback keeps its original one-header pages.
            self.config = self.config.with_array_portal(false);
        }
        let result = if self.use_bit_portal_digits(accessor) {
            self.prepare_bit_portal_digits()?;
            self.emit_aggregate_digit_accessor(accessor)
        } else {
            self.emit_aggregate_accessor(accessor)
        };
        self.config = original_config;
        self.bit_portal_cells = previous;
        result?;
        let load = accessor.kind.returns_value();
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
        if load && self.config.frontier() {
            self.deliver_bit_portal_response(accessor)?;
        }
        self.pop_bit_portal_frame(load && !self.config.frontier())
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
        let stride = self.config.stack_stride();
        let value = self.current_abi_offset(AbiField::Value)?;
        if load {
            self.clear(value - 2 * stride);
            self.move_value(value, value - 2 * stride);
        }
        if !self.head_active {
            self.clear(self.current_abi_offset(AbiField::Active)?);
        }
        self.clear(0);
        if !self.config.frontier() {
            self.clear(-stride);
        }
        self.migrate_context(-self.bit_portal_context_delta());
        self.navigation_origin = NavigationOrigin::for_config(self.config);
        Ok(())
    }

    pub(super) fn emit_bit_dispatcher(&mut self) -> Result<(), AbiCodegenError> {
        let entries = self.bit_dispatch_entries();
        let body = self.capture(|emitter| {
            emitter.move_to(0);
            if emitter.config.frontier() {
                // Its live allocation head supplies the first else flag.
                // Both selected branches consume it before entering a body.
                emitter.move_to(emitter.config.stack_stride());
                emitter.position = 0;
            }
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
            emitter.push_move(-2 * emitter.config.stack_stride());
            emitter.position = 0;
            emitter.emit_shared_bit_portals()?;
            emitter.emit_array_portal_kernel()?;
            let guard = if emitter.head_active {
                0
            } else {
                emitter.current_abi_offset(AbiField::Active)?
            };
            emitter.move_to(guard);
            Ok(())
        })?;
        self.emit_loop(body);
        Ok(())
    }

    pub(super) fn bit_dispatch_entries(&self) -> Vec<(u16, DispatchEntry<'a>)> {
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
            .map(|entry| (self.dispatch_encoding.encode(entry.id()), entry))
            .collect::<Vec<_>>();
        entries.sort_unstable_by_key(|&(code, _)| code);
        entries
    }

    pub(super) fn bit_portal_context_delta(&self) -> isize {
        (if self.config.frontier() { 1 } else { 2 }) * self.config.stack_stride()
    }

    pub(super) fn deliver_bit_portal_response(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        let (region, function) = accessor.bit_context.expect("bound portal");
        let layout = self.layout(function)?;
        let response = if matches!(region, AggregateRegion::Global(_)) {
            layout.frame.route_offset(ROUTE_VALUE)?
        } else {
            layout
                .frame
                .frame_offset(layout.portal_response.expect("load response slot"))
        };
        let destination = response - self.bit_portal_context_delta();
        let value = self.current_abi_offset(AbiField::Value)?;
        self.move_value(value, destination);
        Ok(())
    }

    pub(super) fn bit_portal_fixed_context(&self, accessor: PortalAccessor) -> Option<usize> {
        accessor.bit_origin.map(|function| {
            self.fixed.unwrap().contexts[&function]
                .checked_add_signed(self.bit_portal_context_delta())
                .unwrap()
        })
    }

    fn emit_bit_tree(
        &mut self,
        entries: &[(u16, DispatchEntry<'a>)],
        remaining: u8,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stack_stride();
        self.emit_consuming_bit_tree(
            entries,
            remaining,
            if self.config.frontier() {
                1 - stride
            } else {
                stride + 1
            },
            selection::BitTreeFlag {
                offset: if self.config.frontier() {
                    -stride
                } else {
                    stride
                },
                live: self.config.frontier(),
            },
            selection::EmptyBitBranches::Prune,
            &mut |e, entry, remaining| {
                if let Some((_, entry)) = entry {
                    if e.config.frontier() {
                        let portal = matches!(entry, DispatchEntry::PortalAccessor(_));
                        e.move_to(if portal { -2 * stride } else { -stride });
                        e.position = 0;
                        e.navigation_origin = if portal {
                            NavigationOrigin::ContextHead
                        } else {
                            NavigationOrigin::Frontier
                        };
                    } else {
                        e.move_to(0);
                    }
                    e.pc_packet = PcPacket::KnownZero;
                    e.with_profile_attributes(
                        "abi",
                        format!("abi.dispatch.case.{}", entry.id().get()),
                        "bit dispatch case",
                        entry.profile_attributes(e.program),
                        |e| e.emit_dispatch_entry_body(entry),
                    )?;
                } else {
                    // Consume invalid codes too: every leaf must satisfy the same
                    // zero landing contract before closing the old bit brackets.
                    for bit in 0..remaining {
                        e.clear(if e.config.frontier() {
                            1 - stride + isize::from(bit)
                        } else {
                            stride + 1 + isize::from(bit)
                        });
                    }
                }
                let landing = if e.config.frontier() {
                    if entry.is_none() {
                        stride
                    } else if e.navigation_origin == NavigationOrigin::Frontier {
                        2 * stride
                    } else {
                        3 * stride
                    }
                } else {
                    2 * stride
                };
                e.move_to(landing);
                e.position = 0;
                Ok(())
            },
        )
    }
}
