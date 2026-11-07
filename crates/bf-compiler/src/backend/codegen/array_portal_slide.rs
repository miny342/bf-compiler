//! A page-local aggregate moves both cursors by one inside the same BF loop.
//! Marker cells contain 1 before the operation and 0 afterwards. Reads borrow
//! the current marker as their restore lane; both data and scratch offsets are
//! relative to the moving cursor, rather than fixed per-field absolute cells.
use super::*;

impl AbiEmitter<'_> {
    fn array_slide_markers(&self, width: usize) -> isize {
        if width <= 8 {
            // At the slot leaf all eight slot bits are consumed. Borrow their
            // preceding head and up to seven bits; the final zero stays below
            // PAGE_BITS=26, which are still needed for the return journey.
            17
        } else {
            let maximum = self
                .array_portal
                .unwrap()
                .accessors
                .iter()
                .filter(|a| a.owner.is_none())
                .map(|a| a.width)
                .max()
                .unwrap();
            self.array_aggregate_lane(maximum)
        }
    }

    fn initialize_array_slide(&mut self, marker: isize, width: usize) {
        for i in 0..width {
            self.move_to(marker + i as isize);
            self.adjust(1);
        }
        self.move_to(marker);
    }

    /// Page buffers are disjoint and zero-on-idle. The destination's next
    /// unused cell is also zero, including when it is the first marker lane.
    /// Use destination cells themselves as one-shot guards, then leave the
    /// transported data behind as both cursors advance. No scratch is needed.
    pub(super) fn slide_array_buffer_to_zero(
        &mut self,
        source: isize,
        destination: isize,
        width: usize,
    ) {
        debug_assert!(source.abs_diff(destination) > width);
        self.initialize_array_slide(destination, width);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            e.move_static_value(source, destination, 1);
            e.move_to(destination + 1);
        });
        self.emit_loop(body);
        self.position = destination + width as isize;
        self.move_to(0);
    }

    pub(super) fn array_aggregate_slide_payload(
        &mut self,
        index: usize,
        width: usize,
    ) -> Result<(), AbiCodegenError> {
        let marker = self.array_slide_markers(width);
        let data = self.array_aggregate_lane(0);
        self.with_profile_site(
            "abi",
            "abi.portal.aggregate.slide",
            "page-local sliding aggregate",
            |e| {
                for (flag, read) in [(READ, true), (WRITE, false)] {
                    e.emit_consuming_case(flag, |e| {
                        // A <=64-cell request crosses at most one 256-cell
                        // page boundary. Emit one loop per contiguous segment;
                        // each loop moves both cursors with an invariant delta.
                        let first = width.min(256 - index);
                        for (field, count) in [(0, first), (first, width - first)] {
                            if count == 0 {
                                continue;
                            }
                            let target = aggregate_element_physical_offset(index + field, e.config)?
                                as isize;
                            e.array_slide_segment(
                                marker + field as isize,
                                data + field as isize,
                                target,
                                count,
                                read,
                            );
                        }
                        e.move_to(0);
                        Ok(())
                    })?;
                }
                e.move_to(0);
                Ok(())
            },
        )
    }

    pub(in crate::backend::codegen) fn array_slide_segment(
        &mut self,
        marker: isize,
        data: isize,
        target: isize,
        width: usize,
        read: bool,
    ) {
        self.initialize_array_slide(marker, width);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            if read {
                // The consumed marker doubles as the current restore lane.
                e.move_to(target);
                let copy = e.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(data);
                    e.adjust(1);
                    e.move_to(marker);
                    e.adjust(1);
                    e.move_to(target);
                });
                e.emit_loop(copy);
                e.move_static_value(marker, target, 1);
            } else {
                e.clear(target);
                e.move_static_value(data, target, 1);
            }
            e.move_to(marker + 1);
        });
        self.emit_loop(body);
        // Runtime pointer advances once per iteration; the end is known.
        self.position = marker + width as isize;
    }
}

#[cfg(test)]
#[path = "tests/portal_slide.rs"]
mod tests;
