//! One scalar resolver inside a portal-local repetition loop. Only the root
//! retains the binary cursor, count and aggregate snapshot. Selected pages
//! carry the ordinary one-cell request; no per-page aggregate buffer exists.
use super::*;

const INIT: isize = 48;
const AGAIN: isize = 50;
const INDEX: isize = 18;
const COUNT: isize = 18;
const COUNT_FLAG: isize = 19;
const COUNT_ZERO: isize = 20;
const DONE: isize = 21;
const SAVED_MODE: isize = 22;
const FIELD: isize = 23;
const NEXT_FIELD: isize = 24;
const EACH: isize = 25;
const TEMPORARY: isize = 26;
const FIELD_FLAG: isize = 27;

impl AbiEmitter<'_> {
    pub(super) fn array_iterative_aggregate(&self) -> bool {
        self.array_portal.is_some_and(|p| p.iterative_aggregate)
    }

    pub(in super::super) fn array_iterative_root_start(&self) -> isize {
        -(((self.config.array_portal_root_chunks()
            + 1
            + usize::from(self.nibble_transfer)
            + if self.config.left_stack() { 2 } else { 0 })
            * self.config.stride()) as isize)
    }

    pub(super) fn stage_array_iterative_request(
        &mut self,
        a: Accessor,
    ) -> Result<(), AbiCodegenError> {
        if a.width == 1 {
            return Ok(());
        }
        let Location::Global(root) = self.array_portal_base(a)? else {
            unreachable!()
        };
        let frame = self.layout(a.function)?.frame.clone();
        let start = self.array_iterative_root_start();
        for (offset, value) in [(INIT, 1), (start + COUNT, a.width as u8)] {
            let location = Location::Global(root.checked_add_signed(offset).unwrap());
            self.move_context_to_location(location);
            self.adjust(value);
            self.move_location_to_context(location);
        }
        for i in 0..a.width {
            self.move_location_to_zero(
                Location::Relative(
                    frame.aggregate_element_offset(crate::FrameAggregateId::new(1), i)?,
                ),
                Location::Global(
                    root.checked_add_signed(self.array_aggregate_lane(i))
                        .unwrap(),
                ),
            );
        }
        Ok(())
    }

    fn array_iterative_copy(&mut self, source: isize, destination: isize) {
        let temporary = self.array_iterative_root_start() + TEMPORARY;
        self.copy_locations_to_zeroed_destination(
            Location::Relative(source),
            Location::Relative(destination),
            Location::Relative(temporary),
        );
    }

    pub(in super::super) fn array_iterative_increment(&mut self) {
        let start = self.array_iterative_root_start();
        // The remaining count proves that another valid cell follows. Thus
        // the cursor is below 65535 and [>] cannot reach the trailing sentinel.
        self.with_profile_site_infallible(
            "abi",
            "abi.portal.detail.increment",
            "slide increment",
            |e| {
                e.increment_contiguous_bits(start + 1, start, 0);
            },
        );
    }

    fn array_iterative_more(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), AbiCodegenError>,
    ) -> Result<(), AbiCodegenError> {
        let start = self.array_iterative_root_start();
        self.move_to(start + COUNT_FLAG);
        self.adjust(1);
        self.move_to(start + COUNT);
        let yes = self.capture(|e| {
            body(e)?;
            e.move_to(start + COUNT_FLAG);
            e.adjust(255);
            Ok(())
        })?;
        self.emit_loop(yes);
        // Skip ends at count=0, taken ends at flag=0. The surviving flag=1
        // takes one scan step in the skipped arm; both join at COUNT_ZERO.
        self.push_move(1);
        self.navigation_scan(1);
        self.position = start + COUNT_ZERO;
        self.clear(start + COUNT_FLAG);
        self.move_to(0);
        Ok(())
    }

    fn array_iterative_field(&mut self, maximum: usize) -> Result<(), AbiCodegenError> {
        let start = self.array_iterative_root_start();
        self.move_to(start + FIELD_FLAG);
        self.adjust(1);
        self.emit_consuming_countdown(
            start + FIELD,
            (maximum - 1) as u8,
            0,
            &mut |e| {
                e.reject_countdown_remainder(start + FIELD, start + FIELD_FLAG);
                Ok(())
            },
            &mut |e, field| {
                e.emit_consuming_case(start + FIELD_FLAG, |e| {
                    let field = usize::from(field);
                    // Reads append an output; stores leave VALUE=0. This lane was
                    // emptied when its input was prepared before scalar resolution.
                    e.with_profile_site_infallible(
                        "abi",
                        "abi.portal.detail.buffer.output",
                        "VALUE to aggregate buffer",
                        |e| {
                            e.move_static_value(VALUE, e.array_aggregate_lane(field), 1);
                        },
                    );
                    if field + 1 < maximum {
                        e.with_profile_site_infallible(
                            "abi",
                            "abi.portal.detail.buffer.input",
                            "aggregate buffer to RESTORE",
                            |e| {
                                e.move_static_value(e.array_aggregate_lane(field + 1), RESTORE, 1);
                            },
                        );
                    }
                    // Do not rewrite FIELD while its old countdown brackets close.
                    e.move_to(start + NEXT_FIELD);
                    e.adjust((field + 1) as u8);
                    Ok(())
                })
            },
        )?;
        self.move_static_value(start + NEXT_FIELD, start + FIELD, 1);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_array_iterative_resolver(&mut self) -> Result<(), AbiCodegenError> {
        debug_assert!(self.nibble_transfer);
        let start = self.array_iterative_root_start();
        let plan = self.array_portal.unwrap();
        let maximum = plan
            .accessors
            .iter()
            .filter(|a| a.owner.is_none())
            .map(|a| a.width)
            .max()
            .unwrap();
        let maximum_cells = self.array_portal_max_cells(true).unwrap();
        let exchange = plan
            .accessors
            .iter()
            .any(|a| a.owner.is_none() && a.exchange);
        if !self.array_bidirectional_transport() {
            self.move_boolean_vector(-17, 16, 35);
        }
        self.with_profile_site(
            "abi",
            "abi.portal.aggregate.iterative",
            "retained bit cursor and local loop",
            |e| {
                e.emit_consuming_case(INIT, |e| {
                    e.with_profile_site_infallible(
                        "abi",
                        "abi.portal.detail.index.save",
                        "initial index preservation",
                        |e| {
                            for bit in 0..16 {
                                e.array_iterative_copy(INDEX + bit, start + 1 + bit);
                            }
                        },
                    );
                    e.move_static_value(MODE, start + SAVED_MODE, 1);
                    e.array_iterative_copy(start + SAVED_MODE, MODE);
                    e.with_profile_site_infallible(
                        "abi",
                        "abi.portal.detail.buffer.input",
                        "first aggregate input",
                        |e| {
                            e.move_static_value(e.array_aggregate_lane(0), RESTORE, 1);
                        },
                    );
                    e.move_to(start + DONE);
                    e.adjust(1);
                    Ok(())
                })?;
                e.move_to(AGAIN);
                e.adjust(1);
                let repeated = e.capture(|e| {
                    e.adjust(255);
                    e.move_to(0);
                    e.with_profile_site(
                        "abi",
                        "abi.portal.aggregate.iterative.cell",
                        "shared one-cell resolver",
                        |e| e.array_portal_bits_at_index(maximum_cells, exchange, 1),
                    )?;
                    e.array_iterative_copy(start + DONE, start + EACH);
                    e.emit_consuming_case(start + EACH, |e| {
                        e.move_to(start + COUNT);
                        e.adjust(255);
                        e.with_profile_site(
                            "abi",
                            "abi.portal.detail.field",
                            "field selection and buffer ports",
                            |e| e.array_iterative_field(maximum),
                        )?;
                        e.array_iterative_more(|e| {
                            e.array_iterative_increment();
                            e.with_profile_site_infallible(
                                "abi",
                                "abi.portal.detail.index.copy",
                                "retained index to consuming selector",
                                |e| {
                                    for bit in 0..16 {
                                        e.array_iterative_copy(start + 1 + bit, INDEX + bit);
                                    }
                                },
                            );
                            e.array_iterative_copy(start + SAVED_MODE, MODE);
                            e.move_to(AGAIN);
                            e.adjust(1);
                            Ok(())
                        })
                    })?;
                    e.move_to(AGAIN);
                    Ok(())
                })?;
                e.emit_loop(repeated);
                e.emit_consuming_case(start + DONE, |e| {
                    for bit in 0..16 {
                        e.clear(start + 1 + bit);
                    }
                    e.clear(start + SAVED_MODE);
                    e.clear(start + FIELD);
                    Ok(())
                })?;
                e.move_to(0);
                Ok(())
            },
        )
    }
}
