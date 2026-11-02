//! Continuation dispatch encoding, selection, and entry initialization.

use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) enum DispatchEntry<'a> {
    Continuation(&'a Continuation),
    PortalAccessor(PortalAccessor),
    PortalResume(PortalSite),
    GlobalPortalRouter(GlobalPortalRouter),
    FixedPortalReturn(GlobalPortalRouter),
    StaticResume(StaticResume),
}

impl DispatchEntry<'_> {
    pub(super) fn profile_attributes(
        self,
        program: &ContinuationProgram,
    ) -> BTreeMap<String, String> {
        let kind = match self {
            Self::Continuation(_) => "continuation",
            Self::PortalAccessor(_) => "portal_accessor",
            Self::PortalResume(_) => "portal_resume",
            Self::GlobalPortalRouter(_) => "global_portal_router",
            Self::FixedPortalReturn(_) => "fixed_portal_return",
            Self::StaticResume(_) => "static_resume",
        };
        let mut attributes = BTreeMap::from([
            ("continuation_id".into(), self.id().get().to_string()),
            ("entry_kind".into(), kind.into()),
        ]);
        if let Self::Continuation(c) = self {
            attributes.insert("function_id".into(), c.function().index().to_string());
            attributes.insert(
                "function_name".into(),
                program
                    .function(c.function())
                    .and_then(|f| f.name())
                    .unwrap_or("<generated>")
                    .to_owned(),
            );
        }
        attributes
    }

    pub(super) fn id(self) -> ContinuationId {
        match self {
            Self::Continuation(continuation) => continuation.id(),
            Self::PortalAccessor(accessor) => accessor.id,
            Self::PortalResume(site) => site.resume,
            Self::GlobalPortalRouter(router) => router.id,
            Self::FixedPortalReturn(router) => router.fixed.unwrap().return_id,
            Self::StaticResume(resume) => resume.id,
        }
    }
}

/// Maps stable logical continuation IDs to the bytes stored in ABI PC fields.
/// Dense programs balance the two countdown levels instead of filling 256-entry
/// low-byte pages first. Sparse encoded pages are an internal ABI error.
/// Portal entries receive the first dense ranks to reduce PC transport costs.
/// Reverse pages where it further lowers their aggregate countdown distance.
#[derive(Debug)]
pub(super) struct DispatchEncoding {
    pub(super) reversed_low_pages: HashMap<u8, (u8, u8)>,
    pub(super) page_width: u16,
    pub(super) dense_ranks: Vec<u16>,
    pub(super) bit_width: u8,
    ranks_for_bits: Vec<u16>,
}

impl DispatchEncoding {
    pub(super) fn new(program: &ContinuationProgram, portal: &PortalPlan) -> Self {
        Self::with_regions(program, portal, None)
    }

    pub(super) fn with_regions(
        program: &ContinuationProgram,
        portal: &PortalPlan,
        regions: Option<&RegionPlan>,
    ) -> Self {
        Self::with_fixed_frames(program, portal, regions, None)
    }

