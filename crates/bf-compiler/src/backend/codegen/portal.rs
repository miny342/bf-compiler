//! Dynamic aggregate access, request routing, and resume emission.

use super::*;
use crate::backend::frame_layout::PAGE_CELLS;

impl<'a> AbiEmitter<'a> {
    /// A shared pull must have the same source and consume policy at every
    /// site. Restrict it to one-byte accesses whose source survives writing
    /// the saved resume packet at the caller frontier. Other requests retain
    /// the route protocol rather than multiplying long moves by their sites.
    pub(super) fn shared_bit_portal_request(
        &self,
        accessor_id: ContinuationId,
    ) -> Result<Option<PortalSite>, AbiCodegenError> {
        if !self.shared_fixed_portal_requests
            || !self.config.frontier()
            || self.fixed_nibble_portals
        {
            return Ok(None);
        }
        let accessor = self
            .portal
            .accessors
            .iter()
            .find(|a| a.id == accessor_id)
            .unwrap();
        let Some(function) = accessor.bit_origin else {
            return Ok(None);
        };
        let (region, _) = accessor.bit_context.unwrap();
        if !matches!(region, AggregateRegion::Global(_)) {
            return Ok(None);
        }
        let mut sites = self
            .portal
            .ordered_sites
            .iter()
            .filter(|s| s.accessor == accessor_id);
        let first = *sites.next().expect("bound accessor has request sites");
        if first.cells != 1 {
            return Ok(None);
        }
        let surviving =
            |location| matches!(location, Location::Global(_) | Location::Relative(..=-1));
        let indices = match first.offset {
            PortalOffset::Byte(index) => vec![index],
            PortalOffset::Word(offset) => vec![offset.low, offset.high],
        };
        for &address in &indices {
            if !surviving(self.address_location(address, function)?) {
                return Ok(None);
            }
        }
        if let Some(source) = first.operation.source()
            && !surviving(self.value_operand_element_location(source, 0, function)?)
        {
            return Ok(None);
        }
        for site in sites {
            let same_payload = match (first.operation, site.operation) {
                (PortalOperation::Load { .. }, PortalOperation::Load { .. }) => true,
                (a, b) if a.kind() == b.kind() => a.source() == b.source(),
                _ => false,
            };
            if site.cells != 1
                || site.offset != first.offset
                || !same_payload
                || indices.iter().enumerate().any(|(i, &address)| {
                    self.portal_offset_dead(first, address, i == 0)
                        != self.portal_offset_dead(*site, address, i == 0)
                })
                || self.consume_portal_payload(first) != self.consume_portal_payload(*site)
            {
                return Ok(None);
            }
        }
        Ok(Some(first))
    }

    fn portal_source_dead(&self, site: PortalSite, address: Address) -> bool {
        // Only ordinary frame scalars: aggregate index aliasing can change a
        // value that the runtime-selected access has not read yet.
        matches!(address, Address::Frame(_)) && self.lifetime.terminal_dead(site.origin, address)
    }

    fn portal_offset_dead(&self, site: PortalSite, address: Address, low: bool) -> bool {
        // The offset is reread between leaves. Word halves and a scalar store
        // value may share a source; consume only the final internal read.
        // A dead static frame field can also be consumed for a single-cell
        // global access. Frame portals may alias their own index field, and
        // multi-leaf portals must retain it until the final request.
        let dead_field = matches!(site.region, AggregateRegion::Global(_))
            && site.cells == 1
            && matches!(
                address,
                Address::ArrayElement {
                    array: AggregateRegion::Frame(_),
                    ..
                }
            )
            && self.lifetime.terminal_dead(site.origin, address);
        if site.next_resume.is_some() || !(self.portal_source_dead(site, address) || dead_field) {
            return false;
        }
        if low
            && let PortalOffset::Word(offset) = site.offset
            && offset.high == address
        {
            return false;
        }
        if site.cells == 1
            && let Some(source) = site.operation.source()
            && self
                .value_operand_element_location(source, 0, site.function)
                .ok()
                == self.address_location(address, site.function).ok()
        {
            return false;
        }
        true
    }

    fn consume_portal_payload(&self, site: PortalSite) -> bool {
        let Some(source) = site.operation.source() else {
            return false;
        };
        // In-place exchange overwrites its scalar input with the old payload,
        // so consume even when that result is live. Distinct live inputs must
        // be preserved. Aggregate fields may alias the payload; preserve them.
        if let PortalOperation::Exchange {
            source: Address::Frame(slot),
            destination,
        } = site.operation
            && destination == Address::Frame(slot)
        {
            return true;
        }
        // Multi-leaf stores read a private snapshot buffer. Each leaf is sent
        // exactly once and is never observed by the source program.
        if site.cells > 1 {
            return true;
        }
        matches!(source, ValueOperand::Cell(address) if self.portal_source_dead(site, address))
    }

    pub(super) fn emit_portal_start(&mut self, site: PortalSite) -> Result<(), AbiCodegenError> {
        self.with_profile_site("abi", "abi.portal.start", "portal start", |emitter| {
            emitter.emit_portal_start_inner(site)
        })
    }

    pub(super) fn emit_portal_start_inner(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        if let Some(source) = site.operation.source()
            && site.cells > 1
        {
            let layout = self.layout(site.function)?;
            debug_assert!(layout.portal_temporary_cells >= site.cells);
            let restore =
                Location::Relative(self.function_scratch_offset(site.function, AbiField::Restore)?);
            self.clear_location(restore);
            for leaf in 0..site.cells {
                let src = self.value_operand_element_location(source, leaf, site.function)?;
                let dst = self.portal_temporary_location(site.function, leaf)?;
                self.copy_locations_with_zeroed_restore(src, dst, restore);
            }
        }
        self.emit_portal_call(site)
    }

