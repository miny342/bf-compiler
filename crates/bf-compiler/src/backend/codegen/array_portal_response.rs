//! Uniform fixed responses bypass the mailbox relay. Clearing the destination
//! at the caller also avoids a distant clear in the shared return body.
use super::*;

impl AbiEmitter<'_> {
    fn response_scalar_offset(&self, caller: FunctionId, address: Address) -> Option<isize> {
        let frame = &self.layouts[&caller].frame;
        match address {
            Address::Frame(slot) => Some(frame.frame_offset(slot)),
            Address::AbiValue => Some(frame.scalar_result_offset()),
            _ => None,
        }
    }

    pub(super) fn array_uniform_response(&self, a: Accessor) -> Option<(FunctionId, Address)> {
        let p = self.array_portal?;
        if a.width > 1 || !p.fused_response || !self.local_shared_array_transport(a) {
            return None;
        }
        let mut answer = None;
        for r in p
            .dedicated_resumes
            .values()
            .filter(|r| r.accessor == a.function)
        {
            let Some(output) = r.output else { continue };
            if !self.fixed?.contexts.contains_key(&r.caller) {
                return None;
            }
            let candidate = (r.caller, output);
            if answer.is_some_and(|previous| previous != candidate) {
                return None;
            }
            answer = Some(candidate);
        }
        let (caller, output) = answer?;
        self.response_scalar_offset(caller, output)?;
        answer
    }

    pub(super) fn prepare_array_response(
        &mut self,
        a: Accessor,
        caller: FunctionId,
        mode: u8,
        pull: bool,
    ) -> Result<(), AbiCodegenError> {
        if !pull
            && mode != 1
            && let Some((owner, output)) = self.array_uniform_response(a)
        {
            debug_assert_eq!(owner, caller);
            // All parameters and index bits were snapshotted first. A uniform
            // pull instead clears the result after reading its original inputs.
            self.clear_location(self.address_location(output, caller)?);
        }
        Ok(())
    }

    pub(super) fn finish_array_response_pull(&mut self, a: Accessor, caller: FunctionId, mode: u8) {
        if mode != 1
            && let Some((owner, output)) = self.array_uniform_response(a)
        {
            debug_assert_eq!(owner, caller);
            let target = self.fixed.unwrap().contexts[&caller]
                .checked_add_signed(self.response_scalar_offset(caller, output).unwrap())
                .unwrap();
            // This mode's original offset and store/exchange value have all
            // been consumed or copied to the root. Destination/source aliasing
            // is safe now, without a new runtime flag or a distant root clear.
            self.clear_location(Location::Global(target));
        }
    }

    pub(super) fn emit_array_uniform_return(
        &mut self,
        a: Accessor,
        root: usize,
        landing: isize,
    ) -> Result<bool, AbiCodegenError> {
        let Some((caller, output)) = self.array_uniform_response(a) else {
            return Ok(false);
        };
        let base = self.fixed.unwrap().contexts[&caller];
        let target = base
            .checked_add_signed(self.response_scalar_offset(caller, output).unwrap())
            .unwrap();
        let mailbox = self.fixed.unwrap().contexts[&a.function];
        let saved = self.array_mailbox_saved_offset(a);
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.response.direct",
            "uniform response without mailbox relay",
            |e| {
                e.fixed_context = Some(root);
                // Reads/exchanges have a zero destination. A store has VALUE=0
                // and never touches the possibly inactive read caller's frame.
                e.move_location_to_zero(Location::Relative(VALUE), Location::Global(target));
                e.move_to(0);
                e.migrate_context(mailbox as isize - root as isize);
                e.move_to(saved);
                e.adjust(1);
                e.move_to(saved + landing);
                e.position = 0;
                e.fixed_context = None;
                Ok(())
            },
        )?;
        Ok(true)
    }
}