    pub(super) fn with_fixed_frames(
        program: &ContinuationProgram,
        portal: &PortalPlan,
        regions: Option<&RegionPlan>,
        fixed: Option<&StaticFramePlan>,
    ) -> Self {
        let mut entries = program
            .continuations()
            .iter()
            .filter(|c| regions.is_none_or(|plan| plan.entries.contains(&c.id())))
            .map(|c| (c.id(), false))
            .chain(portal.accessors.iter().map(|a| (a.id, true)))
            .chain(portal.ordered_sites.iter().map(|s| (s.resume, true)))
            .chain(
                portal
                    .routers
                    .iter()
                    .filter(|r| r.fixed.is_none_or(|f| f.shared_request))
                    .map(|r| (r.id, true)),
            )
            .chain(
                portal
                    .routers
                    .iter()
                    .filter_map(|r| r.fixed.map(|f| (f.return_id, true))),
            )
            .chain(
                fixed
                    .into_iter()
                    .flat_map(|p| p.extra_resumes.iter())
                    .map(|r| (r.id, false)),
            )
            .collect::<Vec<_>>();
        let count = entries.len();
        let mut ranks_for_bits =
            vec![0; usize::from(entries.iter().map(|(id, _)| id.get()).max().unwrap_or(0)) + 1];
        for (rank, &(id, _)) in entries.iter().enumerate() {
            ranks_for_bits[usize::from(id.get())] = (rank + 1) as u16;
        }
        let maximum = entries.iter().map(|(id, _)| id.get()).max().unwrap_or(1);
        // IDs are nonzero and unique, including hidden portal IDs. Equality
        // therefore proves that 1..=maximum is dense. Balancing p + n/p
        // bounds both linear countdown levels by approximately sqrt(n).
        // Include the unused zero code when choosing the width so that both
        // encoded bytes fit, even for a program with all 65,535 IDs occupied.
        // Region emission removes soft-only entries without rewriting semantic
        // IDs. Compact those remaining entries in the private PC encoding too.
        let dense = regions.is_some() || (count == usize::from(maximum) && count > 256);
        let page_width = if dense && count > 256 {
            (1_u16..=256)
                .find(|&width| usize::from(width).pow(2) > count)
                .unwrap_or(256)
        } else {
            256
        };
        let mut dense_ranks = Vec::new();
        if dense {
            // Portal PCs cross global/frame boundaries by value. Keep their
            // byte values small to reduce navigation while transferring them,
            // as well as the countdown needed to dispatch them.
            entries.sort_unstable_by_key(|&(id, hidden)| (!hidden, id.get()));
            dense_ranks.resize(usize::from(maximum) + 1, 0);
            for (index, &(id, _)) in entries.iter().enumerate() {
                dense_ranks[usize::from(id.get())] = (index + 1) as u16;
            }
        }
        let mut pages = BTreeMap::<u8, (Vec<u8>, Vec<u8>)>::new();
        for (id, hidden) in entries {
            let rank = dense_ranks
                .get(usize::from(id.get()))
                .copied()
                .unwrap_or(id.get());
            let value = (rank / page_width) * 256 + rank % page_width;
            let page = pages.entry((value >> 8) as u8).or_default();
            page.0.push(value as u8);
            if hidden {
                page.1.push(value as u8);
            }
        }

        let reversed_low_pages = pages
            .into_iter()
            .filter_map(|(high, (lows, hidden))| {
                if hidden.is_empty() {
                    return None;
                }
                let minimum = *lows.iter().min().expect("dispatch page is nonempty");
                let maximum = *lows.iter().max().expect("dispatch page is nonempty");
                let ascending_cost = hidden
                    .iter()
                    .map(|&low| usize::from(low - minimum))
                    .sum::<usize>();
                let descending_cost = hidden
                    .iter()
                    .map(|&low| usize::from(maximum - low))
                    .sum::<usize>();
                (descending_cost < ascending_cost).then_some((high, (minimum, maximum)))
            })
            .collect();
        Self {
            reversed_low_pages,
            page_width,
            dense_ranks,
            bit_width: 0,
            ranks_for_bits,
        }
    }

    pub(super) fn enable_bits(&mut self) {
        let maximum = self.ranks_for_bits.iter().copied().max().unwrap_or(1);
        self.bit_width = (u16::BITS - maximum.leading_zeros()).max(1) as u8;
    }

    pub(super) fn encode(&self, id: ContinuationId) -> u16 {
        if self.bit_width != 0 {
            return self.ranks_for_bits[usize::from(id.get())];
        }
        let rank = self
            .dense_ranks
            .get(usize::from(id.get()))
            .copied()
            .unwrap_or(id.get());
        let value = (rank / self.page_width) * 256 + rank % self.page_width;
        let high = (value >> 8) as u8;
        let low = value as u8;
        let encoded_low = self
            .reversed_low_pages
            .get(&high)
            .map_or(low, |&(minimum, maximum)| minimum + (maximum - low));
        (u16::from(high) << 8) | u16::from(encoded_low)
    }
}

