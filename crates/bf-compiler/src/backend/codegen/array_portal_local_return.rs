//! Portal-local return selection, followed by dispatch of the original PC.
//! The compact selector identifies a shared mailbox, not a call site. Neither
//! page navigation nor the payload kernel transports this root-only selector.
use super::*;

// An unused data lane, outside both the main dispatcher's zero landing and
// the page kernel's index/operation workspace. It remains at the root.
const LOCAL_RETURN: isize = 49;

impl AbiEmitter<'_> {
    pub(super) fn local_shared_array_transport(&self, a: Accessor) -> bool {
        self.array_portal.is_some_and(|p| p.local_return)
            && self.shared_dedicated_array_transport(a)
    }

    fn array_local_return_entries(&self) -> Vec<(u16, Accessor)> {
        self.array_portal
            .into_iter()
            .flat_map(|p| &p.accessors)
            .copied()
            .filter(|&a| self.local_shared_array_transport(a))
            .enumerate()
            .map(|(rank, a)| (rank as u16, a))
            .collect()
    }

    fn all_array_returns_local(&self) -> bool {
        self.array_portal.is_some_and(|p| {
            p.accessors
                .iter()
                .filter(|a| a.owner.is_none())
                .all(|&a| self.local_shared_array_transport(a))
        })
    }

    pub(super) fn array_bidirectional_transport(&self) -> bool {
        self.nibble_transfer
            && self
                .array_portal
                .is_some_and(|p| p.bidirectional && p.accessors.iter().any(|a| a.owner.is_none()))
            && self.all_array_returns_local()
    }

    pub(super) fn emit_array_local_outward(&mut self) -> Result<(), AbiCodegenError> {
        if !self.array_bidirectional_transport() {
            return Ok(());
        }
        let entries = self.array_local_return_entries();
        let bits = (usize::BITS - entries.len().saturating_sub(1).leading_zeros()) as u8;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.local.outward",
            "local mailbox to root selection",
            |e| {
                e.emit_consuming_bit_tree(
                    &entries,
                    bits,
                    1,
                    selection::BitTreeFlag {
                        offset: 0,
                        live: true,
                    },
                    selection::EmptyBitBranches::PreserveDepth,
                    &mut |e, entry, _| {
                        if let Some((rank, a)) = entry {
                            if bits == 0 {
                                e.move_to(0);
                                e.adjust(255);
                            }
                            let AggregateRegion::Global(g) = a.region else {
                                unreachable!()
                            };
                            let root = e.static_layout.aggregate_base_head(g)?;
                            let base = e.fixed.unwrap().contexts[&a.function];
                            e.fixed_context = None;
                            e.move_to(0);
                            e.migrate_context(root as isize - base as isize);
                            // Index bits already occupy 18..33. Close the old
                            // positive guards on the root's zero PC lanes; retain
                            // the return rank in the now-unused ingress instead.
                            for bit in 0..bits {
                                if rank & (1 << bit) != 0 {
                                    e.move_to(-17 + isize::from(bit));
                                    e.adjust(1);
                                }
                            }
                            e.move_to(0);
                        }
                        Ok(())
                    },
                )?;
                e.move_to(0);
                e.fixed_context = None;
                Ok(())
            },
        )
    }

    pub(super) fn array_mailbox_saved_offset(&self, a: Accessor) -> isize {
        let frame = &self.layouts[&a.function].frame;
        frame.allocated_head_offset(0)
    }

    pub(super) fn set_array_local_return(&mut self, a: Accessor) {
        let entries = self.array_local_return_entries();
        let rank = entries
            .iter()
            .find(|(_, b)| b.function == a.function)
            .unwrap()
            .0;
        for bit in 0..16 {
            if rank & (1 << bit) != 0 {
                self.move_to(1 + bit);
                self.adjust(1);
            }
        }
        if !self.all_array_returns_local() {
            self.set(LOCAL_RETURN, 1);
        }
    }

    pub(super) fn emit_array_local_returns(&mut self) -> Result<(), AbiCodegenError> {
        let entries = self.array_local_return_entries();
        if entries.is_empty() {
            return Ok(());
        }
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.local.return",
            "local mailbox selection and retained site PC",
            |e| {
                if e.all_array_returns_local() {
                    return e.emit_array_local_return_tree(&entries);
                }
                e.move_to(LOCAL_RETURN);
                let body = e.capture(|e| {
                    e.adjust(255);
                    e.emit_array_local_return_tree(&entries)?;
                    // All mailbox arguments were consumed on entry. This data
                    // lane is zero; it cannot alias the response at base+2,
                    // since saved and base are chunk-aligned (stride=17).
                    e.move_to(LOCAL_RETURN);
                    Ok(())
                })?;
                e.emit_loop(body);
                e.move_to(0);
                e.fixed_context = None;
                e.navigation_origin = NavigationOrigin::Frontier;
                e.pc_packet = PcPacket::Unknown;
                Ok(())
            },
        )
    }

    fn emit_array_local_return_tree(
        &mut self,
        entries: &[(u16, Accessor)],
    ) -> Result<(), AbiCodegenError> {
        let bits = (usize::BITS - entries.len().saturating_sub(1).leading_zeros()) as u8;
        let stride = self.config.stride() as isize;
        let bidirectional = self.array_bidirectional_transport();
        let landing = if bidirectional { 2 * stride } else { stride };
        self.emit_consuming_bit_tree(
            entries,
            bits,
            if bidirectional { -17 } else { 1 },
            selection::BitTreeFlag {
                offset: 0,
                live: !bidirectional,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                if let Some((_, a)) = entry {
                    let AggregateRegion::Global(g) = a.region else {
                        unreachable!()
                    };
                    let root = e.static_layout.aggregate_base_head(g)?;
                    let base = e.fixed.unwrap().contexts[&a.function];
                    let saved = e.array_mailbox_saved_offset(a);
                    debug_assert!(e.config.left_stack() || saved <= -2 * stride);
                    if bits == 0 && !bidirectional {
                        // A singleton needs no selector tests, but still
                        // consumes the root head borrowed as the first flag.
                        e.move_to(0);
                        e.adjust(255);
                    }
                    e.fixed_context = None;
                    e.move_to(0);
                    if e.emit_array_uniform_return(a, root, landing)? {
                        return Ok(());
                    }
                    let slid = e.return_array_slide_packet(a, root, base)?;
                    e.migrate_context(base as isize - root as isize);
                    e.fixed_context = Some(base);
                    // The mailbox's consumed entry packet holds the response.
                    // Its saved PC and the following zero chunk stay untouched.
                    if a.width > 1 {
                        if !slid {
                            e.return_array_aggregate(a, root)?;
                        }
                    } else {
                        e.move_location_to_zero(
                            Location::Global(root + VALUE as usize),
                            Location::Relative(MAILBOX_VALUE),
                        );
                    }
                    e.move_to(saved);
                    e.adjust(1);
                    e.move_to(saved + landing);
                    // Close old bit/else brackets in the zero chunk following
                    // the saved site PC. Even a sixteen-bit PC is not moved.
                    e.position = 0;
                    e.fixed_context = None;
                }
                Ok(())
            },
        )?;
        self.move_to(0);
        self.push_move(-landing);
        self.position = 0;
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.pc_packet = PcPacket::Unknown;
        Ok(())
    }
}
