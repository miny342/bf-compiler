//! Share distant transport without allocating an ordinary helper activation.
//! The helper's existing static frame is only a zero-on-idle mailbox. Its
//! parameter cells, native bits and saved PC are consumed by shared gates.
//! Array roots still execute the original byte/bit resolver without dispatch.
use super::*;

impl AbiEmitter<'_> {
    pub(super) fn shared_dedicated_array_transport(&self, a: Accessor) -> bool {
        self.array_portal.is_some_and(|p| p.shared_transport)
            && a.owner.is_none()
            && self
                .fixed
                .is_some_and(|p| p.contexts.contains_key(&a.function))
    }

    pub(super) fn emit_shared_dedicated_array_call(
        &mut self,
        call: ContinuationId,
        caller: FunctionId,
        a: Accessor,
        arguments: &[ValueOperand],
        return_to: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        let original_context = self.fixed_context;
        let base = self.fixed.unwrap().contexts[&a.function];
        let frame = self.layout(a.function)?.frame.clone();
        let constants = self.array_portal.unwrap().constants[&call];
        let pull = self.shared_array_portal_requests(a.function)?.is_some();
        let result = self.with_profile_site(
            "abi",
            "abi.portal.scalar.mailbox.call",
            "stage dedicated mailbox",
            |e| {
                e.materialize_direct_bindings(caller)?;
                if e.nibble_transfer {
                    e.emit_array_portal_caller_bits(call, caller, a.function, arguments)?;
                }
                let sources = (0..4)
                    .filter(|&i| !(e.nibble_transfer && i < 2) && !pull && constants[i].is_none())
                    .map(|i| {
                        let address = cell(arguments[i]);
                        Ok((i, address, e.address_location(address, caller)?))
                    })
                    .collect::<Result<Vec<_>, AbiCodegenError>>()?;
                for (n, &(i, address, source)) in sources.iter().enumerate() {
                    let consume = a.width == 1
                        && !sources[n + 1..].iter().any(|&(_, _, p)| p == source)
                        && e.lifetime.terminal_dead(call, address);
                    let offset = if i == 3 {
                        e.array_slide_packet_input(a)
                            .unwrap_or_else(|| frame.frame_offset(FrameSlot::new(i)))
                    } else {
                        frame.frame_offset(FrameSlot::new(i))
                    };
                    let target = base.checked_add_signed(offset).unwrap();
                    if e.nibble_transfer
                        && e.fixed_context.is_none()
                        && let Location::Relative(source) = source
                    {
                        e.relative_to_global_nibbles(
                            source,
                            target,
                            !consume,
                            "abi.portal.scalar.mailbox.input",
                        )?;
                    } else if consume {
                        e.move_location_to_zero(source, Location::Global(target));
                    } else {
                        e.copy_locations_to_zeroed_destination(
                            source,
                            Location::Global(target),
                            Location::Relative(18),
                        );
                    }
                }
                e.snapshot_array_aggregate(call, caller, a)?;
                e.prepare_array_response(a, caller, constants[2].unwrap(), pull)?;
                e.move_to(0);
                e.emit_context_to_global(base, 0);
                e.fixed_context = None;
                e.frontier_origin = true;
                // Resume bits and parameter padding occupy disjoint lanes.
                // No mailbox frame head is marked: only the disposable entry
                // packet is live while the global dispatcher selects it.
                let saved = -(((frame.frame_chunks() - frame.context_chunks()) * e.config.stride())
                    as isize);
                e.set_bit_code_raw(saved, return_to);
                if let Some(mode) = constants[2]
                    && mode != 0
                {
                    e.move_to(frame.frame_offset(FrameSlot::new(2)));
                    e.adjust(mode);
                }
                e.set_next_pc(a.entry)
            },
        );
        // Sibling region terminals are still emitted at the caller origin.
        self.fixed_context = original_context;
        result
    }

    pub(super) fn emit_shared_dedicated_array_return(
        &mut self,
        a: Accessor,
    ) -> Result<(), AbiCodegenError> {
        let AggregateRegion::Global(g) = a.region else {
            unreachable!()
        };
        let root = self.static_layout.aggregate_base_head(g)?;
        let base = self.fixed.unwrap().contexts[&a.function];
        let frame = self.layout(a.function)?.frame.clone();
        self.fixed_context = None;
        self.frontier_origin = true;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.mailbox.return",
            "shared array to mailbox response",
            |e| {
                e.move_to(0);
                e.migrate_context(base as isize - root as isize);
                e.fixed_context = Some(base);
                // Both byte selectors were consumed on entry. In bit mode these
                // scalar lanes were never written. Reads/exchanges return one
                // byte here; a write's VALUE is already zero.
                let output = frame.frame_offset(FrameSlot::new(0));
                e.move_location_to_zero(
                    Location::Global(root + VALUE as usize),
                    Location::Relative(output),
                );
                let saved = -(((frame.frame_chunks() - frame.context_chunks()) * e.config.stride())
                    as isize);
                for bit in 0..e.dispatch_encoding.bit_width {
                    let bit = 1 + isize::from(bit);
                    e.move_static_value(saved + bit, bit, 1);
                }
                e.move_to(0);
                e.adjust(1);
                e.bit_pc_packet_zero = false;
                Ok(())
            },
        )
    }
}
