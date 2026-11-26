//! Local scalar portals borrow the helper's free packet window. Array payload
//! data carry no request/PC workspace in the suspended owner's activation.
//! Single-page countdown cases use per-field offsets and may share the owner's
//! resume/scalar storage. Multi-page payloads retain aligned chunks for scans.
//! For multiple pages two temporarily zero allocation heads delimit navigation:
//! a guide before the array and the selected payload page. No dispatcher,
//! global navigation or nested call runs while these heads are borrowed.
use super::*;

const LOCAL_ID: isize = RETURN_LOW;
pub(super) const LOCAL_PENDING: isize = RETURN_HIGH;
const LOCAL_ID_HIGH: isize = 48;

#[derive(Clone, Copy)]
struct Geometry {
    first: isize,
    last: isize,
    guide: isize,
    cells: usize,
    exchange: bool,
    owner: FunctionId,
    aggregate: crate::FrameAggregateId,
}

impl AbiEmitter<'_> {
    pub(super) fn array_local_enter(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.enter",
            "transient local request",
            |e| {
                let bias = e.array_workspace_bias();
                for (parameter, target) in [(0, LOW), (1, HIGH), (2, MODE), (3, RESTORE)] {
                    let source = e
                        .layout(a.function)?
                        .frame
                        .frame_offset(FrameSlot::new(parameter));
                    e.move_value(source, bias + target);
                }
                let id = e
                    .array_portal
                    .unwrap()
                    .accessors
                    .iter()
                    .filter(|a| a.owner.is_some())
                    .position(|other| other.function == a.function)
                    .unwrap();
                e.set(bias + LOCAL_ID, id as u8);
                e.set(bias + LOCAL_ID_HIGH, (id >> 8) as u8);
                e.set(bias + LOCAL_PENDING, 1);
                e.set_bit_code_to_zero(Location::Relative(0), a.resume);
                e.set(0, 1);
                e.move_to(0);
                Ok(())
            },
        )
    }

    pub(super) fn array_local_resume(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied();
        self.navigation_origin = NavigationOrigin::Frontier;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.resume",
            "transient local return",
            |e| {
                let destination = e.layout(a.function)?.frame.scalar_result_offset();
                e.move_value(e.array_workspace_bias() + VALUE, destination);
                e.move_to(0);
                e.emit_return(a.function, Some(ValueOperand::Cell(Address::AbiValue)))
            },
        )
    }

    pub(super) fn emit_array_local_kernel(&mut self) -> Result<(), AbiCodegenError> {
        let accessors = self
            .array_portal
            .map(|p| {
                p.accessors
                    .iter()
                    .copied()
                    .filter(|a| a.owner.is_some())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if accessors.is_empty() {
            return Ok(());
        }
        self.fixed_context = None;
        self.navigation_origin = NavigationOrigin::Frontier;
        self.emit_consuming_case(LOCAL_PENDING, |e| {
            e.set(TEMP, 1);
            e.emit_consuming_countdown(
                LOCAL_ID_HIGH,
                ((accessors.len() - 1) / 256) as u8,
                0,
                &mut |e| {
                    e.reject_countdown_remainder(LOCAL_ID_HIGH, TEMP);
                    Ok(())
                },
                &mut |e, high| {
                    e.emit_consuming_case(TEMP, |e| {
                        let first = usize::from(high) * 256;
                        let maximum = (accessors.len() - first).min(256) - 1;
                        e.set(BIT_FLAG, 1);
                        e.emit_consuming_countdown(
                            LOCAL_ID,
                            maximum as u8,
                            0,
                            &mut |e| {
                                e.reject_countdown_remainder(LOCAL_ID, BIT_FLAG);
                                Ok(())
                            },
                            &mut |e, low| {
                                e.emit_consuming_case(BIT_FLAG, |e| {
                                    e.array_local_resolve(accessors[first + usize::from(low)])
                                })
                            },
                        )
                    })
                },
            )?;
            e.fixed_context = None;
            e.move_to(0);
            Ok(())
        })
    }

    fn array_local_geometry(&self, a: Accessor) -> Result<Geometry, AbiCodegenError> {
        let AggregateRegion::Frame(aggregate) = a.region else {
            unreachable!()
        };
        let frame = &self.layout(a.owner.unwrap())?.frame;
        let displacement = match (
            self.fixed_context,
            self.fixed.and_then(|p| p.contexts.get(&a.owner.unwrap())),
        ) {
            (Some(helper), Some(owner)) => *owner as isize - helper as isize,
            (None, None) => {
                -(self.layout(a.function)?.frame.frame_chunks() as isize
                    * self.config.stack_stride())
                    - self.array_workspace_bias()
            }
            _ => unreachable!("local helper and owner have the same allocation kind"),
        };
        Ok(Geometry {
            first: displacement + frame.aggregate_element_offset(aggregate, 0)? - 1,
            last: displacement
                + frame.aggregate_element_offset(
                    aggregate,
                    (a.cells - 1) / 256 * 256
                        + ((a.cells - 1) % 256) / self.config.chunk_cells()
                            * self.config.chunk_cells(),
                )?
                - 1,
            guide: displacement + frame.aggregate_base_offset(aggregate)?
                - self.config.stride() as isize,
            cells: a.cells,
            exchange: a.exchange,
            owner: a.owner.unwrap(),
            aggregate,
        })
    }

    fn array_local_resolve(&mut self, a: Accessor) -> Result<(), AbiCodegenError> {
        self.fixed_context = self
            .fixed
            .and_then(|p| p.contexts.get(&a.function))
            .copied()
            .map(|base| {
                base.checked_add_signed(self.array_workspace_bias())
                    .unwrap()
            });
        let geometry = self.array_local_geometry(a)?;
        self.with_profile_site(
            "abi",
            "abi.portal.scalar.local",
            "local payload selection",
            |e| {
                let AggregateRegion::Frame(aggregate) = a.region else {
                    unreachable!()
                };
                let frame = e.layout(a.owner.unwrap())?.frame.clone();
                let maximum_page = (a.cells - 1) / 256;
                if maximum_page == 0 {
                    // High-byte offsets outside the local region skip the access.
                    e.set(PAGE_LOW, 1);
                    e.reject_countdown_remainder(HIGH, PAGE_LOW);
                } else {
                    e.clear(geometry.guide);
                    e.set(BIT_FLAG, 1);
                    e.emit_consuming_countdown(
                        HIGH,
                        maximum_page as u8,
                        0,
                        &mut |e| {
                            e.reject_countdown_remainder(HIGH, BIT_FLAG);
                            Ok(())
                        },
                        &mut |e, page| {
                            e.emit_consuming_case(BIT_FLAG, |e| {
                                let delta = frame
                                    .aggregate_element_offset(aggregate, usize::from(page) * 256)?
                                    - frame.aggregate_element_offset(aggregate, 0)?;
                                e.clear(geometry.first + delta);
                                e.set(PAGE_LOW, 1);
                                if usize::from(page) == maximum_page && !a.cells.is_multiple_of(256)
                                {
                                    e.set(PAGE_HIGH, 1);
                                }
                                Ok(())
                            })
                        },
                    )?;
                }
                e.emit_consuming_case(PAGE_LOW, |e| {
                    e.array_portal_operation_flags(a.exchange)?;
                    if maximum_page > 0 && !a.cells.is_multiple_of(256) {
                        e.set(MODE, 1);
                        e.emit_consuming_case(PAGE_HIGH, |e| {
                            e.clear(MODE);
                            e.array_local_payload_selector(geometry, a.cells % 256)
                        })?;
                        e.emit_consuming_case(MODE, |e| {
                            e.array_local_payload_selector(geometry, 256)
                        })?;
                    } else {
                        e.array_local_payload_selector(geometry, a.cells.min(256))?;
                    }
                    if maximum_page > 0 {
                        e.array_local_to_page(geometry);
                        e.move_to(0);
                        e.adjust(1); // Restore the selected allocation head.
                        e.array_local_from_page(geometry);
                    }
                    Ok(())
                })?;
                if maximum_page > 0 {
                    e.set(geometry.guide, 1);
                }
                // Invalid offsets still consume all request fields. The positive
                // free window must be zero before the ordinary helper return.
                for field in [MODE, RESTORE, LOW, HIGH, PAGE_HIGH, READ, WRITE, EXCHANGE] {
                    e.clear(field);
                }
                e.move_to(0);
                Ok(())
            },
        )
    }

    fn array_local_payload_selector(
        &mut self,
        geometry: Geometry,
        cells: usize,
    ) -> Result<(), AbiCodegenError> {
        self.set(BIT_FLAG, 1);
        self.emit_consuming_countdown(
            LOW,
            (cells - 1) as u8,
            0,
            &mut |e| {
                e.reject_countdown_remainder(LOW, BIT_FLAG);
                Ok(())
            },
            &mut |e, index| {
                e.emit_consuming_case(BIT_FLAG, |e| {
                    e.array_local_payload(geometry, usize::from(index))
                })
            },
        )
    }

    // These scans stay within the owner's array. They never inspect the call
    // stack or use global navigation, so the borrowed zero heads are private
    // to this uninterrupted kernel. Every path returns to the helper origin.
    fn array_local_to_page(&mut self, geometry: Geometry) {
        if geometry.cells <= 256 {
            self.migrate_context(geometry.first);
        } else {
            self.move_to(geometry.last);
            let scan = self.capture_infallible(|e| e.push_move(-(e.config.stride() as isize)));
            self.emit_loop(scan);
            self.position = 0;
        }
    }

    fn array_local_from_page(&mut self, geometry: Geometry) {
        if geometry.cells <= 256 {
            self.migrate_context(-geometry.first);
        } else {
            self.move_to(-(self.config.stride() as isize));
            let scan = self.capture_infallible(|e| e.push_move(-(e.config.stride() as isize)));
            self.emit_loop(scan);
            self.position = 0; // Now at the borrowed guide head.
            self.migrate_context(-geometry.guide);
        }
    }

    fn array_local_payload(
        &mut self,
        geometry: Geometry,
        index: usize,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.detail.local.payload",
            "local leaf operation and transport",
            |e| e.array_local_payload_inner(geometry, index),
        )
    }

    fn array_local_payload_inner(
        &mut self,
        geometry: Geometry,
        index: usize,
    ) -> Result<(), AbiCodegenError> {
        let target = if geometry.cells <= 256 {
            // The countdown case knows its index. Static field positions may
            // span resume padding and scalar chunks; no runtime cursor or
            // actual allocation head is required for this single-page path.
            let frame = &self.layout(geometry.owner)?.frame;
            frame.aggregate_element_offset(geometry.aggregate, index)?
                - frame.aggregate_element_offset(geometry.aggregate, 0)?
                + 1
        } else {
            self.config.logical_offset_from_head(index) as isize
        };
        self.emit_consuming_case(READ, |e| {
            e.array_local_to_page(geometry);
            e.move_to(target);
            let body = e.capture_infallible(|e| {
                e.adjust(255);
                e.move_to(0);
                e.array_local_from_page(geometry);
                e.move_to(VALUE);
                e.adjust(1);
                e.move_to(RESTORE);
                e.adjust(1);
                e.array_local_to_page(geometry);
                e.move_to(target);
            });
            e.emit_loop(body);
            e.move_to(0);
            e.array_local_from_page(geometry);
            Ok(())
        })?;
        self.emit_consuming_case(WRITE, |e| {
            e.array_local_to_page(geometry);
            e.clear(target);
            e.move_to(0);
            e.array_local_from_page(geometry);
            Ok(())
        })?;
        if geometry.exchange {
            self.emit_consuming_case(EXCHANGE, |e| {
                e.array_local_to_page(geometry);
                e.move_to(target);
                let body = e.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(0);
                    e.array_local_from_page(geometry);
                    e.move_to(VALUE);
                    e.adjust(1);
                    e.array_local_to_page(geometry);
                    e.move_to(target);
                });
                e.emit_loop(body);
                e.move_to(0);
                e.array_local_from_page(geometry);
                Ok(())
            })?;
        }
        self.move_to(RESTORE);
        let body = self.capture_infallible(|e| {
            e.adjust(255);
            e.array_local_to_page(geometry);
            e.move_to(target);
            e.adjust(1);
            e.move_to(0);
            e.array_local_from_page(geometry);
            e.move_to(RESTORE);
        });
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }
}
