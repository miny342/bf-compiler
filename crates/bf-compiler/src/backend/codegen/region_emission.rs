//! Local execution (including soft cycles) followed by one hard terminal.
use super::*;

impl AbiEmitter<'_> {
    pub(super) fn emit_region(
        &mut self,
        region: &Region,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        self.branch_temporary_depth = 0;
        let layout = self.layout(function)?;
        let packet_selector = layout.frame.function_field_relocated(AbiField::PcLow);
        let single = region.terminals.len() == 1
            && std::env::var("BFC_EVAL_SINGLE_TERMINAL").as_deref() != Ok("0");
        let selector = (!single).then(|| {
            Location::Relative(layout.frame.frame_offset(layout.region_selector.unwrap()))
        });
        self.emit_region_node(&region.root, selector)?;
        debug_assert_eq!(self.branch_temporary_depth, 0);
        debug_assert!(self.region_loops.is_empty());

        // A closed soft SCC never reaches a terminal. Its generated native
        // loop cannot finish, so no selector or hard gate is needed after it.
        if region.terminals.is_empty() {
            return Ok(());
        }

        if single {
            // All frame-relative gates are closed here. The unique terminal
            // can migrate to another context without a selector transport.
            let terminal = self.program.continuation(region.terminals[0]).unwrap();
            return self.with_continuation_site(terminal, |emitter| {
                emitter.with_source_span(terminal.terminator_source(), |emitter| {
                    emitter.emit_terminator(terminal)
                })
            });
        }

        self.with_profile_site(
            "abi",
            "abi.region.select",
            "region terminal selection",
            |emitter| {
                // Stage only after local branches have closed. Ordinary bit
                // functions borrow the consumed PC; portal fields stay fixed.
                let pc = emitter.function_scratch_offset(function, AbiField::PcLow)?;
                let gate = emitter.function_scratch_offset(function, AbiField::Branch)?;
                emitter.move_location(selector.unwrap(), Location::Relative(pc));
                emitter.move_to(pc);
                emitter.adjust(255);
                emitter.set(gate, 1);
                emitter.emit_region_terminal_level(&region.terminals, 0, function)
            },
        )?;
        if packet_selector {
            // Every selected terminal landed one stride above its destination
            // context. Close all old selector guards on free zero tape before
            // restoring the actual destination origin.
            self.move_to(0);
            self.push_move(-self.config.stack_stride());
            self.position = 0;
        }
        Ok(())
    }

    fn emit_region_node(
        &mut self,
        node: &RegionNode,
        selector: Option<Location>,
    ) -> Result<(), AbiCodegenError> {
        if matches!(node.flow, RegionFlow::Continue) {
            let (_, gate) = *self
                .region_loops
                .iter()
                .rev()
                .find(|(id, _)| *id == node.id)
                .expect("backedge targets an active ancestor loop");
            return self.with_profile_site(
                "abi",
                "abi.region.continue",
                "soft loop backedge",
                |emitter| {
                    emitter.set_location(gate, 1);
                    Ok(())
                },
            );
        }
        if !node.loop_header {
            return self.emit_region_node_body(node, selector);
        }
        let function = self.program.continuation(node.id).unwrap().function();
        self.materialize_direct_bindings(function)?;
        let gate = Location::Relative(self.acquire_branch_temporary(function)?);
        self.region_loops.push((node.id, gate));
        self.set_location(gate, 1);
        self.move_context_to_location(gate);
        let body = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(gate);
            emitter.emit_region_node_body(node, selector)?;
            // Only a backedge to this header sets this flag. Terminal paths
            // leave every loop flag zero; a backedge to an outer header leaves
            // intervening loops zero and unwinds them before restarting it.
            emitter.move_context_to_location(gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_location_to_context(gate);
        self.region_loops.pop();
        self.branch_temporary_depth -= 1;
        Ok(())
    }

    fn emit_region_node_body(
        &mut self,
        node: &RegionNode,
        selector: Option<Location>,
    ) -> Result<(), AbiCodegenError> {
        let continuation = self
            .program
            .continuation(node.id)
            .expect("validated region node");
        self.with_continuation_site(continuation, |emitter| {
            emitter.emit_all(
                &continuation.body()[..emitter.return_body_length(continuation)],
                continuation.function(),
                Some(continuation.body_sources()),
            )?;
            emitter.with_source_span(continuation.terminator_source(), |emitter| {
                match &node.flow {
                    RegionFlow::Continue => unreachable!("backedges have no local body"),
                    RegionFlow::Terminal(index) => emitter.with_profile_site(
                        "abi",
                        "abi.region.select",
                        "region terminal selection",
                        |emitter| {
                            if let Some(selector) = selector {
                                emitter.set_location(selector, *index);
                            }
                            Ok(())
                        },
                    ),
                    RegionFlow::Goto(next) => emitter.emit_region_node(next, selector),
                    RegionFlow::Branch(then_node, else_node) => {
                        emitter.emit_region_branch(continuation, then_node, else_node, selector)
                    }
                }
            })
        })
    }

    fn emit_region_branch(
        &mut self,
        continuation: &Continuation,
        then_node: &RegionNode,
        else_node: &RegionNode,
        selector: Option<Location>,
    ) -> Result<(), AbiCodegenError> {
        let Terminator::Branch { condition, .. } = continuation.terminator() else {
            unreachable!("region branch");
        };
        let function = continuation.function();
        self.materialize_direct_bindings(function)?;
        if self.inplace_compare
            && let Address::Frame(slot) = condition
            && let Some((flag, zero)) = self.layout(function)?.frame.truth_guards(*slot)
        {
            let value = self.layout(function)?.frame.frame_offset(*slot);
            return self.emit_slide_region_branch(
                (value, flag, zero),
                then_node,
                else_node,
                selector,
            );
        }
        let condition = self.address_location(*condition, function)?;
        let then_gate = Location::Relative(self.acquire_branch_temporary(function)?);
        let else_gate = Location::Relative(self.acquire_branch_temporary(function)?);
        self.move_location(condition, then_gate);
        self.set_location(else_gate, 1);

        self.move_context_to_location(then_gate);
        let body = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(then_gate);
            emitter.clear_location(else_gate);
            emitter.emit_region_node(then_node, selector)?;
            // Never clear the original condition here: the successor can
            // reuse that allocated slot, including as a terminal operand.
            emitter.move_context_to_location(then_gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_location_to_context(then_gate);

        self.move_context_to_location(else_gate);
        let body = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(else_gate);
            emitter.emit_region_node(else_node, selector)?;
            emitter.move_context_to_location(else_gate);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_location_to_context(else_gate);
        self.branch_temporary_depth -= 2;
        Ok(())
    }

    /// Consume the condition in place, then close the taken loop at its private
    /// zero flag. Successors may reuse the condition as a new live value. The
    /// skipped path remains at value=0; >[>] joins both paths at the zero guard.
    /// Existing comparison guards suffice, without widening the frame.
    fn emit_slide_region_branch(
        &mut self,
        guards: (isize, isize, isize),
        then_node: &RegionNode,
        else_node: &RegionNode,
        selector: Option<Location>,
    ) -> Result<(), AbiCodegenError> {
        let (value, flag, zero) = guards;
        debug_assert_eq!((flag - value, zero - flag), (1, 1));
        // Every operation using private comparison guards leaves them zero.
        self.move_to(flag);
        self.adjust(1);
        self.move_to(value);
        let body = self.capture(|emitter| {
            emitter.clear_current();
            emitter.move_to(flag);
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.emit_region_node(then_node, selector)?;
            // Nested comparisons can reuse these guards, but leave them zero.
            // Close at the flag, preserving any new value in the condition.
            emitter.move_to(flag);
            Ok(())
        })?;
        self.emit_loop(body);
        self.push_move(1);
        let site = self.current_profile_site();
        self.emit_loop(vec![AnnotatedBfInstruction::new(
            site,
            AnnotatedBfOperation::Move(1),
        )]);
        self.position = zero;
        self.move_to(flag);
        let body = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.emit_region_node(else_node, selector)?;
            emitter.move_to(flag);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    fn emit_region_terminal_level(
        &mut self,
        terminals: &[ContinuationId],
        level: usize,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let pc = self.function_scratch_offset(function, AbiField::PcLow)?;
        let gate = self.function_scratch_offset(function, AbiField::Branch)?;
        let packet_selector = self
            .layout(function)?
            .frame
            .function_field_relocated(AbiField::PcLow);
        self.move_to(pc);
        let nonzero = self.capture(|emitter| {
            if level + 1 == terminals.len() {
                emitter.clear_current();
                emitter.clear(gate);
            } else {
                emitter.adjust(255);
                emitter.move_to(0);
                emitter.emit_region_terminal_level(terminals, level + 1, function)?;
            }
            emitter.move_to(pc);
            Ok(())
        })?;
        self.emit_loop(nonzero);
        self.move_to(0);

        self.move_to(gate);
        let body = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.navigation_origin = NavigationOrigin::for_config(emitter.config);
            let terminal = emitter.program.continuation(terminals[level]).unwrap();
            emitter.with_continuation_site(terminal, |emitter| {
                emitter.with_source_span(terminal.terminator_source(), |emitter| {
                    emitter.emit_terminator(terminal)
                })
            })?;
            if packet_selector {
                // The terminal may have written a new PC or changed context.
                // Its packet must not be mistaken for old region guards.
                // Rebase onto its packet head so our guards lie in the next
                // free chunk, then unwind before the shared tail moves back.
                let shift = if emitter.config.frontier()
                    && emitter.navigation_origin == NavigationOrigin::ContextHead
                {
                    2
                } else {
                    1
                };
                emitter.move_to(shift * emitter.config.stack_stride());
                emitter.position = 0;
                emitter.navigation_origin = NavigationOrigin::for_config(emitter.config);
            }
            // Packet guards now close on free zero tape. Legacy fixed guards
            // close on destination ABI fields: calls initialize those fields,
            // and returns resume callers whose gates were already consumed.
            emitter.move_to(gate);
            Ok(())
        })?;
        self.with_profile_site(
            "abi",
            format!("abi.region.enter.{}", terminals[level].get()),
            "region terminal",
            |emitter| {
                emitter.emit_loop(body);
                Ok(())
            },
        )?;
        self.move_to(0);
        Ok(())
    }
}
