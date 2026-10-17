//! Uniform fixed caller arguments are pulled by the shared array helper.
//! Dynamic/nonuniform callers retain ordinary call parameter snapshots.
use super::*;

impl AbiEmitter<'_> {
    /// A fixed caller stays allocated throughout its portal call. Pull its
    /// arguments once in the shared helper instead of first snapshotting them
    /// into helper parameters at every call site. Each mode must have a single
    /// source recipe, including identical alias/last-use policy at all sites.
    /// Keep the ordinary parameter bridge for dynamic or nonuniform callers.
    pub(in super::super) fn shared_array_portal_requests(
        &mut self,
        callee: FunctionId,
    ) -> Result<Option<Vec<SharedRequest>>, AbiCodegenError> {
        if let Some(requests) = self.shared_array_requests.get(&callee) {
            return Ok(requests.clone());
        }
        let requests = self.plan_shared_array_portal_requests(callee)?;
        self.shared_array_requests.insert(callee, requests.clone());
        Ok(requests)
    }

    fn plan_shared_array_portal_requests(
        &self,
        callee: FunctionId,
    ) -> Result<Option<Vec<SharedRequest>>, AbiCodegenError> {
        let Some(plan) = self.array_portal else {
            return Ok(None);
        };
        if !plan
            .accessors
            .iter()
            .any(|a| a.function == callee && a.owner.is_none() && a.width == 1)
            || !self.fixed.is_some_and(|p| p.contexts.contains_key(&callee))
        {
            return Ok(None);
        }
        let mut recipes = BTreeMap::new();
        for c in self.program.continuations() {
            let Terminator::Call {
                callee: target,
                arguments,
                ..
            } = c.terminator()
            else {
                continue;
            };
            if *target != callee {
                continue;
            }
            if !self
                .fixed
                .is_some_and(|p| p.contexts.contains_key(&c.function()))
            {
                return Ok(None);
            }
            let constants = plan.constants[&c.id()];
            let mode = constants[2].unwrap();
            let sources =
                std::array::from_fn(|i| constants[i].is_none().then(|| cell(arguments[i])));
            let consume = std::array::from_fn(|i| {
                sources[i].is_some_and(|address| {
                    !sources[i + 1..].contains(&Some(address))
                        && self.lifetime.terminal_dead(c.id(), address)
                })
            });
            let recipe = SharedRequest {
                caller: c.function(),
                mode,
                sources,
                consume,
            };
            if let Some(previous) = recipes.insert(mode, recipe.clone())
                && previous != recipe
            {
                return Ok(None);
            }
        }
        Ok((!recipes.is_empty()).then(|| recipes.into_values().collect()))
    }

    pub(super) fn emit_shared_array_portal_request(
        &mut self,
        a: Accessor,
        requests: &[SharedRequest],
        root: usize,
    ) -> Result<(), AbiCodegenError> {
        let counter = self
            .layout(a.function)?
            .frame
            .frame_offset(FrameSlot::new(2));
        let flag = self
            .layout(a.function)?
            .frame
            .function_scratch_offset(AbiField::Restore);
        self.set_location(Location::Global(root + MODE as usize), 0);
        self.set(flag, 1);
        self.emit_consuming_countdown(
            counter,
            requests.last().unwrap().mode,
            0,
            &mut |e| {
                e.reject_countdown_remainder(counter, flag);
                Ok(())
            },
            &mut |e, mode| {
                e.emit_consuming_case(flag, |e| {
                    let Some(request) = requests.iter().find(|r| r.mode == mode) else {
                        return Ok(());
                    };
                    e.with_profile_attributes(
                        "abi",
                        format!("abi.portal.scalar.request.pull.{mode}"),
                        "shared fixed caller request pull",
                        BTreeMap::from([
                            ("caller".into(), request.caller.index().to_string()),
                            ("mode".into(), mode.to_string()),
                        ]),
                        |e| {
                            let caller_base = e.fixed.unwrap().contexts[&request.caller];
                            let restore = Location::Relative(flag);
                            for (i, dst) in [(0, LOW), (1, HIGH), (3, RESTORE)] {
                                if e.nibble_transfer && i < 2 {
                                    continue;
                                }
                                let Some(address) = request.sources[i] else {
                                    continue;
                                };
                                let source = match e.address_location(address, request.caller)? {
                                    Location::Relative(offset) => Location::Global(
                                        caller_base.checked_add_signed(offset).unwrap(),
                                    ),
                                    location => location,
                                };
                                let target = Location::Global(root + dst as usize);
                                if request.consume[i] {
                                    e.move_location_to_zero(source, target);
                                } else {
                                    e.copy_locations_to_zeroed_destination(source, target, restore);
                                }
                            }
                            if mode != 0 {
                                e.move_context_to_location(Location::Global(root + MODE as usize));
                                e.adjust(mode);
                                e.move_location_to_context(Location::Global(root + MODE as usize));
                            }
                            e.finish_array_response_pull(a, request.caller, mode);
                            Ok(())
                        },
                    )
                })
            },
        )
    }
}
