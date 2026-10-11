//! Shared portal-relative resolvers after the ordinary bit dispatch tree.
//! Only navigation and return transport remain specialized for each region.

use super::*;

struct Group {
    gate: AbiField,
    accessors: Vec<PortalAccessor>,
    cells: usize,
    digits: bool,
}

impl AbiEmitter<'_> {
    pub(super) fn bit_portal_region_cells(
        &self,
        accessor: PortalAccessor,
    ) -> Result<usize, AbiCodegenError> {
        let (region, function) = accessor.bit_context.expect("bound bit accessor");
        Ok(match region {
            AggregateRegion::Global(global) => match self
                .program
                .global(global)
                .expect("portal global")
                .value_type()
            {
                ValueType::Array(cells) | ValueType::Aggregate { cells } => cells,
                _ => unreachable!("aggregate portal"),
            },
            AggregateRegion::Frame(aggregate) => self
                .function(function)?
                .frame_aggregates()
                .iter()
                .find(|a| a.id() == aggregate)
                .expect("portal aggregate")
                .cells(),
            AggregateRegion::Outbox => unreachable!("outbox portal"),
        })
    }

    fn shared_bit_portal_groups(&self) -> Result<Vec<Group>, AbiCodegenError> {
        let mut groups = Vec::new();
        for (kind, small, gate) in [
            (PortalAccessKind::Load, true, AbiField::NextPcLow),
            (PortalAccessKind::Store, true, AbiField::NextPcHigh),
            (PortalAccessKind::Load, false, AbiField::ReturnPcLow),
            (PortalAccessKind::Store, false, AbiField::ReturnPcHigh),
        ] {
            for digits in [false, true] {
                let mut accessors = Vec::new();
                let mut cells = 0;
                for &accessor in &self.portal.accessors {
                    if accessor.kind != kind || self.use_bit_portal_digits(accessor) != digits {
                        continue;
                    }
                    let size = self.bit_portal_region_cells(accessor)?;
                    if (size <= 256) == small {
                        accessors.push(accessor);
                        cells = cells.max(size);
                    }
                }
                // Seven selector bits can close in the portal's zero fields
                // Active..Branch without touching Index/Value/high offset.
                // Larger groups retain the verified bound-accessor fallback.
                if !accessors.is_empty() && accessors.len() <= 128 {
                    groups.push(Group {
                        gate,
                        accessors,
                        cells,
                        digits,
                    });
                }
            }
        }
        Ok(groups)
    }

    pub(super) fn stage_shared_bit_portal(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<bool, AbiCodegenError> {
        let groups = self.shared_bit_portal_groups()?;
        let mixed = groups.iter().any(|g| g.digits) && groups.iter().any(|g| !g.digits);
        for group in groups {
            let Some(rank) = group.accessors.iter().position(|a| a.id == accessor.id) else {
                continue;
            };
            let stride = self.config.stride() as isize;
            let bits =
                (usize::BITS - group.accessors.len().saturating_sub(1).leading_zeros()).max(1);
            self.bit_pc_packet_zero = false;
            for bit in 0..bits {
                if rank & (1 << bit) != 0 {
                    self.move_to(stride + 1 + bit as isize);
                    self.adjust(1);
                }
            }
            self.add_abi_field(group.gate, 1)?;
            self.add_abi_field(
                AbiField::Condition,
                if mixed && group.digits { 2 } else { 1 },
            )?;
            if self.config.frontier() {
                // Pending is outside both the consumed PC and its zero unwind window.
                self.set(3 * stride, 1);
            }
            self.move_to(0);
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn emit_shared_bit_portals(&mut self) -> Result<(), AbiCodegenError> {
        if !self.config.frontier() {
            return self.emit_shared_bit_portals_inner();
        }
        self.fixed_context = None;
        if self.shared_bit_portal_groups()?.is_empty() {
            self.frontier_origin = true;
            return Ok(());
        }
        let stride = self.config.stride() as isize;
        self.move_to(2 * stride);
        let body = self.capture(|e| {
            e.adjust(255);
            // The generic origin is the portal selector packet, one chunk
            // above its header. Ordinary packets have no pending flag.
            e.move_to(-stride);
            e.position = 0;
            e.frontier_origin = false;
            e.emit_shared_bit_portals_inner()?;
            e.move_to(2 * stride);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.frontier_origin = true;
        Ok(())
    }

    fn emit_shared_bit_portals_inner(&mut self) -> Result<(), AbiCodegenError> {
        let groups = self.shared_bit_portal_groups()?;
        // This phase follows any main-dispatch leaf; its runtime origin is
        // selected below rather than inherited from a particular emitted leaf.
        self.fixed_context = None;
        if groups.is_empty() {
            return Ok(());
        }
        // Legacy functions reserve Condition=0. Frontier functions reach this
        // phase only through the pending wrapper, at the temporary header.
        // Inspect the selected representation's resolver classes only after
        // a portal request.
        let (digit_groups, byte_groups): (Vec<_>, Vec<_>) =
            groups.into_iter().partition(|g| g.digits);
        let gate = self.current_abi_offset(AbiField::Condition)?;
        self.move_to(gate);
        let body = self.capture(|e| {
            e.adjust(255);
            if digit_groups.is_empty() {
                e.emit_shared_bit_portal_groups(&byte_groups)?;
            } else if byte_groups.is_empty() {
                e.emit_shared_bit_portal_groups(&digit_groups)?;
            } else {
                // Pending=1 selects bytes; pending=2 selects digits. After
                // a digit resolver returns, the temporary ABI's group fields
                // are zero, so the byte group guards safely fall through.
                // No additional mode or else flag is needed.
                e.move_to(gate);
                let digits = e.capture(|e| {
                    e.adjust(255);
                    e.emit_shared_bit_portal_groups(&digit_groups)?;
                    e.move_to(gate);
                    Ok(())
                })?;
                e.emit_loop(digits);
                e.emit_shared_bit_portal_groups(&byte_groups)?;
            }
            // Keep every inner group/mode bracket on the temporary ABI. Only
            // this outer bracket closes on zero tape (legacy: caller Condition).
            e.with_profile_site("abi", "abi.portal.shared.pop", "shared portal pop", |e| {
                e.pop_bit_portal_frame(false)
            })?;
            e.fixed_context = None;
            if e.config.frontier() {
                e.move_to(e.config.stride() as isize);
                e.position = 0;
            }
            e.move_to(gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        if self.config.frontier() {
            self.push_move(-(self.config.stride() as isize));
            self.position = 0;
        }
        Ok(())
    }

    fn emit_shared_bit_portal_groups(&mut self, groups: &[Group]) -> Result<(), AbiCodegenError> {
        for group in groups {
            let kind = if group.accessors[0].kind == PortalAccessKind::Load {
                "load"
            } else {
                "store"
            };
            let class = if group.cells <= 256 { "direct" } else { "page" };
            let suffix = if group.digits { ".nibbles" } else { "" };
            self.with_profile_site(
                "abi",
                format!("abi.portal.shared.group.{kind}.{class}{suffix}"),
                "shared portal resolver group",
                |e| e.emit_shared_bit_portal_group(group),
            )?;
        }
        Ok(())
    }

    fn emit_shared_bit_portal_group(&mut self, group: &Group) -> Result<(), AbiCodegenError> {
        let gate = self.current_abi_offset(group.gate)?;
        self.move_to(gate);
        let body = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            let bits = (usize::BITS - group.accessors.len().saturating_sub(1).leading_zeros())
                .max(1) as u8;
            let entries = group
                .accessors
                .iter()
                .copied()
                .enumerate()
                .map(|(rank, accessor)| (rank as u16, accessor))
                .collect::<Vec<_>>();
            emitter.with_profile_site(
                "abi",
                "abi.portal.shared.enter",
                "shared resolver navigation",
                |e| {
                    e.emit_bit_portal_origin_tree(&entries, bits)?;
                    // The old selector brackets closed at portal Active=0.
                    // Restore the portal root after closing them all.
                    e.move_to(e.config.stride() as isize);
                    e.push_move(-e.current_abi_offset(AbiField::Active)?);
                    e.position = 0;
                    e.fixed_context = None;
                    Ok(())
                },
            )?;
            let previous = emitter.bit_portal_cells.replace(group.cells);
            let result = if group.digits {
                emitter.emit_aggregate_digit_accessor(group.accessors[0])
            } else {
                emitter.emit_aggregate_accessor(group.accessors[0])
            };
            emitter.bit_portal_cells = previous;
            result?;
            emitter.with_profile_site(
                "abi",
                "abi.portal.shared.return",
                "shared resolver return",
                |e| {
                    e.set_abi_field(AbiField::Branch, 1)?;
                    e.emit_bit_portal_return_level(&group.accessors, 0)?;
                    e.move_to(0);
                    if group.accessors[0].kind == PortalAccessKind::Load && !e.config.frontier() {
                        let value = e.current_abi_offset(AbiField::Value)?;
                        let caller_value = value - 2 * e.config.stride() as isize;
                        e.clear(caller_value);
                        e.move_value(value, caller_value);
                    }
                    e.fixed_context = None;
                    Ok(())
                },
            )?;
            // Close and test all remaining groups before freeing this ABI.
            emitter.move_to(gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    fn shared_bit_portal_location(
        &self,
        accessor: PortalAccessor,
    ) -> Result<Location, AbiCodegenError> {
        let (region, function) = accessor.bit_context.expect("bound bit accessor");
        Ok(match self.portal_base_location(region, function)? {
            Location::Relative(offset) => {
                Location::Relative(offset - self.bit_portal_context_delta())
            }
            global => global,
        })
    }

    fn emit_bit_portal_origin_tree(
        &mut self,
        entries: &[(u16, PortalAccessor)],
        bits: u8,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stride() as isize;
        self.emit_consuming_bit_tree(
            entries,
            bits,
            stride + 1,
            selection::BitTreeFlag {
                offset: stride,
                live: false,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                if let Some((rank, accessor)) = entry {
                    e.move_to(0);
                    e.fixed_context = e.bit_portal_fixed_context(accessor);
                    match e.shared_bit_portal_location(accessor)? {
                        Location::Global(base) => {
                            e.emit_context_to_global(base, e.config.context_chunks())
                        }
                        Location::Relative(offset) => e.migrate_context(offset),
                    }
                    if e.use_bit_portal_digits(accessor) {
                        e.prepare_bit_portal_digits()?;
                    }
                    e.add_abi_field(AbiField::ReturnPcLow, rank as u8)?;
                    // Map the old selector guards to zero portal fields 2..9,
                    // preserving the request and the rank's return selector.
                    e.position = stride - e.current_abi_offset(AbiField::Active)?;
                }
                // Empty branches cannot be reached by a compiler-written rank.
                Ok(())
            },
        )
    }

    fn emit_bit_portal_return_level(
        &mut self,
        accessors: &[PortalAccessor],
        level: usize,
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::ReturnPcLow)?;
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(
            counter,
            (accessors.len() - 1) as u8,
            level as u8,
            &mut |_| Ok(()),
            &mut |e, level| {
                e.emit_consuming_case(branch, |e| {
                    let accessor = accessors[usize::from(level)];
                    e.fixed_context = e.bit_portal_fixed_context(accessor);
                    let load = accessor.kind == PortalAccessKind::Load;
                    match e.shared_bit_portal_location(accessor)? {
                        Location::Global(base) => {
                            if load {
                                e.move_bit_portal_value_to_stack(base)?;
                            } else {
                                e.emit_global_to_context(base, e.config.context_chunks());
                            }
                        }
                        Location::Relative(offset) => {
                            let value = e.current_abi_offset(AbiField::Value)?;
                            if load {
                                e.move_value(value, value - offset);
                            }
                            e.migrate_context(-offset);
                        }
                    }
                    if load && e.config.frontier() {
                        e.deliver_bit_portal_response(accessor)?;
                    }
                    // The temporary stack ABI has zero selector/gate fields;
                    // all old brackets close there before it can be freed.
                    Ok(())
                })
            },
        )
    }
}