    pub(super) fn emit_portal_call(&mut self, site: PortalSite) -> Result<(), AbiCodegenError> {
        self.with_profile_attributes(
            "abi",
            "abi.portal.request",
            "portal request (static origin)",
            BTreeMap::from([
                ("region".into(), format!("{:?}", site.region)),
                ("function".into(), site.function.index().to_string()),
                ("cells".into(), site.cells.to_string()),
                ("leaf".into(), site.leaf.to_string()),
                (
                    "accessor_encoded".into(),
                    self.dispatch_encoding.encode(site.accessor).to_string(),
                ),
                (
                    "resume_encoded".into(),
                    self.dispatch_encoding.encode(site.resume).to_string(),
                ),
            ]),
            |emitter| emitter.emit_portal_call_inner(site),
        )
    }

    pub(super) fn emit_portal_call_inner(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        if self.config.bit_pc() && matches!(site.region, AggregateRegion::Global(_)) {
            return self.emit_bit_global_portal_request(site);
        }
        if let Some(router) = site.router
            && !self.config.bit_pc()
        {
            return self.stage_global_portal(site, router);
        }
        let restore =
            Location::Relative(self.function_scratch_offset(site.function, AbiField::Restore)?);

        if !self.config.bit_pc() {
            for field in AbiField::ALL {
                self.clear_location(self.portal_field_location(
                    site.region,
                    field,
                    site.function,
                )?);
            }
        }
        self.clear_location(restore);
        let offset_low = self.portal_field_location(site.region, AbiField::Index, site.function)?;
        let offset_high =
            self.portal_field_location(site.region, AbiField::Scratch0, site.function)?;
        match site.offset {
            PortalOffset::Byte(index) => {
                let source = self.address_location(index, site.function)?;
                if self.portal_offset_dead(site, index, true) {
                    self.move_location_to_zero(source, offset_low);
                } else {
                    self.copy_locations_to_zeroed_destination(source, offset_low, restore);
                }
            }
            PortalOffset::Word(offset) => {
                let low = self.address_location(offset.low, site.function)?;
                let high = self.address_location(offset.high, site.function)?;
                if self.portal_offset_dead(site, offset.low, true) {
                    self.move_location_to_zero(low, offset_low);
                } else {
                    self.copy_locations_to_zeroed_destination(low, offset_low, restore);
                }
                if self.portal_offset_dead(site, offset.high, false) {
                    self.move_location_to_zero(high, offset_high);
                } else {
                    self.copy_locations_to_zeroed_destination(high, offset_high, restore);
                }
            }
        }
        if let Some(source) = site.operation.source() {
            let value_source = if site.cells > 1 {
                self.portal_temporary_location(site.function, site.leaf)?
            } else {
                self.value_operand_element_location(source, site.leaf, site.function)?
            };
            let value_port =
                self.portal_field_location(site.region, AbiField::Value, site.function)?;
            if self.consume_portal_payload(site) {
                self.move_location_to_zero(value_source, value_port);
            } else {
                self.copy_locations_to_zeroed_destination(value_source, value_port, restore);
            }
        }
        if self.config.bit_pc() {
            return self.push_bit_portal_frames(site);
        }
        self.set_location(
            self.portal_field_location(site.region, AbiField::Active, site.function)?,
            1,
        );
        self.set_pc_locations(
            site.region,
            site.function,
            AbiField::NextPcLow,
            AbiField::NextPcHigh,
            site.accessor,
        )?;
        self.set_pc_locations(
            site.region,
            site.function,
            AbiField::ReturnPcLow,
            AbiField::ReturnPcHigh,
            site.resume,
        )?;
        self.enter_portal(site.region, site.function)
    }

    pub(super) fn stage_global_portal_data(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        let restore =
            Location::Relative(self.function_scratch_offset(site.function, AbiField::Restore)?);
        self.stage_global_portal_data_with_restore(site, restore, false)
    }

    fn stage_portal_source(
        &mut self,
        source: Location,
        destination: Location,
        restore: Location,
        consume: bool,
        zero_destination: bool,
    ) {
        match (consume, zero_destination) {
            (true, true) => self.move_location_to_zero(source, destination),
            (true, false) => self.move_location(source, destination),
            (false, true) => {
                self.copy_locations_to_zeroed_destination(source, destination, restore);
            }
            (false, false) => {
                self.copy_locations_with_zeroed_restore(source, destination, restore);
            }
        }
    }

    pub(super) fn stage_global_portal_data_with_restore(
        &mut self,
        site: PortalSite,
        restore: Location,
        shared: bool,
    ) -> Result<(), AbiCodegenError> {
        // A fixed origin can fill the array protocol directly: both source
        // and destination have absolute addresses. Keep dynamic origins on
        // the shared route transport, including its retained nibble digits.
        let direct = shared || self.direct_bit_portal_request(site.function, site.region);
        // Root Index/high/Value are consumed or returned to zero before the
        // response is dispatched. Use the same invariant as route→root's
        // move_location_to_zero, avoiding a separate global visit to clear.
        let (route_low, route_high, route_value) = if direct {
            (
                self.portal_field_location(site.region, AbiField::Index, site.function)?,
                self.portal_field_location(site.region, AbiField::Scratch0, site.function)?,
                self.portal_field_location(site.region, AbiField::Value, site.function)?,
            )
        } else {
            (
                self.route_location(ROUTE_OFFSET_LOW)?,
                self.route_location(ROUTE_OFFSET_HIGH)?,
                self.route_location(ROUTE_VALUE)?,
            )
        };
        self.clear_location(restore);
        self.with_profile_site(
            "abi",
            "abi.portal.stage.offset",
            "abi.portal.stage.offset",
            |emitter| {
                match site.offset {
                    PortalOffset::Byte(index) => {
                        let source = emitter.address_location(index, site.function)?;
                        emitter.stage_portal_source(
                            source,
                            route_low,
                            restore,
                            emitter.portal_offset_dead(site, index, true),
                            direct,
                        );
                        if !direct {
                            emitter.clear_location(route_high);
                        }
                    }
                    PortalOffset::Word(offset) => {
                        let low = emitter.address_location(offset.low, site.function)?;
                        let high = emitter.address_location(offset.high, site.function)?;
                        emitter.stage_portal_source(
                            low,
                            route_low,
                            restore,
                            emitter.portal_offset_dead(site, offset.low, true),
                            direct,
                        );
                        emitter.stage_portal_source(
                            high,
                            route_high,
                            restore,
                            emitter.portal_offset_dead(site, offset.high, false),
                            direct,
                        );
                    }
                }

                Ok(())
            },
        )?;
        self.with_profile_site(
            "abi",
            "abi.portal.stage.payload",
            "abi.portal.stage.payload",
            |emitter| {
                if let Some(source) = site.operation.source() {
                    let value_source = if site.cells > 1 {
                        emitter.portal_temporary_location(site.function, site.leaf)?
                    } else {
                        emitter.value_operand_element_location(source, site.leaf, site.function)?
                    };
                    emitter.stage_portal_source(
                        value_source,
                        route_value,
                        restore,
                        emitter.consume_portal_payload(site),
                        direct,
                    );
                } else if !direct {
                    emitter.clear_location(route_value);
                }

                Ok(())
            },
        )?;
        Ok(())
    }

