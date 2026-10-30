//! Bounded aggregate requests share one snapshot and one return PC.
//! A zero-on-idle buffer snapshots the complete value before any write to
//! its destination. The unrolled and slide trials transport page-local buffers;
//! the iterative trial retains them only at the root. Chunked activation data
//! stays separate from the dense global page and slide-buffer layouts.
use super::*;

const WIDTH: isize = 48;
const WIDTH_FLAG: isize = 50;
const PAYLOAD: crate::FrameAggregateId = crate::FrameAggregateId::new(1);

impl AbiEmitter<'_> {
    pub(super) fn array_aggregate_lane(&self, index: usize) -> isize {
        if self.array_portal.is_some_and(|p| p.slide_aggregate) {
            // Only global page metadata uses this dense private buffer. Local
            // activation aggregates retain their allocation heads.
            return (self.config.array_header_chunks() * self.config.stride() + 1 + index) as isize;
        }
        if self.array_iterative_aggregate() {
            return self.array_iterative_root_start()
                + 34
                + self.config.try_logical_offset_from_head(index).unwrap() as isize;
        }
        (self.config.array_header_chunks() * self.config.stride()
            + self.config.try_logical_offset_from_head(index).unwrap()) as isize
    }

    fn array_aggregate_widths(&self) -> Vec<usize> {
        let mut widths = self
            .array_portal
            .unwrap()
            .accessors
            .iter()
            .filter(|a| a.owner.is_none())
            .map(|a| a.width)
            .collect::<Vec<_>>();
        widths.sort_unstable();
        widths.dedup();
        widths
    }

    pub(super) fn snapshot_array_aggregate(
        &mut self,
        call: ContinuationId,
        caller: FunctionId,
        a: Accessor,
    ) -> Result<(), AbiCodegenError> {
        if a.width == 1 {
            return Ok(());
        }
        let Terminator::AggregateStore { source, offset, .. } =
            self.array_portal.unwrap().dedicated_requests[&call]
        else {
            return Ok(());
        };
        let base = self.fixed.unwrap().contexts[&a.function];
        let frame = self.layout(a.function)?.frame.clone();
        self.with_profile_site(
            "abi",
            "abi.portal.aggregate.snapshot",
            "snapshot whole store value",
            |e| {
                for i in 0..a.width {
                    let src = e.value_operand_element_location(source, i, caller)?;
                    let target_offset = if let Some(offset) = e.array_slide_packet_payload(a, i) {
                        offset
                    } else {
                        frame.aggregate_element_offset(PAYLOAD, i)?
                    };
                    let dst = base.checked_add_signed(target_offset).unwrap();
                    let address = match source {
                        ValueOperand::Cell(a) => a,
                        ValueOperand::Array(array) => Address::ArrayElement { array, index: i },
                        ValueOperand::Aggregate {
                            region: array,
                            offset,
                            ..
                        } => Address::ArrayElement {
                            array,
                            index: offset + i,
                        },
                    };
                    // Snapshot every leaf before touching the target. Dead owned
                    // leaves can move; globals and offset lanes remain intact.
                    let consume = address != offset.low
                        && address != offset.high
                        && e.lifetime.terminal_dead(call, address);
                    if e.nibble_transfer
                        && e.fixed_context.is_none()
                        && let Location::Relative(src) = src
                    {
                        e.relative_to_global_nibbles(
                            src,
                            dst,
                            !consume,
                            "abi.portal.aggregate.input",
                        )?;
                    } else if consume {
                        e.move_location_to_zero(src, Location::Global(dst));
                    } else {
                        e.copy_locations_to_zeroed_destination(
                            src,
                            Location::Global(dst),
                            Location::Relative(e.array_workspace_bias() + 18),
                        );
                    }
                }
                Ok(())
            },
        )
    }

    pub(super) fn stage_array_aggregate_request(
        &mut self,
        a: Accessor,
    ) -> Result<(), AbiCodegenError> {
        if self.array_iterative_aggregate() {
            return self.stage_array_iterative_request(a);
        }
        let widths = self.array_aggregate_widths();
        if a.width == 1 && widths.len() == 1 {
            return Ok(());
        }
        let Location::Global(root) = self.array_portal_base(a)? else {
            unreachable!()
        };
        let rank = widths.iter().position(|&w| w == a.width).unwrap();
        if rank != 0 {
            self.move_context_to_location(Location::Global(root + WIDTH as usize));
            self.adjust(rank as u8);
            self.move_location_to_context(Location::Global(root + WIDTH as usize));
        }
        if a.width > 1 {
            let frame = self.layout(a.function)?.frame.clone();
            for i in 0..a.width {
                self.move_location_to_zero(
                    Location::Relative(frame.aggregate_element_offset(PAYLOAD, i)?),
                    Location::Global(
                        root.checked_add_signed(self.array_aggregate_lane(i))
                            .unwrap(),
                    ),
                );
            }
        }
        Ok(())
    }

    pub(super) fn emit_array_aggregate_resolvers(
        &mut self,
        digits: bool,
    ) -> Result<(), AbiCodegenError> {
        if self.array_iterative_aggregate() {
            return self.emit_array_iterative_resolver();
        }
        let widths = self.array_aggregate_widths();
        if widths.len() == 1 {
            return self.emit_array_portal_resolver(digits, widths[0]);
        }
        self.move_to(WIDTH_FLAG);
        self.adjust(1);
        self.emit_consuming_countdown(
            WIDTH,
            (widths.len() - 1) as u8,
            0,
            &mut |e| {
                e.reject_countdown_remainder(WIDTH, WIDTH_FLAG);
                Ok(())
            },
            &mut |e, rank| {
                e.emit_consuming_case(WIDTH_FLAG, |e| {
                    e.emit_array_portal_resolver(digits, widths[rank as usize])
                })
            },
        )
    }

    pub(super) fn carry_array_aggregate(&mut self, width: usize, delta: isize) {
        if width > 1 {
            // Up to three cells, the moving guard costs almost as much BF
            // as unrolling, and adds dynamic work. Wider buffers amortize it.
            if width >= 4 && self.array_portal.is_some_and(|p| p.slide_page_transport) {
                let source = self.array_aggregate_lane(0);
                self.with_profile_site_infallible(
                    "abi",
                    "abi.portal.aggregate.page.slide",
                    "slide dense buffer between pages",
                    |e| {
                        e.slide_array_buffer_to_zero(source, source + delta, width);
                    },
                );
                return;
            }
            for i in 0..width {
                let lane = self.array_aggregate_lane(i);
                self.move_static_value(lane, lane + delta, 1);
            }
        }
    }

    pub(super) fn array_aggregate_payload(
        &mut self,
        index: usize,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        if self.array_portal.is_some_and(|p| p.slide_aggregate) {
            return self.array_aggregate_slide_payload(index, width);
        }
        self.emit_consuming_case(READ, |e| {
            for i in 0..width {
                let target = aggregate_element_physical_offset(index + i, e.config)? as isize;
                let lane = e.array_aggregate_lane(i);
                e.move_to(target);
                let read = e.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(lane);
                    e.adjust(1);
                    e.move_to(RESTORE);
                    e.adjust(1);
                    e.move_to(target);
                });
                e.emit_loop(read);
                e.move_static_value(RESTORE, target, 1);
            }
            Ok(())
        })?;
        self.emit_consuming_case(WRITE, |e| {
            for i in 0..width {
                let target = aggregate_element_physical_offset(index + i, e.config)? as isize;
                e.clear(target);
                e.move_static_value(e.array_aggregate_lane(i), target, 1);
            }
            Ok(())
        })?;
        self.move_to(0);
        Ok(())
    }

    pub(super) fn return_array_aggregate(
        &mut self,
        a: Accessor,
        root: usize,
    ) -> Result<(), AbiCodegenError> {
        let frame = self.layout(a.function)?.frame.clone();
        for i in 0..a.width {
            self.move_location_to_zero(
                Location::Global(
                    root.checked_add_signed(self.array_aggregate_lane(i))
                        .unwrap(),
                ),
                Location::Relative(frame.aggregate_element_offset(PAYLOAD, i)?),
            );
        }
        Ok(())
    }

    pub(super) fn resume_array_aggregate(
        &mut self,
        a: Accessor,
        r: DedicatedResume,
        caller_base: Option<usize>,
    ) -> Result<(), AbiCodegenError> {
        if a.width == 1 {
            return Ok(());
        }
        if let Some(output) = r.aggregate_output {
            let base = self.fixed.unwrap().contexts[&a.function];
            let frame = self.layout(a.function)?.frame.clone();
            for i in 0..a.width {
                let src = base
                    .checked_add_signed(frame.aggregate_element_offset(PAYLOAD, i)?)
                    .unwrap();
                let dst = self.value_operand_element_location(output, i, r.caller)?;
                if self.nibble_transfer
                    && caller_base.is_none()
                    && let Location::Relative(dst) = dst
                {
                    self.move_global_to_relative_nibbles(src, dst, None);
                } else {
                    self.move_location(Location::Global(src), dst);
                }
            }
        }
        let original = &self.array_portal.unwrap().dedicated_requests[&r.request];
        let offset = match *original {
            Terminator::AggregateLoad { offset, .. }
            | Terminator::AggregateStore { offset, .. } => offset,
            _ => unreachable!(),
        };
        if !self.lifetime.terminal_dead(r.request, offset.low)
            || !self.lifetime.terminal_dead(r.request, offset.high)
        {
            // Public CIR exposes the final logical offset. Update after load
            // delivery, as the VM does, including destinations aliasing it.
            for _ in 1..a.width {
                self.increment_portal_offset(
                    super::super::portal_plan::PortalOffset::Word(offset),
                    r.caller,
                )?;
            }
        }
        Ok(())
    }
}