impl<'a> AbiEmitter<'a> {
    pub(super) fn initialize_main(&mut self, check_capacity: bool) -> Result<(), AbiCodegenError> {
        if self.config.uniform_frames() {
            return self.initialize_uniform_main();
        }
        if self.fixed.is_some() {
            return self.initialize_fixed_main(check_capacity);
        }
        let function = self.function(self.program.main())?;
        let function_id = function.id();
        let entry = function.entry();
        let frame = self.layout(function_id)?.frame.clone();
        // Keep the dispatch landing and optional portal workspace on tape too.
        let free_chunks = if self.config.array_portal() { 8 } else { 4 };
        if self.config.left_stack()
            && frame
                .frame_chunks()
                .checked_add(free_chunks)
                .and_then(|n| n.checked_mul(self.config.stride()))
                .is_none_or(|n| n > self.static_layout.anchor_head())
        {
            return Err(AbiCodegenError::InvalidStackLayout(
                "main frame exceeds reserved left stack",
            ));
        }
        if check_capacity && !self.config.left_stack() {
            frame.validate_main_capacity(self.static_layout.anchor_head())?;
        }

        self.initialize_anchor_bank();
        let stride = self.config.stride();
        let context_base = if self.config.left_stack() {
            self.static_layout.anchor_head() - (frame.frame_chunks() + 1) * stride
        } else {
            self.static_layout.anchor_head()
                + stride
                + (frame.frame_chunks() - frame.context_chunks()) * stride
        };
        for chunk in 0..frame.frame_chunks() {
            self.set_raw(
                context_base as isize + frame.allocated_head_offset(chunk),
                1,
            );
        }
        if !self.head_active {
            self.set_raw(
                (context_base as isize) + frame.abi_offset(AbiField::Active),
                1,
            );
        }
        self.set_pc_raw(context_base as isize, entry);
        let guard = if self.head_active {
            0
        } else {
            frame.abi_offset(AbiField::Active)
        };
        self.move_to(context_base as isize + guard);

        // Rebase bookkeeping without moving the runtime pointer.
        self.position = guard;
        Ok(())
    }

    pub(super) fn initialize_anchor_bank(&mut self) {
        let stride = self.config.stride();
        let (bank, group) = self.static_layout.anchor_bank();
        if group > 1 {
            // Each guide is zero when its phase digit is zero. Every
            // breadcrumb starts at one; one per level marks the return path.
            let levels = self.anchor_levels.clone();
            for phase in 0..group {
                let anchor = (bank + phase * stride) as isize;
                for level in &levels {
                    if phase / level.step % level.radix != 0 {
                        self.set_raw(anchor + level.guide, 1);
                    }
                    self.set_raw(anchor + level.breadcrumb, 1);
                }
            }
        }
    }