    pub(super) fn stage_global_portal(
        &mut self,
        site: PortalSite,
        router: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        self.stage_global_portal_data(site)?;
        self.with_profile_site(
            "abi",
            "abi.portal.stage.pc",
            "abi.portal.stage.pc",
            |emitter| {
                for (index, value) in [
                    (
                        ROUTE_ACCESSOR_LOW,
                        emitter.dispatch_encoding.encode(site.accessor) as u8,
                    ),
                    (
                        ROUTE_ACCESSOR_HIGH,
                        (emitter.dispatch_encoding.encode(site.accessor) >> 8) as u8,
                    ),
                    (
                        ROUTE_RESUME_LOW,
                        emitter.dispatch_encoding.encode(site.resume) as u8,
                    ),
                    (
                        ROUTE_RESUME_HIGH,
                        (emitter.dispatch_encoding.encode(site.resume) >> 8) as u8,
                    ),
                ] {
                    if (emitter.fixed_context.is_none()
                        && (!site.frame_return
                            || matches!(index, ROUTE_RESUME_LOW | ROUTE_RESUME_HIGH)))
                        || (site.shared_fixed
                            && matches!(index, ROUTE_RESUME_LOW | ROUTE_RESUME_HIGH))
                    {
                        emitter.set_location(emitter.route_location(index)?, value);
                    }
                }

                Ok(())
            },
        )?;
        if site.shared_request {
            self.set_next_pc(router)
        } else if self.fixed_context.is_some() {
            // This inline route knows both PCs. Transport only runtime data,
            // then set the constants once at the selected static portal.
            let return_id = if site.shared_fixed {
                self.portal
                    .routers
                    .iter()
                    .find(|r| r.id == router)
                    .expect("validated fixed router")
                    .fixed
                    .expect("fixed portal origin")
                    .return_id
            } else {
                site.resume
            };
            self.move_global_portal_request_fields(site.region, false)?;
            self.enter_portal(site.region, site.function)?;
            for (field, value) in [
                (
                    AbiField::NextPcLow,
                    self.dispatch_encoding.encode(site.accessor) as u8,
                ),
                (
                    AbiField::NextPcHigh,
                    (self.dispatch_encoding.encode(site.accessor) >> 8) as u8,
                ),
                (
                    AbiField::ReturnPcLow,
                    self.dispatch_encoding.encode(return_id) as u8,
                ),
                (
                    AbiField::ReturnPcHigh,
                    (self.dispatch_encoding.encode(return_id) >> 8) as u8,
                ),
            ] {
                self.set_abi_field(field, value)?;
            }
            self.set_abi_field(AbiField::Active, 1)
        } else {
            self.set_next_pc(router)
        }
    }

    pub(super) fn emit_global_portal_router(
        &mut self,
        router: GlobalPortalRouter,
    ) -> Result<(), AbiCodegenError> {
        let key = format!("abi.portal.router.global.{}", router.global.index());
        self.with_profile_site("abi", &key, "global portal router", |emitter| {
            emitter.emit_global_portal_router_inner(router)
        })
    }

    pub(super) fn emit_global_portal_router_inner(
        &mut self,
        router: GlobalPortalRouter,
    ) -> Result<(), AbiCodegenError> {
        let region = AggregateRegion::Global(router.global);
        if let Some(origin) = router.fixed {
            self.move_global_portal_request_fields(region, false)?;
            self.enter_portal(region, origin.function)?;
            let accessor = self
                .portal
                .accessors
                .iter()
                .find(|a| a.kind == router.kind && !a.frame_return)
                .expect("validated fixed accessor")
                .id;
            for (field, value) in [
                (
                    AbiField::NextPcLow,
                    self.dispatch_encoding.encode(accessor) as u8,
                ),
                (
                    AbiField::NextPcHigh,
                    (self.dispatch_encoding.encode(accessor) >> 8) as u8,
                ),
                (
                    AbiField::ReturnPcLow,
                    self.dispatch_encoding.encode(origin.return_id) as u8,
                ),
                (
                    AbiField::ReturnPcHigh,
                    (self.dispatch_encoding.encode(origin.return_id) >> 8) as u8,
                ),
            ] {
                self.set_abi_field(field, value)?;
            }
            return self.set_abi_field(AbiField::Active, 1);
        }
        if let Some(selector) = router.return_selector {
            self.move_global_portal_request_fields(region, false)?;
            // PC constants stay at the selected static portal. Only a compact
            // global selector is retained there; the site PC stays in the frame.
            self.enter_portal(region, self.program.main())?;
            let accessor = self
                .portal
                .accessors
                .iter()
                .find(|a| a.kind == router.kind && a.frame_return)
                .expect("validated global accessor")
                .id;
            let accessor = self.dispatch_encoding.encode(accessor);
            self.set_abi_field(AbiField::NextPcLow, accessor as u8)?;
            self.set_abi_field(AbiField::NextPcHigh, (accessor >> 8) as u8)?;
            self.set_abi_field(AbiField::ReturnPcLow, selector)?;
            return self.set_abi_field(AbiField::Active, 1);
        }
        self.move_global_portal_request(region)?;
        self.set_location(
            self.portal_field_location(region, AbiField::Active, self.program.main())?,
            1,
        );
        self.enter_portal(region, self.program.main())
    }

