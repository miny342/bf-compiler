//! Keep the 16-bit index in the existing page workspace through navigation.
//! Caller conversion counts down; selection and the return path consume
//! Boolean cells. Page zero's resume packet is never borrowed.
use super::*;

const INDEX: isize = 18;
const PAGE_BITS: isize = INDEX + 8;
const SAVED_BITS: isize = LOW;

impl AbiEmitter<'_> {
    fn array_portal_carry_bits(&mut self, delta: isize, value: bool, first: isize, width: usize) {
        self.with_profile_site_infallible(
            "abi",
            "abi.portal.detail.page.transport",
            "page request/response transport",
            |e| {
                e.array_portal_carry_bits_inner(delta, value, first, width);
            },
        );
    }

    fn array_portal_carry_bits_inner(
        &mut self,
        delta: isize,
        value: bool,
        first: isize,
        width: usize,
    ) {
        if delta == 0 {
            return;
        }
        let carried: &[isize] = if value { &[VALUE] } else { &[MODE, RESTORE] };
        for &cell in carried {
            // Every page lane is zero until this request arrives; the return
            // trip revisits cells consumed on the outward trip.
            self.move_static_value(cell, cell + delta, 1);
        }
        self.carry_array_aggregate(width, delta);
        let remaining = match (value, first) {
            // The selected high digit is already consumed; carry payload and
            // low page bits, using its first zero bit as the terminator.
            (false, n) if n == PAGE_BITS + 4 => Some((INDEX, 12)),
            (false, _) => Some((INDEX, 16)),
            // On return only the still-unconsumed high page bits are live.
            (true, PAGE_BITS) => Some((PAGE_BITS + 4, 4)),
            (true, _) => None,
        };
        if let Some((first, len)) = remaining {
            // No navigation scan, call or dispatcher observes the borrowed
            // zero bit/header head while the vector mover uses its sentinel.
            self.move_boolean_vector(first, len, delta);
        }
        self.migrate_context(delta);
    }

    fn array_portal_bit_page(
        &mut self,
        first: isize,
        maximum: u8,
        multiplier: isize,
        returning: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.detail.page",
            "page selection and transport",
            |e| e.array_portal_bit_page_inner(first, maximum, multiplier, returning, width),
        )
    }

    fn array_portal_bit_page_inner(
        &mut self,
        first: isize,
        maximum: u8,
        multiplier: isize,
        returning: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        let entries = (0..=u16::from(maximum)).map(|i| (i, i)).collect::<Vec<_>>();
        self.emit_consuming_bit_tree(
            &entries,
            4,
            first,
            selection::BitTreeFlag {
                offset: PENDING,
                live: false,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                if let Some((_, n)) = entry {
                    e.array_portal_carry_bits(n as isize * multiplier, returning, first, width);
                    if !returning {
                        // Restore only after all selector brackets close:
                        // writing their consumed guards here would repeat them.
                        for i in 0..4 {
                            if n & (1 << i) != 0 {
                                e.move_to(SAVED_BITS + i);
                                e.adjust(1);
                            }
                        }
                    }
                }
                e.move_to(0);
                Ok(())
            },
        )?;
        if !returning {
            for i in 0..4 {
                self.move_static_value(SAVED_BITS + i, first + i, 1);
            }
        }
        self.move_to(0);
        Ok(())
    }

    pub(super) fn array_portal_bits(&mut self, width: usize) -> Result<(), AbiCodegenError> {
        let maximum_cells = self.array_portal_width_cells(width);
        // Incoming bits are outside the dispatch unwind window.
        if !self.array_bidirectional_transport() {
            let first = self.array_ingress_offset();
            self.move_boolean_vector(first, 16, 18 - first);
        }
        self.array_portal_bits_at_index(
            maximum_cells,
            self.array_portal_global_exchange(width),
            width,
        )
    }

    pub(super) fn array_portal_bits_at_index(
        &mut self,
        maximum_cells: usize,
        allow_exchange: bool,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        let maximum_page = (maximum_cells - 1) / 256;
        let page = aggregate_page_portal_offset(1, self.config)? as isize;
        if maximum_page >= 16 {
            self.array_portal_bit_page(
                PAGE_BITS + 4,
                (maximum_page / 16) as u8,
                16 * page,
                false,
                width,
            )?;
        }
        if maximum_page > 0 {
            self.array_portal_bit_page(PAGE_BITS, maximum_page.min(15) as u8, page, false, width)?;
        }
        self.array_portal_operation_flags(allow_exchange)?;
        let entries = (0..maximum_cells.min(256) as u16)
            .map(|i| (i, i))
            .collect::<Vec<_>>();
        self.emit_consuming_bit_tree(
            &entries,
            8,
            INDEX,
            selection::BitTreeFlag {
                offset: PENDING,
                live: false,
            },
            selection::EmptyBitBranches::PreserveDepth,
            &mut |e, entry, _| {
                if let Some((_, index)) = entry {
                    e.array_portal_payload(usize::from(index), allow_exchange, width)?;
                }
                Ok(())
            },
        )?;
        self.move_to(0);
        if maximum_page > 0 {
            self.array_portal_bit_page(PAGE_BITS, maximum_page.min(15) as u8, -page, true, width)?;
        }
        if maximum_page >= 16 {
            self.array_portal_bit_page(
                PAGE_BITS + 4,
                (maximum_page / 16) as u8,
                -16 * page,
                true,
                width,
            )?;
        }
        Ok(())
    }
}
