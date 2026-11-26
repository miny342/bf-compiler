//! Scalar global accessors share dispatch, not the ordinary function protocol.
//! Caller locals stay in place. A root-only saved PC names a caller-specific
//! resume gate; that gate delivers VALUE straight to the actual destination.
//! No helper activation, scalar outbox or runtime frame sweep is involved.
use super::*;

impl<'a> AbiEmitter<'a> {
    fn dedicated_saved_head(&self) -> isize {
        -(((1 + usize::from(self.nibble_transfer) + if self.config.left_stack() { 2 } else { 0 })
            * self.config.stride()) as isize)
    }

    pub(in super::super) fn emit_dedicated_array_call(
        &mut self,
        call: ContinuationId,
        caller: FunctionId,
        callee: FunctionId,
        arguments: &[ValueOperand],
        return_to: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        let p = self.array_portal.unwrap();
        let a = *p.accessors.iter().find(|a| a.function == callee).unwrap();
        if self.shared_dedicated_array_transport(a) {
            return self.emit_shared_dedicated_array_call(call, caller, a, arguments, return_to);
        }
        let constants = p.constants[&call];
        let AggregateRegion::Global(g) = a.region else {
            unreachable!()
        };
        let root = self.static_layout.aggregate_base_head(g)?;
        let original_context = self.fixed_context;
        let result = self.with_profile_site(
            "abi",
            "abi.portal.scalar.dedicated.call",
            "dedicated scalar request",
            |e| {
                e.materialize_direct_bindings(caller)?;
                if e.nibble_transfer {
                    e.emit_array_portal_caller_bits(call, caller, callee, arguments)?;
                }
                let sources = (0..4)
                    .filter(|&i| i != 2 && !(e.nibble_transfer && i < 2) && constants[i].is_none())
                    .map(|i| {
                        let address = cell(arguments[i]);
                        Ok((i, address, e.address_location(address, caller)?))
                    })
                    .collect::<Result<Vec<_>, AbiCodegenError>>()?;
                for (n, &(i, address, source)) in sources.iter().enumerate() {
                    let consume = !sources[n + 1..].iter().any(|&(_, _, p)| p == source)
                        && e.lifetime.terminal_dead(call, address);
                    let target = root + [LOW, HIGH, MODE, RESTORE][i] as usize;
                    if e.nibble_transfer
                        && e.fixed_context.is_none()
                        && let Location::Relative(source) = source
                    {
                        e.relative_to_global_nibbles(
                            source,
                            target,
                            !consume,
                            "abi.portal.scalar.dedicated.input",
                        )?;
                    } else if consume {
                        e.move_location_to_zero(source, Location::Global(target));
                    } else {
                        // The caller's consumed PC window is free until dispatch.
                        e.copy_locations_to_zeroed_destination(
                            source,
                            Location::Global(target),
                            Location::Relative(e.array_workspace_bias() + 18),
                        );
                    }
                }
                e.move_to(0);
                e.emit_context_to_global(root, 0);
                e.fixed_context = None;
                e.navigation_origin = NavigationOrigin::Frontier;
                let saved = e.dedicated_saved_head();
                e.set_bit_code_raw(saved, return_to);
                if let Some(mode) = constants[2]
                    && mode != 0
                {
                    e.move_to(MODE);
                    e.adjust(mode);
                }
                if e.config.left_stack() {
                    e.migrate_context(-e.array_workspace_bias());
                }
                e.set_next_pc(a.entry)
            },
        );
        // Other terminal arms are emitted from the same caller. As with
        // emit_fixed_call, runtime migration must not leak into their metadata.
        self.fixed_context = original_context;
        result
    }

    pub(super) fn emit_dedicated_array_enter(
        &mut self,
        _a: Accessor,
    ) -> Result<(), AbiCodegenError> {
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.enter",
            "activate array-local resolver",
            |e| {
                if e.config.left_stack() {
                    e.migrate_context(e.array_workspace_bias());
                }
                // The global dispatcher consumed the entry PC. Its old bit/else
                // guards close in the zero landing packet after this leaf.
                let saved = e.dedicated_saved_head();
                for bit in 0..e.dispatch_encoding.bit_width {
                    let bit = 1 + isize::from(bit);
                    e.move_static_value(saved + bit, bit, 1);
                }
                e.move_to(0);
                e.adjust(1);
                e.move_to(PENDING);
                e.adjust(1);
                e.move_to(0);
                e.leave_array_root();
                Ok(())
            },
        )
    }

    pub(in super::super) fn emit_dedicated_array_resume(
        &mut self,
        r: DedicatedResume,
    ) -> Result<(), AbiCodegenError> {
        let AggregateRegion::Global(g) = r.region else {
            unreachable!()
        };
        let root = self.static_layout.aggregate_base_head(g)?;
        let a = *self
            .array_portal
            .unwrap()
            .accessors
            .iter()
            .find(|a| a.function == r.accessor)
            .unwrap();
        let shared = self.shared_dedicated_array_transport(a);
        let local = self.local_shared_array_transport(a);
        let fused = self.array_uniform_response(a).is_some();
        let origin = if shared {
            self.fixed.unwrap().contexts[&a.function]
                .checked_add_signed(if local {
                    self.array_mailbox_saved_offset(a)
                } else {
                    0
                })
                .unwrap()
        } else {
            root
        };
        let value = if local {
            self.fixed.unwrap().contexts[&a.function] + MAILBOX_VALUE as usize
        } else if shared {
            origin
                .checked_add_signed(
                    self.layout(a.function)?
                        .frame
                        .frame_offset(FrameSlot::new(0)),
                )
                .unwrap()
        } else {
            root + VALUE as usize
        };
        let caller_base = self.fixed.and_then(|p| p.contexts.get(&r.caller)).copied();
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.dedicated.resume",
            "direct scalar response",
            |e| {
                e.move_to(0);
                if let Some(base) = caller_base {
                    e.migrate_context(base as isize - origin as isize);
                } else {
                    // No extra caller head was allocated: the ordinary free
                    // frontier and its outbound anchor breadcrumbs identify it.
                    e.emit_global_to_context(origin, 0);
                }
                e.fixed_context = caller_base;
                e.resume_array_aggregate(a, r, caller_base)?;
                if let Some(output) = r.output.filter(|_| !fused) {
                    let target = e.address_location(output, r.caller)?;
                    if e.nibble_transfer
                        && caller_base.is_none()
                        && let Location::Relative(target) = target
                    {
                        e.move_global_to_relative_nibbles(value, target, None);
                    } else {
                        e.move_location(Location::Global(value), target);
                    }
                }
                Ok(())
            },
        )?;
        // Keep the resume region intact: its successor can be a soft-only
        // node without a separate global dispatcher entry.
        let target = self.program.continuation(r.id).unwrap();
        self.emit_function_entry(target)
    }
}
