//! Decompose index bytes at the caller and pass native Boolean digits.
//! Root-only ingress stays outside the dispatcher's zero landing packet.
use super::*;

impl AbiEmitter<'_> {
    pub(in super::super) fn array_portal_caller_bits(&self, callee: FunctionId) -> bool {
        self.nibble_transfer
            && self.array_portal.is_some_and(|p| {
                p.accessors
                    .iter()
                    .any(|a| a.function == callee && a.owner.is_none())
            })
    }

    pub(in super::super) fn emit_array_portal_caller_bits(
        &mut self,
        call: ContinuationId,
        caller: FunctionId,
        callee: FunctionId,
        arguments: &[ValueOperand],
    ) -> Result<(), AbiCodegenError> {
        let plan = self.array_portal.unwrap();
        let constants = plan.constants[&call];
        let callee_frame = self.layout(callee)?.frame.clone();
        let callee_context = (callee_frame.frame_chunks() * self.config.stride()) as isize;
        let fixed_callee = self.fixed.and_then(|p| p.contexts.get(&callee)).copied();
        let first = callee_frame.aggregate_element_offset(crate::FrameAggregateId::new(0), 0)?;
        // Decompose beyond future parameters, before marking callee heads.
        // Fixed callees have a separate pool; dynamic callees use a known delta.
        let zero = fixed_callee.map_or(callee_context + 18, |_| 18);
        let bits = std::array::from_fn::<_, 8, _>(|i| zero + 1 + i as isize);
        for byte in 0..2 {
            if let Some(value) = constants[byte] {
                debug_assert_eq!(value, 0, "only absent index bytes are constant parameters");
                continue;
            }
            let address = cell(arguments[byte]);
            let source_location = self.address_location(address, caller)?;
            let aliased_later = (byte + 1..arguments.len()).any(|i| {
                constants[i].is_none()
                    && self
                        .address_location(cell(arguments[i]), caller)
                        .is_ok_and(|p| p == source_location)
            });
            let consume = !aliased_later && self.lifetime.terminal_dead(call, address);
            let Location::Relative(source) = source_location else {
                unreachable!("portal indices are frame-owned and bindings were materialized")
            };
            let preserve = !consume;
            self.with_profile_site_infallible(
                "abi",
                "abi.portal.scalar.index.decompose",
                "caller byte to native bits",
                |e| {
                    // Static countdown levels encode the known bit flips.
                    // The transport.rs slide increment was evaluated here too,
                    // but its runtime carry scan executes more logical RLE.
                    e.array_portal_bit_increment_level(source, bits[0], 8, 0);
                    if preserve {
                        // Rebuild a live byte from eight Boolean tests, without
                        // packing or counting down its numeric value again.
                        for (i, bit) in bits.into_iter().enumerate() {
                            e.move_to(bit);
                            let body = e.capture_infallible(|e| {
                                e.adjust(255);
                                e.move_to(source);
                                e.adjust(1_u8 << i);
                                e.move_to(zero + 10);
                                e.adjust(1);
                                e.move_to(bit);
                            });
                            e.emit_loop(body);
                            e.move_static_value(zero + 10, bit, 1);
                        }
                    }
                    e.move_to(0);
                },
            );
            let offset = first + (byte * 8) as isize;
            let destination = fixed_callee
                .map_or(Location::Relative(callee_context + offset), |base| {
                    Location::Global(base.checked_add_signed(offset).unwrap())
                });
            let context_chunks = self.navigation_context_chunks();
            self.with_profile_site_infallible(
                "abi",
                "abi.portal.scalar.index.transport.bits",
                "native bit transport",
                |e| {
                    let delta = match (destination, e.fixed_context) {
                        (Location::Relative(p), _) => Some(p - bits[0]),
                        (Location::Global(p), Some(base)) => {
                            Some(p as isize - base as isize - bits[0])
                        }
                        _ => None,
                    };
                    if let Some(delta) = delta {
                        e.move_boolean_vector(bits[0], 8, delta);
                    } else {
                        let Location::Global(destination) = destination else {
                            unreachable!()
                        };
                        // A dynamic caller needs navigation, rather than a
                        // constant delta. Each Boolean crosses at most once.
                        for (i, bit) in bits.into_iter().enumerate() {
                            e.move_to(bit);
                            let body = e.capture_infallible(|e| {
                                e.adjust(255);
                                e.move_to(0);
                                e.emit_context_to_global(destination + i, context_chunks);
                                e.adjust(1);
                                e.emit_global_to_context(destination + i, context_chunks);
                                e.move_to(bit);
                            });
                            e.emit_loop(body);
                        }
                        e.move_to(0);
                    }
                },
            );
        }
        Ok(())
    }

    pub(super) fn emit_array_portal_helper_bits(
        &mut self,
        a: Accessor,
        root: usize,
    ) -> Result<(), AbiCodegenError> {
        let first = self
            .layout(a.function)?
            .frame
            .aggregate_element_offset(crate::FrameAggregateId::new(0), 0)?;
        let destination = root - 17;
        if let Some(base) = self.fixed_context {
            // No navigation scan can observe this temporarily borrowed head.
            // It is an allocated helper head, unlike the zero ingress sentinel.
            self.move_to(first + 16);
            self.adjust(255);
            self.move_boolean_vector(first, 16, destination as isize - base as isize - first);
            self.move_to(first + 16);
            self.adjust(1);
        } else {
            let chunks = self.navigation_context_chunks();
            for i in 0..16 {
                self.move_to(first + i);
                let body = self.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(0);
                    e.emit_context_to_global(destination + i as usize, chunks);
                    e.adjust(1);
                    e.emit_global_to_context(destination + i as usize, chunks);
                    e.move_to(first + i);
                });
                self.emit_loop(body);
            }
        }
        self.move_to(0);
        Ok(())
    }
}
