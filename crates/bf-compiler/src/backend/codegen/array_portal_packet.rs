//! Accessor-to-root memcpy packet for eligible nibble/static mailboxes. It borrows
//! its native-index buffer, which is zero before/after entry. Caller staging
//! already writes this wire layout, so no extra byte-value relay is needed.
//! Root and mailbox share the index/header/buffer wire layout, including holes.
//! The saved PC and dispatch packet stay outside this buffer. Navigation never
//! scans the fixed mailbox's private heads; markers are zero again on exit.
use super::*;

const FIRST: isize = 18;
const LAST: isize = 48;

impl AbiEmitter<'_> {
    pub(super) fn array_slide_packet_source(&self, a: Accessor) -> Option<isize> {
        (self.array_portal.is_some_and(|p| p.slide_request_packet)
            && self.local_shared_array_transport(a)
            && self.array_bidirectional_transport()
            && self.config.stride() == 17
            && (a.width == 1 || self.array_portal.unwrap().slide_aggregate))
            .then(|| {
                self.layouts[&a.function]
                    .frame
                    .aggregate_element_offset(crate::FrameAggregateId::new(0), 0)
                    .expect("packet accessor has an index buffer")
            })
    }

    pub(super) fn array_slide_packet_input(&self, a: Accessor) -> Option<isize> {
        self.array_slide_packet_source(a)
            .map(|first| first + RESTORE - FIRST)
    }

    pub(super) fn array_slide_packet_payload(&self, a: Accessor, index: usize) -> Option<isize> {
        self.array_slide_packet_source(a)
            .map(|first| first + self.array_aggregate_lane(index) - FIRST)
    }

    pub(super) fn stage_array_slide_packet(
        &mut self,
        a: Accessor,
        root: Location,
        shared: Option<&[SharedRequest]>,
    ) -> Result<bool, AbiCodegenError> {
        let Some(first) = self.array_slide_packet_source(a) else {
            return Ok(false);
        };
        let Location::Global(root) = root else {
            unreachable!()
        };
        let base = self
            .fixed_context
            .expect("shared mailbox has a fixed origin");
        let frame = self.layout(a.function)?.frame.clone();
        debug_assert!(frame.context_chunks() == 0);
        self.with_profile_site(
            "abi",
            "abi.portal.packet.slide",
            "slide shared request packet to array root",
            |e| {
                if let Some(requests) = shared {
                    // Pull into the nearby wire packet; response-clear timing
                    // stays after reading all original caller arguments.
                    let wire_origin = base.checked_add_signed(first - FIRST).unwrap();
                    e.emit_shared_array_portal_request(a, requests, wire_origin)?;
                } else {
                    // The numeric mode is the only staged parameter not already
                    // in wire order. Its value is bounded by two.
                    e.move_static_value(
                        frame.frame_offset(FrameSlot::new(2)),
                        first + MODE - FIRST,
                        1,
                    );
                }
                let mut widths = e
                    .array_portal
                    .unwrap()
                    .accessors
                    .iter()
                    .filter(|a| a.owner.is_none())
                    .map(|a| a.width)
                    .collect::<Vec<_>>();
                widths.sort_unstable();
                widths.dedup();
                let rank = widths.iter().position(|&w| w == a.width).unwrap();
                if rank != 0 {
                    e.move_to(first + LAST - FIRST);
                    e.adjust(rank as u8);
                }
                let target = root as isize - base as isize + FIRST;
                let last = if a.width > 1 {
                    e.array_aggregate_lane(a.width - 1)
                } else {
                    // Width one is always rank zero. Other idle header fields
                    // already contain zero; stop before VALUE instead of
                    // sending eleven additional zero marker cells.
                    debug_assert_eq!(rank, 0);
                    RESTORE
                };
                let width = (last - FIRST + 1) as usize;
                let marker = first + width as isize + 1;
                debug_assert!(
                    2 * width + 3
                        <= frame.aggregate_chunk_count(crate::FrameAggregateId::new(0))?
                            * e.config.stride()
                );
                e.slide_array_packet_from_markers(first, target, marker, width);
                Ok(())
            },
        )?;
        Ok(true)
    }

    /// The page walk has finished, so its consumed index lanes can act as
    /// source-side return markers. Mailbox aggregates still contain allocation
    /// heads: split at physical gaps instead of sliding through those heads.
    pub(super) fn return_array_slide_packet(
        &mut self,
        a: Accessor,
        root: usize,
        mailbox: usize,
    ) -> Result<bool, AbiCodegenError> {
        if a.width == 1 || self.array_slide_packet_source(a).is_none() {
            return Ok(false);
        }
        let frame = self.layout(a.function)?.frame.clone();
        self.with_profile_site(
            "abi",
            "abi.portal.packet.return.slide",
            "slide dense response to chunked mailbox",
            |e| {
                e.fixed_context = Some(root);
                let mut field = 0;
                while field < a.width {
                    let first =
                        frame.aggregate_element_offset(crate::FrameAggregateId::new(1), field)?;
                    let mut count = 1;
                    while count < 16
                        && field + count < a.width
                        && frame.aggregate_element_offset(
                            crate::FrameAggregateId::new(1),
                            field + count,
                        )? == first + count as isize
                    {
                        count += 1;
                    }
                    e.slide_array_packet_from_markers(
                        e.array_aggregate_lane(field),
                        mailbox as isize - root as isize + first,
                        17,
                        count,
                    );
                    field += count;
                }
                e.fixed_context = None;
                Ok(())
            },
        )?;
        Ok(true)
    }

    /// Keep markers next to the source, so the moving loop contains only the
    /// transfer's one distant round trip. Unlike a destination-guarded mover,
    /// reaching/leaving the loop guard needs no additional distant moves.
    pub(super) fn slide_array_packet_from_markers(
        &mut self,
        source: isize,
        destination: isize,
        marker: isize,
        width: usize,
    ) {
        debug_assert!(source.abs_diff(destination) > width);
        debug_assert!(source.abs_diff(marker) > width);
        debug_assert!(destination.abs_diff(marker) > width);
        for i in 0..width {
            self.move_to(marker + i as isize);
            self.adjust(1);
        }
        self.move_to(marker);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_static_value(source, destination, 1);
            e.move_to(marker + 1);
        });
        self.emit_loop(body);
        self.position = marker + width as isize;
        self.move_to(0);
    }
}

#[cfg(test)]
#[path = "tests/portal_packet.rs"]
mod tests;
