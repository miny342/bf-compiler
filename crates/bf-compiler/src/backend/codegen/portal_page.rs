//! Page-local request transport using bounded constant-distance jumps.

use super::*;

impl<'a> AbiEmitter<'a> {
    pub(super) fn emit_page_portal_accessor(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        self.emit_page_portal_accessor_with_digits(kind, false)
    }

    pub(super) fn emit_page_portal_accessor_with_digits(
        &mut self,
        kind: PortalAccessKind,
        digits: bool,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.page",
            "page portal resolver",
            |emitter| {
                let page_span = aggregate_page_portal_offset(1, emitter.config)? as isize;
                let sixteen_page_span = aggregate_page_portal_offset(16, emitter.config)? as isize;

                // Keep the two page digits for the return trip. Each outward
                // selector is consumed before moving the request directly to
                // its chosen portal, rather than carrying Index/Value once per
                // digit unit. Restore and Scratch3 hold the return selectors.
                if digits {
                    emitter.clear_abi_field(AbiField::Scratch0)?;
                } else {
                    emitter.split_page_selectors()?;
                }

                let mut high_fields = match kind {
                    PortalAccessKind::Load => vec![
                        AbiField::Index,
                        AbiField::Restore,
                        AbiField::Scratch1,
                        AbiField::Scratch2,
                        AbiField::Scratch3,
                    ],
                    PortalAccessKind::Store
                    | PortalAccessKind::Exchange
                    | PortalAccessKind::Runtime { .. } => vec![
                        AbiField::Index,
                        AbiField::Value,
                        AbiField::Restore,
                        AbiField::Scratch1,
                        AbiField::Scratch2,
                        AbiField::Scratch3,
                    ],
                };
                if digits {
                    high_fields.push(AbiField::PcLow);
                }
                if matches!(kind, PortalAccessKind::Runtime { .. }) {
                    high_fields.push(AbiField::PcHigh);
                }
                emitter.emit_page_portal_digit(
                    AbiField::Scratch2,
                    sixteen_page_span,
                    &high_fields,
                )?;
                let mut low_fields = match kind {
                    PortalAccessKind::Load => vec![
                        AbiField::Index,
                        AbiField::Restore,
                        AbiField::Scratch1,
                        AbiField::Scratch3,
                    ],
                    PortalAccessKind::Store
                    | PortalAccessKind::Exchange
                    | PortalAccessKind::Runtime { .. } => vec![
                        AbiField::Index,
                        AbiField::Value,
                        AbiField::Restore,
                        AbiField::Scratch1,
                        AbiField::Scratch3,
                    ],
                };
                if digits {
                    low_fields.push(AbiField::PcLow);
                }
                if matches!(kind, PortalAccessKind::Runtime { .. }) {
                    low_fields.push(AbiField::PcHigh);
                }
                emitter.emit_page_portal_digit(AbiField::Scratch1, page_span, &low_fields)?;

                // One shared payload resolver suffices for all selected pages.
                if digits {
                    emitter.emit_direct_payload_nibbles(kind)?;
                } else {
                    emitter.emit_direct_payload_countdown(kind)?;
                }

                let low_return_fields: &[AbiField] = match kind {
                    PortalAccessKind::Load
                    | PortalAccessKind::Exchange
                    | PortalAccessKind::Runtime { .. } => &[AbiField::Scratch3, AbiField::Value],
                    PortalAccessKind::Store => &[AbiField::Scratch3],
                };
                emitter.emit_page_portal_digit(AbiField::Restore, -page_span, low_return_fields)?;
                let high_return_fields: &[AbiField] = match kind {
                    PortalAccessKind::Load
                    | PortalAccessKind::Exchange
                    | PortalAccessKind::Runtime { .. } => &[AbiField::Value],
                    PortalAccessKind::Store => &[],
                };
                emitter.emit_page_portal_digit(
                    AbiField::Scratch3,
                    -sixteen_page_span,
                    high_return_fields,
                )?;
                Ok(())
            },
        )
    }

    /// The countdown depth is the consumed byte's value. Materialize both
    /// outward and return digits once at its selected level instead of updating
    /// a nibble on every decrement and copying it for the return trip.
    pub(super) fn split_page_selectors(&mut self) -> Result<(), AbiCodegenError> {
        for field in [
            AbiField::Scratch1,
            AbiField::Scratch2,
            AbiField::Restore,
            AbiField::Scratch3,
        ] {
            self.clear_abi_field(field)?;
        }
        self.set_abi_field(AbiField::Branch, 1)?;
        self.split_page_selector_level(0)?;
        self.move_to(0);
        Ok(())
    }

    fn split_page_selector_level(&mut self, level: u8) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::Scratch0)?;
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(counter, u8::MAX, level, &mut |_| Ok(()), &mut |e, level| {
            e.emit_consuming_case(branch, |e| {
                for (field, digit) in [
                    (AbiField::Scratch1, level % 16),
                    (AbiField::Restore, level % 16),
                    (AbiField::Scratch2, level / 16),
                    (AbiField::Scratch3, level / 16),
                ] {
                    if digit != 0 {
                        e.add_abi_field(field, digit)?;
                    }
                }
                Ok(())
            })
        })
    }

    /// Limit the shared jump table using declared payload sizes. The walk
    /// fallback still accepts a digit beyond that limit without truncation.
    fn page_digit_limit(&self, delta: isize) -> Result<u8, AbiCodegenError> {
        let max_cells = self.bit_portal_cells.unwrap_or_else(|| {
            self.program
                .globals()
                .iter()
                .map(|g| match g.value_type() {
                    ValueType::Array(n) | ValueType::Aggregate { cells: n } => n,
                    _ => 1,
                })
                .chain(
                    self.program
                        .functions()
                        .iter()
                        .flat_map(|f| f.frame_aggregates().iter().map(|a| a.cells())),
                )
                .max()
                .unwrap_or(1)
        });
        let max_page = max_cells.saturating_sub(1) / 256;
        let page_span = aggregate_page_portal_offset(1, self.config)? as isize;
        let limit = if delta.abs() == page_span {
            max_page
        } else {
            max_page / 16
        };
        Ok(limit.min(15) as u8)
    }

    pub(super) fn emit_page_portal_digit(
        &mut self,
        counter: AbiField,
        delta: isize,
        carried: &[AbiField],
    ) -> Result<(), AbiCodegenError> {
        let maximum = self.page_digit_limit(delta)?;
        // Entered from a consumed page gate, or a consumed previous selector.
        self.add_abi_field(AbiField::Branch, 1)?;
        self.emit_page_portal_jump_level(counter, delta, carried, maximum, 0)
    }

    /// Digits are 0..=15. Nested countdowns select one constant-distance jump.
    /// Branch and the consumed selector are zero at the destination portal,
    /// so all outer countdown levels exit there despite the changed origin.
    pub(super) fn emit_page_portal_jump_level(
        &mut self,
        counter: AbiField,
        delta: isize,
        carried: &[AbiField],
        maximum: u8,
        level: u8,
    ) -> Result<(), AbiCodegenError> {
        let counter_offset = self.current_abi_offset(counter)?;
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(
            counter_offset,
            maximum,
            level,
            &mut |e| {
                if maximum < 15 {
                    // Walk the excess digit before the selected constant jump.
                    // Carry its live gate with the request; skipped pages stay clean.
                    let mut fields = carried.to_vec();
                    for field in [counter, AbiField::Branch] {
                        if !fields.contains(&field) {
                            fields.push(field);
                        }
                    }
                    e.move_to(counter_offset);
                    let body = e.capture(|e| {
                        e.adjust(255);
                        e.move_to(0);
                        for &field in &fields {
                            e.move_page_portal_field(field, delta)?;
                        }
                        e.migrate_context(delta);
                        e.move_to(counter_offset);
                        Ok(())
                    })?;
                    e.emit_loop(body);
                }
                Ok(())
            },
            &mut |e, level| {
                e.emit_consuming_case(branch, |e| {
                    if level != 0 {
                        let jump = delta * isize::from(level);
                        for &field in carried {
                            if field != counter {
                                e.move_page_portal_field(field, jump)?;
                            }
                        }
                        e.migrate_context(jump);
                    }
                    Ok(())
                })
            },
        )
    }

    fn move_page_portal_field(
        &mut self,
        field: AbiField,
        delta: isize,
    ) -> Result<(), AbiCodegenError> {
        let field = self.current_abi_offset(field)?;
        // Only one uninterrupted request occupies page headers. Outward
        // transfers empty the origin; returns revisit those emptied lanes.
        self.move_static_value(field, delta + field, 1);
        Ok(())
    }
}
