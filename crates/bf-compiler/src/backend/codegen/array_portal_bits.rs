//! Keep the 16-bit index in the existing page workspace through navigation.
//! Only byte/digit input conversion counts down; selection and the return path
//! consume Boolean cells. Page zero's resume packet is never borrowed.
use super::*;

const INDEX: isize = 18;
const PAGE_BITS: isize = INDEX + 8;
const SAVED_BITS: isize = LOW;

impl AbiEmitter<'_> {
    fn array_portal_decode_bits(&mut self, source: isize, first: isize, width: usize) {
        // The countdown depth determines every bit transition at compile
        // time. Emit those constant +/-1 updates without runtime carry scans.
        self.array_portal_bit_increment_level(source, first, width, 0);
        self.move_to(0);
    }

    fn array_portal_bit_increment_level(
        &mut self,
        source: isize,
        first: isize,
        width: usize,
        level: u16,
    ) {
        self.move_to(source);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            let next = level + 1;
            for i in 0..=level.trailing_ones() {
                e.move_to(first + i as isize);
                e.adjust(if next & (1 << i) == 0 { 255 } else { 1 });
            }
            if next < (1 << width) - 1 {
                e.array_portal_bit_increment_level(source, first, width, next);
            }
            e.move_to(source);
        });
        self.emit_loop(body);
    }

    fn array_portal_carry_bits(&mut self, delta: isize, value: bool, first: isize) {
        if delta == 0 {
            return;
        }
        let carried: &[isize] = if value { &[VALUE] } else { &[MODE, RESTORE] };
        for &cell in carried {
            self.move_value(cell, cell + delta);
        }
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
                    e.array_portal_carry_bits(n as isize * multiplier, returning, first);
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

    pub(super) fn array_portal_bits(&mut self, digits: bool) -> Result<(), AbiCodegenError> {
        let maximum_cells = self.array_portal_max_cells(digits).unwrap();
        let maximum_page = (maximum_cells - 1) / 256;
        let page = aggregate_page_portal_offset(1, self.config)? as isize;
        // Arrival happens after dispatch unwinding: its old guards also use
        // this workspace, so entry must keep the numeric index in the header.
        // Convert it exactly once, retaining page bits through the return.
        // Fixed input supplies two bytes; nibble input supplies four digits.
        if digits {
            self.array_portal_decode_bits(PAGE_HIGH, PAGE_BITS + 4, 4);
            self.array_portal_decode_bits(HIGH, PAGE_BITS, 4);
            self.array_portal_decode_bits(PAGE_LOW, INDEX + 4, 4);
            self.array_portal_decode_bits(LOW, INDEX, 4);
        } else {
            self.array_portal_decode_bits(HIGH, PAGE_BITS, 8);
            self.array_portal_decode_bits(LOW, INDEX, 8);
        }
        if maximum_page >= 16 {
            self.array_portal_bit_page(PAGE_BITS + 4, (maximum_page / 16) as u8, 16 * page, false)?;
        }
        if maximum_page > 0 {
            self.array_portal_bit_page(PAGE_BITS, maximum_page.min(15) as u8, page, false)?;
        }
        self.array_portal_operation_flags()?;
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
                    e.array_portal_payload(usize::from(index))?;
                }
                Ok(())
            },
        )?;
        self.move_to(0);
        if maximum_page > 0 {
            self.array_portal_bit_page(PAGE_BITS, maximum_page.min(15) as u8, -page, true)?;
        }
        if maximum_page >= 16 {
            self.array_portal_bit_page(PAGE_BITS + 4, (maximum_page / 16) as u8, -16 * page, true)?;
        }
        Ok(())
    }
}
