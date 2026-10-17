//! Byte input keeps numeric selectors so native countdowns can select the
//! payload without constructing and immediately consuming a Boolean vector.
//! Nibble-enabled requests use the separate retained-bit kernel.
use super::*;

impl AbiEmitter<'_> {
    fn array_portal_byte_page(
        &mut self,
        counter: isize,
        maximum: u8,
        delta: isize,
        carried: &[isize],
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        // All headers except the one carrying this request are zero. The
        // origin's consumed guard stays zero while outer brackets close at
        // the new page. The return trip revisits emptied outward headers.
        self.move_to(BIT_FLAG);
        self.adjust(1);
        self.emit_consuming_countdown(
            counter,
            maximum,
            0,
            &mut |e| {
                e.reject_countdown_remainder(counter, BIT_FLAG);
                Ok(())
            },
            &mut |e, digit| {
                e.emit_consuming_case(BIT_FLAG, |e| {
                    let jump = isize::from(digit) * delta;
                    if jump != 0 {
                        for &cell in carried {
                            e.move_static_value(cell, cell + jump, 1);
                        }
                        e.carry_array_aggregate(width, jump);
                        e.migrate_context(jump);
                    }
                    Ok(())
                })
            },
        )
    }

    pub(super) fn array_portal_bytes(&mut self, width: usize) -> Result<(), AbiCodegenError> {
        let cells = self.array_portal_width_cells(width);
        let maximum_page = ((cells - 1) / 256).min(usize::from(u8::MAX));
        let page = aggregate_page_portal_offset(1, self.config)? as isize;
        if maximum_page > 0 {
            self.move_to(BIT_FLAG);
            self.adjust(1);
            // Emit the outward and return digits at the selected countdown
            // depth, without runtime carry updates or preservation copies.
            self.emit_consuming_countdown(
                HIGH,
                maximum_page as u8,
                0,
                &mut |e| {
                    e.reject_countdown_remainder(HIGH, BIT_FLAG);
                    Ok(())
                },
                &mut |e, value| {
                    e.emit_consuming_case(BIT_FLAG, |e| {
                        for (cell, digit) in [
                            (PAGE_LOW, value % 16),
                            (RETURN_LOW, value % 16),
                            (PAGE_HIGH, value / 16),
                            (RETURN_HIGH, value / 16),
                        ] {
                            if digit != 0 {
                                e.move_to(cell);
                                e.adjust(digit);
                            }
                        }
                        Ok(())
                    })
                },
            )?;
            if maximum_page >= 16 {
                self.array_portal_byte_page(
                    PAGE_HIGH,
                    (maximum_page / 16) as u8,
                    16 * page,
                    &[MODE, RESTORE, LOW, PAGE_LOW, RETURN_LOW, RETURN_HIGH],
                    width,
                )?;
            }
            self.array_portal_byte_page(
                PAGE_LOW,
                maximum_page.min(15) as u8,
                page,
                &[MODE, RESTORE, LOW, RETURN_LOW, RETURN_HIGH],
                width,
            )?;
        } else {
            // Small shared groups do not route pages, but must still drain
            // the incoming high-byte lane before the next request.
            self.clear(HIGH);
        }
        let allow_exchange = self.array_portal_global_exchange(width);
        self.array_portal_operation_flags(allow_exchange)?;
        self.move_to(BIT_FLAG);
        self.adjust(1);
        self.emit_consuming_countdown(
            LOW,
            (cells.min(256) - 1) as u8,
            0,
            &mut |e| {
                e.reject_countdown_remainder(LOW, BIT_FLAG);
                Ok(())
            },
            &mut |e, index| {
                e.emit_consuming_case(BIT_FLAG, |e| {
                    e.array_portal_payload(usize::from(index), allow_exchange, width)
                })
            },
        )?;
        if maximum_page > 0 {
            self.array_portal_byte_page(
                RETURN_LOW,
                maximum_page.min(15) as u8,
                -page,
                &[RETURN_HIGH, VALUE],
                width,
            )?;
            if maximum_page >= 16 {
                self.array_portal_byte_page(
                    RETURN_HIGH,
                    (maximum_page / 16) as u8,
                    -16 * page,
                    &[VALUE],
                    width,
                )?;
            }
        }
        self.move_to(0);
        Ok(())
    }
}
