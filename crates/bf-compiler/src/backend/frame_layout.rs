//! Physical layout of scalar activation frames for the continuation ABI.
//!
//! A frame is made from chunks containing one allocation flag followed by
//! `chunk_cells` data cells. Static aggregate fields can share resume padding
//! and scalar/result chunks. Dynamically indexed regions retain aligned portal
//! geometry so their selectors do not depend on scalar allocation.

use crate::cir::ir::{
    FrameAggregateDescriptor, FrameAggregateId, FrameArrayDescriptor, FrameArrayId, FrameSlot,
};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// The Brainfuck tape size guaranteed by the interpreter and ABI version 0.
pub const TAPE_CELLS: usize = 30_000;

/// Number of logical cells shared by frame contexts and array portals.
pub const PROTOCOL_CELLS: usize = 16;

/// Number of payload cells covered by one page portal.
pub const PAGE_CELLS: usize = 256;

/// Default number of data cells in a physical chunk.
pub const DEFAULT_CHUNK_CELLS: usize = 16;

/// Portal wire units stay independent of the selectable stack chunk width.
pub(crate) const GLOBAL_STORAGE_CHUNK_CELLS: usize = 16;

/// Version-0 chunk geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiConfig {
    chunk_cells: usize,
    check_frame_capacity: bool,
    uniform_frames: bool,
    bit_pc: bool,
    frontier: bool,
    array_portal: bool,
    array_portal_buffer_cells: usize,
    array_portal_root_cells: usize,
    wide_portal_header: bool,
    left_stack: bool,
    transient_route: bool,
}

impl AbiConfig {
    /// Creates a chunk geometry large enough for the 16-cell protocol.
    pub const fn new(chunk_cells: usize) -> Result<Self, FrameLayoutError> {
        match chunk_cells {
            cells if cells >= PROTOCOL_CELLS && cells < isize::MAX as usize => Ok(Self {
                chunk_cells,
                check_frame_capacity: true,
                uniform_frames: false,
                bit_pc: false,
                frontier: false,
                array_portal: false,
                array_portal_buffer_cells: 0,
                array_portal_root_cells: 0,
                wide_portal_header: false,
                left_stack: false,
                transient_route: false,
            }),
            _ => Err(FrameLayoutError::UnsupportedChunkCells { chunk_cells }),
        }
    }

    /// Global portal wire geometry is independent of stack allocation units.
    pub(crate) const fn global_storage(mut self) -> Self {
        self.chunk_cells = GLOBAL_STORAGE_CHUNK_CELLS;
        self.uniform_frames = false;
        self
    }

    pub(crate) const fn with_frame_capacity_check(mut self, enabled: bool) -> Self {
        self.check_frame_capacity = enabled;
        self
    }

    pub(crate) fn with_stack_chunk_cells(mut self, cells: usize) -> Result<Self, FrameLayoutError> {
        Self::new(cells)?;
        self.chunk_cells = cells;
        Ok(self)
    }

    pub(crate) const fn with_uniform_frames(mut self, enabled: bool) -> Self {
        self.uniform_frames = enabled;
        self
    }

    pub(crate) const fn uniform_frames(self) -> bool {
        self.uniform_frames
    }

    pub const fn chunk_cells(self) -> usize {
        self.chunk_cells
    }

    /// Physical width of `flag | data[D]`.
    pub const fn stride(self) -> usize {
        self.chunk_cells + 1
    }

    pub(crate) const fn with_left_stack(mut self, enabled: bool) -> Self {
        self.left_stack = enabled;
        self
    }

    pub(crate) const fn left_stack(self) -> bool {
        self.left_stack
    }

    pub(crate) const fn with_transient_route(mut self, enabled: bool) -> Self {
        self.transient_route = enabled;
        self
    }

    /// Direction in which a new activation/PC packet is allocated. Payload
    /// bytes within every chunk and local aggregate still increase normally.
    pub(crate) const fn stack_stride(self) -> isize {
        if self.left_stack {
            -(self.stride() as isize)
        } else {
            self.stride() as isize
        }
    }

    /// Chunks occupied by global array portal metadata. The experimental
    /// protocol reserves PC/index/header and any bounded bulk buffer on each
    /// global page, sharing its geometry with the global aggregate fallback.
    /// Global payload cells are contiguous after this chunked metadata;
    /// this does not change activation-owned payload or its allocation heads.
    /// Otherwise bit PCs stay on the stack.
    /// Local aggregate layouts select zero or one header separately.
    pub const fn portal_chunks(self) -> usize {
        if self.array_portal {
            self.array_header_chunks() + self.array_portal_buffer_cells.div_ceil(self.chunk_cells)
        } else {
            PROTOCOL_CELLS.div_ceil(self.chunk_cells)
        }
    }

    pub(crate) const fn array_header_chunks(self) -> usize {
        if self.wide_portal_header {
            0
        } else if self.left_stack {
            5
        } else {
            3
        }
    }

    /// Wide-only pools execute entirely inside their accessor. Their page
    /// headers need no dispatcher/resume-PC landing packets.
    pub(crate) const fn with_wide_portal_header(mut self, enabled: bool) -> Self {
        self.wide_portal_header = enabled;
        self
    }

    pub(crate) const fn wide_portal_bias(self) -> isize {
        if self.wide_portal_header {
            3 * self.global_storage().stride() as isize
        } else {
            0
        }
    }

    pub(crate) const fn with_array_portal(mut self, enabled: bool) -> Self {
        self.array_portal = enabled;
        self
    }

    pub(crate) const fn with_array_portal_buffer(mut self, cells: usize) -> Self {
        self.array_portal_buffer_cells = cells;
        self
    }

    pub(crate) const fn with_array_portal_root_buffer(mut self, cells: usize) -> Self {
        self.array_portal_root_cells = cells;
        self
    }

    pub(crate) const fn array_portal_root_chunks(self) -> usize {
        self.array_portal_root_cells.div_ceil(self.chunk_cells)
    }

    pub(crate) const fn array_portal(self) -> bool {
        self.array_portal
    }

    pub(crate) const fn with_bit_pc(mut self, enabled: bool) -> Self {
        self.bit_pc = enabled;
        self
    }

    pub(crate) const fn with_frontier(mut self, enabled: bool) -> Self {
        self.frontier = enabled && self.bit_pc;
        self
    }

    pub(crate) const fn frontier(self) -> bool {
        self.frontier
    }

    pub(crate) const fn bit_pc(self) -> bool {
        self.bit_pc
    }

    /// Portal/legacy context geometry; frontier function layouts omit it.
    pub(crate) const fn context_chunks(self) -> usize {
        if self.bit_pc { 1 } else { self.portal_chunks() }
    }

    /// Checked physical offset of a logical data cell from its region's first head.
    pub fn try_logical_offset_from_head(
        self,
        logical_cell: usize,
    ) -> Result<usize, FrameLayoutError> {
        (logical_cell / self.chunk_cells)
            .checked_mul(self.stride())
            .and_then(|offset| offset.checked_add(1))
            .and_then(|offset| offset.checked_add(logical_cell % self.chunk_cells))
            .ok_or(FrameLayoutError::SizeOverflow)
    }

    pub(crate) const fn logical_offset_from_head(self, logical_cell: usize) -> usize {
        (logical_cell / self.chunk_cells) * self.stride() + 1 + logical_cell % self.chunk_cells
    }
}

impl Default for AbiConfig {
    fn default() -> Self {
        Self {
            chunk_cells: DEFAULT_CHUNK_CELLS,
            check_frame_capacity: true,
            uniform_frames: false,
            bit_pc: false,
            frontier: false,
            array_portal: false,
            array_portal_buffer_cells: 0,
            array_portal_root_cells: 0,
            wide_portal_header: false,
            left_stack: false,
            transient_route: false,
        }
    }
}

/// A logical field in the common 16-cell context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AbiField {
    Value = 0,
    /// Byte-PC dispatch-loop guard. Bit contexts normally use their allocated
    /// chunk head instead, allowing this ordinary-context field to hold a local.
    Active = 1,
    PcLow = 2,
    PcHigh = 3,
    NextPcLow = 4,
    NextPcHigh = 5,
    /// Reserved zero in ordinary bit-PC function contexts; portal contexts
    /// use this field for conditions or the temporary pending selector.
    Condition = 6,
    Restore = 7,
    Branch = 8,
    /// Portal index in portal contexts. Function-local templates leave this
    /// field untouched; fixed global contexts use caller-specific return gates.
    Index = 9,
    ReturnPcLow = 10,
    ReturnPcHigh = 11,
    Scratch0 = 12,
    Scratch1 = 13,
    Scratch2 = 14,
    Scratch3 = 15,
}

