//! Keep global request offsets as four nibble digits through portal resolution.
//! Local portals retain the byte countdown. Fields 2..9 must be zero before the
//! shared origin brackets close, so incoming digits initially use fields 10..16.
//! Index/ReturnPcHigh hold the low-byte digits; Scratch1/Scratch2 hold the page
//! digits. ReturnPcLow remains available for the origin selector. After its
//! brackets close, PcLow can hold the payload high digit and the page digits
//! can be copied into Restore/Scratch3 for the return trip.
use super::*;

impl AbiEmitter<'_> {
    pub(super) fn use_bit_portal_digits(&self, accessor: PortalAccessor) -> bool {
        self.config.bit_pc()
            && self.nibble_transfer
            && self.nibble_portals
            && accessor
                .bit_context
                .is_some_and(|(region, _)| matches!(region, AggregateRegion::Global(_)))
            && (accessor.bit_origin.is_none() || self.fixed_nibble_portals)
    }

    pub(super) fn prepare_bit_portal_digits(&mut self) -> Result<(), AbiCodegenError> {
        // A bounded high-digit sum supplies only a zero/nonzero page test.
        // Keep all fields 2..9 zero for the still-open origin selector.
        let low = self.current_abi_offset(AbiField::Scratch1)?;
        let high = self.current_abi_offset(AbiField::Scratch2)?;
        let sum = self.current_abi_offset(AbiField::Scratch0)?;
        let restore = self.current_abi_offset(AbiField::Restore)?;
        let temporary = self.current_abi_offset(AbiField::NextPcLow)?;
        self.copy(low, sum, restore);
        self.copy(high, temporary, restore);
        self.move_static_value(temporary, sum, 1);
        Ok(())
    }

    pub(super) fn emit_aggregate_digit_accessor(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.accessor",
            "nibble portal resolver",
            |e| e.emit_aggregate_digit_accessor_inner(accessor.kind),
        )
    }

    fn emit_aggregate_digit_accessor_inner(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        self.move_abi_field(AbiField::ReturnPcHigh, AbiField::PcLow);
        // Page return digits are copied only after the old origin tree closed.
        let restore = self.current_abi_offset(AbiField::NextPcLow)?;
        let low = self.current_abi_offset(AbiField::Scratch1)?;
        let high = self.current_abi_offset(AbiField::Scratch2)?;
        let low_return = self.current_abi_offset(AbiField::Restore)?;
        let high_return = self.current_abi_offset(AbiField::Scratch3)?;
        self.copy(low, low_return, restore);
        self.copy(high, high_return, restore);
        if self.bit_portal_cells.is_some_and(|n| n <= 256) {
            self.emit_direct_payload_nibbles(kind)?;
        } else {
            self.emit_digit_portal_direct_test()?;
            let branch = self.current_abi_offset(AbiField::Branch)?;
            self.move_to(branch);
            let direct = self.capture(|e| {
                e.adjust(255);
                e.move_to(0);
                e.emit_direct_payload_nibbles(kind)?;
                e.move_to(branch);
                Ok(())
            })?;
            self.emit_loop(direct);
            self.set_abi_field(AbiField::Branch, 1)?;
            self.clear_branch_on_nonzero(AbiField::Condition)?;
            self.move_to(branch);
            let page = self.capture(|e| {
                e.adjust(255);
                e.move_to(0);
                e.emit_page_portal_accessor_with_digits(kind, true)?;
                e.move_to(branch);
                Ok(())
            })?;
            self.emit_loop(page);
        }
        for field in [
            AbiField::PcLow,
            AbiField::PcHigh,
            AbiField::NextPcLow,
            AbiField::Index,
            AbiField::Condition,
            AbiField::Restore,
            AbiField::Branch,
            AbiField::ReturnPcHigh,
            AbiField::Scratch0,
            AbiField::Scratch1,
            AbiField::Scratch2,
            AbiField::Scratch3,
        ] {
            self.clear_abi_field(field)?;
        }
        self.move_to(0);
        Ok(())
    }

    fn emit_digit_portal_direct_test(&mut self) -> Result<(), AbiCodegenError> {
        self.set_abi_field(AbiField::Condition, 1)?;
        self.set_abi_field(AbiField::Branch, 1)?;
        let source = self.current_abi_offset(AbiField::Scratch0)?;
        self.move_to(source);
        let body = self.capture(|e| {
            e.clear_current();
            e.clear_abi_field(AbiField::Branch)?;
            e.clear_abi_field(AbiField::Condition)?;
            e.move_to(source);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_direct_payload_nibbles(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let maximum = self
            .bit_portal_cells
            .unwrap_or(256)
            .saturating_sub(1)
            .min(255) as u8;
        self.with_profile_site(
            "abi",
            "abi.portal.payload.nibbles",
            "two nibble payload selector",
            |e| {
                e.set_abi_field(AbiField::Branch, 1)?;
                e.emit_payload_high_nibble(0, maximum, kind)
            },
        )
    }

    fn emit_payload_high_nibble(
        &mut self,
        high: u8,
        maximum: u8,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::PcLow)?;
        self.move_to(counter);
        let body = self.capture(|e| {
            if high == maximum / 16 {
                e.clear_current();
                e.clear_abi_field(AbiField::Branch)?;
            } else {
                e.adjust(255);
                e.emit_payload_high_nibble(high + 1, maximum, kind)?;
            }
            e.move_to(counter);
            Ok(())
        })?;
        self.emit_loop(body);
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.move_to(branch);
        let body = self.capture(|e| {
            e.adjust(255);
            e.add_abi_field(AbiField::Branch, 1)?;
            e.emit_payload_low_nibble(high * 16, 0, (maximum - high * 16).min(15), kind)?;
            e.move_to(branch);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    fn emit_payload_low_nibble(
        &mut self,
        base: u8,
        low: u8,
        maximum: u8,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let index = self.current_abi_offset(AbiField::Index)?;
        self.move_to(index);
        let body = self.capture(|e| {
            if low == maximum {
                e.clear_current();
                e.clear_abi_field(AbiField::Branch)?;
            } else {
                e.adjust(255);
                e.emit_payload_low_nibble(base, low + 1, maximum, kind)?;
            }
            e.move_to(index);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.emit_direct_payload_countdown_case(base + low, kind)
    }
}