    pub(super) fn emit_dispatcher(&mut self) -> Result<(), AbiCodegenError> {
        if self.config.uniform_frames() {
            return self.with_profile_site(
                "abi",
                "abi.dispatch.bits",
                "uniform bit PC tree",
                |e| e.emit_uniform_dispatcher(),
            );
        }
        if self.config.bit_pc() {
            return self.emit_bit_dispatcher();
        }
        let body = self.capture(|emitter| {
            emitter.move_to(0);
            let mut pages = BTreeMap::<u8, Vec<DispatchEntry<'_>>>::new();
            for continuation in emitter.program.continuations() {
                if emitter
                    .regions
                    .is_some_and(|plan| !plan.entries.contains(&continuation.id()))
                {
                    continue;
                }
                let encoded = emitter.dispatch_encoding.encode(continuation.id());
                pages
                    .entry((encoded >> 8) as u8)
                    .or_default()
                    .push(DispatchEntry::Continuation(continuation));
            }
            for &accessor in &emitter.portal.accessors {
                let encoded = emitter.dispatch_encoding.encode(accessor.id);
                pages
                    .entry((encoded >> 8) as u8)
                    .or_default()
                    .push(DispatchEntry::PortalAccessor(accessor));
            }
            for &site in &emitter.portal.ordered_sites {
                let encoded = emitter.dispatch_encoding.encode(site.resume);
                pages
                    .entry((encoded >> 8) as u8)
                    .or_default()
                    .push(DispatchEntry::PortalResume(site));
            }
            for &router in &emitter.portal.routers {
                if router.fixed.is_none_or(|f| f.shared_request) {
                    let encoded = emitter.dispatch_encoding.encode(router.id);
                    pages
                        .entry((encoded >> 8) as u8)
                        .or_default()
                        .push(DispatchEntry::GlobalPortalRouter(router));
                }
                if let Some(origin) = router.fixed {
                    let encoded = emitter.dispatch_encoding.encode(origin.return_id);
                    pages
                        .entry((encoded >> 8) as u8)
                        .or_default()
                        .push(DispatchEntry::FixedPortalReturn(router));
                }
            }
            if let Some(fixed) = emitter.fixed {
                for &resume in &fixed.extra_resumes {
                    let encoded = emitter.dispatch_encoding.encode(resume.id);
                    pages
                        .entry((encoded >> 8) as u8)
                        .or_default()
                        .push(DispatchEntry::StaticResume(resume));
                }
            }
            let pages = pages
                .into_iter()
                .map(|(high, mut entries)| {
                    // A dispatched body can migrate to a fresh context whose PcLow
                    // is zero until the end of this dispatcher cycle. Keeping the
                    // zero case first prevents that fresh context from being
                    // mistaken for continuation xx00 later in the same page.
                    entries.sort_by_key(|entry| emitter.dispatch_encoding.encode(entry.id()) as u8);
                    (high, entries)
                })
                .collect::<Vec<_>>();
            let high_span = usize::from(
                pages.last().expect("nonempty dispatcher").0
                    - pages.first().expect("nonempty dispatcher").0,
            ) + 1;
            if high_span != pages.len() {
                return Err(AbiCodegenError::SparseDispatchPages);
            }
            emitter.with_profile_site(
                "abi",
                "abi.dispatch.pages.countdown",
                "dispatch page countdown",
                |emitter| emitter.emit_page_countdown(&pages),
            )?;
            emitter.move_abi_field(AbiField::NextPcLow, AbiField::PcLow);
            emitter.move_abi_field(AbiField::NextPcHigh, AbiField::PcHigh);
            let active = emitter.current_abi_offset(AbiField::Active)?;
            emitter.move_to(active);
            Ok(())
        })?;
        self.emit_loop(body);
        Ok(())
    }

