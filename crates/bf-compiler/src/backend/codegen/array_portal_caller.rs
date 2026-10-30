//! Decompose index bytes at the caller and pass native Boolean digits.
//! Root-only ingress stays outside the dispatcher's zero landing packet.
use super::*;

// The emitter accepts any split from 1..=8. Use six lower case bits and two
// upper bits for now: nearly the minimum dynamic RLE without the full table.
const UNROLLED_INDEX_BLOCK_BITS: usize = 6;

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
        if let Some(&index) = plan.shifted_indices.get(&call) {
            return self.emit_shifted_portal_index(caller, callee, index);
        }
        let accessor = plan
            .accessors
            .iter()
            .find(|a| a.function == callee)
            .unwrap();
        let constants = plan.constants[&call];
        let callee_frame = self.layout(callee)?.frame.clone();
        let dedicated = plan.dedicated
            && accessor.owner.is_none()
            && !self.shared_dedicated_array_transport(*accessor);
        let callee_context = callee_frame.frame_chunks() as isize * self.config.stack_stride();
        let fixed_callee = self.fixed.and_then(|p| p.contexts.get(&callee)).copied();
        let first = if dedicated {
            0
        } else {
            callee_frame.aggregate_element_offset(crate::FrameAggregateId::new(0), 0)?
        };
        // Decompose beyond future parameters, before marking callee heads.
        // Fixed callees have a separate pool; dynamic callees use a known delta.
        let free = self.array_workspace_bias() + 18;
        let zero = if dedicated {
            free
        } else {
            fixed_callee.map_or(callee_context + free, |_| free)
        };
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
            let preserve = !consume || accessor.width > 1;
            // Array length predicts the useful digit range, but does not
            // prove runtime bounds. Always decompose all eight bits so live
            // indices and out-of-range routing retain their old semantics.
            let maximum = if byte == 0 {
                (accessor.cells - 1).min(255)
            } else {
                (accessor.cells - 1) / 256
            };
            let significant = (usize::BITS - maximum.leading_zeros()) as usize;
            let block_bits = significant.clamp(1, 6);
            let flag = zero;
            let second_flag = 2 * flag - source;
            let shared = source < flag
                && second_flag > bits[7] + 1
                && self.fixed_context.is_none_or(|_| {
                    second_flag < self.fixed.unwrap().transient_ends[&caller] as isize
                });
            self.with_profile_site_infallible(
                "abi",
                "abi.portal.scalar.index.decompose",
                "caller byte to native bits",
                |e| {
                    // Equally spaced flags permit a sliding branch join
                    // without transporting the numeric byte first. Both lie
                    // beyond the future callee, and are cleared before calls
                    // or navigation can observe these transient tape cells.
                    if shared {
                        e.decompose_shared_bits(source, bits[0], flag, 8, block_bits);
                    } else {
                        // Unroll four lower-six-bit tables in the existing
                        // workspace. One flag suffices even for a distant
                        // fixed-frame source; upper flips are statically known.
                        e.decompose_unrolled_bits(
                            source,
                            bits[0],
                            zero,
                            8,
                            UNROLLED_INDEX_BLOCK_BITS,
                        );
                    }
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
            let destination = if dedicated {
                let AggregateRegion::Global(g) = accessor.region else {
                    unreachable!()
                };
                Location::Global(
                    self.static_layout
                        .aggregate_base_head(g)?
                        .checked_add_signed(self.array_ingress_offset())
                        .unwrap()
                        + byte * 8,
                )
            } else {
                fixed_callee.map_or(Location::Relative(callee_context + offset), |base| {
                    Location::Global(base.checked_add_signed(offset).unwrap())
                })
            };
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

    fn emit_shifted_portal_index(
        &mut self,
        caller: FunctionId,
        callee: FunctionId,
        index: ShiftedIndex,
    ) -> Result<(), AbiCodegenError> {
        let plan = self.array_portal.unwrap();
        let accessor = *plan
            .accessors
            .iter()
            .find(|a| a.function == callee)
            .unwrap();
        let frame = self.layout(callee)?.frame.clone();
        let dedicated = plan.dedicated && !self.shared_dedicated_array_transport(accessor);
        let context = frame.frame_chunks() as isize * self.config.stack_stride();
        let fixed = self.fixed.and_then(|p| p.contexts.get(&callee)).copied();
        let first = if dedicated {
            0
        } else {
            frame.aggregate_element_offset(crate::FrameAggregateId::new(0), 0)?
        };
        let destination = if dedicated {
            let AggregateRegion::Global(g) = accessor.region else {
                unreachable!()
            };
            Location::Global(
                self.static_layout
                    .aggregate_base_head(g)?
                    .checked_add_signed(self.array_ingress_offset())
                    .unwrap(),
            )
        } else {
            fixed.map_or(Location::Relative(context + first), |base| {
                Location::Global(base.checked_add_signed(first).unwrap())
            })
        };
        let free = self.array_workspace_bias() + 18;
        let zero = if dedicated {
            free
        } else {
            fixed.map_or(context + free, |_| free)
        };
        let bits = std::array::from_fn::<_, 8, _>(|i| zero + 1 + i as isize);
        let Location::Relative(source) = self.address_location(index.source, caller)? else {
            unreachable!()
        };
        let second = 2 * zero - source;
        let shared = source < zero
            && second > bits[7] + 1
            && self
                .fixed_context
                .is_none_or(|_| second < self.fixed.unwrap().transient_ends[&caller] as isize);
        self.with_profile_site_infallible(
            "abi",
            "abi.portal.scalar.index.shifted",
            "unscaled byte directly to shifted bits",
            |e| {
                for bit in 0..index.shift {
                    if index.constant & (1 << bit) != 0 {
                        let target = match destination {
                            Location::Relative(p) => Location::Relative(p + bit as isize),
                            Location::Global(p) => Location::Global(p + bit),
                        };
                        e.move_context_to_location(target);
                        e.adjust(1);
                        e.move_location_to_context(target);
                    }
                }
                e.with_profile_site_infallible(
                    "abi",
                    "abi.portal.scalar.index.decompose",
                    "original index byte to bits",
                    |e| {
                        if shared {
                            e.decompose_shared_bits(source, bits[0], zero, 8, 6);
                        } else {
                            e.decompose_unrolled_bits(
                                source,
                                bits[0],
                                zero,
                                8,
                                UNROLLED_INDEX_BLOCK_BITS,
                            );
                        }
                        e.move_to(0);
                    },
                );
                let target = match destination {
                    Location::Relative(p) => Location::Relative(p + index.shift as isize),
                    Location::Global(p) => Location::Global(p + index.shift),
                };
                let chunks = e.navigation_context_chunks();
                e.with_profile_site_infallible(
                    "abi",
                    "abi.portal.scalar.index.transport.bits",
                    "shifted bit transport",
                    |e| {
                        let delta = match (target, e.fixed_context) {
                            (Location::Relative(p), _) => Some(p - bits[0]),
                            (Location::Global(p), Some(base)) => {
                                Some(p as isize - base as isize - bits[0])
                            }
                            _ => None,
                        };
                        if let Some(delta) = delta {
                            e.move_boolean_vector(bits[0], 8, delta);
                        } else {
                            let Location::Global(target) = target else {
                                unreachable!()
                            };
                            for (i, bit) in bits.into_iter().enumerate() {
                                e.move_to(bit);
                                let body = e.capture_infallible(|e| {
                                    e.adjust(255);
                                    e.move_to(0);
                                    e.emit_context_to_global(target + i, chunks);
                                    e.adjust(1);
                                    e.emit_global_to_context(target + i, chunks);
                                    e.move_to(bit);
                                });
                                e.emit_loop(body);
                            }
                        }
                        e.move_to(0);
                    },
                );
            },
        );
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
        let destination = if self.array_bidirectional_transport() {
            root + 18
        } else {
            root.checked_add_signed(self.array_ingress_offset())
                .unwrap()
        };
        if let Some(base) = self.fixed_context {
            // No navigation scan observes this head during the vector move.
            // An ordinary helper allocated it; a mailbox leaves it zero.
            let allocated_head = !self.shared_dedicated_array_transport(a);
            if allocated_head {
                self.move_to(first + 16);
                self.adjust(255);
            }
            self.move_boolean_vector(first, 16, destination as isize - base as isize - first);
            if allocated_head {
                self.move_to(first + 16);
                self.adjust(1);
            }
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
