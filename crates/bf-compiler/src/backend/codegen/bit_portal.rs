//! Shared portal-relative resolvers after the ordinary bit dispatch tree.
//! Only navigation and return transport remain specialized for each region.

use super::*;

struct Group {
    gate: AbiField,
    accessors: Vec<PortalAccessor>,
    cells: usize,
    digits: bool,
    kind: PortalAccessKind,
    local_pages: bool,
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
        // Operation is a consumed 0/1/2 byte at the selected payload, rather
        // than another complete selector. Gates belong to the temporary stack
        // header; the root's PcHigh operation byte is independent of them.
        let gates = [
            AbiField::NextPcLow,
            AbiField::NextPcHigh,
            AbiField::ReturnPcLow,
            AbiField::ReturnPcHigh,
            AbiField::PcLow,
            AbiField::PcHigh,
        ];
        for digits in [false, true] {
            let mut gate_index = 0;
            for small in [true, false] {
                for local_pages in [false, true] {
                    let mut accessors = Vec::new();
                    for &accessor in &self.portal.accessors {
                        if self.use_bit_portal_digits(accessor) == digits
                            && (self.bit_portal_region_cells(accessor)? <= 256) == small
                            && (self.array_portal.is_some()
                                && matches!(
                                    accessor.bit_context.unwrap().0,
                                    AggregateRegion::Frame(_)
                                ))
                                == local_pages
                        {
                            accessors.push(accessor);
                        }
                    }
                    for chunk in accessors.chunks(128) {
                        // Seven origin bits fit the portal's zero unwind fields.
                        // Extreme numbers retain the bound-accessor fallback.
                        let Some(&gate) = gates.get(gate_index) else {
                            break;
                        };
                        gate_index += 1;
                        let mut cells = 0;
                        for &accessor in chunk {
                            cells = cells.max(self.bit_portal_region_cells(accessor)?);
                        }
                        let first = chunk[0].kind;
                        let kind = if chunk.iter().all(|a| a.kind == first) {
                            first
                        } else {
                            PortalAccessKind::Runtime {
                                exchange: chunk
                                    .iter()
                                    .any(|a| a.kind == PortalAccessKind::Exchange),
                            }
                        };
                        groups.push(Group {
                            gate,
                            accessors: chunk.to_vec(),
                            cells,
                            digits,
                            kind,
                            local_pages,
                        });
                    }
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
            let stride = self.config.stack_stride();
            let bits =
                (usize::BITS - group.accessors.len().saturating_sub(1).leading_zeros()).max(1);
            self.pc_packet = PcPacket::Unknown;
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
            self.navigation_origin = NavigationOrigin::Frontier;
            return Ok(());
        }
        let stride = self.config.stack_stride();
        self.move_to(2 * stride);
        let body = self.capture(|e| {
            e.adjust(255);
            // The generic origin is the portal selector packet, one chunk
            // above its header. Ordinary packets have no pending flag.
            e.move_to(-stride);
            e.position = 0;
            e.navigation_origin = NavigationOrigin::ContextHead;
            e.emit_shared_bit_portals_inner()?;
            e.move_to(2 * stride);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.navigation_origin = NavigationOrigin::Frontier;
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
                e.move_to(e.config.stack_stride());
                e.position = 0;
            }
            e.move_to(gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        if self.config.frontier() {
            self.push_move(-(self.config.stack_stride()));
            self.position = 0;
        }
        Ok(())
    }

    fn emit_shared_bit_portal_groups(&mut self, groups: &[Group]) -> Result<(), AbiCodegenError> {
        for group in groups {
            let kind = match group.kind {
                PortalAccessKind::Load => "load",
                PortalAccessKind::Store => "store",
                PortalAccessKind::Exchange => "exchange",
                PortalAccessKind::Runtime { .. } => "shared",
            };
            let class = if group.cells <= 256 { "direct" } else { "page" };
            let suffix = if group.digits { ".nibbles" } else { "" };
            self.with_profile_attributes(
                "abi",
                format!(
                    "abi.portal.shared.group.{kind}.{class}{suffix}.{:?}",
                    group.gate
                ),
                "shared portal resolver group",
                BTreeMap::from([
                    ("gate".into(), format!("{:?}", group.gate)),
                    ("origins".into(), group.accessors.len().to_string()),
                    ("payload_cells".into(), group.cells.to_string()),
                ]),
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
                    e.emit_bit_portal_origin_tree(
                        &entries,
                        bits,
                        matches!(group.kind, PortalAccessKind::Runtime { .. }),
                    )?;
                    // The old selector brackets closed at portal Active=0.
                    // Restore the portal root after closing them all.
                    e.move_to(e.config.stack_stride());
                    e.push_move(-e.current_abi_offset(AbiField::Active)?);
                    e.position = 0;
                    e.fixed_context = None;
                    Ok(())
                },
            )?;
            // Scratch3 kept the operation outside the origin tree's zero
            // unwind window. That tree is closed now; page selection will
            // reuse Scratch3 for its return digit, and carry PcHigh outwards.
            if matches!(group.kind, PortalAccessKind::Runtime { .. }) {
                emitter.move_abi_field(AbiField::Scratch3, AbiField::PcHigh);
            }
            let previous = emitter.bit_portal_cells.replace(group.cells);
            let mut resolver = group.accessors[0];
            resolver.kind = group.kind;
            let original_config = emitter.config;
            if group.local_pages {
                emitter.config = emitter.config.with_array_portal(false);
            }
            let result = if group.digits {
                emitter.emit_aggregate_digit_accessor(resolver)
            } else {
                emitter.emit_aggregate_accessor(resolver)
            };
            emitter.config = original_config;
            emitter.bit_portal_cells = previous;
            result?;
            emitter.with_profile_site(
                "abi",
                "abi.portal.shared.return",
                "shared resolver return",
                |e| {
                    e.add_abi_field(AbiField::Branch, 1)?;
                    e.emit_bit_portal_return_level(&group.accessors, 0)?;
                    e.move_to(0);
                    if !e.config.frontier() {
                        let value = e.current_abi_offset(AbiField::Value)?;
                        let caller_value = value - 2 * e.config.stack_stride();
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
        runtime_mode: bool,
    ) -> Result<(), AbiCodegenError> {
        let stride = self.config.stack_stride();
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
                    let operation = match accessor.kind {
                        PortalAccessKind::Load => 0,
                        PortalAccessKind::Store => 1,
                        PortalAccessKind::Exchange => 2,
                        PortalAccessKind::Runtime { .. } => {
                            unreachable!("sites have a static operation")
                        }
                    };
                    if runtime_mode && operation != 0 {
                        e.add_abi_field(AbiField::Scratch3, operation)?;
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
                    let load = accessor.kind.returns_value();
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