    pub(super) fn emit_page_countdown(
        &mut self,
        pages: &[(u8, Vec<DispatchEntry<'a>>)],
    ) -> Result<(), AbiCodegenError> {
        let minimum = pages.first().expect("nonempty dispatcher").0;
        let maximum = pages.last().expect("nonempty dispatcher").0;
        self.add_abi_field(AbiField::PcHigh, 0_u8.wrapping_sub(minimum))?;
        self.set_abi_field(AbiField::Branch, 1)?;
        self.emit_page_countdown_level(0, maximum - minimum, pages)
    }

    pub(super) fn emit_page_countdown_level(
        &mut self,
        level: u8,
        maximum: u8,
        pages: &[(u8, Vec<DispatchEntry<'a>>)],
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::PcHigh)?;
        let flag = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(
            counter,
            maximum,
            level,
            &mut |e| {
                e.reject_countdown_remainder(counter, flag);
                Ok(())
            },
            &mut |e, level| {
                let (high, entries) = &pages[usize::from(level)];
                e.with_profile_site(
                    "abi",
                    format!("abi.dispatch.page.{high}"),
                    format!("dispatch page {high}"),
                    |e| e.emit_page_countdown_case(entries),
                )
            },
        )
    }

    pub(super) fn emit_page_countdown_case(
        &mut self,
        entries: &[DispatchEntry<'a>],
    ) -> Result<(), AbiCodegenError> {
        let branch = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_case(branch, |e| e.emit_dispatch_page_body(entries))
    }

    pub(super) fn emit_dispatch_page_body(
        &mut self,
        entries: &[DispatchEntry<'a>],
    ) -> Result<(), AbiCodegenError> {
        let low_span = usize::from(
            (self
                .dispatch_encoding
                .encode(entries.last().expect("nonempty dispatch page").id()) as u8)
                - (self
                    .dispatch_encoding
                    .encode(entries.first().expect("nonempty dispatch page").id())
                    as u8),
        ) + 1;
        if low_span != entries.len() {
            let page = (self.dispatch_encoding.encode(entries[0].id()) >> 8) as u8;
            return Err(AbiCodegenError::SparseDispatchPage { page });
        }
        self.with_profile_site(
            "abi",
            "abi.dispatch.page.countdown",
            "dispatch page countdown",
            |emitter| emitter.emit_countdown_dispatch(entries),
        )
    }

    pub(super) fn emit_countdown_dispatch(
        &mut self,
        entries: &[DispatchEntry<'a>],
    ) -> Result<(), AbiCodegenError> {
        let minimum = entries
            .first()
            .map(|entry| self.dispatch_encoding.encode(entry.id()) as u8)
            .expect("every dispatch page contains at least one entry");
        let maximum = entries
            .last()
            .map(|entry| self.dispatch_encoding.encode(entry.id()) as u8)
            .expect("every dispatch page contains at least one entry");
        // Normalize the page's occupied low-byte range to zero. Values below
        // `minimum` wrap above the range and cannot alias a valid case.
        self.add_abi_field(AbiField::PcLow, 0_u8.wrapping_sub(minimum))?;
        self.set_abi_field(AbiField::Branch, 1)?;
        self.emit_countdown_level(0, maximum - minimum, entries)
    }

    pub(super) fn emit_countdown_level(
        &mut self,
        level: u8,
        maximum: u8,
        entries: &[DispatchEntry<'a>],
    ) -> Result<(), AbiCodegenError> {
        let counter = self.current_abi_offset(AbiField::PcLow)?;
        let flag = self.current_abi_offset(AbiField::Branch)?;
        self.emit_consuming_countdown(
            counter,
            maximum,
            level,
            &mut |e| {
                e.reject_countdown_remainder(counter, flag);
                Ok(())
            },
            &mut |e, level| {
                let entry = entries[usize::from(level)];
                e.with_profile_attributes(
                    "abi",
                    format!("abi.dispatch.case.{}", entry.id().get()),
                    format!("dispatch case {}", entry.id().get()),
                    entry.profile_attributes(e.program),
                    |e| e.emit_countdown_case(entry),
                )
            },
        )
    }

    pub(super) fn emit_countdown_case(
        &mut self,
        entry: DispatchEntry<'a>,
    ) -> Result<(), AbiCodegenError> {
        let branch = self.current_abi_offset(AbiField::Branch)?;
        let body = self.capture_consuming_case(branch, |e| e.emit_dispatch_entry_body(entry))?;
        self.emit_dispatch_entry_gate(entry.id(), body)?;
        self.move_to(0);
        Ok(())
    }

    /// Attribute only the one-shot gate brackets, so loop iterations measure
    /// actual BF dispatcher visits independently of the emitted body shape.
    pub(super) fn emit_dispatch_entry_gate(
        &mut self,
        id: ContinuationId,
        body: Vec<AnnotatedBfInstruction>,
    ) -> Result<(), AbiCodegenError> {
        self.with_profile_site(
            "abi",
            format!("abi.dispatch.enter.{}", id.get()),
            "dispatcher entry",
            |emitter| {
                emitter.emit_loop(body);
                Ok(())
            },
        )
    }

    pub(super) fn emit_dispatch_entry_body(
        &mut self,
        entry: DispatchEntry<'a>,
    ) -> Result<(), AbiCodegenError> {
        let previous = self.fixed_context;
        let result = self.emit_dispatch_entry_body_inner(entry);
        self.fixed_context = previous;
        result
    }

    pub(super) fn emit_dispatch_entry_body_inner(
        &mut self,
        entry: DispatchEntry<'a>,
    ) -> Result<(), AbiCodegenError> {
        match entry {
            DispatchEntry::Continuation(continuation) => {
                if let Some(a) = self
                    .wide_array
                    .and_then(|p| p.accessors.iter().find(|a| a.entry == continuation.id()))
                    .copied()
                {
                    return self.emit_wide_array(a);
                }
                if let Some(resume) = self
                    .array_portal
                    .and_then(|p| p.dedicated_resumes.get(&continuation.id()))
                    .copied()
                {
                    return self.emit_dedicated_array_resume(resume);
                }
                if let Some(accessor) = self
                    .array_portal
                    .and_then(|p| {
                        p.accessors
                            .iter()
                            .find(|a| a.entry == continuation.id() || a.resume == continuation.id())
                    })
                    .copied()
                {
                    return if accessor.entry == continuation.id() {
                        self.emit_array_portal_enter(accessor)
                    } else {
                        self.emit_array_portal_resume(accessor)
                    };
                }
                if let Some(resume) = self
                    .fixed
                    .and_then(|p| p.resumes.get(&continuation.id()))
                    .copied()
                {
                    return self.emit_static_resume(resume);
                }
                self.fixed_context = self
                    .fixed
                    .and_then(|p| p.contexts.get(&continuation.function()))
                    .copied();
                self.emit_function_entry(continuation)
            }
            DispatchEntry::StaticResume(resume) => self.emit_static_resume(resume),
            DispatchEntry::PortalAccessor(accessor) => {
                self.fixed_context = None;
                if self.config.bit_pc() {
                    return self.emit_bit_portal_accessor(accessor);
                }
                self.emit_aggregate_accessor(accessor)?;
                if accessor.frame_return {
                    self.emit_global_return_selector(accessor.kind)?;
                } else {
                    self.move_abi_field(AbiField::ReturnPcLow, AbiField::NextPcLow);
                    self.move_abi_field(AbiField::ReturnPcHigh, AbiField::NextPcHigh);
                }
                Ok(())
            }
            DispatchEntry::PortalResume(site) => {
                self.fixed_context = self
                    .fixed
                    .and_then(|p| p.contexts.get(&site.function))
                    .copied();
                self.emit_portal_resume(site)
            }
            DispatchEntry::GlobalPortalRouter(router) => {
                self.fixed_context = router
                    .fixed
                    .map(|f| self.fixed.unwrap().contexts[&f.function]);
                self.emit_global_portal_router(router)
            }
            DispatchEntry::FixedPortalReturn(router) => {
                let origin = router.fixed.unwrap();
                self.fixed_context = Some(self.fixed.unwrap().contexts[&origin.function]);
                self.emit_fixed_portal_return(router)
            }
        }
    }

    pub(super) fn emit_function_entry(
        &mut self,
        continuation: &'a Continuation,
    ) -> Result<(), AbiCodegenError> {
        if let Some(region) = self
            .regions
            .and_then(|plan| plan.regions.get(&continuation.id()))
        {
            self.emit_region(region, continuation.function())
        } else {
            self.emit_continuation_body(continuation)
        }
    }

    pub(super) fn emit_continuation_body(
        &mut self,
        continuation: &Continuation,
    ) -> Result<(), AbiCodegenError> {
        self.with_continuation_site(continuation, |emitter| {
            emitter.emit_continuation_body_inner(continuation)
        })
    }

    pub(super) fn emit_continuation_body_inner(
        &mut self,
        continuation: &Continuation,
    ) -> Result<(), AbiCodegenError> {
        self.branch_temporary_depth = 0;
        let previous = self.retained_value;
        let previous_outbox = self.retained_outbox.take();
        self.retained_outbox = self
            .retained_aggregates
            .resumes
            .get(&continuation.id())
            .map(|offsets| (continuation.function(), offsets.clone()));
        self.retained_value = self
            .retained_results
            .resumes
            .get(&continuation.id())
            .map(|&offset| (continuation.function(), offset));
        let result = (|| {
            self.emit_all(
                &continuation.body()[..self.return_body_length(continuation)],
                continuation.function(),
                Some(continuation.body_sources()),
            )?;
            self.with_source_span(continuation.terminator_source(), |emitter| {
                emitter.emit_terminator(continuation)
            })
        })();
        self.retained_value = previous;
        self.retained_outbox = previous_outbox;
        result
    }

    pub(super) fn clear_branch_on_nonzero(
        &mut self,
        condition: AbiField,
    ) -> Result<(), AbiCodegenError> {
        let condition = self.current_abi_offset(condition)?;
        self.move_to(condition);
        let body = self.capture(|emitter| {
            emitter.clear_current();
            emitter.clear_abi_field(AbiField::Branch)?;
            emitter.move_to(condition);
            Ok(())
        })?;
        self.emit_loop(body);
        self.move_to(0);
        Ok(())
    }
}