    // Keep the generic seven-byte protocol for fallback routing and its
    // controlled fixture. Inline fixed routes only transport the data fields.
    pub(super) fn move_global_portal_request(
        &mut self,
        region: AggregateRegion,
    ) -> Result<(), AbiCodegenError> {
        self.move_global_portal_request_fields(region, true)
    }

    pub(super) fn move_global_portal_request_fields(
        &mut self,
        region: AggregateRegion,
        transport_pc: bool,
    ) -> Result<(), AbiCodegenError> {
        self.move_global_portal_request_fields_with_digits(region, transport_pc, false)
    }

    pub(super) fn move_global_portal_request_fields_with_digits(
        &mut self,
        region: AggregateRegion,
        transport_pc: bool,
        digits: bool,
    ) -> Result<(), AbiCodegenError> {
        // A static portal starts zero and its resume path clears every protocol
        // field after each access. Route staging is single-use, so moving the
        // request bytes is cheaper than restored cross-stack copies and remote
        // clears. Retained-PC and inline fixed routes send only offset halves
        // and payload. Generic fallback routes also send the four PC bytes.
        for (route, field) in [
            (ROUTE_OFFSET_LOW, AbiField::Index),
            (ROUTE_OFFSET_HIGH, AbiField::Scratch0),
            (ROUTE_VALUE, AbiField::Value),
            (ROUTE_ACCESSOR_LOW, AbiField::NextPcLow),
            (ROUTE_ACCESSOR_HIGH, AbiField::NextPcHigh),
            (ROUTE_RESUME_LOW, AbiField::ReturnPcLow),
            (ROUTE_RESUME_HIGH, AbiField::ReturnPcHigh),
        ] {
            if !transport_pc && route >= ROUTE_ACCESSOR_LOW {
                continue;
            }
            self.with_profile_site(
                "abi",
                format!(
                    "abi.portal.route.field.{}",
                    [
                        "offset_low",
                        "offset_high",
                        "payload",
                        "accessor_low",
                        "accessor_high",
                        "resume_low",
                        "resume_high"
                    ][route]
                ),
                "request byte",
                |emitter| {
                    let source = emitter.route_location(route)?;
                    let destination =
                        emitter.portal_field_location(region, field, emitter.program.main())?;
                    if digits && matches!(route, ROUTE_OFFSET_LOW | ROUTE_OFFSET_HIGH) {
                        let Location::Relative(source) = source else {
                            unreachable!()
                        };
                        let (low, high) = if route == ROUTE_OFFSET_LOW {
                            (AbiField::Index, AbiField::ReturnPcHigh)
                        } else {
                            (AbiField::Scratch1, AbiField::Scratch2)
                        };
                        let Location::Global(low) =
                            emitter.portal_field_location(region, low, emitter.program.main())?
                        else {
                            unreachable!()
                        };
                        let Location::Global(high) =
                            emitter.portal_field_location(region, high, emitter.program.main())?
                        else {
                            unreachable!()
                        };
                        return emitter.relative_to_global_digits(
                            source,
                            low,
                            Some(high),
                            false,
                            "abi.portal.route",
                            false,
                        );
                    }
                    // Bound both offset bytes: large arenas can make the high
                    // byte expensive too. Generic routes also bound low PC bytes;
                    // retained-PC routes never transport those fields. Bit
                    // accessors also bound payload transport; other payloads
                    // and generic high PC bytes keep compact unary transport.
                    let use_nibbles = emitter.nibble_transfer
                        && emitter.fixed_context.is_none()
                        && (matches!(
                            route,
                            ROUTE_OFFSET_LOW
                                | ROUTE_OFFSET_HIGH
                                | ROUTE_ACCESSOR_LOW
                                | ROUTE_RESUME_LOW
                        ) || (emitter.config.bit_pc() && route == ROUTE_VALUE));
                    if use_nibbles {
                        let Location::Relative(source) = source else {
                            unreachable!("route staging is frame-relative")
                        };
                        let Location::Global(destination) = destination else {
                            unreachable!("global portal fields are static")
                        };
                        emitter.move_relative_to_global_nibbles(source, destination)?;
                    } else {
                        emitter.with_profile_site_infallible(
                            "abi",
                            "abi.portal.route.transport.unary",
                            "unary transport",
                            |emitter| {
                                emitter.move_location_to_zero(source, destination);
                            },
                        );
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// Common static return handler. Site-specific resume PCs remain in the
    /// suspended caller's route and are consumed only after returning there.
    fn emit_global_portal_return(
        &mut self,
        global: GlobalId,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.return.common",
            "common global portal return",
            |emitter| {
                let load = kind.returns_value();
                for field in AbiField::ALL {
                    if !load || field != AbiField::Value {
                        emitter.clear_abi_field(field)?;
                    }
                }
                let base = emitter.static_layout.aggregate_base_head(global)?;
                if load {
                    let value = emitter.current_abi_offset(AbiField::Value)?;
                    emitter.move_global_portal_value_to_context(base, value)?;
                } else {
                    emitter.emit_global_to_context(base, emitter.config.context_chunks());
                }
                for (route, field) in [
                    (ROUTE_RESUME_LOW, AbiField::NextPcLow),
                    (ROUTE_RESUME_HIGH, AbiField::NextPcHigh),
                ] {
                    emitter.move_location(
                        emitter.route_location(route)?,
                        Location::Relative(emitter.current_abi_offset(field)?),
                    );
                }
                Ok(())
            },
        )
    }

    /// Shared accessor returns directly, using a small local selector rather
    /// than another full dispatcher visit or one payload resolver per global.
    pub(super) fn emit_global_return_selector(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.return.select",
            "global return selection",
            |emitter| {
                emitter.move_abi_field(AbiField::ReturnPcLow, AbiField::PcLow);
                emitter.set_abi_field(AbiField::Condition, 1)?;
                emitter.emit_global_return_level(kind, 0)
            },
        )
    }

    fn emit_global_return_level(
        &mut self,
        kind: PortalAccessKind,
        level: usize,
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::PcLow)?;
        let gate = self.current_abi_offset(AbiField::Condition)?;
        let maximum = (self.portal.return_globals.len() - 1) as u8;
        self.emit_consuming_countdown(
            counter,
            maximum,
            level as u8,
            &mut |_| Ok(()),
            &mut |e, level| {
                e.emit_consuming_case(gate, |e| {
                    e.emit_global_portal_return(e.portal.return_globals[usize::from(level)], kind)
                })
            },
        )
    }

    pub(super) fn emit_aggregate_accessor(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site("abi", "abi.portal.accessor", "portal accessor", |emitter| {
            emitter.emit_aggregate_accessor_inner(accessor)
        })
    }

    pub(super) fn emit_aggregate_accessor_inner(
        &mut self,
        accessor: PortalAccessor,
    ) -> Result<(), AbiCodegenError> {
        // A byte-sized logical offset can be dispatched directly without
        // moving the portal context. Larger offsets use the page portal
        // resolver, which moves only the request fields between page-local
        // protocol prefixes.
        self.emit_direct_or_page_accessor(accessor.kind)?;
        // Index/page selectors and their gates are consumed, copies drain
        // their restore lane, and the direct test consumes Scratch1. Retain
        // the explicit phase-gate reset and drain any unused high byte.
        self.clear_abi_field(AbiField::Condition)?;
        if self
            .bit_portal_cells
            .is_some_and(|cells| cells <= PAGE_CELLS)
        {
            // The bound direct path never examines an incoming high byte.
            self.clear_abi_field(AbiField::Scratch0)?;
        }
        Ok(())
    }

    pub(super) fn emit_direct_or_page_accessor(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        if self
            .bit_portal_cells
            .is_some_and(|cells| cells <= PAGE_CELLS)
        {
            // Valid offsets in this bound region cannot reach another page.
            return self.emit_direct_payload_countdown(kind);
        }
        self.emit_portal_direct_test()?;

        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.move_to(branch);
        let direct = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.emit_direct_payload_countdown(kind)?;
            emitter.move_to(branch);
            Ok(())
        })?;
        self.emit_loop(direct);
        self.move_to(0);

        // Condition is one for the direct path and zero for the page path.
        // Starting with Branch=1 and clearing it when Condition is nonzero
        // therefore selects the page resolver only for a nonzero high byte.
        self.set_abi_field(AbiField::Branch, 1)?;
        self.clear_branch_on_nonzero(AbiField::Condition)?;
        self.move_to(branch);
        let page = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.emit_page_portal_accessor(kind)?;
            emitter.move_to(branch);
            Ok(())
        })?;
        self.emit_loop(page);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_portal_direct_test(&mut self) -> Result<(), AbiCodegenError> {
        // Scratch0 holds the high byte, which the page resolver still needs.
        // Its adjacent Scratch1/2 are private until that resolver splits it.
        // Use the two possible loop exits instead of saving/restoring high.
        for field in [AbiField::Condition, AbiField::Restore, AbiField::Branch] {
            self.clear_abi_field(field)?;
        }
        let source = self.current_abi_offset(AbiField::Scratch0)?;
        let flag = self.current_abi_offset(AbiField::Scratch1)?;
        let zero = self.current_abi_offset(AbiField::Scratch2)?;
        self.emit_preserving_zero_test(source, flag, zero);
        self.move_to(flag);
        let direct = self.capture(|emitter| {
            emitter.adjust(255);
            // Keep the decision across the first guarded body, which consumes
            // Branch. The second guarded body observes its inverse.
            emitter.add_abi_field(AbiField::Branch, 1)?;
            emitter.add_abi_field(AbiField::Condition, 1)?;
            emitter.move_to(flag);
            Ok(())
        })?;
        self.emit_loop(direct);
        self.move_to(0);
        Ok(())
    }

    pub(super) fn emit_direct_payload_countdown(
        &mut self,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let maximum = self.bit_portal_cells.map_or(u8::MAX, |cells| {
            cells.saturating_sub(1).min(usize::from(u8::MAX)) as u8
        });
        self.with_profile_site(
            "abi",
            "abi.portal.payload.direct",
            "direct payload countdown",
            |emitter| {
                // The enclosing direct/page gate has already been consumed.
                emitter.add_abi_field(AbiField::Branch, 1)?;
                emitter.emit_direct_payload_countdown_level(0, maximum, kind)
            },
        )
    }

    pub(super) fn emit_direct_payload_countdown_level(
        &mut self,
        level: u8,
        maximum: u8,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::Index)?;
        let flag = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(
            counter,
            maximum,
            level,
            &mut |e| {
                e.reject_countdown_remainder(counter, flag);
                Ok(())
            },
            &mut |e, level| e.emit_direct_payload_countdown_case(level, kind),
        )
    }

    pub(super) fn emit_direct_payload_countdown_case(
        &mut self,
        element: u8,
        kind: PortalAccessKind,
    ) -> Result<(), AbiCodegenError> {
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_case(branch, |e| {
            let payload =
                aggregate_element_physical_offset(usize::from(element), e.config)? as isize;
            let value = e.current_abi_offset(AbiField::Value)?;
            let scratch = e.current_abi_offset(AbiField::Scratch2)?;
            e.emit_portal_payload_exchange(kind, payload, value, scratch)?;
            Ok(())
        })
    }

    /// Shared exchange family at an already selected payload cell. Read and
    /// write specialize the same protocol: read retains payload, write drops
    /// its old value, exchange returns it through the in/out mailbox. Scratch
    /// is zero afterwards. All selector and transport paths use this leaf.
    pub(super) fn emit_portal_payload_exchange(
        &mut self,
        kind: PortalAccessKind,
        payload: isize,
        value: isize,
        scratch: isize,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.detail.payload",
            "legacy selected payload operation",
            |e| e.emit_portal_payload_exchange_inner(kind, payload, value, scratch),
        )
    }

    fn emit_portal_payload_exchange_inner(
        &mut self,
        kind: PortalAccessKind,
        payload: isize,
        value: isize,
        scratch: isize,
    ) -> Result<(), AbiCodegenError> {
        debug_assert!(payload != value && payload != scratch && value != scratch);
        match kind {
            // Value starts zero on reads. Scratch2 was the zero-test guard
            // or a consumed page digit, and all requests drain it on return.
            PortalAccessKind::Load => self.copy_to_zeroed(payload, value, scratch),
            PortalAccessKind::Store => self.move_value(value, payload),
            PortalAccessKind::Exchange => {
                self.move_static_value(payload, scratch, 1);
                // Both destinations are zero from their preceding move. The
                // mailbox has to be emptied before the old payload can enter.
                self.move_static_value(value, payload, 1);
                self.move_static_value(scratch, value, 1);
            }
            PortalAccessKind::Runtime {
                exchange: allow_exchange,
            } => {
                // All local flags/high digit and Index are consumed by this
                // point. Index may be reused only if it is zero again before
                // the enclosing selector brackets close.
                let mode = self.current_abi_offset(AbiField::PcHigh)?;
                let read = self.current_abi_offset(AbiField::Branch)?;
                let save = self.current_abi_offset(AbiField::PcLow)?;
                let store = self.current_abi_offset(AbiField::Index)?;
                if !allow_exchange {
                    // A read/write-only group needs just one destructive
                    // if/else. Keep each ordinary primitive unchanged so a
                    // read does not visit an empty incoming-value transfer.
                    self.set(read, 1);
                    self.move_to(mode);
                    let overwrite = self.capture_infallible(|e| {
                        e.adjust(255);
                        e.clear(read);
                        e.move_value(value, payload);
                        e.move_to(mode);
                    });
                    self.emit_loop(overwrite);
                    self.move_to(read);
                    let load = self.capture_infallible(|e| {
                        e.adjust(255);
                        e.copy_to_zeroed(payload, value, scratch);
                        e.move_to(read);
                    });
                    self.emit_loop(load);
                    self.move_to(0);
                    return Ok(());
                }
                self.set(read, 1);
                self.set(save, 1);
                self.clear(scratch);
                self.move_to(mode);
                let nonread = self.capture_infallible(|e| {
                    e.adjust(255);
                    e.clear(read);
                    e.set(store, 1);
                    e.move_to(mode);
                    let exchange = e.capture_infallible(|e| {
                        e.adjust(255);
                        e.clear(store);
                        e.move_to(mode);
                    });
                    e.emit_loop(exchange);
                    e.move_to(store);
                    let overwrite = e.capture_infallible(|e| {
                        e.adjust(255);
                        e.clear(save);
                        e.clear(payload);
                        e.move_to(store);
                    });
                    e.emit_loop(overwrite);
                    e.move_to(mode);
                });
                self.emit_loop(nonread);
                self.move_to(save);
                let old = self.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_static_value(payload, scratch, 1);
                    e.move_to(save);
                });
                self.emit_loop(old);
                // The payload is now zero for every mode; read's input
                // mailbox is zero. Share the incoming-value move verbatim.
                self.move_static_value(value, payload, 1);
                self.move_to(read);
                let restore = self.capture_infallible(|e| {
                    e.adjust(255);
                    e.move_to(scratch);
                    let copy = e.capture_infallible(|e| {
                        e.adjust(255);
                        e.move_to(payload);
                        e.adjust(1);
                        e.move_to(value);
                        e.adjust(1);
                        e.move_to(scratch);
                    });
                    e.emit_loop(copy);
                    e.move_to(read);
                });
                self.emit_loop(restore);
                // Read consumed scratch while restoring payload and returning
                // its old value. Store left scratch zero; exchange returns it.
                self.move_static_value(scratch, value, 1);
                self.move_to(0);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn abi_field_offsets(
        &self,
        fields: [AbiField; 8],
    ) -> Result<[isize; 8], AbiCodegenError> {
        let mut offsets = [0; 8];
        for (offset, field) in offsets.iter_mut().zip(fields) {
            *offset = self.current_abi_offset(field)?;
        }
        Ok(offsets)
    }

    #[cfg(test)]
    pub(super) fn decompose_abi_byte(
        &mut self,
        source: AbiField,
        bits: &[isize; 8],
        temporary: isize,
    ) -> Result<(), AbiCodegenError> {
        self.clear(temporary);
        for &bit in bits {
            self.clear(bit);
        }
        let source = self.current_abi_offset(source)?;
        self.move_to(source);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.increment_bits(bits, temporary, 0, source);
        });
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }

    /// Consume a byte with a bounded countdown. Each entered level updates
    /// the result directly; after the source reaches zero, all enclosing
    /// loops exit without touching it. No binary carry scratch cells are needed.
    #[cfg(test)]
    pub(super) fn split_abi_nibbles(
        &mut self,
        source: AbiField,
        low: AbiField,
        high: AbiField,
    ) -> Result<(), AbiCodegenError> {
        let source = self.current_abi_offset(source)?;
        let low = self.current_abi_offset(low)?;
        let high = self.current_abi_offset(high)?;
        self.clear(low);
        self.clear(high);
        self.split_nibble_level(source, low, high, 1);
        self.move_to(0);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn split_nibble_level(&mut self, source: isize, low: isize, high: isize, level: u8) {
        self.move_to(source);
        let body = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_to(low);
            if level.is_multiple_of(16) {
                emitter.adjust(0_u8.wrapping_sub(15));
                emitter.move_to(high);
                emitter.adjust(1);
            } else {
                emitter.adjust(1);
            }
            if level < u8::MAX {
                emitter.split_nibble_level(source, low, high, level + 1);
            }
            emitter.move_to(source);
        });
        self.emit_loop(body);
    }

    pub(super) fn emit_portal_resume(&mut self, site: PortalSite) -> Result<(), AbiCodegenError> {
        self.with_profile_site("abi", "abi.portal.resume", "portal resume", |emitter| {
            emitter.emit_portal_resume_inner(site)
        })
    }

    pub(super) fn emit_portal_resume_inner(
        &mut self,
        site: PortalSite,
    ) -> Result<(), AbiCodegenError> {
        let is_load = site.operation.kind().returns_value();
        let frame = self.layout(site.function)?.frame.clone();
        if !(self.config.bit_pc()
            || site.shared_fixed
            || (self.portal.frame_returns && site.frame_return))
        {
            self.with_profile_site(
                "abi",
                "abi.portal.resume.clear",
                "abi.portal.resume.clear",
                |emitter| {
                    for field in AbiField::ALL {
                        if is_load && field == AbiField::Value {
                            continue;
                        }
                        emitter.clear_abi_field(field)?;
                    }

                    Ok(())
                },
            )?;
            self.with_profile_site(
                "abi",
                "abi.portal.resume.transport",
                "abi.portal.resume.transport",
                |emitter| {
                    match site.region {
                        AggregateRegion::Frame(aggregate) => {
                            let context_delta = -frame.aggregate_base_offset(aggregate)?;
                            if is_load {
                                let source = emitter.current_abi_offset(AbiField::Value)?;
                                let destination = context_delta + frame.abi_offset(AbiField::Value);
                                emitter.move_value(source, destination);
                            }
                            emitter.clear_abi_field(AbiField::Value)?;
                            emitter.migrate_context(context_delta);
                        }
                        AggregateRegion::Global(global) => {
                            let base = emitter.static_layout.aggregate_base_head(global)?;
                            if is_load {
                                emitter.move_global_portal_value_to_context(
                                    base,
                                    frame.abi_offset(AbiField::Value),
                                )?;
                            } else {
                                emitter.clear_abi_field(AbiField::Value)?;
                                emitter.emit_global_to_context(base, frame.context_chunks());
                            }
                        }
                        AggregateRegion::Outbox => {
                            unreachable!("outbox cannot use the aggregate portal")
                        }
                    }

                    Ok(())
                },
            )?;
        }
        self.with_profile_site(
            "abi",
            "abi.portal.resume.deliver",
            "abi.portal.resume.deliver",
            |emitter| {
                if let Some(destination) = site.operation.destination() {
                    let source = Location::Relative(if emitter.config.frontier() {
                        if matches!(site.region, AggregateRegion::Global(_)) {
                            frame.route_offset(ROUTE_VALUE)?
                        } else {
                            frame.frame_offset(
                                emitter
                                    .layout(site.function)?
                                    .portal_response
                                    .expect("load response slot"),
                            )
                        }
                    } else {
                        frame.abi_offset(AbiField::Value)
                    });
                    let destination = if site.cells > 1 {
                        emitter.portal_temporary_location(site.function, site.leaf)?
                    } else {
                        emitter.value_operand_element_location(
                            destination,
                            site.leaf,
                            site.function,
                        )?
                    };
                    emitter.move_location(source, destination);
                }

                Ok(())
            },
        )?;
        if let Some(next_resume) = site.next_resume {
            self.with_profile_site(
                "abi",
                "abi.portal.resume.advance",
                "abi.portal.resume.advance",
                |emitter| {
                    emitter.increment_portal_offset(site.offset, site.function)?;

                    Ok(())
                },
            )?;
            let next = *self
                .portal
                .ordered_sites
                .iter()
                .find(|candidate| candidate.resume == next_resume)
                .expect("portal leaf resume chain must be complete");
            self.emit_portal_call(next)
        } else {
            if let Some(destination) = site.operation.destination()
                && site.cells > 1
            {
                for leaf in 0..site.cells {
                    let source = self.portal_temporary_location(site.function, leaf)?;
                    let destination =
                        self.value_operand_element_location(destination, leaf, site.function)?;
                    self.move_location(source, destination);
                }
            }
            // Store staging and final load delivery consume every private
            // buffer leaf, so the buffer is already zero for the next request.
            self.set_next_pc(site.return_to)
        }
    }

    /// Return once per fixed function/global/kind pair. The site PC remains
    /// in its caller's route, so only runtime offset/payload crosses the gap.
    pub(super) fn emit_fixed_portal_return(
        &mut self,
        router: GlobalPortalRouter,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            "abi.portal.fixed.return",
            "shared fixed portal return",
            |emitter| {
                let origin = router.fixed.expect("fixed portal return");
                let frame = emitter.layout(origin.function)?.frame.clone();
                let load = router.kind.returns_value();
                for field in AbiField::ALL {
                    if !load || field != AbiField::Value {
                        emitter.clear_abi_field(field)?;
                    }
                }
                let base = emitter.static_layout.aggregate_base_head(router.global)?;
                if load {
                    emitter.move_global_portal_value_to_context(
                        base,
                        frame.abi_offset(AbiField::Value),
                    )?;
                } else {
                    emitter.emit_global_to_context(base, frame.context_chunks());
                }
                for (route, field) in [
                    (ROUTE_RESUME_LOW, AbiField::NextPcLow),
                    (ROUTE_RESUME_HIGH, AbiField::NextPcHigh),
                ] {
                    emitter.move_location(
                        emitter.route_location(route)?,
                        Location::Relative(frame.abi_offset(field)),
                    );
                }
                Ok(())
            },
        )
    }

    pub(super) fn increment_portal_offset(
        &mut self,
        offset: PortalOffset,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        let PortalOffset::Word(offset) = offset else {
            unreachable!("single-cell Version-0 access never increments its byte index")
        };
        let low = self.address_location(offset.low, function)?;
        let high = self.address_location(offset.high, function)?;
        let condition = Location::Relative(if self.config.frontier() {
            8
        } else {
            self.current_abi_offset(AbiField::Condition)?
        });
        let restore =
            Location::Relative(self.function_scratch_offset(function, AbiField::Restore)?);
        let branch = Location::Relative(self.function_scratch_offset(function, AbiField::Branch)?);
        self.copy_locations(low, condition, restore);
        self.move_context_to_location(condition);
        self.adjust(1);
        self.move_location_to_context(condition);
        self.set_location(branch, 1);
        self.move_context_to_location(condition);
        let nonzero = self.capture_infallible(|emitter| {
            emitter.clear_current();
            emitter.move_location_to_context(condition);
            emitter.clear_location(branch);
            emitter.move_context_to_location(condition);
        });
        self.emit_loop(nonzero);
        self.move_location_to_context(condition);

        self.move_context_to_location(low);
        self.adjust(1);
        self.move_location_to_context(low);
        self.move_context_to_location(branch);
        let carry = self.capture_infallible(|emitter| {
            emitter.adjust(255);
            emitter.move_location_to_context(branch);
            emitter.move_context_to_location(high);
            emitter.adjust(1);
            emitter.move_location_to_context(high);
            emitter.move_context_to_location(branch);
        });
        self.emit_loop(carry);
        self.move_location_to_context(branch);
        Ok(())
    }

    pub(super) fn move_global_portal_value_to_context(
        &mut self,
        base: usize,
        destination: isize,
    ) -> Result<(), AbiCodegenError> {
        let context_chunks = self.config.context_chunks();
        // The pointer currently uses the global portal base as its origin.
        self.emit_global_to_context(base, context_chunks);
        self.clear(destination);
        self.emit_context_to_global(base, context_chunks);

        let value = self.current_abi_offset(AbiField::Value)?;
        if self.nibble_transfer && self.fixed_context.is_none() {
            self.global_to_relative_nibbles(base, value, destination, false);
            return Ok(());
        }
        self.move_to(value);
        let body = self.capture(|emitter| {
            emitter.adjust(255);
            emitter.move_to(0);
            emitter.emit_global_to_context(base, context_chunks);
            emitter.move_to(destination);
            emitter.adjust(1);
            emitter.move_to(0);
            emitter.emit_context_to_global(base, context_chunks);
            emitter.move_to(value);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        self.emit_global_to_context(base, context_chunks);
        Ok(())
    }

    pub(super) fn set_pc_locations(
        &mut self,
        array: AggregateRegion,
        function: FunctionId,
        low: AbiField,
        high: AbiField,
        value: ContinuationId,
    ) -> Result<(), AbiCodegenError> {
        let value = self.dispatch_encoding.encode(value);
        self.set_location(
            self.portal_field_location(array, low, function)?,
            value as u8,
        );
        self.set_location(
            self.portal_field_location(array, high, function)?,
            (value >> 8) as u8,
        );
        Ok(())
    }

    pub(super) fn enter_portal(
        &mut self,
        array: AggregateRegion,
        function: FunctionId,
    ) -> Result<(), AbiCodegenError> {
        match self.portal_base_location(array, function)? {
            Location::Relative(offset) => self.migrate_context(offset),
            Location::Global(position) => {
                let context_chunks = self.layout(function)?.frame.context_chunks();
                self.emit_context_to_global(position, context_chunks);
            }
        }
        Ok(())
    }

    pub(super) fn portal_base_location(
        &self,
        array: AggregateRegion,
        function: FunctionId,
    ) -> Result<Location, AbiCodegenError> {
        Ok(match array {
            AggregateRegion::Frame(aggregate) => Location::Relative(
                self.layout(function)?
                    .frame
                    .aggregate_base_offset(aggregate)?,
            ),
            AggregateRegion::Global(global) => {
                Location::Global(self.static_layout.aggregate_base_head(global)?)
            }
            AggregateRegion::Outbox => {
                unreachable!("validated portal aggregate cannot be outbox")
            }
        })
    }

    pub(super) fn portal_field_location(
        &self,
        array: AggregateRegion,
        field: AbiField,
        function: FunctionId,
    ) -> Result<Location, AbiCodegenError> {
        Ok(match array {
            AggregateRegion::Frame(aggregate) => Location::Relative(
                self.layout(function)?
                    .frame
                    .aggregate_portal_offset(aggregate, field)?,
            ),
            AggregateRegion::Global(global) => Location::Global(
                self.static_layout
                    .aggregate_portal_field_position(global, field)?,
            ),
            AggregateRegion::Outbox => {
                unreachable!("validated portal aggregate cannot be outbox")
            }
        })
    }

    pub(super) fn portal_temporary_location(
        &self,
        function: FunctionId,
        index: usize,
    ) -> Result<Location, AbiCodegenError> {
        let layout = self.layout(function)?;
        debug_assert!(index < layout.portal_temporary_cells);
        Ok(Location::Relative(layout.frame.frame_offset(
            FrameSlot::new(layout.portal_temporary_start + index),
        )))
    }

    pub(super) fn route_location(&self, index: usize) -> Result<Location, AbiCodegenError> {
        Ok(Location::Relative(
            crate::FrameLayout::route_lane_offset(self.config, GLOBAL_ROUTE_NIBBLE_CELLS, index)?
                + self.bit_route_bias,
        ))
    }
}