impl AbiField {
    pub const ALL: [Self; PROTOCOL_CELLS] = [
        Self::Value,
        Self::Active,
        Self::PcLow,
        Self::PcHigh,
        Self::NextPcLow,
        Self::NextPcHigh,
        Self::Condition,
        Self::Restore,
        Self::Branch,
        Self::Index,
        Self::ReturnPcLow,
        Self::ReturnPcHigh,
        Self::Scratch0,
        Self::Scratch1,
        Self::Scratch2,
        Self::Scratch3,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Scratch belonging to an ordinary function, distinct from portal metadata.
/// Packet cells are borrowed only between dispatch consumption and PC writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FunctionScratchLayout {
    #[default]
    Fixed,
    PacketRestore,
    Packet,
}

impl FunctionScratchLayout {
    fn packet_cell(self, field: AbiField) -> Option<usize> {
        match (self, field) {
            (Self::PacketRestore | Self::Packet, AbiField::Restore) => Some(5),
            (Self::Packet, AbiField::PcLow) => Some(6),
            (Self::Packet, AbiField::Branch) => Some(7),
            _ => None,
        }
    }
}

/// Complete layout of one function activation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameLayout {
    config: AbiConfig,
    uniform: Option<UniformFrame>,
    function_scratch: FunctionScratchLayout,
    value_cells: usize,
    /// Logical data offsets when some scalar slots reserve comparison guards.
    scalar_offsets: Option<Vec<usize>>,
    /// Scalar slots stored after the live bits in the bottom resume chunk.
    resume_slots: BTreeMap<usize, usize>,
    /// Ordinary-function fields freed by borrowing the consumed PC for compare.
    context_slots: BTreeMap<usize, AbiField>,
    compare_slots: BTreeSet<usize>,
    reserved_value_cells: usize,
    outbox_cells: usize,
    /// Ordinary bit functions share scalar/aggregate transport, right aligned.
    return_buffer: Option<(usize, usize)>, // (physical cells, aggregate prefix)
    /// Right-aligned result lanes share the sole saved-resume chunk.
    resume_outbox: bool,
    portal_value: bool,
    route_cells: usize,
    value_chunks: usize,
    frame_aggregates: Vec<FrameAggregateLayout>,
    /// Static fields fill spare resume lanes, then share scalar/result chunks.
    packed_aggregates: BTreeMap<FrameAggregateId, PackedAggregateLayout>,
    aggregate_chunks: usize,
    outbox_chunks: usize,
    route_chunks: usize,
    context_chunks: usize,
    resume_chunks: usize,
    resume_bits: u8,
    frame_chunks: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameAggregateLayout {
    descriptor: FrameAggregateDescriptor,
    config: AbiConfig,
    portal_chunks: usize,
    base_chunk: usize,
    chunks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UniformFrame {
    data_base: usize,
    outbox_base: usize,
    aggregate_bases: BTreeMap<FrameAggregateId, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PackedAggregateLayout {
    resume_start: usize,
    resume_cells: usize,
    local_start: usize,
    truth_guards: bool,
}

#[derive(Clone, Copy, Default)]
enum BankTail {
    #[default]
    Private,
    ImmutableZero,
}

#[derive(Clone, Copy, Default)]
struct BankCursor {
    next: usize,
    tail: BankTail,
}

impl BankCursor {
    fn scalar(&mut self) -> Result<usize, FrameLayoutError> {
        let slot = self.next;
        self.next = slot.checked_add(1).ok_or(FrameLayoutError::SizeOverflow)?;
        self.tail = BankTail::Private;
        Ok(slot)
    }

    /// Only consecutive banks can share an immutable boundary zero.
    fn compare_bank(&mut self, data_cells: usize, share: bool) -> Result<usize, FrameLayoutError> {
        let reuse = share && matches!(self.tail, BankTail::ImmutableZero);
        let candidate = self.next - usize::from(reuse);
        let start = if candidate % data_cells + 4 <= data_cells {
            candidate
        } else {
            let within = self.next % data_cells;
            self.next
                .checked_add(if within + 4 > data_cells {
                    data_cells - within
                } else {
                    0
                })
                .ok_or(FrameLayoutError::SizeOverflow)?
        };
        self.next = start.checked_add(4).ok_or(FrameLayoutError::SizeOverflow)?;
        self.tail = BankTail::ImmutableZero;
        Ok(start + 1)
    }
}

impl FrameLayout {
    /// Lays out parameter, local, and temporary slots followed by outbox and
    /// context chunks. Passing zero outbox cells selects the scalar-only ABI.
    pub fn new(
        config: AbiConfig,
        value_cells: usize,
        outbox_cells: usize,
    ) -> Result<Self, FrameLayoutError> {
        Self::with_aggregates(config, value_cells, &[], outbox_cells)
    }

    /// Lay out scalar slots, aligned array regions, an aggregate outbox, and
    /// the common dispatch context in that order.
    pub fn with_arrays(
        config: AbiConfig,
        value_cells: usize,
        frame_arrays: &[FrameArrayDescriptor],
        outbox_cells: usize,
    ) -> Result<Self, FrameLayoutError> {
        for descriptor in frame_arrays {
            if !(1..=256).contains(&descriptor.cells()) {
                return Err(FrameLayoutError::InvalidArrayLength {
                    array: descriptor.id(),
                    cells: descriptor.cells(),
                });
            }
        }
        Self::with_aggregates(config, value_cells, frame_arrays, outbox_cells)
            .map_err(array_compat_error)
    }

    /// Lay out aligned Version-1 aggregate regions, scalar slots, an aggregate
    /// outbox, and the common dispatch context in that order.
    ///
    /// A zero-cell aggregate keeps its descriptor identity but consumes no
    /// portal or payload chunks.
    pub fn with_aggregates(
        config: AbiConfig,
        value_cells: usize,
        frame_aggregates: &[FrameAggregateDescriptor],
        outbox_cells: usize,
    ) -> Result<Self, FrameLayoutError> {
        Self::with_aggregates_and_route(config, value_cells, frame_aggregates, outbox_cells, 0)
    }

    pub(crate) fn with_aggregates_and_route(
        config: AbiConfig,
        value_cells: usize,
        frame_aggregates: &[FrameAggregateDescriptor],
        outbox_cells: usize,
        route_cells: usize,
    ) -> Result<Self, FrameLayoutError> {
        let value_chunks = checked_chunks(value_cells, config)?;
        let mut aggregate_chunks = 0usize;
        let mut aggregate_layouts = Vec::with_capacity(frame_aggregates.len());
        for descriptor in frame_aggregates {
            if aggregate_layouts
                .iter()
                .any(|layout: &FrameAggregateLayout| layout.descriptor.id() == descriptor.id())
            {
                return Err(FrameLayoutError::DuplicateFrameAggregate {
                    aggregate: descriptor.id(),
                });
            }
            // Experimental global portals use three metadata chunks, but
            // local arrays start as payload only. Legacy local users add their
            // one-header geometry after the private portal plan is known.
            let portal_chunks = if config.array_portal() {
                0
            } else {
                config.portal_chunks()
            };
            let chunks =
                aggregate_region_chunks_with_portals(descriptor.cells(), config, portal_chunks)?;
            let base_chunk = aggregate_chunks;
            aggregate_layouts.push(FrameAggregateLayout {
                descriptor: *descriptor,
                config,
                portal_chunks,
                base_chunk,
                chunks,
            });
            aggregate_chunks = aggregate_chunks
                .checked_add(chunks)
                .ok_or(FrameLayoutError::SizeOverflow)?;
        }
        let outbox_chunks = checked_chunks(outbox_cells, config)?;
        let route_chunks = if config.transient_route {
            0
        } else {
            checked_chunks(route_cells, config)?
        };
        let context_chunks = if config.frontier() {
            0
        } else {
            config.context_chunks()
        };
        let frame_chunks = value_chunks
            .checked_add(aggregate_chunks)
            .and_then(|chunks| chunks.checked_add(outbox_chunks))
            .and_then(|chunks| chunks.checked_add(route_chunks))
            .and_then(|chunks| chunks.checked_add(context_chunks))
            .and_then(|chunks| chunks.checked_add(usize::from(config.bit_pc())))
            .ok_or(FrameLayoutError::SizeOverflow)?;

        let layout = Self {
            config,
            uniform: None,
            function_scratch: FunctionScratchLayout::Fixed,
            value_cells,
            scalar_offsets: None,
            resume_slots: BTreeMap::new(),
            context_slots: BTreeMap::new(),
            compare_slots: BTreeSet::new(),
            reserved_value_cells: value_cells,
            outbox_cells,
            return_buffer: None,
            resume_outbox: false,
            portal_value: true,
            route_cells,
            value_chunks,
            frame_aggregates: aggregate_layouts,
            packed_aggregates: BTreeMap::new(),
            aggregate_chunks,
            outbox_chunks,
            route_chunks,
            context_chunks,
            resume_chunks: usize::from(config.bit_pc()),
            resume_bits: 16,
            frame_chunks,
        };

        // Even with an anchor at cell zero, the anchor chunk, root frame,
        // and first free frontier head must all be addressable.
        let minimum_tape_cells = layout.minimum_main_tape_cells(0)?;
        if config.check_frame_capacity && minimum_tape_cells > TAPE_CELLS {
            return Err(FrameLayoutError::FrameTooLarge {
                frame_chunks,
                minimum_tape_cells,
                tape_cells: TAPE_CELLS,
            });
        }

        debug_assert!(layout.regions_do_not_overlap());
        Ok(layout)
    }

    pub(crate) fn uniform_local_cells(&self) -> usize {
        self.reserved_value_cells
            + self
                .frame_aggregates
                .iter()
                .map(|a| a.descriptor.cells())
                .sum::<usize>()
    }

    pub(crate) fn uniform_aggregate_prefix(&self) -> usize {
        self.return_buffer.map_or(0, |(_, prefix)| prefix)
    }

    pub(crate) fn uniform_result_cells(&self) -> usize {
        self.return_buffer
            .map_or(self.outbox_cells, |(cells, _)| cells)
    }

    pub(crate) fn make_uniform(&mut self, config: AbiConfig, bits: u8, locals: usize) {
        let data_base = usize::from(bits) + 2;
        let mut cursor = data_base + self.reserved_value_cells;
        let mut aggregate_bases = BTreeMap::new();
        for a in &self.frame_aggregates {
            aggregate_bases.insert(a.descriptor.id(), cursor);
            cursor += a.descriptor.cells();
        }
        self.config = config;
        self.uniform = Some(UniformFrame {
            data_base,
            outbox_base: data_base + locals,
            aggregate_bases,
        });
        self.resume_slots.clear();
        self.context_slots.clear();
        self.resume_bits = bits;
        self.frame_chunks = 1;
        self.context_chunks = 1;
        self.resume_chunks = 1;
        self.route_chunks = 0;
    }

    /// Only cells actually owned by this function need clearing on return.
    pub(crate) fn uniform_cleanup_offsets(&self) -> BTreeSet<isize> {
        let mut offsets = BTreeSet::new();
        for slot in 0..self.value_cells {
            let value = self.frame_offset(FrameSlot::new(slot));
            offsets.insert(value);
            if self.compare_slots.contains(&slot) {
                offsets.extend(value - 1..=value + 2);
            }
        }
        for a in &self.frame_aggregates {
            let base = self.uniform.as_ref().unwrap().aggregate_bases[&a.descriptor.id()] as isize;
            offsets.extend(base..base + a.descriptor.cells() as isize);
        }
        let u = self.uniform.as_ref().unwrap();
        offsets
            .extend(u.outbox_base as isize..(u.outbox_base + self.uniform_result_cells()) as isize);
        offsets
    }

    /// Put result transport in scalar padding before allocating extra chunks.
    /// Index zero is nearest the route/context, independent of caller width.
    pub(crate) fn unify_return_buffer(
        &mut self,
        outbox_cells: usize,
        scalar: bool,
        outgoing: usize,
        aggregate_prefix: usize,
        portal_value: bool,
    ) -> Result<(), FrameLayoutError> {
        self.outbox_cells = outbox_cells;
        let cells = if self.outbox_cells == 0 {
            usize::from(scalar)
        } else {
            self.outbox_cells
                .checked_add(aggregate_prefix)
                .ok_or(FrameLayoutError::SizeOverflow)?
        };
        self.return_buffer = Some((cells.max(outgoing), aggregate_prefix));
        self.portal_value = portal_value;
        self.repack_result_chunks()
    }

    fn local_chunk_count(&self, values: usize) -> Result<usize, FrameLayoutError> {
        if let Some((cells, _)) = self.return_buffer {
            checked_chunks(
                values
                    .checked_add(cells)
                    .ok_or(FrameLayoutError::SizeOverflow)?,
                self.config,
            )
        } else {
            Ok(checked_chunks(values, self.config)? + self.outbox_chunks)
        }
    }

    fn repack_result_chunks(&mut self) -> Result<(), FrameLayoutError> {
        let chunks = self.local_chunk_count(self.reserved_value_cells)?;
        self.frame_chunks = self.frame_chunks - self.value_chunks - self.outbox_chunks + chunks;
        self.outbox_chunks = chunks - self.value_chunks;
        debug_assert!(self.regions_do_not_overlap());
        Ok(())
    }

    pub(crate) fn unified_returns(&self) -> bool {
        self.return_buffer.is_some()
    }

    /// Statically addressed local regions need only payload chunks. Regions
    /// accessed through the legacy resolver retain one header per page,
    /// independently of global geometry. Experimental scalar helpers instead
    /// borrow transient workspace outside the owner's activation.
    pub(crate) fn set_local_array_portals(
        &mut self,
        legacy: &BTreeSet<FrameAggregateId>,
    ) -> Result<(), FrameLayoutError> {
        let mut chunks = 0usize;
        for aggregate in &mut self.frame_aggregates {
            aggregate.config = self.config.with_array_portal(false);
            aggregate.portal_chunks = usize::from(legacy.contains(&aggregate.descriptor.id()));
            aggregate.base_chunk = chunks;
            aggregate.chunks = aggregate_region_chunks_with_portals(
                aggregate.descriptor.cells(),
                aggregate.config,
                aggregate.portal_chunks,
            )?;
            chunks = chunks
                .checked_add(aggregate.chunks)
                .ok_or(FrameLayoutError::SizeOverflow)?;
        }
        self.frame_chunks = self.frame_chunks - self.aggregate_chunks + chunks;
        self.aggregate_chunks = chunks;
        let minimum_tape_cells = self.minimum_main_tape_cells(0)?;
        if self.config.check_frame_capacity && minimum_tape_cells > TAPE_CELLS {
            return Err(FrameLayoutError::FrameTooLarge {
                frame_chunks: self.frame_chunks,
                minimum_tape_cells,
                tape_cells: TAPE_CELLS,
            });
        }
        debug_assert!(self.regions_do_not_overlap());
        Ok(())
    }

    /// The scalar result lane shares aggregate[0] unless CIR observes both.
    pub(crate) fn scalar_result_offset(&self) -> isize {
        if let Some(u) = &self.uniform {
            return u.outbox_base as isize;
        }
        if self.return_buffer.is_some() {
            self.return_lane_offset(0)
        } else {
            self.abi_offset(AbiField::Value)
        }
    }

    fn return_lane_offset(&self, index: usize) -> isize {
        if self.config.left_stack() {
            return ((self.route_chunks + index / self.config.chunk_cells() + 1)
                * self.config.stride()) as isize
                + (self.config.chunk_cells() - index % self.config.chunk_cells()) as isize;
        }
        -(self.route_chunks as isize * self.config.stride() as isize)
            - self.config.logical_offset_from_head(index) as isize
    }

    /// Reserve [zero, value, flag, zero] for selected comparison/truth operands.
    /// Frontier banks may share an adjacent immutable zero. Keep every bank
    /// within one data chunk so no allocation head is a guard.
    /// All other scalar slots retain one-cell storage. Callers use this only
    /// for BF emission; the default layout and CIR cost estimates stay compact.
    pub(crate) fn reserve_compare_slots(
        &mut self,
        slots: &BTreeSet<usize>,
    ) -> Result<(), FrameLayoutError> {
        if slots.is_empty() {
            return Ok(());
        }
        let mut offsets = Vec::with_capacity(self.value_cells);
        let mut cursor = BankCursor::default();
        for slot in 0..self.value_cells {
            offsets.push(if slots.contains(&slot) {
                cursor.compare_bank(self.config.chunk_cells(), self.config.frontier())?
            } else {
                cursor.scalar()?
            });
        }
        let next = cursor.next;
        let new_chunks = checked_chunks(next, self.config)?;
        let old_chunks = self.value_chunks + self.outbox_chunks;
        let local_chunks = self.local_chunk_count(next)?;
        self.frame_chunks = self.frame_chunks - old_chunks + local_chunks;
        self.value_chunks = new_chunks;
        self.outbox_chunks = local_chunks - new_chunks;
        self.reserved_value_cells = next;
        self.scalar_offsets = Some(offsets);
        self.compare_slots = slots.clone();
        let minimum_tape_cells = self.minimum_main_tape_cells(0)?;
        if self.config.check_frame_capacity && minimum_tape_cells > TAPE_CELLS {
            return Err(FrameLayoutError::FrameTooLarge {
                frame_chunks: self.frame_chunks,
                minimum_tape_cells,
                tape_cells: TAPE_CELLS,
            });
        }
        debug_assert!(self.regions_do_not_overlap());
        Ok(())
    }

    /// Ordinary functions execute at the free frontier. Only live resume bits
    /// and their following zero are reserved; remaining data lanes hold locals.
    pub(crate) fn pack_frontier_locals(&mut self, bits: u8) -> Result<(), FrameLayoutError> {
        assert!(self.config.frontier() && (1..=16).contains(&bits));
        self.resume_bits = bits;
        let chunks = checked_chunks(usize::from(bits) + 1, self.config)?;
        self.frame_chunks = self.frame_chunks - self.resume_chunks + chunks;
        self.resume_chunks = chunks;
        let padding = chunks * self.config.chunk_cells() - usize::from(bits) - 1;
        let mut slots = (0..self.value_cells)
            .rev()
            .filter(|slot| !self.compare_slots.contains(slot))
            .take(padding)
            .enumerate()
            .map(|(i, slot)| (slot, usize::from(bits) + 1 + i))
            .collect::<BTreeMap<_, _>>();
        // Preserve the existing scalar placement, then use remaining resume
        // padding for [zero,value,flag,zero] comparison banks, sharing only
        // immutable boundary zeros. No bank crosses an allocation head.
        let mut resume = BankCursor {
            next: usize::from(bits) + 1 + slots.len(),
            // The reserved PC zero is immutable until a scalar follows it.
            tail: if slots.is_empty() {
                BankTail::ImmutableZero
            } else {
                BankTail::Private
            },
        };
        let resume_end = chunks * self.config.chunk_cells();
        for &slot in self.compare_slots.iter().rev() {
            let mut trial = resume;
            let value = trial.compare_bank(self.config.chunk_cells(), true)?;
            if trial.next > resume_end {
                break;
            }
            slots.insert(slot, value);
            resume = trial;
        }
        let mut offsets = Vec::with_capacity(self.value_cells);
        let mut cursor = BankCursor::default();
        for slot in 0..self.value_cells {
            offsets.push(if slots.contains_key(&slot) {
                0
            } else if self.compare_slots.contains(&slot) {
                cursor.compare_bank(self.config.chunk_cells(), true)?
            } else {
                cursor.scalar()?
            });
        }
        let next = cursor.next;
        let old = self.value_chunks + self.outbox_chunks;
        let local_chunks = self.local_chunk_count(next)?;
        self.frame_chunks = self.frame_chunks - old + local_chunks;
        self.value_chunks = checked_chunks(next, self.config)?;
        self.outbox_chunks = local_chunks - self.value_chunks;
        self.reserved_value_cells = next;
        self.scalar_offsets = Some(offsets);
        self.resume_slots = slots;
        debug_assert!(self.context_slots.is_empty());
        debug_assert!(
            (0..self.value_cells)
                .all(|i| self.frame_offset(FrameSlot::new(i)) != self.resume_zero_offset())
        );
        debug_assert!(self.regions_do_not_overlap());
        Ok(())
    }

    /// Static fields need no portal geometry. Single-page local selectors also
    /// address each field statically in their countdown cases. Larger dynamic
    /// regions and wire buffers retain their aligned layout.
    pub(crate) fn pack_frame_aggregates(
        &mut self,
        dynamic: &BTreeSet<FrameAggregateId>,
        predicates: &BTreeSet<FrameAggregateId>,
        indexed_arrays: &BTreeSet<FrameAggregateId>,
    ) -> Result<(), FrameLayoutError> {
        debug_assert!(self.config.frontier() && self.uniform.is_none());
        debug_assert!(self.packed_aggregates.is_empty());
        let old_chunks = self.value_chunks + self.outbox_chunks + self.aggregate_chunks;
        let mut next = self.reserved_value_cells;
        let mut resume_next = self.resume_values_end();
        let resume_end = self.resume_chunks * self.config.chunk_cells();
        let config = self.config;
        let return_buffer = self.return_buffer;
        let outbox_chunks = self.outbox_chunks;
        let local_chunks_for = |values: usize| {
            if let Some((cells, _)) = return_buffer {
                checked_chunks(
                    values
                        .checked_add(cells)
                        .ok_or(FrameLayoutError::SizeOverflow)?,
                    config,
                )
            } else {
                Ok(checked_chunks(values, config)? + outbox_chunks)
            }
        };
        let mut aggregate_chunks = 0usize;
        for aggregate in &mut self.frame_aggregates {
            if aggregate.descriptor.cells() > 0
                && aggregate.portal_chunks == 0
                && (!dynamic.contains(&aggregate.descriptor.id())
                    || indexed_arrays.contains(&aggregate.descriptor.id()))
            {
                let cells = aggregate.descriptor.cells();
                let truth_guards = predicates.contains(&aggregate.descriptor.id())
                    && cells
                        .checked_mul(3)
                        .is_some_and(|n| n <= self.config.chunk_cells());
                let span = if truth_guards { cells * 3 } else { cells };
                let contiguous = truth_guards;
                debug_assert!(!contiguous || span <= self.config.chunk_cells());
                let align = |offset: usize| {
                    let within = offset % self.config.chunk_cells();
                    offset
                        + if within + span > self.config.chunk_cells() {
                            self.config.chunk_cells() - within
                        } else {
                            0
                        }
                };
                let resume_start = if contiguous {
                    align(resume_next)
                } else {
                    resume_next
                };
                let resume_cells = if contiguous {
                    if resume_start + span <= resume_end {
                        span
                    } else {
                        0
                    }
                } else {
                    span.min(resume_end - resume_start)
                };
                let local_start = if contiguous && resume_cells == 0 {
                    align(next)
                } else {
                    next
                };
                let proposed_next = local_start
                    .checked_add(span - resume_cells)
                    .ok_or(FrameLayoutError::SizeOverflow)?;
                let added_chunks = local_chunks_for(proposed_next)? - local_chunks_for(next)?;
                if added_chunks > aggregate.chunks
                    || (indexed_arrays.contains(&aggregate.descriptor.id())
                        && added_chunks == aggregate.chunks)
                {
                    // Do not trade a dedicated array chunk for just as many
                    // alignment/result chunks, or grow a predicate's storage.
                    aggregate.base_chunk = aggregate_chunks;
                    aggregate_chunks = aggregate_chunks
                        .checked_add(aggregate.chunks)
                        .ok_or(FrameLayoutError::SizeOverflow)?;
                    continue;
                }
                self.packed_aggregates.insert(
                    aggregate.descriptor.id(),
                    PackedAggregateLayout {
                        resume_start,
                        resume_cells,
                        local_start,
                        truth_guards,
                    },
                );
                if resume_cells > 0 {
                    resume_next = resume_start + resume_cells;
                }
                next = proposed_next;
                aggregate.chunks = 0;
            } else {
                aggregate.base_chunk = aggregate_chunks;
                aggregate_chunks = aggregate_chunks
                    .checked_add(aggregate.chunks)
                    .ok_or(FrameLayoutError::SizeOverflow)?;
            }
        }
        let local_chunks = self.local_chunk_count(next)?;
        self.value_chunks = checked_chunks(next, self.config)?;
        self.outbox_chunks = local_chunks - self.value_chunks;
        self.reserved_value_cells = next;
        self.aggregate_chunks = aggregate_chunks;
        self.frame_chunks = self.frame_chunks - old_chunks + local_chunks + aggregate_chunks;
        debug_assert!(self.regions_do_not_overlap());
        Ok(())
    }

    /// Result offsets stay caller-independent: in a one-chunk activation the
    /// nearest chunk is also the saved-resume chunk. Its high lanes may hold
    /// the existing right-aligned outbox if every local and guard fits below it.
    pub(crate) fn pack_resume_outbox(&mut self) {
        let Some((cells, _)) = self.return_buffer else {
            return;
        };
        if !self.config.frontier()
            || !self.config.left_stack()
            || self.uniform.is_some()
            || self.resume_chunks != 1
            || self.route_chunks != 0
            || self.aggregate_chunks != 0
            || self.reserved_value_cells != 0
            || self.outbox_chunks != 1
            || cells == 0
            || cells > self.config.chunk_cells()
        {
            return;
        }
        let used = std::iter::once(self.resume_values_end())
            .chain(
                self.packed_aggregates
                    .values()
                    .map(|a| a.resume_start + a.resume_cells),
            )
            .chain([usize::from(self.resume_bits) + 1])
            .max()
            .unwrap();
        if used > self.config.chunk_cells() - cells {
            return;
        }
        self.resume_outbox = true;
        self.outbox_chunks = 0;
        self.frame_chunks -= 1;
        debug_assert_eq!(self.frame_chunks, 1);
        debug_assert!(self.regions_do_not_overlap());
    }

    pub(crate) fn resume_zero_offset(&self) -> isize {
        if self.uniform.is_some() {
            return 1 + isize::from(self.resume_bits);
        }
        if self.config.left_stack() {
            return self.left_resume_data_offset(usize::from(self.resume_bits));
        }
        -(self.frame_chunks as isize * self.config.stride() as isize)
            + self
                .config
                .logical_offset_from_head(usize::from(self.resume_bits)) as isize
    }

    /// Legacy context ABI resume-padding ablation.
    pub(crate) fn pack_resume_locals(&mut self, bits: u8) -> Result<bool, FrameLayoutError> {
        self.pack_abi_locals(bits, false)
    }

    /// Pack unguarded locals only when it removes a scalar chunk. Live return
    /// bits and comparison banks remain disjoint. A 16-bit reservation selects
    /// context-only packing; smaller reservations also use resume padding.
    /// Apply after reserving comparison banks. Return cleanup clears all packed
    /// locals, and context initialization must preserve transported parameters.
    pub(crate) fn pack_abi_locals(
        &mut self,
        bits: u8,
        transient_compare: bool,
    ) -> Result<bool, FrameLayoutError> {
        if !self.config.bit_pc() {
            return Ok(false);
        }
        let context_fields = if transient_compare {
            &[
                AbiField::Scratch0,
                AbiField::Scratch1,
                AbiField::Scratch2,
                AbiField::Scratch3,
                AbiField::Index,
            ][..]
        } else {
            &[][..]
        };
        self.pack_abi_fields(bits, context_fields)
    }

    /// Pack retired ordinary fields while retaining the portal wire layout.
    /// Condition stays zero; temporary fields depend on function_scratch.
    /// Reuse Active only when the context head is the dispatch-loop guard.
    pub(crate) fn pack_bit_context_locals(
        &mut self,
        bits: u8,
        reuse_active: bool,
    ) -> Result<bool, FrameLayoutError> {
        let mut fields = vec![
            AbiField::Scratch0,
            AbiField::Scratch1,
            AbiField::Scratch2,
            AbiField::Scratch3,
            AbiField::Index,
            AbiField::NextPcLow,
            AbiField::NextPcHigh,
            AbiField::ReturnPcLow,
            AbiField::ReturnPcHigh,
            AbiField::PcHigh,
            AbiField::Active,
        ];
        if !reuse_active {
            fields.pop();
        }
        if self.unified_returns() && !self.portal_value {
            fields.push(AbiField::Value);
        }
        for field in [AbiField::Restore, AbiField::PcLow, AbiField::Branch] {
            if self.function_field_relocated(field) {
                fields.push(field);
            }
        }
        // Preserve the existing five-lane placement whenever it already
        // removes a chunk. Extra PC lanes should pay for another shrink,
        // rather than merely moving additional live locals into the header.
        for width in 5..=fields.len() {
            let mut candidate = self.clone();
            if candidate.pack_abi_fields(bits, &fields[..width])? {
                *self = candidate;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn pack_abi_fields(
        &mut self,
        bits: u8,
        context_fields: &[AbiField],
    ) -> Result<bool, FrameLayoutError> {
        if !self.config.bit_pc() {
            return Ok(false);
        }
        let padding = self.config.chunk_cells().saturating_sub(usize::from(bits));
        let candidates = (0..self.value_cells)
            .rev()
            .filter(|slot| !self.compare_slots.contains(slot))
            .take(padding + context_fields.len())
            .collect::<Vec<_>>();
        let context_slots = candidates
            .iter()
            .copied()
            .zip(context_fields.iter().copied())
            .collect::<BTreeMap<_, _>>();
        let slots = candidates
            .into_iter()
            .skip(context_fields.len())
            .enumerate()
            .map(|(index, slot)| (slot, usize::from(bits) + index))
            .collect::<BTreeMap<_, _>>();
        let mut offsets = Vec::with_capacity(self.value_cells);
        let mut next = 0usize;
        for slot in 0..self.value_cells {
            if slots.contains_key(&slot) || context_slots.contains_key(&slot) {
                offsets.push(0); // The resume/context map addresses this slot.
                continue;
            }
            if self.compare_slots.contains(&slot) {
                let within = next % self.config.chunk_cells();
                if within + 4 > self.config.chunk_cells() {
                    next += self.config.chunk_cells() - within;
                }
                offsets.push(next + 1);
                next += 4;
            } else {
                offsets.push(next);
                next += 1;
            }
        }
        let chunks = checked_chunks(next, self.config)?;
        let old_chunks = self.value_chunks + self.outbox_chunks;
        let local_chunks = self.local_chunk_count(next)?;
        if local_chunks >= old_chunks {
            return Ok(false);
        }
        self.frame_chunks -= old_chunks - local_chunks;
        self.value_chunks = chunks;
        self.outbox_chunks = local_chunks - chunks;
        self.reserved_value_cells = next;
        self.scalar_offsets = Some(offsets);
        self.resume_slots = slots;
        self.context_slots = context_slots;
        debug_assert!(self.regions_do_not_overlap());
        Ok(true)
    }

    pub(crate) const fn resume_chunks(&self) -> usize {
        self.resume_chunks
    }

    /// Prefer a returned scalar in the saved packet's spare tail. Exchange
    /// existing scalar homes only: no storage, guards or cleanup extent changes.
    pub(crate) fn prefer_resume_result(&mut self, slot: FrameSlot) {
        let slot = slot.index();
        if self.compare_slots.contains(&slot) || self.resume_slots.contains_key(&slot) {
            return;
        }
        let Some((&other, &data)) = self.resume_slots.iter().find(|(other, data)| {
            !self.compare_slots.contains(other) && **data < self.config.chunk_cells()
        }) else {
            return;
        };
        let offsets = self
            .scalar_offsets
            .as_mut()
            .expect("packed frontier scalars");
        offsets[other] = offsets[slot];
        offsets[slot] = 0;
        self.resume_slots.remove(&other);
        self.resume_slots.insert(slot, data);
        debug_assert!(self.regions_do_not_overlap());
    }

    pub(crate) fn resume_local_data(&self, data: usize) -> bool {
        self.resume_slots.iter().any(|(slot, &offset)| {
            if self.compare_slots.contains(slot) {
                (offset - 1..offset + 3).contains(&data)
            } else {
                offset == data
            }
        }) || (self.resume_outbox
            && (self.config.chunk_cells() - self.return_buffer.unwrap().0
                ..self.config.chunk_cells())
                .contains(&data))
            || self.packed_aggregates.values().any(|layout| {
                (layout.resume_start..layout.resume_start + layout.resume_cells).contains(&data)
            })
    }

    fn resume_values_end(&self) -> usize {
        self.resume_slots
            .iter()
            .map(|(slot, &offset)| {
                offset
                    + if self.compare_slots.contains(slot) {
                        3
                    } else {
                        1
                    }
            })
            .chain([usize::from(self.resume_bits) + 1])
            .max()
            .unwrap()
    }

    /// Only live storage needs return cleanup. Allocation starts zero, and
    /// scalar/result tail padding is never exposed as program or scratch data.
    /// Keep whole aligned aggregate regions: legacy selectors and internal
    /// accessor packets can use their payload padding as temporary markers.
    pub(crate) fn frontier_cleanup_offsets(
        &self,
    ) -> Result<Option<BTreeSet<isize>>, FrameLayoutError> {
        if !self.config.frontier() || self.uniform.is_some() || self.return_buffer.is_none() {
            return Ok(None);
        }
        let mut owned = BTreeSet::new();
        for data in 0..self.reserved_value_cells {
            owned.insert(self.local_data_offset(data)?);
        }
        for index in 0..self.return_buffer.unwrap().0 {
            owned.insert(self.return_lane_offset(index));
        }
        for data in 0..self.resume_chunks * self.config.chunk_cells() {
            if data < usize::from(self.resume_bits) || self.resume_local_data(data) {
                let offset = if self.config.left_stack() {
                    self.left_resume_data_offset(data)
                } else {
                    -(((self.frame_chunks - self.context_chunks) * self.config.stride()) as isize)
                        + self.config.try_logical_offset_from_head(data)? as isize
                };
                owned.insert(offset);
            }
        }
        if self.route_chunks > 0 {
            for index in 0..self.route_cells {
                owned.insert(self.route_offset(index)?);
            }
        }
        for aggregate in &self.frame_aggregates {
            if self
                .packed_aggregates
                .contains_key(&aggregate.descriptor.id())
                || aggregate.descriptor.cells() == 0
            {
                continue;
            }
            let base = self.aggregate_base_offset(aggregate.descriptor.id())?;
            for chunk in 0..aggregate.chunks {
                for data in 1..=self.config.chunk_cells() {
                    owned.insert(base + (chunk * self.config.stride() + data) as isize);
                }
            }
        }
        Ok(Some(owned))
    }

    pub(crate) fn context_local_field(&self, field: AbiField) -> bool {
        self.context_slots
            .values()
            .any(|&reserved| reserved == field)
    }

    /// For a small aggregate, use otherwise inaccessible payload padding.
    /// Each field i owns flag=i+n and zero=i+2n. All three lie in the
    /// first payload data chunk when 3*n <= D, with equal physical spacing.
    /// No allocation head, protocol field or neighboring aggregate is used.
    /// Activation cleanup and each test leave this padding zero.
    pub(crate) fn aggregate_truth_guards(
        &self,
        aggregate: FrameAggregateId,
        index: usize,
    ) -> Result<Option<(isize, isize)>, FrameLayoutError> {
        let layout = self.aggregate_layout(aggregate)?;
        if self.uniform.is_some()
            || self
                .packed_aggregates
                .get(&aggregate)
                .is_some_and(|a| !a.truth_guards)
        {
            return Ok(None);
        }
        let cells = layout.descriptor.cells();
        if cells == 0
            || cells
                .checked_mul(3)
                .is_none_or(|n| n > self.config.chunk_cells())
        {
            return Ok(None);
        }
        let source = self.aggregate_element_offset(aggregate, index)?;
        Ok(Some((source + cells as isize, source + 2 * cells as isize)))
    }

    pub const fn config(&self) -> AbiConfig {
        self.config
    }

    /// Existing comparison guards can also support a non-destructive truth
    /// test. Do not infer private scratch from padding or neighboring values.
    pub(crate) fn truth_guards(&self, slot: FrameSlot) -> Option<(isize, isize)> {
        self.compare_slots.contains(&slot.index()).then(|| {
            let value = self.frame_offset(slot);
            (value + 1, value + 2)
        })
    }

    pub const fn value_cells(&self) -> usize {
        self.value_cells
    }

    pub const fn outbox_cells(&self) -> usize {
        self.outbox_cells
    }

    pub const fn value_chunks(&self) -> usize {
        self.value_chunks
    }

    pub const fn outbox_chunks(&self) -> usize {
        self.outbox_chunks
    }

    #[cfg(test)]
    pub(crate) const fn route_chunks(&self) -> usize {
        self.route_chunks
    }

    pub(crate) const fn has_route_scratch(&self) -> bool {
        self.route_cells > 0
    }

    pub(crate) fn route_offset(&self, index: usize) -> Result<isize, FrameLayoutError> {
        if self.uniform.is_some() {
            return Self::route_lane_offset(self.config, 16, index);
        }
        Self::route_lane_offset(self.config, self.route_cells, index)
    }

    /// Route entries share an offset convention, but only users reserve them.
    /// Shared portal emitters cannot use main's layout: main may have no route.
    pub(crate) fn route_lane_offset(
        config: AbiConfig,
        route_cells: usize,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        if index >= route_cells {
            return Err(FrameLayoutError::SizeOverflow);
        }
        if config.uniform_frames() {
            return Ok(config.stack_stride() + 17 + index as isize);
        }
        if config.transient_route {
            // Pooled frontier paths need only the nine short-lived scratch
            // lanes. 1..7 remain available to ordinary instruction scratch;
            // 8..16 are drained before a call or dispatch PC is installed.
            debug_assert!(index >= 7, "persistent portal route needs its own storage");
            return Ok(index as isize + 1);
        }
        let route_chunks = checked_chunks(route_cells, config)?;
        if config.left_stack() {
            return Ok(
                ((route_chunks - index / config.chunk_cells()) * config.stride()) as isize
                    + 1
                    + (index % config.chunk_cells()) as isize,
            );
        }
        Ok(-(route_chunks as isize * config.stride() as isize)
            + config.try_logical_offset_from_head(index)? as isize)
    }

    pub const fn array_chunks(&self) -> usize {
        self.aggregate_chunks
    }

    /// Total chunks occupied by frame-owned aggregate regions.
    pub const fn aggregate_chunks(&self) -> usize {
        self.aggregate_chunks
    }

    pub const fn context_chunks(&self) -> usize {
        self.context_chunks
    }

    pub const fn frame_chunks(&self) -> usize {
        self.frame_chunks
    }

    /// Number of unused value cells before the outbox/context region.
    pub const fn value_padding_cells(&self) -> usize {
        (self.value_chunks * self.config.chunk_cells - self.reserved_value_cells).saturating_sub(
            match self.return_buffer {
                Some((cells, _)) => cells,
                None => 0,
            },
        )
    }

    /// Number of unused cells at the high end of the outbox allocation.
    pub const fn outbox_padding_cells(&self) -> usize {
        if self.resume_outbox {
            return 0;
        }
        if let Some((cells, _)) = self.return_buffer {
            (self.value_chunks + self.outbox_chunks) * self.config.chunk_cells
                - self.reserved_value_cells
                - cells
        } else {
            self.outbox_chunks * self.config.chunk_cells - self.outbox_cells
        }
    }

    /// Physical size from the frame-bottom head up to, but not including, the
    /// frontier head.
    pub const fn physical_cells(&self) -> usize {
        self.frame_chunks * self.config.stride()
    }

    /// Offset of a value slot from the body origin (frontier or legacy context).
    ///
    /// This convenience accessor is intended for already validated IR.
    pub fn frame_offset(&self, slot: FrameSlot) -> isize {
        self.try_frame_offset(slot)
            .expect("frame slot must belong to this frame layout")
    }

    /// Checked form of [`Self::frame_offset`].
    pub fn try_frame_offset(&self, slot: FrameSlot) -> Result<isize, FrameLayoutError> {
        let index = slot.index();
        if index >= self.value_cells {
            return Err(FrameLayoutError::FrameSlotOutOfBounds {
                slot: index,
                value_cells: self.value_cells,
            });
        }

        if let Some(u) = &self.uniform {
            let offset = self.scalar_offsets.as_ref().map_or(index, |xs| xs[index]);
            return Ok((u.data_base + offset) as isize);
        }
        if let Some(&data) = self.resume_slots.get(&index) {
            if self.config.left_stack() {
                return Ok(self.left_resume_data_offset(data));
            }
            let bottom =
                -(((self.frame_chunks - self.context_chunks) * self.config.stride()) as isize);
            return Ok(bottom + self.config.logical_offset_from_head(data) as isize);
        }
        if let Some(&field) = self.context_slots.get(&index) {
            return Ok(self.abi_offset(field));
        }

        let data_index = self
            .scalar_offsets
            .as_ref()
            .map_or(index, |offsets| offsets[index]);
        self.local_data_offset(data_index)
    }

    fn local_data_offset(&self, data_index: usize) -> Result<isize, FrameLayoutError> {
        if self.config.left_stack() {
            return Ok(((self.route_chunks + self.value_chunks + self.outbox_chunks
                - data_index / self.config.chunk_cells())
                * self.config.stride()) as isize
                + 1
                + (data_index % self.config.chunk_cells()) as isize);
        }
        let chunks_below_context = self.value_chunks + self.outbox_chunks + self.route_chunks;
        Ok(
            -(chunks_below_context as isize * self.config.stride() as isize)
                + self.config.try_logical_offset_from_head(data_index)? as isize,
        )
    }

    /// Offset of an aligned aggregate's base head from the dispatch-context base.
    pub fn aggregate_base_offset(
        &self,
        aggregate: FrameAggregateId,
    ) -> Result<isize, FrameLayoutError> {
        let layout = self.aggregate_layout(aggregate)?;
        if let Some(u) = &self.uniform {
            return Ok(u.aggregate_bases[&aggregate] as isize - 1);
        }
        if layout.descriptor.cells() == 0 {
            return Err(FrameLayoutError::ZeroSizedFrameAggregate { aggregate });
        }
        if let Some(layout) = self.packed_aggregates.get(&aggregate) {
            return Ok(self.packed_aggregate_element_offset(layout, 0)? - 1);
        }
        let chunks_below_context =
            self.value_chunks + self.aggregate_chunks + self.outbox_chunks + self.route_chunks;
        if self.config.left_stack() {
            return Ok(((self.route_chunks
                + self.value_chunks
                + self.outbox_chunks
                + 1
                + layout.base_chunk)
                * self.config.stride()) as isize);
        }
        Ok(-((chunks_below_context - layout.base_chunk) as isize * self.config.stride() as isize))
    }

    pub fn aggregate_chunk_count(
        &self,
        aggregate: FrameAggregateId,
    ) -> Result<usize, FrameLayoutError> {
        Ok(self.aggregate_layout(aggregate)?.chunks)
    }

    /// Offset of one aggregate payload cell from the dispatch-context base.
    pub fn aggregate_element_offset(
        &self,
        aggregate: FrameAggregateId,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        let layout = self.aggregate_layout(aggregate)?;
        if index >= layout.descriptor.cells() {
            return Err(FrameLayoutError::AggregateElementOutOfBounds {
                aggregate,
                index,
                cells: layout.descriptor.cells(),
            });
        }
        if let Some(u) = &self.uniform {
            return Ok((u.aggregate_bases[&aggregate] + index) as isize);
        }
        if let Some(layout) = self.packed_aggregates.get(&aggregate) {
            return self.packed_aggregate_element_offset(layout, index);
        }
        Ok(self.aggregate_base_offset(aggregate)?
            + aggregate_element_offset_with_portals(index, layout.config, layout.portal_chunks)?
                as isize)
    }

    /// Offset of a protocol field in an aligned aggregate portal.
    pub fn aggregate_portal_offset(
        &self,
        aggregate: FrameAggregateId,
        field: AbiField,
    ) -> Result<isize, FrameLayoutError> {
        Ok(self.aggregate_base_offset(aggregate)?
            + self.config.try_logical_offset_from_head(field.index())? as isize)
    }

    pub fn aggregate_base_offset_from_frontier(
        &self,
        aggregate: FrameAggregateId,
    ) -> Result<isize, FrameLayoutError> {
        Ok(self.context_offset_from_frontier() + self.aggregate_base_offset(aggregate)?)
    }

    pub fn aggregate_element_offset_from_frontier(
        &self,
        aggregate: FrameAggregateId,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        Ok(
            self.context_offset_from_frontier()
                + self.aggregate_element_offset(aggregate, index)?,
        )
    }

    fn aggregate_layout(
        &self,
        aggregate: FrameAggregateId,
    ) -> Result<&FrameAggregateLayout, FrameLayoutError> {
        self.frame_aggregates
            .iter()
            .find(|layout| layout.descriptor.id() == aggregate)
            .ok_or(FrameLayoutError::UnknownFrameAggregate { aggregate })
    }

    fn packed_aggregate_element_offset(
        &self,
        layout: &PackedAggregateLayout,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        if index < layout.resume_cells {
            let data = layout.resume_start + index;
            if self.config.left_stack() {
                return Ok(self.left_resume_data_offset(data));
            }
            let bottom =
                -(((self.frame_chunks - self.context_chunks) * self.config.stride()) as isize);
            return Ok(bottom + self.config.try_logical_offset_from_head(data)? as isize);
        }
        self.local_data_offset(layout.local_start + index - layout.resume_cells)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_base_offset`].
    pub fn array_base_offset(&self, array: FrameArrayId) -> Result<isize, FrameLayoutError> {
        self.aggregate_base_offset(array)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_chunk_count`].
    pub fn array_chunk_count(&self, array: FrameArrayId) -> Result<usize, FrameLayoutError> {
        self.aggregate_chunk_count(array)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_element_offset`].
    pub fn array_element_offset(
        &self,
        array: FrameArrayId,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        self.aggregate_element_offset(array, index)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_portal_offset`].
    pub fn array_portal_offset(
        &self,
        array: FrameArrayId,
        field: AbiField,
    ) -> Result<isize, FrameLayoutError> {
        self.aggregate_portal_offset(array, field)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for
    /// [`Self::aggregate_base_offset_from_frontier`].
    pub fn array_base_offset_from_frontier(
        &self,
        array: FrameArrayId,
    ) -> Result<isize, FrameLayoutError> {
        self.aggregate_base_offset_from_frontier(array)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for
    /// [`Self::aggregate_element_offset_from_frontier`].
    pub fn array_element_offset_from_frontier(
        &self,
        array: FrameArrayId,
        index: usize,
    ) -> Result<isize, FrameLayoutError> {
        self.aggregate_element_offset_from_frontier(array, index)
            .map_err(array_compat_error)
    }

    /// Offset of an outbox cell from the dispatch-context base head.
    /// Logical chunk zero is immediately below the optional route staging
    /// chunk and therefore remains stable for callers using the same layout.
    pub fn outbox_offset(&self, index: usize) -> Result<isize, FrameLayoutError> {
        if index >= self.outbox_cells {
            return Err(FrameLayoutError::OutboxCellOutOfBounds {
                cell: index,
                outbox_cells: self.outbox_cells,
            });
        }

        Ok(self.outbox_transport_offset(index))
    }

    /// Callee transport cannot depend on the caller's logical result width.
    pub(crate) fn outbox_transport_offset(&self, index: usize) -> isize {
        if let Some(u) = &self.uniform {
            let prefix = self.return_buffer.map_or(0, |(_, prefix)| prefix);
            return (u.outbox_base + prefix + index) as isize;
        }

        if let Some((_, prefix)) = self.return_buffer {
            return self.return_lane_offset(index + prefix);
        }
        let chunk = index / self.config.chunk_cells;
        let within = index % self.config.chunk_cells;
        if self.config.left_stack() {
            return ((self.route_chunks + chunk + 1) * self.config.stride()) as isize
                + 1
                + within as isize;
        }
        -((self.route_chunks + chunk + 1) as isize * self.config.stride() as isize)
            + 1
            + within as isize
    }

    /// Offset of an ABI field from the dispatch-context base head.
    pub const fn abi_offset(&self, field: AbiField) -> isize {
        self.config.logical_offset_from_head(field.index()) as isize
    }

    pub(crate) fn set_function_scratch(&mut self, scratch: FunctionScratchLayout) {
        debug_assert!(self.config.bit_pc() || scratch == FunctionScratchLayout::Fixed);
        self.function_scratch = scratch;
    }

    /// Portal fields retain abi_offset; only ordinary instructions use this.
    pub(crate) fn function_scratch_offset(&self, field: AbiField) -> isize {
        if self.uniform.is_some() {
            if field == AbiField::Value {
                return self.scalar_result_offset();
            }
            if field == AbiField::Active {
                return 0;
            }
            return self.config.stack_stride()
                + self
                    .function_scratch
                    .packet_cell(field)
                    .map_or(self.abi_offset(field), |cell| cell as isize);
        }

        self.function_scratch.packet_cell(field).map_or_else(
            || self.abi_offset(field),
            |cell| {
                (if self.config.frontier() {
                    cell
                } else {
                    self.config.stride() + cell
                }) as isize
            },
        )
    }

    pub(crate) fn function_field_relocated(&self, field: AbiField) -> bool {
        self.function_scratch.packet_cell(field).is_some()
    }

    /// Offset of the context base head from the current frontier head.
    pub const fn context_offset_from_frontier(&self) -> isize {
        -(self.context_chunks as isize * self.config.stack_stride())
    }

    /// Enumerate the saved-resume chunk first, then all other allocated heads.
    pub(crate) fn allocated_head_offset(&self, chunk: usize) -> isize {
        if self.uniform.is_some() {
            return 0;
        }

        if self.config.left_stack() {
            let head = if chunk < self.resume_chunks {
                self.frame_chunks - chunk
            } else {
                chunk - self.resume_chunks + 1
            };
            (head * self.config.stride()) as isize
        } else {
            -((self.frame_chunks - self.context_chunks) as isize - chunk as isize)
                * self.config.stride() as isize
        }
    }

    fn left_resume_data_offset(&self, data: usize) -> isize {
        ((self.frame_chunks - data / self.config.chunk_cells()) * self.config.stride()) as isize
            + 1
            + (data % self.config.chunk_cells()) as isize
    }

    /// Offset of a value slot from the current frontier head.
    pub fn frame_offset_from_frontier(&self, slot: FrameSlot) -> isize {
        self.context_offset_from_frontier() + self.frame_offset(slot)
    }

    /// Offset of an ABI field from the current frontier head.
    pub const fn abi_offset_from_frontier(&self, field: AbiField) -> isize {
        self.context_offset_from_frontier() + self.abi_offset(field)
    }

    /// Offset of an outbox cell from the current frontier head.
    pub fn outbox_offset_from_frontier(&self, index: usize) -> Result<isize, FrameLayoutError> {
        Ok(self.context_offset_from_frontier() + self.outbox_offset(index)?)
    }

    /// Minimum tape length needed when the anchor head is at `anchor_head`.
    /// This includes the anchor data, root frame, and frontier head.
    pub fn minimum_main_tape_cells(&self, anchor_head: usize) -> Result<usize, FrameLayoutError> {
        let chunks_after_anchor = self
            .frame_chunks
            .checked_add(if self.config.bit_pc() { 6 } else { 1 })
            .ok_or(FrameLayoutError::SizeOverflow)?;
        anchor_head
            .checked_add(
                chunks_after_anchor
                    .checked_mul(self.config.stride())
                    .ok_or(FrameLayoutError::SizeOverflow)?,
            )
            .and_then(|frontier| frontier.checked_add(1))
            .ok_or(FrameLayoutError::SizeOverflow)
    }

    /// Verifies that the static prefix, anchor, minimum main frame, and
    /// frontier head fit on the ABI's 30,000-cell tape.
    pub fn validate_main_capacity(&self, anchor_head: usize) -> Result<(), FrameLayoutError> {
        self.validate_main_capacity_in(anchor_head, TAPE_CELLS)
    }

    /// Capacity check with an explicit tape size, useful to callers and tests.
    pub fn validate_main_capacity_in(
        &self,
        anchor_head: usize,
        tape_cells: usize,
    ) -> Result<(), FrameLayoutError> {
        let required_cells = self.minimum_main_tape_cells(anchor_head)?;
        if required_cells > tape_cells {
            return Err(FrameLayoutError::MainFrameDoesNotFit {
                anchor_head,
                frame_chunks: self.frame_chunks,
                required_cells,
                tape_cells,
            });
        }
        Ok(())
    }

    fn regions_do_not_overlap(&self) -> bool {
        if let Some((cells, _)) = self.return_buffer {
            return self.reserved_value_cells + if self.resume_outbox { 0 } else { cells }
                <= (self.value_chunks + self.outbox_chunks) * self.config.chunk_cells
                && self.frame_chunks
                    == self.value_chunks
                        + self.aggregate_chunks
                        + self.outbox_chunks
                        + self.route_chunks
                        + self.context_chunks
                        + self.resume_chunks;
        }
        let context_start =
            (self.value_chunks + self.aggregate_chunks + self.outbox_chunks + self.route_chunks)
                * self.config.stride();
        let frame_end = self.frame_chunks * self.config.stride();
        context_start < frame_end
            && (self.value_chunks + self.aggregate_chunks) * self.config.stride() <= context_start
            && (self.outbox_chunks + self.route_chunks) * self.config.stride()
                <= context_start
                    - (self.value_chunks + self.aggregate_chunks) * self.config.stride()
    }
}

fn array_compat_error(error: FrameLayoutError) -> FrameLayoutError {
    match error {
        FrameLayoutError::DuplicateFrameAggregate { aggregate } => {
            FrameLayoutError::DuplicateFrameArray { array: aggregate }
        }
        FrameLayoutError::UnknownFrameAggregate { aggregate } => {
            FrameLayoutError::UnknownFrameArray { array: aggregate }
        }
        FrameLayoutError::AggregateElementOutOfBounds {
            aggregate,
            index,
            cells,
        } => FrameLayoutError::ArrayElementOutOfBounds {
            array: aggregate,
            index,
            cells,
        },
        other => other,
    }
}

fn checked_chunks(cells: usize, config: AbiConfig) -> Result<usize, FrameLayoutError> {
    cells
        .checked_add(config.chunk_cells() - 1)
        .map(|rounded| rounded / config.chunk_cells())
        .ok_or(FrameLayoutError::SizeOverflow)
}

/// Storage, rounded to stack-sized allocation units, for a global aggregate.
/// Experimental global pages have a chunked portal followed by up to 256
/// contiguous payload cells. Only the end of the whole region is rounded;
/// there are no allocation heads in its payload. Local aggregates use the
/// separate chunked geometry below, including legacy local fallback users.
pub(crate) fn aggregate_region_chunks(
    cells: usize,
    config: AbiConfig,
) -> Result<usize, FrameLayoutError> {
    if config.array_portal() {
        let pages = cells.div_ceil(PAGE_CELLS);
        return pages
            .checked_mul(config.portal_chunks())
            .and_then(|chunks| chunks.checked_mul(config.stride()))
            .and_then(|headers| headers.checked_add(cells))
            .and_then(|physical| physical.checked_add(config.stride() - 1))
            .map(|physical| physical / config.stride())
            .ok_or(FrameLayoutError::SizeOverflow);
    }
    aggregate_region_chunks_with_portals(cells, config, config.portal_chunks())
}

fn aggregate_region_chunks_with_portals(
    cells: usize,
    config: AbiConfig,
    portal_chunks: usize,
) -> Result<usize, FrameLayoutError> {
    if cells == 0 {
        return Ok(0);
    }
    // Each page restarts at a chunk head. For widths such as D24, padding
    // at the end of a 256-cell page cannot store the following page's data.
    let tail_chunks = checked_chunks(cells % PAGE_CELLS, config)?;
    let data_chunks = checked_chunks(PAGE_CELLS, config)?
        .checked_mul(cells / PAGE_CELLS)
        .and_then(|full| full.checked_add(tail_chunks))
        .ok_or(FrameLayoutError::SizeOverflow)?;
    let pages = cells
        .checked_add(PAGE_CELLS - 1)
        .map(|rounded| rounded / PAGE_CELLS)
        .ok_or(FrameLayoutError::SizeOverflow)?;
    pages
        .checked_mul(portal_chunks)
        .and_then(|portal_chunks| data_chunks.checked_add(portal_chunks))
        .ok_or(FrameLayoutError::SizeOverflow)
}

/// Physical offset of a global payload cell from its root portal head.
/// Frame aggregates always use `aggregate_element_offset_with_portals`.
pub(crate) fn aggregate_element_physical_offset(
    index: usize,
    config: AbiConfig,
) -> Result<usize, FrameLayoutError> {
    if config.array_portal() {
        return aggregate_page_portal_offset(index / PAGE_CELLS, config)?
            .checked_add(
                config
                    .portal_chunks()
                    .checked_mul(config.stride())
                    .ok_or(FrameLayoutError::SizeOverflow)?,
            )
            .and_then(|offset| offset.checked_add(index % PAGE_CELLS))
            .ok_or(FrameLayoutError::SizeOverflow);
    }
    aggregate_element_offset_with_portals(index, config, config.portal_chunks())
}

fn aggregate_element_offset_with_portals(
    index: usize,
    config: AbiConfig,
    portal_chunks: usize,
) -> Result<usize, FrameLayoutError> {
    let page = index / PAGE_CELLS;
    let within_page = index % PAGE_CELLS;
    let page_chunks = PAGE_CELLS
        .checked_add(config.chunk_cells() - 1)
        .map(|rounded| rounded / config.chunk_cells())
        .ok_or(FrameLayoutError::SizeOverflow)?;
    let page_span = page_chunks
        .checked_add(portal_chunks)
        .ok_or(FrameLayoutError::SizeOverflow)?;
    let chunk = page
        .checked_mul(page_span)
        .and_then(|offset| offset.checked_add(portal_chunks))
        .and_then(|offset| offset.checked_add(within_page / config.chunk_cells()))
        .ok_or(FrameLayoutError::SizeOverflow)?;
    chunk
        .checked_mul(config.stride())
        .and_then(|offset| offset.checked_add(1))
        .and_then(|offset| offset.checked_add(within_page % config.chunk_cells()))
        .ok_or(FrameLayoutError::SizeOverflow)
}

/// Physical offset of a page portal head from the aggregate's root portal
/// head. Page zero is the root portal itself.
pub(crate) fn aggregate_page_portal_offset(
    page: usize,
    config: AbiConfig,
) -> Result<usize, FrameLayoutError> {
    if config.array_portal() {
        return config
            .portal_chunks()
            .checked_mul(config.stride())
            .and_then(|headers| headers.checked_add(PAGE_CELLS))
            .and_then(|span| page.checked_mul(span))
            .ok_or(FrameLayoutError::SizeOverflow);
    }
    let page_chunks = PAGE_CELLS
        .checked_add(config.chunk_cells() - 1)
        .map(|rounded| rounded / config.chunk_cells())
        .ok_or(FrameLayoutError::SizeOverflow)?;
    let page_span = page_chunks
        .checked_add(config.portal_chunks())
        .ok_or(FrameLayoutError::SizeOverflow)?;
    page.checked_mul(page_span)
        .and_then(|chunk| chunk.checked_mul(config.stride()))
        .ok_or(FrameLayoutError::SizeOverflow)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameLayoutError {
    UnsupportedChunkCells {
        chunk_cells: usize,
    },
    SizeOverflow,
    InvalidArrayLength {
        array: FrameArrayId,
        cells: usize,
    },
    DuplicateFrameAggregate {
        aggregate: FrameAggregateId,
    },
    UnknownFrameAggregate {
        aggregate: FrameAggregateId,
    },
    ZeroSizedFrameAggregate {
        aggregate: FrameAggregateId,
    },
    AggregateElementOutOfBounds {
        aggregate: FrameAggregateId,
        index: usize,
        cells: usize,
    },
    DuplicateFrameArray {
        array: FrameArrayId,
    },
    UnknownFrameArray {
        array: FrameArrayId,
    },
    ArrayElementOutOfBounds {
        array: FrameArrayId,
        index: usize,
        cells: usize,
    },
    FrameTooLarge {
        frame_chunks: usize,
        minimum_tape_cells: usize,
        tape_cells: usize,
    },
    MainFrameDoesNotFit {
        anchor_head: usize,
        frame_chunks: usize,
        required_cells: usize,
        tape_cells: usize,
    },
    FrameSlotOutOfBounds {
        slot: usize,
        value_cells: usize,
    },
    OutboxCellOutOfBounds {
        cell: usize,
        outbox_cells: usize,
    },
}

impl fmt::Display for FrameLayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedChunkCells { chunk_cells } => {
                write!(
                    f,
                    "ABI chunk size must be at least 16 data cells and fit the host address space, got {chunk_cells}"
                )
            }
            Self::SizeOverflow => write!(f, "frame layout size exceeds the host address space"),
            Self::InvalidArrayLength { array, cells } => write!(
                f,
                "frame array {} must contain between 1 and 256 cells, got {cells}",
                array.index()
            ),
            Self::DuplicateFrameAggregate { aggregate } => write!(
                f,
                "frame aggregate {} occurs more than once",
                aggregate.index()
            ),
            Self::UnknownFrameAggregate { aggregate } => {
                write!(f, "frame aggregate {} does not exist", aggregate.index())
            }
            Self::ZeroSizedFrameAggregate { aggregate } => write!(
                f,
                "zero-sized frame aggregate {} has no physical base or portal",
                aggregate.index()
            ),
            Self::AggregateElementOutOfBounds {
                aggregate,
                index,
                cells,
            } => write!(
                f,
                "element {index} is outside frame aggregate {} with {cells} cells",
                aggregate.index()
            ),
            Self::DuplicateFrameArray { array } => {
                write!(f, "frame array {} occurs more than once", array.index())
            }
            Self::UnknownFrameArray { array } => {
                write!(f, "frame array {} does not exist", array.index())
            }
            Self::ArrayElementOutOfBounds {
                array,
                index,
                cells,
            } => write!(
                f,
                "element {index} is outside frame array {} with {cells} cells",
                array.index()
            ),
            Self::FrameTooLarge {
                frame_chunks,
                minimum_tape_cells,
                tape_cells,
            } => write!(
                f,
                "a {frame_chunks}-chunk frame requires at least {minimum_tape_cells} cells, but the ABI tape has {tape_cells}"
            ),
            Self::MainFrameDoesNotFit {
                anchor_head,
                frame_chunks,
                required_cells,
                tape_cells,
            } => write!(
                f,
                "main frame ({frame_chunks} chunks) after anchor cell {anchor_head} requires {required_cells} tape cells, but only {tape_cells} are available"
            ),
            Self::FrameSlotOutOfBounds { slot, value_cells } => write!(
                f,
                "frame slot {slot} is outside a layout with {value_cells} value cells"
            ),
            Self::OutboxCellOutOfBounds { cell, outbox_cells } => write!(
                f,
                "outbox cell {cell} is outside a layout with {outbox_cells} cells"
            ),
        }
    }
}

impl Error for FrameLayoutError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_comparison_banks_share_only_their_immutable_zero() {
        let config = AbiConfig::default().with_bit_pc(true).with_frontier(true);
        let mut frame = FrameLayout::new(config, 5, 0).unwrap();
        frame.reserve_compare_slots(&(0..5).collect()).unwrap();
        assert_eq!(frame.reserved_value_cells, 16);
        assert_eq!(frame.value_chunks(), 1);
        for slot in 0..4 {
            assert_eq!(
                frame.frame_offset(FrameSlot::new(slot)) + 2,
                frame.frame_offset(FrameSlot::new(slot + 1)) - 1
            );
        }
        // A data/flag cell never substitutes for a zero, and an allocation
        // head breaks sharing even when banks are adjacent logically.
        let mut cursor = BankCursor::default();
        let first = cursor.compare_bank(16, true).unwrap();
        assert_eq!(first, 1);
        cursor.scalar().unwrap();
        let separated = cursor.compare_bank(16, true).unwrap();
        assert_eq!(separated, 6);
        cursor.next = 16;
        let across_head = cursor.compare_bank(16, true).unwrap();
        assert_eq!(across_head, 17);
    }

    #[test]
    fn packed_static_fields_share_scalar_chunks_without_borrowing_portal_storage() {
        let first = FrameAggregateId::new(0);
        let second = FrameAggregateId::new(1);
        let dynamic = FrameAggregateId::new(2);
        for data in [16, 24, 32, 64, 128] {
            for bits in [1, 13, 16] {
                let config = AbiConfig::new(data)
                    .unwrap()
                    .with_bit_pc(true)
                    .with_frontier(true)
                    .with_left_stack(true);
                let mut frame = FrameLayout::with_aggregates_and_route(
                    config,
                    11,
                    &[
                        FrameAggregateDescriptor::new(first, 3),
                        FrameAggregateDescriptor::new(second, 33),
                        FrameAggregateDescriptor::new(dynamic, 259),
                    ],
                    8,
                    16,
                )
                .unwrap();
                frame
                    .set_local_array_portals(&BTreeSet::from([dynamic]))
                    .unwrap();
                frame.unify_return_buffer(8, true, 0, 0, false).unwrap();
                frame
                    .reserve_compare_slots(&BTreeSet::from([0, 3]))
                    .unwrap();
                frame.pack_frontier_locals(bits).unwrap();
                let before = frame.frame_chunks();
                let dynamic_chunks = frame.aggregate_chunk_count(dynamic).unwrap();
                frame
                    .pack_frame_aggregates(
                        &BTreeSet::from([dynamic]),
                        &BTreeSet::new(),
                        &BTreeSet::new(),
                    )
                    .unwrap();
                assert!(frame.frame_chunks() <= before);
                assert_eq!(frame.aggregate_chunk_count(dynamic), Ok(dynamic_chunks));
                let mut occupied = BTreeSet::new();
                for i in 0..11 {
                    assert!(occupied.insert(frame.frame_offset(FrameSlot::new(i))));
                }
                for id in [first, second, dynamic] {
                    for i in 0..frame.aggregate_layout(id).unwrap().descriptor.cells() {
                        let offset = frame.aggregate_element_offset(id, i).unwrap();
                        assert!(
                            occupied.insert(offset),
                            "D={data} bits={bits} aggregate={} index={i} offset={offset}",
                            id.index()
                        );
                    }
                }
                for i in 0..8 {
                    assert!(occupied.insert(frame.outbox_offset(i).unwrap()));
                }
                for slot in [0, 3] {
                    let (flag, zero) = frame.truth_guards(FrameSlot::new(slot)).unwrap();
                    assert!(occupied.insert(flag));
                    assert!(occupied.insert(zero));
                }
                let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
                for offset in occupied {
                    assert!(cleanup.contains(&offset));
                    assert_ne!(offset.rem_euclid(config.stride() as isize), 0);
                    assert_ne!(offset, frame.resume_zero_offset());
                    assert!(
                        offset > 0 && offset <= frame.physical_cells() as isize + data as isize
                    );
                    for bit in 0..usize::from(bits) {
                        assert_ne!(offset, frame.left_resume_data_offset(bit));
                    }
                }
                assert_eq!(frame.aggregate_truth_guards(first, 0), Ok(None));
            }
        }
    }

    #[test]
    fn transient_route_borrows_only_the_consumed_packets_upper_nine_cells() {
        for data in [16, 32, 64, 128] {
            let config = AbiConfig::new(data)
                .unwrap()
                .with_bit_pc(true)
                .with_frontier(true)
                .with_left_stack(true);
            let ordinary = FrameLayout::with_aggregates_and_route(config, 4, &[], 3, 16).unwrap();
            let mut transient = FrameLayout::with_aggregates_and_route(
                config.with_transient_route(true),
                4,
                &[],
                3,
                16,
            )
            .unwrap();
            transient.set_function_scratch(FunctionScratchLayout::Packet);
            assert_eq!(transient.frame_chunks() + 1, ordinary.frame_chunks());
            assert_eq!(transient.route_chunks(), 0);
            assert!(transient.has_route_scratch());
            for index in 7..16 {
                assert_eq!(transient.route_offset(index), Ok(index as isize + 1));
                for field in [AbiField::Restore, AbiField::PcLow, AbiField::Branch] {
                    assert_ne!(
                        transient.route_offset(index).unwrap(),
                        transient.function_scratch_offset(field)
                    );
                }
            }
        }
    }

    #[test]
    fn frontier_cleanup_omits_unexposed_result_tail_padding() {
        let config = AbiConfig::new(64)
            .unwrap()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_left_stack(true);
        let mut frame = FrameLayout::new(config, 1, 1).unwrap();
        frame.unify_return_buffer(1, true, 0, 0, false).unwrap();
        frame.pack_frontier_locals(13).unwrap();
        let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
        assert!(cleanup.contains(&frame.frame_offset(FrameSlot::new(0))));
        let result = frame.outbox_offset(0).unwrap();
        assert!(cleanup.contains(&result));
        assert!(!cleanup.contains(&(result + 1)));
        assert!(!cleanup.contains(&frame.resume_zero_offset()));
    }

    #[test]
    fn resume_outbox_keeps_result_offsets_and_clears_each_shared_lane() {
        for data in [16, 24, 32, 64, 128] {
            for bits in [1, 8, 13, 16] {
                for values in [0, 1, 3, 9, 16] {
                    for result in [1, 3, 8, 16, 33] {
                        for prefix in [0, 1] {
                            let config = AbiConfig::new(data)
                                .unwrap()
                                .with_bit_pc(true)
                                .with_frontier(true)
                                .with_left_stack(true);
                            let mut frame = FrameLayout::new(config, values, result).unwrap();
                            frame
                                .unify_return_buffer(result, true, 0, prefix, false)
                                .unwrap();
                            frame.pack_frontier_locals(bits).unwrap();
                            frame
                                .pack_frame_aggregates(
                                    &BTreeSet::new(),
                                    &BTreeSet::new(),
                                    &BTreeSet::new(),
                                )
                                .unwrap();
                            let chunks = frame.frame_chunks();
                            let results = (0..result)
                                .map(|i| frame.outbox_offset(i).unwrap())
                                .collect::<BTreeSet<_>>();
                            frame.pack_resume_outbox();
                            let fits = usize::from(bits) + 1 + values + result + prefix <= data;
                            assert_eq!(frame.resume_outbox, fits);
                            assert_eq!(frame.frame_chunks(), chunks - usize::from(fits));
                            assert_eq!(
                                (0..result)
                                    .map(|i| frame.outbox_offset(i).unwrap())
                                    .collect::<BTreeSet<_>>(),
                                results
                            );
                            if fits {
                                assert_eq!(frame.frame_chunks(), 1);
                                assert_eq!(frame.outbox_padding_cells(), 0);
                                let locals = (0..values)
                                    .map(|i| frame.frame_offset(FrameSlot::new(i)))
                                    .collect::<BTreeSet<_>>();
                                assert!(locals.is_disjoint(&results));
                                let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
                                for offset in locals.union(&results) {
                                    assert!(cleanup.contains(offset));
                                    assert!(
                                        (data as isize + 1..2 * (data as isize + 1))
                                            .contains(offset)
                                    );
                                    assert_ne!(*offset, frame.resume_zero_offset());
                                    for bit in 0..usize::from(bits) {
                                        assert_ne!(*offset, frame.left_resume_data_offset(bit));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn comparison_banks_can_share_resume_with_fields_and_outbox() {
        let aggregate = FrameAggregateId::new(0);
        for data in [32, 64, 128] {
            let config = AbiConfig::new(data)
                .unwrap()
                .with_bit_pc(true)
                .with_frontier(true)
                .with_left_stack(true);
            let mut frame = FrameLayout::with_aggregates_and_route(
                config,
                3,
                &[FrameAggregateDescriptor::new(aggregate, 3)],
                3,
                0,
            )
            .unwrap();
            frame.set_local_array_portals(&BTreeSet::new()).unwrap();
            frame.unify_return_buffer(3, true, 0, 0, false).unwrap();
            frame
                .reserve_compare_slots(&BTreeSet::from([0, 1]))
                .unwrap();
            frame.pack_frontier_locals(13).unwrap();
            frame
                .pack_frame_aggregates(&BTreeSet::new(), &BTreeSet::new(), &BTreeSet::new())
                .unwrap();
            frame.pack_resume_outbox();
            assert_eq!(frame.frame_chunks(), 1);
            let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
            let mut occupied = BTreeSet::new();
            for bit in 0..13 {
                occupied.insert(frame.left_resume_data_offset(bit));
            }
            assert!(occupied.insert(frame.resume_zero_offset()));
            let mut zeros = BTreeSet::from([frame.resume_zero_offset()]);
            for i in 0..3 {
                let offset = frame.frame_offset(FrameSlot::new(i));
                assert!(occupied.insert(offset));
                assert!(cleanup.contains(&offset));
                if i < 2 {
                    assert!(frame.resume_slots.contains_key(&i));
                    assert!(occupied.insert(offset + 1)); // Mutable flags never alias.
                    assert!(cleanup.contains(&(offset + 1)));
                    assert_ne!((offset + 1).rem_euclid(config.stride() as isize), 0);
                    for delta in [-1, 2] {
                        let zero = offset + delta;
                        assert!(occupied.insert(zero) || zeros.contains(&zero));
                        zeros.insert(zero);
                        assert!(cleanup.contains(&(offset + delta)));
                        assert_ne!((offset + delta).rem_euclid(config.stride() as isize), 0);
                    }
                }
            }
            for i in 0..3 {
                for offset in [
                    frame.aggregate_element_offset(aggregate, i).unwrap(),
                    frame.outbox_offset(i).unwrap(),
                ] {
                    assert!(occupied.insert(offset));
                    assert!(cleanup.contains(&offset));
                }
            }
        }
    }

    #[test]
    fn single_page_arrays_pack_without_using_a_real_allocation_head() {
        let aggregate = FrameAggregateId::new(0);
        for data in [16, 24, 32, 64, 128] {
            for cells in [3, 7, 16, 33, 123, 255, 256] {
                let config = AbiConfig::new(data)
                    .unwrap()
                    .with_bit_pc(true)
                    .with_frontier(true)
                    .with_left_stack(true)
                    .with_array_portal(true);
                let mut frame = FrameLayout::with_aggregates_and_route(
                    config,
                    4,
                    &[FrameAggregateDescriptor::new(aggregate, cells)],
                    1,
                    0,
                )
                .unwrap();
                frame.set_local_array_portals(&BTreeSet::new()).unwrap();
                frame.unify_return_buffer(1, true, 0, 0, false).unwrap();
                frame.pack_frontier_locals(13).unwrap();
                let before = frame.frame_chunks();
                frame
                    .pack_frame_aggregates(
                        &BTreeSet::from([aggregate]),
                        &BTreeSet::new(),
                        &BTreeSet::from([aggregate]),
                    )
                    .unwrap();
                frame.pack_resume_outbox();
                assert!(frame.frame_chunks() <= before);
                assert!(frame.aggregate_chunk_count(aggregate).unwrap() <= cells.div_ceil(data));
                let first = frame.aggregate_element_offset(aggregate, 0).unwrap();
                let mut occupied = (0..4)
                    .map(|i| frame.frame_offset(FrameSlot::new(i)))
                    .chain([frame.outbox_offset(0).unwrap()])
                    .collect::<BTreeSet<_>>();
                let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
                for i in 0..cells {
                    let offset = frame.aggregate_element_offset(aggregate, i).unwrap();
                    assert!(occupied.insert(offset));
                    assert!(cleanup.contains(&offset));
                    assert_ne!(offset.rem_euclid(config.stride() as isize), 0);
                    assert_ne!(offset, frame.resume_zero_offset());
                }
                assert_eq!(frame.aggregate_base_offset(aggregate), Ok(first - 1));
            }
        }
    }

    #[test]
    fn packed_predicates_own_contiguous_guards_in_resume_or_local_data() {
        let aggregate = FrameAggregateId::new(0);
        for data in [16, 24, 64, 128] {
            for scalars in [0, 3, 11, 33] {
                let config = AbiConfig::new(data)
                    .unwrap()
                    .with_bit_pc(true)
                    .with_frontier(true)
                    .with_left_stack(true);
                let mut frame = FrameLayout::with_aggregates_and_route(
                    config,
                    scalars,
                    &[FrameAggregateDescriptor::new(aggregate, 3)],
                    3,
                    0,
                )
                .unwrap();
                frame.set_local_array_portals(&BTreeSet::new()).unwrap();
                frame.unify_return_buffer(3, true, 0, 0, false).unwrap();
                frame.pack_frontier_locals(13).unwrap();
                frame
                    .pack_frame_aggregates(
                        &BTreeSet::new(),
                        &BTreeSet::from([aggregate]),
                        &BTreeSet::new(),
                    )
                    .unwrap();
                let cleanup = frame.frontier_cleanup_offsets().unwrap().unwrap();
                let mut occupied = (0..scalars)
                    .map(|i| frame.frame_offset(FrameSlot::new(i)))
                    .chain((0..3).map(|i| frame.outbox_offset(i).unwrap()))
                    .collect::<BTreeSet<_>>();
                for i in 0..3 {
                    let source = frame.aggregate_element_offset(aggregate, i).unwrap();
                    let (flag, zero) = frame.aggregate_truth_guards(aggregate, i).unwrap().unwrap();
                    assert_eq!((flag - source, zero - flag), (3, 3));
                    for offset in [source, flag, zero] {
                        assert!(occupied.insert(offset));
                        assert!(cleanup.contains(&offset));
                        assert_ne!(offset.rem_euclid(config.stride() as isize), 0);
                        assert_ne!(offset, frame.resume_zero_offset());
                    }
                }
            }
        }
    }

    #[test]
    fn left_frontier_values_results_and_sixteen_bit_resume_are_disjoint() {
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_left_stack(true);
        for bits in 1..=16 {
            for values in [0, 1, 8, 15, 16, 17, 31, 33, 64] {
                for result in [0, 1, 3, 16, 17, 33] {
                    let mut frame = FrameLayout::new(config, values, result).unwrap();
                    frame
                        .unify_return_buffer(result, result > 0, 0, 0, false)
                        .unwrap();
                    frame.pack_frontier_locals(bits).unwrap();
                    let locals = (0..values)
                        .map(|i| frame.frame_offset(FrameSlot::new(i)))
                        .collect::<BTreeSet<_>>();
                    let returns = (0..result)
                        .map(|i| frame.outbox_offset(i).unwrap())
                        .collect::<BTreeSet<_>>();
                    assert_eq!(locals.len(), values);
                    assert_eq!(returns.len(), result);
                    assert!(locals.is_disjoint(&returns));
                    let pc = (1..=isize::from(bits))
                        .map(|i| frame.allocated_head_offset(0) + i)
                        .collect::<BTreeSet<_>>();
                    assert!(locals.is_disjoint(&pc) && returns.is_disjoint(&pc));
                    assert!(!locals.contains(&frame.resume_zero_offset()));
                    assert!(!returns.contains(&frame.resume_zero_offset()));
                    let heads = (0..frame.frame_chunks())
                        .map(|i| frame.allocated_head_offset(i))
                        .collect::<BTreeSet<_>>();
                    assert_eq!(
                        heads,
                        (1..=frame.frame_chunks())
                            .map(|i| (i * config.stride()) as isize)
                            .collect()
                    );
                }
            }
        }
    }

    #[test]
    fn left_return_transport_does_not_depend_on_caller_local_count() {
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_left_stack(true);
        let make = |values| {
            let mut frame = FrameLayout::new(config, values, 33).unwrap();
            frame.unify_return_buffer(33, true, 0, 0, false).unwrap();
            frame.pack_frontier_locals(13).unwrap();
            frame
        };
        let small = make(1);
        let large = make(65);
        for index in 0..33 {
            assert_eq!(
                small.outbox_offset(index).unwrap(),
                large.outbox_offset(index).unwrap()
            );
        }
    }

    #[test]
    fn array_portal_workspace_is_not_reserved_in_local_activations() {
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_array_portal(true);
        let plain = FrameAggregateId::new(0);
        let dynamic = FrameAggregateId::new(1);
        let legacy = FrameAggregateId::new(2);
        let descriptors = [
            FrameAggregateDescriptor::new(plain, 3),
            FrameAggregateDescriptor::new(dynamic, 257),
            FrameAggregateDescriptor::new(legacy, 257),
        ];
        let mut frame = FrameLayout::with_aggregates(config, 8, &descriptors, 0).unwrap();
        let before = frame.frame_chunks();
        frame
            .set_local_array_portals(&BTreeSet::from([legacy]))
            .unwrap();
        assert_eq!(frame.frame_chunks(), before + 2);
        assert_eq!(frame.aggregate_chunk_count(plain), Ok(1));
        assert_eq!(frame.aggregate_chunk_count(dynamic), Ok(17));
        assert_eq!(frame.aggregate_chunk_count(legacy), Ok(19));
        for (aggregate, portals) in [(plain, 0), (dynamic, 0), (legacy, 1)] {
            let base = frame.aggregate_base_offset(aggregate).unwrap();
            for index in 0..frame
                .aggregate_layout(aggregate)
                .unwrap()
                .descriptor
                .cells()
            {
                assert_eq!(
                    frame.aggregate_element_offset(aggregate, index),
                    Ok(base
                        + aggregate_element_offset_with_portals(index, config, portals).unwrap()
                            as isize)
                );
            }
        }
        assert!(frame.regions_do_not_overlap());
    }

    #[test]
    fn transient_array_workspace_does_not_reject_a_large_payload_frame() {
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_array_portal(true);
        let aggregate = FrameAggregateId::new(0);
        let descriptors = [FrameAggregateDescriptor::new(aggregate, 28_000)];
        let mut frame = FrameLayout::with_aggregates(config, 0, &descriptors, 0).unwrap();
        frame.set_local_array_portals(&BTreeSet::new()).unwrap();
        assert_eq!(frame.aggregate_chunk_count(aggregate), Ok(1_750));
        // Capacity must be checked again when legacy accesses add headers.
        assert!(matches!(
            frame.set_local_array_portals(&BTreeSet::from([aggregate])),
            Err(FrameLayoutError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_unsupported_chunk_sizes() {
        for chunk_cells in [0, 1, 8, 12, usize::MAX] {
            assert_eq!(
                AbiConfig::new(chunk_cells),
                Err(FrameLayoutError::UnsupportedChunkCells { chunk_cells })
            );
        }
        assert_eq!(AbiConfig::new(16), Ok(AbiConfig::default()));
        for cells in [17, 32, 64, 256, 1024] {
            assert_eq!(AbiConfig::new(cells).unwrap().chunk_cells(), cells);
        }
    }

    #[test]
    fn checked_logical_offset_rejects_host_size_overflow() {
        let config = AbiConfig::new(16).unwrap();

        assert_eq!(
            config.try_logical_offset_from_head(usize::MAX),
            Err(FrameLayoutError::SizeOverflow),
        );
    }

    #[test]
    fn exact_layout_for_sixteen_cell_chunks() {
        let config = AbiConfig::new(16).unwrap();
        let layout = FrameLayout::new(config, 17, 0).unwrap();

        assert_eq!(config.stride(), 17);
        assert_eq!(config.portal_chunks(), 1);
        assert_eq!(layout.value_chunks(), 2);
        assert_eq!(layout.value_padding_cells(), 15);
        assert_eq!(layout.outbox_chunks(), 0);
        assert_eq!(layout.context_chunks(), 1);
        assert_eq!(layout.frame_chunks(), 3);
        assert_eq!(layout.physical_cells(), 51);

        assert_eq!(layout.frame_offset(FrameSlot::new(0)), -33);
        assert_eq!(layout.frame_offset(FrameSlot::new(15)), -18);
        assert_eq!(layout.frame_offset(FrameSlot::new(16)), -16);
        assert_eq!(layout.context_offset_from_frontier(), -17);
        assert_eq!(layout.frame_offset_from_frontier(FrameSlot::new(0)), -50);
        assert_eq!(layout.abi_offset(AbiField::Value), 1);
        assert_eq!(layout.abi_offset(AbiField::Scratch3), 16);
        assert_eq!(layout.abi_offset_from_frontier(AbiField::Value), -16);
        assert_eq!(layout.abi_offset_from_frontier(AbiField::Scratch3), -1);
    }

    #[test]
    fn returned_scalar_preference_only_exchanges_existing_unguarded_homes() {
        for data in [16, 24, 32, 64] {
            for bits in [1, 13, 15, 16] {
                let config = AbiConfig::new(data)
                    .unwrap()
                    .with_bit_pc(true)
                    .with_frontier(true)
                    .with_left_stack(true);
                let mut frame = FrameLayout::with_aggregates(config, 12, &[], 3).unwrap();
                frame.unify_return_buffer(3, true, 0, 0, false).unwrap();
                frame
                    .reserve_compare_slots(&BTreeSet::from([1, 2]))
                    .unwrap();
                frame.pack_frontier_locals(bits).unwrap();
                frame.pack_resume_outbox();
                let before = frame.clone();
                frame.prefer_resume_result(FrameSlot::new(0));
                assert_eq!(frame.frame_chunks(), before.frame_chunks());
                assert_eq!(
                    frame.frontier_cleanup_offsets(),
                    before.frontier_cleanup_offsets()
                );
                let homes = |f: &FrameLayout| {
                    (0..12)
                        .map(|i| f.frame_offset(FrameSlot::new(i)))
                        .collect::<BTreeSet<_>>()
                };
                assert_eq!(homes(&frame), homes(&before));
                for i in [1, 2] {
                    assert_eq!(
                        frame.truth_guards(FrameSlot::new(i)),
                        before.truth_guards(FrameSlot::new(i))
                    );
                    assert_eq!(
                        frame.frame_offset(FrameSlot::new(i)),
                        before.frame_offset(FrameSlot::new(i))
                    );
                }
                for i in 0..3 {
                    assert_eq!(frame.outbox_offset(i), before.outbox_offset(i));
                }
                let once = frame.clone();
                frame.prefer_resume_result(FrameSlot::new(0));
                assert_eq!(frame, once);
                frame.prefer_resume_result(FrameSlot::new(1));
                assert_eq!(frame, once); // Comparison banks never move individually.
            }
        }
    }

    #[test]
    fn resume_padding_removes_scalar_chunks_without_overlapping_other_regions() {
        for bits in [1, 8, 15, 16] {
            let mut layout = FrameLayout::with_aggregates_and_route(
                AbiConfig::default().with_bit_pc(true),
                17,
                &[FrameAggregateDescriptor::new(FrameAggregateId::new(0), 257)],
                18,
                16,
            )
            .unwrap();
            let original = layout.clone();
            let changed = layout.pack_resume_locals(bits).unwrap();
            assert_eq!(changed, bits != 16);
            if !changed {
                assert_eq!(layout, original);
                continue;
            }
            assert_eq!(layout.frame_chunks(), original.frame_chunks() - 1);
            let bottom = -(((layout.frame_chunks() - 1) * 17) as isize);
            let offsets = (0..17)
                .map(|slot| layout.frame_offset(FrameSlot::new(slot)))
                .collect::<BTreeSet<_>>();
            assert_eq!(offsets.len(), 17);
            for data in 0..16 {
                assert_eq!(
                    offsets.contains(&(bottom + 1 + data as isize)),
                    data >= usize::from(bits),
                );
            }
            for index in 0..257 {
                assert!(
                    !offsets.contains(
                        &layout
                            .aggregate_element_offset(FrameAggregateId::new(0), index)
                            .unwrap()
                    )
                );
            }
            for index in 0..18 {
                assert!(!offsets.contains(&layout.outbox_offset(index).unwrap()));
            }
            for index in 0..16 {
                assert!(!offsets.contains(&layout.route_offset(index).unwrap()));
            }
        }
    }

    #[test]
    fn resume_packing_keeps_compare_banks_and_skips_nonshrinking_layouts() {
        let mut layout = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 17, 0).unwrap();
        layout
            .reserve_compare_slots(&BTreeSet::from([0, 16]))
            .unwrap();
        assert!(layout.pack_resume_locals(8).unwrap());
        for slot in [0, 16] {
            let value = layout.frame_offset(FrameSlot::new(slot));
            assert!(layout.truth_guards(FrameSlot::new(slot)).is_some());
            let chunk = value.div_euclid(17);
            for cell in [value - 1, value, value + 1, value + 2] {
                assert_eq!(cell.div_euclid(17), chunk);
                assert_ne!(cell.rem_euclid(17), 0);
            }
        }
        let mut layout = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 16, 0).unwrap();
        let original = layout.clone();
        assert!(!layout.pack_resume_locals(15).unwrap());
        assert_eq!(layout, original);
        let mut byte = FrameLayout::new(AbiConfig::default(), 1, 0).unwrap();
        let original = byte.clone();
        assert!(!byte.pack_resume_locals(1).unwrap());
        assert_eq!(byte, original);
    }

    #[test]
    fn consumed_pc_scratch_frees_context_locals_even_with_a_full_resume_pc() {
        let mut layout = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 5, 0).unwrap();
        assert!(layout.pack_abi_locals(16, true).unwrap());
        assert_eq!(layout.value_chunks(), 0);
        assert_eq!(layout.frame_chunks(), 2);
        let fields = [
            AbiField::Index,
            AbiField::Scratch3,
            AbiField::Scratch2,
            AbiField::Scratch1,
            AbiField::Scratch0,
        ];
        for (slot, field) in fields.into_iter().enumerate() {
            assert_eq!(
                layout.frame_offset(FrameSlot::new(slot)),
                layout.abi_offset(field)
            );
            assert!(layout.context_local_field(field));
        }
        for data in 0..16 {
            assert!(!layout.resume_local_data(data));
        }
        for field in [
            AbiField::Value,
            AbiField::Active,
            AbiField::PcHigh,
            AbiField::NextPcLow,
            AbiField::NextPcHigh,
            AbiField::ReturnPcLow,
            AbiField::ReturnPcHigh,
        ] {
            assert!(!layout.context_local_field(field));
        }
    }

    #[test]
    fn old_pc_fields_pack_locals_without_occupying_the_zero_or_region_selector() {
        let mut layout = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 10, 0).unwrap();
        assert!(layout.pack_bit_context_locals(16, false).unwrap());
        assert_eq!(layout.value_chunks(), 0);
        let offsets = (0..10)
            .map(|i| layout.frame_offset(FrameSlot::new(i)))
            .collect::<BTreeSet<_>>();
        assert_eq!(offsets.len(), 10);
        for field in [
            AbiField::PcHigh,
            AbiField::NextPcLow,
            AbiField::NextPcHigh,
            AbiField::ReturnPcLow,
            AbiField::ReturnPcHigh,
        ] {
            assert!(layout.context_local_field(field));
        }
        for field in [
            AbiField::Condition,
            AbiField::PcLow,
            AbiField::Active,
            AbiField::Value,
            AbiField::Restore,
            AbiField::Branch,
        ] {
            assert!(!layout.context_local_field(field));
            assert!(!offsets.contains(&layout.abi_offset(field)));
        }
    }

    #[test]
    fn extra_pc_lanes_preserve_a_five_lane_layout_that_already_shrinks() {
        let original = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 17, 0).unwrap();
        let mut previous = original.clone();
        assert!(previous.pack_abi_locals(16, true).unwrap());
        let mut extended = original;
        assert!(extended.pack_bit_context_locals(16, false).unwrap());
        assert_eq!(extended, previous);
    }

    #[test]
    fn active_local_requires_the_context_head_dispatch_guard() {
        let original = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 11, 0).unwrap();
        let mut legacy = original.clone();
        assert!(!legacy.pack_bit_context_locals(16, false).unwrap());
        assert_eq!(legacy, original);
        let mut packed = original;
        assert!(packed.pack_bit_context_locals(16, true).unwrap());
        assert_eq!(packed.value_chunks(), 0);
        assert!(packed.context_local_field(AbiField::Active));
        assert!(!packed.context_local_field(AbiField::Condition));
        assert!(!packed.context_local_field(AbiField::PcLow));
    }

    #[test]
    fn function_packet_scratch_frees_fields_without_changing_portals() {
        let mut layout = FrameLayout::new(AbiConfig::default().with_bit_pc(true), 14, 0).unwrap();
        layout.set_function_scratch(FunctionScratchLayout::Packet);
        assert!(layout.pack_bit_context_locals(16, true).unwrap());
        assert_eq!(layout.value_chunks(), 0);
        for (field, cell) in [
            (AbiField::Restore, 5),
            (AbiField::PcLow, 6),
            (AbiField::Branch, 7),
        ] {
            assert!(layout.context_local_field(field));
            assert_eq!(layout.function_scratch_offset(field), (17 + cell) as isize);
            assert_eq!(layout.abi_offset(field), (field.index() + 1) as isize);
        }
        assert!(!layout.context_local_field(AbiField::Condition));
        assert!(!layout.context_local_field(AbiField::Value));
    }

    #[test]
    fn right_aligned_results_use_local_padding_before_new_chunks() {
        for values in [0, 1, 8, 15, 16, 17, 31] {
            for cells in [0, 1, 8, 16, 17, 32] {
                let config = AbiConfig::default().with_bit_pc(true);
                let mut layout = FrameLayout::new(config, values, cells).unwrap();
                layout
                    .unify_return_buffer(cells, false, 0, 0, false)
                    .unwrap();
                assert_eq!(layout.frame_chunks(), (values + cells).div_ceil(16) + 2);
                let scalar = (0..values)
                    .map(|i| layout.frame_offset(FrameSlot::new(i)))
                    .collect::<BTreeSet<_>>();
                for i in 0..cells {
                    let offset = layout.outbox_offset(i).unwrap();
                    assert_eq!(offset, -1 - (i / 16 * 17 + i % 16) as isize);
                    assert!(!scalar.contains(&offset));
                    assert_ne!(offset.rem_euclid(17), 0);
                }
                if cells > 0 {
                    assert_eq!(
                        layout.scalar_result_offset(),
                        layout.outbox_offset(0).unwrap()
                    );
                }
                layout
                    .reserve_compare_slots(&(0..values.min(3)).collect())
                    .unwrap();
                layout.set_function_scratch(FunctionScratchLayout::Packet);
                layout.pack_bit_context_locals(16, true).unwrap();
                let scalar = (0..values)
                    .map(|i| layout.frame_offset(FrameSlot::new(i)))
                    .collect::<BTreeSet<_>>();
                for i in 0..cells {
                    assert!(!scalar.contains(&layout.outbox_offset(i).unwrap()));
                }
                for i in 0..values.min(3) {
                    let value = layout.frame_offset(FrameSlot::new(i));
                    for j in 0..cells {
                        assert!(
                            !(value - 1..=value + 2).contains(&layout.outbox_offset(j).unwrap())
                        );
                    }
                }
            }
        }
        let config = AbiConfig::default().with_bit_pc(true);
        let mut void = FrameLayout::new(config, 8, 0).unwrap();
        void.unify_return_buffer(0, false, 0, 0, false).unwrap();
        assert_eq!(void.outbox_chunks(), 0);
        assert_eq!(void.value_padding_cells(), 8);
        let mut aggregate = FrameLayout::new(config, 8, 8).unwrap();
        aggregate
            .unify_return_buffer(8, false, 0, 0, false)
            .unwrap();
        assert_eq!(aggregate.frame_chunks(), void.frame_chunks());
        assert_eq!(aggregate.outbox_chunks(), 0);
        assert_eq!(aggregate.value_padding_cells(), 0);
    }

    #[test]
    fn outbox_is_reversed_below_context_and_disjoint_from_values() {
        let layout = FrameLayout::new(AbiConfig::default(), 17, 18).unwrap();

        assert_eq!(layout.value_chunks(), 2);
        assert_eq!(layout.outbox_chunks(), 2);
        assert_eq!(layout.outbox_padding_cells(), 14);
        assert_eq!(layout.frame_chunks(), 5);
        assert_eq!(layout.frame_offset(FrameSlot::new(16)), -50);
        assert_eq!(layout.outbox_offset(0), Ok(-16));
        assert_eq!(layout.outbox_offset(15), Ok(-1));
        assert_eq!(layout.outbox_offset(16), Ok(-33));
        assert_eq!(layout.outbox_offset(17), Ok(-32));
        assert!(layout.frame_offset(FrameSlot::new(16)) < layout.outbox_offset(17).unwrap());
        assert!(layout.outbox_offset(0).unwrap() < layout.abi_offset(AbiField::Value));
    }

    #[test]
    fn aligned_arrays_fit_below_near_context_scalars_for_d16() {
        let first = FrameArrayId::new(0);
        let second = FrameArrayId::new(1);
        let layout = FrameLayout::with_arrays(
            AbiConfig::new(16).unwrap(),
            3,
            &[
                FrameArrayDescriptor::new(first, 17),
                FrameArrayDescriptor::new(second, 8),
            ],
            18,
        )
        .unwrap();

        assert_eq!(layout.value_chunks(), 1);
        assert_eq!(layout.array_chunk_count(first), Ok(3));
        assert_eq!(layout.array_chunk_count(second), Ok(2));
        assert_eq!(layout.array_chunks(), 5);
        assert_eq!(layout.outbox_chunks(), 2);
        assert_eq!(layout.context_chunks(), 1);
        assert_eq!(layout.frame_chunks(), 9);
        assert_eq!(layout.frame_offset(FrameSlot::new(0)), -50);
        assert_eq!(layout.array_base_offset(first), Ok(-136));
        assert_eq!(layout.array_portal_offset(first, AbiField::Value), Ok(-135));
        assert_eq!(layout.array_element_offset(first, 0), Ok(-118));
        assert_eq!(layout.array_element_offset(first, 16), Ok(-101));
        assert_eq!(layout.array_base_offset(second), Ok(-85));
        assert_eq!(layout.outbox_offset(0), Ok(-16));
    }

    #[test]
    fn checked_array_layout_rejects_invalid_descriptors_and_indices() {
        let config = AbiConfig::default();
        let array = FrameArrayId::new(0);
        assert_eq!(
            FrameLayout::with_arrays(config, 0, &[FrameArrayDescriptor::new(array, 0)], 0,),
            Err(FrameLayoutError::InvalidArrayLength { array, cells: 0 })
        );
        assert_eq!(
            FrameLayout::with_arrays(
                config,
                0,
                &[
                    FrameArrayDescriptor::new(array, 1),
                    FrameArrayDescriptor::new(array, 2),
                ],
                0,
            ),
            Err(FrameLayoutError::DuplicateFrameArray { array })
        );

        let layout =
            FrameLayout::with_arrays(config, 0, &[FrameArrayDescriptor::new(array, 1)], 0).unwrap();
        assert_eq!(
            layout.array_element_offset(array, 1),
            Err(FrameLayoutError::ArrayElementOutOfBounds {
                array,
                index: 1,
                cells: 1,
            })
        );
        assert_eq!(
            layout.array_base_offset(FrameArrayId::new(1)),
            Err(FrameLayoutError::UnknownFrameArray {
                array: FrameArrayId::new(1),
            })
        );
    }

    #[test]
    fn checked_access_rejects_cells_outside_their_regions() {
        let layout = FrameLayout::new(AbiConfig::default(), 1, 0).unwrap();

        assert_eq!(
            layout.try_frame_offset(FrameSlot::new(1)),
            Err(FrameLayoutError::FrameSlotOutOfBounds {
                slot: 1,
                value_cells: 1,
            })
        );
        assert_eq!(
            layout.outbox_offset(0),
            Err(FrameLayoutError::OutboxCellOutOfBounds {
                cell: 0,
                outbox_cells: 0,
            })
        );
    }

    #[test]
    fn minimum_main_capacity_includes_anchor_frame_and_frontier() {
        let d16 = FrameLayout::new(AbiConfig::new(16).unwrap(), 0, 0).unwrap();

        // D=16: anchor chunk 0..16, frame 17..33, frontier head 34.
        assert_eq!(d16.minimum_main_tape_cells(0), Ok(35));

        assert_eq!(d16.validate_main_capacity_in(29_965, 30_000), Ok(()));
        assert_eq!(
            d16.validate_main_capacity_in(29_966, 30_000),
            Err(FrameLayoutError::MainFrameDoesNotFit {
                anchor_head: 29_966,
                frame_chunks: 1,
                required_cells: 30_001,
                tape_cells: 30_000,
            })
        );
    }

    #[test]
    fn rejects_a_frame_that_cannot_fit_even_without_static_globals() {
        let error = FrameLayout::new(AbiConfig::new(16).unwrap(), 28_224, 0).unwrap_err();
        assert!(matches!(error, FrameLayoutError::FrameTooLarge { .. }));
    }

    #[test]
    fn version_one_aggregate_crosses_legacy_and_chunk_boundaries() {
        let aggregate = FrameAggregateId::new(3);
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let layout = FrameLayout::with_aggregates(
                config,
                0,
                &[FrameAggregateDescriptor::new(aggregate, 299)],
                0,
            )
            .unwrap();
            let base = layout.aggregate_base_offset(aggregate).unwrap();

            assert_eq!(
                layout.aggregate_chunk_count(aggregate),
                Ok(aggregate_region_chunks(299, config).unwrap())
            );
            for index in [0, 255, 256, 298] {
                assert_eq!(
                    layout.aggregate_element_offset(aggregate, index),
                    Ok(base + aggregate_element_physical_offset(index, config).unwrap() as isize)
                );
            }
            assert_eq!(
                layout.aggregate_element_offset(aggregate, 299),
                Err(FrameLayoutError::AggregateElementOutOfBounds {
                    aggregate,
                    index: 299,
                    cells: 299,
                })
            );
        }
    }

    #[test]
    fn zero_sized_frame_aggregate_has_identity_without_storage() {
        let empty = FrameAggregateId::new(0);
        let full = FrameAggregateId::new(1);
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let mixed = FrameLayout::with_aggregates(
                config,
                2,
                &[
                    FrameAggregateDescriptor::new(empty, 0),
                    FrameAggregateDescriptor::new(full, 1),
                ],
                0,
            )
            .unwrap();
            let without_empty = FrameLayout::with_aggregates(
                config,
                2,
                &[FrameAggregateDescriptor::new(full, 1)],
                0,
            )
            .unwrap();

            assert_eq!(mixed.aggregate_chunk_count(empty), Ok(0));
            assert_eq!(mixed.aggregate_chunks(), without_empty.aggregate_chunks());
            assert_eq!(mixed.frame_chunks(), without_empty.frame_chunks());
            assert_eq!(
                mixed.aggregate_base_offset(full),
                without_empty.aggregate_base_offset(full)
            );
            assert_eq!(
                mixed.aggregate_base_offset(empty),
                Err(FrameLayoutError::ZeroSizedFrameAggregate { aggregate: empty })
            );
            assert_eq!(
                mixed.aggregate_portal_offset(empty, AbiField::Value),
                Err(FrameLayoutError::ZeroSizedFrameAggregate { aggregate: empty })
            );
            assert_eq!(
                mixed.aggregate_element_offset(empty, 0),
                Err(FrameLayoutError::AggregateElementOutOfBounds {
                    aggregate: empty,
                    index: 0,
                    cells: 0,
                })
            );
        }
    }

    #[test]
    fn aggregate_layout_checks_overflow_capacity_and_duplicate_ids() {
        let aggregate = FrameAggregateId::new(0);
        assert_eq!(
            FrameLayout::with_aggregates(
                AbiConfig::default(),
                0,
                &[FrameAggregateDescriptor::new(aggregate, usize::MAX)],
                0,
            ),
            Err(FrameLayoutError::SizeOverflow)
        );
        assert!(matches!(
            FrameLayout::with_aggregates(
                AbiConfig::default(),
                0,
                &[FrameAggregateDescriptor::new(aggregate, 30_000)],
                0,
            ),
            Err(FrameLayoutError::FrameTooLarge { .. })
        ));
        assert_eq!(
            FrameLayout::with_aggregates(
                AbiConfig::default(),
                0,
                &[
                    FrameAggregateDescriptor::new(aggregate, 0),
                    FrameAggregateDescriptor::new(aggregate, 1),
                ],
                0,
            ),
            Err(FrameLayoutError::DuplicateFrameAggregate { aggregate })
        );
    }
}

#[cfg(test)]
mod frontier_tests {
    use super::*;

    #[test]
    fn resume_bits_zero_and_locals_share_chunks_without_a_context() {
        let config = AbiConfig::default().with_bit_pc(true).with_frontier(true);
        for bits in 1..=16 {
            for locals in [0, 1, 2, 15, 16, 17, 31, 33] {
                for result in [0, 1, 3, 16, 33] {
                    let mut frame = FrameLayout::new(config, locals, result).unwrap();
                    frame
                        .unify_return_buffer(result, result == 1, 0, 0, false)
                        .unwrap();
                    let guards = if locals >= 2 {
                        BTreeSet::from([0, locals - 1])
                    } else {
                        BTreeSet::new()
                    };
                    frame.reserve_compare_slots(&guards).unwrap();
                    frame.set_function_scratch(FunctionScratchLayout::Packet);
                    frame.pack_frontier_locals(bits).unwrap();
                    assert_eq!(frame.context_chunks(), 0);
                    let bottom = -(frame.physical_cells() as isize);
                    let mut occupied = (0..usize::from(bits))
                        .map(|i| bottom + config.logical_offset_from_head(i) as isize)
                        .collect::<BTreeSet<_>>();
                    assert!(occupied.insert(frame.resume_zero_offset()));
                    let mut zeros = BTreeSet::from([frame.resume_zero_offset()]);
                    for i in 0..locals {
                        let offset = frame.frame_offset(FrameSlot::new(i));
                        assert!(offset < 0 && offset.rem_euclid(config.stride() as isize) != 0);
                        assert!(
                            occupied.insert(offset),
                            "bits={bits} locals={locals} result={result}"
                        );
                        if guards.contains(&i) {
                            assert!(occupied.insert(offset + 1));
                            assert_ne!((offset + 1).rem_euclid(config.stride() as isize), 0);
                            for zero in [offset - 1, offset + 2] {
                                assert!(occupied.insert(zero) || zeros.contains(&zero));
                                assert_ne!(zero.rem_euclid(config.stride() as isize), 0);
                                zeros.insert(zero);
                            }
                        }
                    }
                    for i in 0..result {
                        assert!(occupied.insert(frame.outbox_offset(i).unwrap()));
                    }
                    assert_eq!(frame.function_scratch_offset(AbiField::Restore), 5);
                }
            }
        }
        let mut frame = FrameLayout::new(config, 2, 0).unwrap();
        frame.pack_frontier_locals(13).unwrap();
        assert_eq!(frame.frame_chunks(), 1);
        assert_eq!(frame.resume_zero_offset(), -3);
        assert_eq!(frame.frame_offset(FrameSlot::new(0)), -1);
        assert_eq!(frame.frame_offset(FrameSlot::new(1)), -2);
        let mut frame = FrameLayout::new(config, 15, 0).unwrap();
        frame.pack_frontier_locals(16).unwrap();
        assert_eq!(frame.frame_chunks(), 2);
        assert_eq!(frame.resume_zero_offset(), -16);
    }
}
