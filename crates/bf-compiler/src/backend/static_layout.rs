//! Checked physical layout of file-scope objects and the stack anchor.
//!
//! Global aggregate regions occupy the low-address end. Regions with at most
//! one payload chunk follow larger regions, keeping small structs near the
//! stack anchor instead of behind large arenas. Each group retains reverse
//! declaration order, so low-numbered arena regions remain nearest the anchor.
//! Every nonempty aggregate receives an aligned portal prefix; zero-sized
//! aggregates retain identity without consuming tape. Scalar globals and the
//! D=16 remote-copy scratch sit next to the stack anchor, keeping their emitted
//! navigation templates bounded even when aggregate storage is very large.
//! The optional left-stack layout instead puts the bounded stack first, then
//! compact globals, internal fixed contexts, and the remaining large globals.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;

use crate::backend::frame_layout::{
    AbiConfig, AbiField, TAPE_CELLS, aggregate_element_physical_offset, aggregate_region_chunks,
};
use crate::cir::ir::{GlobalDescriptor, GlobalId, ValueType};

/// Absolute tape positions assigned to all file-scope objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticLayout {
    config: AbiConfig,
    globals: Vec<GlobalLayout>,
    scalar_cells: usize,
    aggregate_ingress_cells: usize,
    remote_copy_scratch_start: Option<usize>,
    anchor_head: usize,
    anchor_bank_base: usize,
    anchor_group: usize,
    left_stack: bool,
    internal_start: usize,
    static_end: usize,
}

pub(crate) const REMOTE_COPY_SCRATCH_CELLS: usize = 9;
const ANCHOR_BANK_GROUP: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalLayout {
    Cell {
        id: GlobalId,
        position: usize,
    },
    Aggregate {
        id: GlobalId,
        cells: usize,
        base_head: usize,
        chunks: usize,
    },
}

impl GlobalLayout {
    const fn id(self) -> GlobalId {
        match self {
            Self::Cell { id, .. } | Self::Aggregate { id, .. } => id,
        }
    }
}

impl StaticLayout {
    pub(crate) fn new_left(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
        check_capacity: bool,
        anchor_bank: bool,
        portal_ingress: usize,
        stack_cells: usize,
    ) -> Result<Self, StaticLayoutError> {
        let mut layout =
            Self::new_with_capacity_check(config, descriptors, false, anchor_bank, portal_ingress)?;
        let group = layout.anchor_group;
        let mut cursor = stack_cells
            .checked_add(group * config.stride())
            .ok_or(StaticLayoutError::SizeOverflow)?;
        for global in &mut layout.globals {
            if let GlobalLayout::Cell { position, .. } = global {
                *position = cursor;
                cursor = cursor
                    .checked_add(1)
                    .ok_or(StaticLayoutError::SizeOverflow)?;
            }
        }
        layout.remote_copy_scratch_start = Some(cursor);
        cursor = cursor
            .checked_add(REMOTE_COPY_SCRATCH_CELLS)
            .ok_or(StaticLayoutError::SizeOverflow)?;
        let mut compact = layout.scalar_cells;
        let mut near = HashSet::new();
        // Static addresses retain their individual portal roots. Shared BF
        // selectors still serve them; only the compact objects occupy the
        // near pool. Large objects follow the fixed-frame reservation.
        for descriptor in descriptors {
            let cells = match descriptor.value_type() {
                ValueType::Array(cells) | ValueType::Aggregate { cells } => cells,
                _ => continue,
            };
            if compact.checked_add(cells).is_some_and(|n| n <= 65_536) {
                compact += cells;
                near.insert(descriptor.id());
            }
        }
        for is_near in [true, false] {
            if !is_near {
                layout.internal_start = cursor;
            }
            for descriptor in descriptors {
                if near.contains(&descriptor.id()) != is_near {
                    continue;
                }
                let global = layout
                    .globals
                    .iter_mut()
                    .find(|g| g.id() == descriptor.id())
                    .unwrap();
                let GlobalLayout::Aggregate {
                    cells,
                    base_head,
                    chunks,
                    ..
                } = global
                else {
                    continue;
                };
                if *cells > 0 {
                    cursor = cursor
                        .checked_add(layout.aggregate_ingress_cells)
                        .ok_or(StaticLayoutError::SizeOverflow)?;
                }
                *base_head = cursor;
                cursor = cursor
                    .checked_add(
                        chunks
                            .checked_mul(config.global_storage().stride())
                            .ok_or(StaticLayoutError::SizeOverflow)?,
                    )
                    .ok_or(StaticLayoutError::SizeOverflow)?;
            }
        }
        layout.anchor_head = stack_cells;
        layout.anchor_bank_base = stack_cells;
        layout.static_end = cursor;
        layout.left_stack = true;
        if check_capacity {
            layout.validate_capacity()?;
        }
        Ok(layout)
    }
    /// Lay out globals and verify that the static prefix and anchor chunk fit
    /// on the ABI's guaranteed tape.
    pub fn new(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
    ) -> Result<Self, StaticLayoutError> {
        Self::new_with_capacity_check(config, descriptors, true, false, 0)
    }

    pub(crate) fn new_unbounded(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
    ) -> Result<Self, StaticLayoutError> {
        Self::new_with_capacity_check(config, descriptors, false, false, 0)
    }

    pub(crate) fn new_with_anchor_bank(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
        check_capacity: bool,
    ) -> Result<Self, StaticLayoutError> {
        Self::new_with_capacity_check(config, descriptors, check_capacity, true, 0)
    }

    /// A root-only ingress chunk keeps live index bits outside the main
    /// dispatcher's zero landing window. It does not enlarge page strides or
    /// any function activation, and is consumed before page navigation.
    pub(crate) fn new_with_array_portal_ingress(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
        check_capacity: bool,
        anchor_bank: bool,
    ) -> Result<Self, StaticLayoutError> {
        Self::new_with_capacity_check(config, descriptors, check_capacity, anchor_bank, 1)
    }

    /// Dedicated scalar accessors keep a saved resume packet and, optionally,
    /// native index bits before the root. Neither enlarges any page stride.
    /// Iterative aggregates add their cursor/count/buffer prefix here as well,
    /// reserving it once per root rather than once per page.
    pub(crate) fn new_with_array_portal_packets(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
        check_capacity: bool,
        anchor_bank: bool,
        index_bits: bool,
    ) -> Result<Self, StaticLayoutError> {
        Self::new_with_capacity_check(
            config,
            descriptors,
            check_capacity,
            anchor_bank,
            1 + usize::from(index_bits) + config.array_portal_root_chunks(),
        )
    }

    fn new_with_capacity_check(
        config: AbiConfig,
        descriptors: &[GlobalDescriptor],
        check_capacity: bool,
        anchor_bank: bool,
        portal_ingress: usize,
    ) -> Result<Self, StaticLayoutError> {
        validate_descriptors(descriptors)?;

        let scalar_cells = descriptors
            .iter()
            .filter(|descriptor| descriptor.value_type() == ValueType::Cell)
            .count();
        let mut globals = Vec::with_capacity(descriptors.len());
        let mut next_head = 0usize;
        let mut aggregates = descriptors
            .iter()
            .rev()
            .filter_map(|descriptor| match descriptor.value_type() {
                ValueType::Array(cells) | ValueType::Aggregate { cells } => {
                    Some((descriptor, cells))
                }
                ValueType::Cell | ValueType::Void => None,
            })
            .collect::<Vec<_>>();
        // A stable partition preserves reverse declaration order within both
        // groups. Portal prefixes and total storage are unchanged; only region
        // bases move. With D=16, the near-anchor group holds up to 16 cells.
        aggregates.sort_by_key(|(_, cells)| *cells <= config.chunk_cells());
        for (descriptor, cells) in aggregates {
            if portal_ingress > 0 && cells > 0 {
                next_head = next_head
                    .checked_add(
                        config
                            .stride()
                            .checked_mul(portal_ingress)
                            .ok_or(StaticLayoutError::SizeOverflow)?,
                    )
                    .ok_or(StaticLayoutError::SizeOverflow)?;
            }
            let chunks = aggregate_region_chunks(cells, config.global_storage())
                .map_err(|_| StaticLayoutError::SizeOverflow)?;
            let physical_cells = chunks
                .checked_mul(config.global_storage().stride())
                .ok_or(StaticLayoutError::SizeOverflow)?;
            globals.push(GlobalLayout::Aggregate {
                id: descriptor.id(),
                cells,
                base_head: next_head,
                chunks,
            });
            next_head = next_head
                .checked_add(physical_cells)
                .ok_or(StaticLayoutError::SizeOverflow)?;
        }

        let mut scalar_position = next_head;
        for descriptor in descriptors {
            if descriptor.value_type() == ValueType::Cell {
                globals.push(GlobalLayout::Cell {
                    id: descriptor.id(),
                    position: scalar_position,
                });
                scalar_position = scalar_position
                    .checked_add(1)
                    .ok_or(StaticLayoutError::SizeOverflow)?;
            }
        }
        let remote_copy_scratch_start = Some(scalar_position);
        next_head = scalar_position
            .checked_add(REMOTE_COPY_SCRATCH_CELLS)
            .ok_or(StaticLayoutError::SizeOverflow)?;

        let anchor_bank_base = next_head;
        let anchor_group = if anchor_bank { ANCHOR_BANK_GROUP } else { 1 };
        // The public anchor head remains the last bank head: the dynamic
        // stack begins one stride after it. Globals keep their old addresses.
        next_head = next_head
            .checked_add(
                (anchor_group - 1)
                    .checked_mul(config.stride())
                    .ok_or(StaticLayoutError::SizeOverflow)?,
            )
            .ok_or(StaticLayoutError::SizeOverflow)?;

        let layout = Self {
            config,
            globals,
            scalar_cells,
            aggregate_ingress_cells: portal_ingress * config.stride(),
            remote_copy_scratch_start,
            anchor_head: next_head,
            anchor_bank_base,
            anchor_group,
            left_stack: false,
            internal_start: next_head,
            static_end: 0,
        };
        if check_capacity {
            layout.validate_capacity()?;
        }
        Ok(layout)
    }

    /// Geometry of global portal storage, independent of stack chunk width.
    pub const fn global_config(&self) -> AbiConfig {
        self.config.global_storage()
    }

    pub const fn config(&self) -> AbiConfig {
        self.config
    }

    pub const fn scalar_cells(&self) -> usize {
        self.scalar_cells
    }

    pub(crate) fn remote_copy_scratch_position(&self, index: usize) -> Option<usize> {
        self.remote_copy_scratch_start
            .filter(|_| index < REMOTE_COPY_SCRATCH_CELLS)
            .and_then(|start| start.checked_add(index))
    }

    /// Absolute position of the stack anchor head.
    pub const fn anchor_head(&self) -> usize {
        self.anchor_head
    }

    /// Canonical (leftmost) bank head and number of phase anchors. Right-stack
    /// reservations precede it; left-stack reservations leave it unchanged.
    pub(crate) const fn anchor_bank(&self) -> (usize, usize) {
        if self.anchor_group == 1 {
            (self.anchor_head, 1)
        } else {
            (self.anchor_bank_base, self.anchor_group)
        }
    }

    /// Reserve compiler-owned storage before emitting absolute addresses.
    /// Right-stack reservations move the anchor and preserve user globals.
    /// Left-stack reservations preserve the anchor/compact globals and move
    /// the large globals after the new internal block.
    pub(crate) fn reserve_internal_cells(
        &mut self,
        cells: usize,
    ) -> Result<usize, StaticLayoutError> {
        if self.left_stack {
            let start = self.internal_start;
            self.static_end = self
                .static_end
                .checked_add(cells)
                .ok_or(StaticLayoutError::SizeOverflow)?;
            self.internal_start = start
                .checked_add(cells)
                .ok_or(StaticLayoutError::SizeOverflow)?;
            for global in &mut self.globals {
                if let GlobalLayout::Aggregate { base_head, .. } = global
                    && *base_head >= start
                {
                    *base_head += cells;
                }
            }
            return Ok(start);
        }
        let end = self
            .anchor_head
            .checked_add(cells)
            .ok_or(StaticLayoutError::SizeOverflow)?;
        let start = if self.anchor_group == 1 {
            self.anchor_head
        } else {
            // Keep every phase lane adjacent to the dynamic stack. Reserving
            // fixed storage at the last bank head would overwrite its flags
            // and leave the coarse scan's sentinel far behind the stack.
            self.anchor_bank_base
        };
        if self.anchor_group > 1 {
            self.anchor_bank_base += cells;
        }
        self.anchor_head = end;
        Ok(start)
    }

    /// Move a just-reserved internal block before the small aggregate globals,
    /// scalar globals and remote-copy scratch, retaining their proximity to
    /// the stack anchor.
    /// The anchor/bank and total storage width stay in place. Return the
    /// distance by which the internal block's absolute positions move left.
    pub(crate) fn place_internal_before_near_globals(&mut self, cells: usize) -> usize {
        if self.left_stack {
            return 0;
        }
        let scratch = self.remote_copy_scratch_start.expect("static scratch");
        let suffix_start = self
            .globals
            .iter()
            .filter_map(|global| match global {
                GlobalLayout::Aggregate {
                    cells, base_head, ..
                } if *cells > 0 && *cells <= self.config.chunk_cells() => {
                    Some(*base_head - self.aggregate_ingress_cells)
                }
                _ => None,
            })
            .min()
            .unwrap_or(scratch - self.scalar_cells);
        let internal_start = self.anchor_bank().0 - cells;
        for global in &mut self.globals {
            match global {
                GlobalLayout::Cell { position, .. } => *position += cells,
                GlobalLayout::Aggregate { base_head, .. } if *base_head >= suffix_start => {
                    *base_head += cells;
                }
                _ => {}
            }
        }
        self.remote_copy_scratch_start = Some(scratch + cells);
        internal_start - suffix_start
    }

    /// Minimum tape length containing the static regions and the complete
    /// anchor chunk, including its ABI scratch cells.
    pub fn minimum_tape_cells(&self) -> Result<usize, StaticLayoutError> {
        if self.left_stack {
            return Ok(self.static_end);
        }
        self.anchor_head
            .checked_add(self.config.stride())
            .ok_or(StaticLayoutError::SizeOverflow)
    }

    pub fn validate_capacity(&self) -> Result<(), StaticLayoutError> {
        self.validate_capacity_in(TAPE_CELLS)
    }

    /// Capacity check against an explicit tape size, primarily useful when
    /// composing this prefix with a frame layout and in tests.
    pub fn validate_capacity_in(&self, tape_cells: usize) -> Result<(), StaticLayoutError> {
        let required_cells = self.minimum_tape_cells()?;
        if required_cells > tape_cells {
            return Err(StaticLayoutError::StaticAreaTooLarge {
                anchor_head: self.anchor_head,
                required_cells,
                tape_cells,
            });
        }
        Ok(())
    }

    /// Absolute position of an ordinary scalar global.
    pub fn scalar_position(&self, global: GlobalId) -> Result<usize, StaticLayoutError> {
        match self.global_layout(global)? {
            GlobalLayout::Cell { position, .. } => Ok(position),
            GlobalLayout::Aggregate { .. } => Err(StaticLayoutError::ExpectedScalar { global }),
        }
    }

    /// Absolute position of an aligned global aggregate's aux/base head.
    pub fn aggregate_base_head(&self, global: GlobalId) -> Result<usize, StaticLayoutError> {
        match self.global_layout(global)? {
            GlobalLayout::Aggregate { cells: 0, .. } => {
                Err(StaticLayoutError::ZeroSizedAggregate { global })
            }
            GlobalLayout::Aggregate { base_head, .. } => Ok(base_head),
            GlobalLayout::Cell { .. } => Err(StaticLayoutError::ExpectedAggregate { global }),
        }
    }

    /// Number of allocation units measured using [`Self::global_config`].
    pub fn aggregate_chunk_count(&self, global: GlobalId) -> Result<usize, StaticLayoutError> {
        match self.global_layout(global)? {
            GlobalLayout::Aggregate { chunks, .. } => Ok(chunks),
            GlobalLayout::Cell { .. } => Err(StaticLayoutError::ExpectedAggregate { global }),
        }
    }

    /// Absolute position of a statically indexed aggregate payload cell.
    pub fn aggregate_element_position(
        &self,
        global: GlobalId,
        index: usize,
    ) -> Result<usize, StaticLayoutError> {
        let GlobalLayout::Aggregate {
            cells, base_head, ..
        } = self.global_layout(global)?
        else {
            return Err(StaticLayoutError::ExpectedAggregate { global });
        };
        if index >= cells {
            return Err(StaticLayoutError::AggregateElementOutOfBounds {
                global,
                index,
                cells,
            });
        }
        let offset = aggregate_element_physical_offset(index, self.config.global_storage())
            .map_err(|_| StaticLayoutError::SizeOverflow)?;
        base_head
            .checked_add(offset)
            .ok_or(StaticLayoutError::SizeOverflow)
    }

    /// Absolute position of one field in a global aggregate's portal prefix.
    pub fn aggregate_portal_field_position(
        &self,
        global: GlobalId,
        field: AbiField,
    ) -> Result<usize, StaticLayoutError> {
        let base_head = self.aggregate_base_head(global)?;
        checked_position(base_head, self.config.global_storage(), field.index())
    }

    /// Version-0 compatibility alias for [`Self::aggregate_base_head`].
    pub fn array_base_head(&self, global: GlobalId) -> Result<usize, StaticLayoutError> {
        self.aggregate_base_head(global).map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_chunk_count`].
    pub fn array_chunk_count(&self, global: GlobalId) -> Result<usize, StaticLayoutError> {
        self.aggregate_chunk_count(global)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_element_position`].
    pub fn array_element_position(
        &self,
        global: GlobalId,
        index: usize,
    ) -> Result<usize, StaticLayoutError> {
        self.aggregate_element_position(global, index)
            .map_err(array_compat_error)
    }

    /// Version-0 compatibility alias for [`Self::aggregate_portal_field_position`].
    pub fn array_portal_field_position(
        &self,
        global: GlobalId,
        field: AbiField,
    ) -> Result<usize, StaticLayoutError> {
        self.aggregate_portal_field_position(global, field)
            .map_err(array_compat_error)
    }

    fn global_layout(&self, global: GlobalId) -> Result<GlobalLayout, StaticLayoutError> {
        self.globals
            .iter()
            .copied()
            .find(|layout| layout.id() == global)
            .ok_or(StaticLayoutError::UnknownGlobal { global })
    }
}

fn validate_descriptors(descriptors: &[GlobalDescriptor]) -> Result<(), StaticLayoutError> {
    let mut ids = HashSet::with_capacity(descriptors.len());
    for descriptor in descriptors {
        if !ids.insert(descriptor.id()) {
            return Err(StaticLayoutError::DuplicateGlobalId {
                global: descriptor.id(),
            });
        }
        match descriptor.value_type() {
            ValueType::Cell => {}
            ValueType::Array(cells) if (1..=256).contains(&cells) => {}
            ValueType::Array(cells) => {
                return Err(StaticLayoutError::InvalidArrayLength {
                    global: descriptor.id(),
                    cells,
                });
            }
            ValueType::Aggregate { .. } => {}
            ValueType::Void => {
                return Err(StaticLayoutError::InvalidGlobalType {
                    global: descriptor.id(),
                    actual: ValueType::Void,
                });
            }
        }
    }
    Ok(())
}

fn array_compat_error(error: StaticLayoutError) -> StaticLayoutError {
    match error {
        StaticLayoutError::ExpectedAggregate { global } => {
            StaticLayoutError::ExpectedArray { global }
        }
        StaticLayoutError::AggregateElementOutOfBounds {
            global,
            index,
            cells,
        } => StaticLayoutError::ArrayElementOutOfBounds {
            global,
            index,
            cells,
        },
        other => other,
    }
}

#[cfg(test)]
fn checked_chunks(cells: usize, config: AbiConfig) -> Result<usize, StaticLayoutError> {
    cells
        .checked_add(config.chunk_cells() - 1)
        .map(|rounded| rounded / config.chunk_cells())
        .ok_or(StaticLayoutError::SizeOverflow)
}

fn checked_position(
    base_head: usize,
    config: AbiConfig,
    logical_cell: usize,
) -> Result<usize, StaticLayoutError> {
    let chunk = logical_cell / config.chunk_cells();
    let within = logical_cell % config.chunk_cells();
    chunk
        .checked_mul(config.stride())
        .and_then(|offset| offset.checked_add(1))
        .and_then(|offset| offset.checked_add(within))
        .and_then(|offset| base_head.checked_add(offset))
        .ok_or(StaticLayoutError::SizeOverflow)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaticLayoutError {
    DuplicateGlobalId {
        global: GlobalId,
    },
    InvalidGlobalType {
        global: GlobalId,
        actual: ValueType,
    },
    InvalidArrayLength {
        global: GlobalId,
        cells: usize,
    },
    UnknownGlobal {
        global: GlobalId,
    },
    ExpectedScalar {
        global: GlobalId,
    },
    ExpectedArray {
        global: GlobalId,
    },
    ExpectedAggregate {
        global: GlobalId,
    },
    ZeroSizedAggregate {
        global: GlobalId,
    },
    AggregateElementOutOfBounds {
        global: GlobalId,
        index: usize,
        cells: usize,
    },
    ArrayElementOutOfBounds {
        global: GlobalId,
        index: usize,
        cells: usize,
    },
    SizeOverflow,
    StaticAreaTooLarge {
        anchor_head: usize,
        required_cells: usize,
        tape_cells: usize,
    },
}

impl fmt::Display for StaticLayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateGlobalId { global } => {
                write!(f, "global ID {} occurs more than once", global.index())
            }
            Self::InvalidGlobalType { global, actual } => {
                write!(f, "global {} has invalid type {actual:?}", global.index())
            }
            Self::InvalidArrayLength { global, cells } => write!(
                f,
                "global array {} has length {cells}; expected 1..=256",
                global.index()
            ),
            Self::UnknownGlobal { global } => {
                write!(f, "global {} has no static layout", global.index())
            }
            Self::ExpectedScalar { global } => {
                write!(f, "global {} is not a scalar", global.index())
            }
            Self::ExpectedArray { global } => {
                write!(f, "global {} is not an array", global.index())
            }
            Self::ExpectedAggregate { global } => {
                write!(f, "global {} is not an aggregate", global.index())
            }
            Self::ZeroSizedAggregate { global } => write!(
                f,
                "zero-sized global aggregate {} has no physical base or portal",
                global.index()
            ),
            Self::AggregateElementOutOfBounds {
                global,
                index,
                cells,
            } => write!(
                f,
                "aggregate cell {index} is outside global {}'s {cells}-cell payload",
                global.index()
            ),
            Self::ArrayElementOutOfBounds {
                global,
                index,
                cells,
            } => write!(
                f,
                "array element {index} is outside global {}'s {cells}-cell payload",
                global.index()
            ),
            Self::SizeOverflow => write!(f, "static layout size overflowed usize"),
            Self::StaticAreaTooLarge {
                anchor_head,
                required_cells,
                tape_cells,
            } => write!(
                f,
                "static area with anchor at {anchor_head} needs {required_cells} tape cells, but only {tape_cells} are available"
            ),
        }
    }
}

impl Error for StaticLayoutError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::frame_layout::PROTOCOL_CELLS;

    fn mixed_descriptors() -> Vec<GlobalDescriptor> {
        vec![
            GlobalDescriptor::array(GlobalId::new(0), 3),
            GlobalDescriptor::cell(GlobalId::new(1)),
            GlobalDescriptor::array(GlobalId::new(2), 17),
            GlobalDescriptor::cell(GlobalId::new(3)),
        ]
    }

    #[test]
    fn left_stack_keeps_compact_globals_before_internal_storage_and_large_heap() {
        let descriptors = vec![
            GlobalDescriptor::aggregate(GlobalId::new(0), 131_072),
            GlobalDescriptor::cell(GlobalId::new(1)),
            GlobalDescriptor::aggregate(GlobalId::new(2), 257),
            GlobalDescriptor::aggregate(GlobalId::new(3), 65_536),
        ];
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_left_stack(true);
        for bank in [false, true] {
            let mut layout =
                StaticLayout::new_left(config, &descriptors, false, bank, 34, 4096).unwrap();
            let before = layout.clone();
            let scalar = layout.scalar_position(GlobalId::new(1)).unwrap();
            let near = layout.aggregate_base_head(GlobalId::new(2)).unwrap();
            let large = layout.aggregate_base_head(GlobalId::new(0)).unwrap();
            assert_eq!(layout.anchor_head(), 4096);
            assert!(4096 < scalar && scalar < near && near < large);
            let pool = layout.reserve_internal_cells(137).unwrap();
            assert!(near < pool && pool < large);
            assert_eq!(layout.anchor_bank(), before.anchor_bank());
            assert_eq!(layout.scalar_position(GlobalId::new(1)).unwrap(), scalar);
            assert_eq!(layout.aggregate_base_head(GlobalId::new(2)).unwrap(), near);
            for id in [GlobalId::new(0), GlobalId::new(3)] {
                assert_eq!(
                    layout.aggregate_base_head(id).unwrap(),
                    before.aggregate_base_head(id).unwrap() + 137
                );
            }
            let required = layout.minimum_tape_cells().unwrap();
            assert_eq!(required, before.minimum_tape_cells().unwrap() + 137);
            assert!(layout.validate_capacity_in(required).is_ok());
            assert!(layout.validate_capacity_in(required - 1).is_err());
        }
    }

    #[test]
    fn fixed_storage_precedes_the_complete_anchor_bank() {
        let globals = mixed_descriptors();
        let mut layout =
            StaticLayout::new_with_anchor_bank(AbiConfig::default(), &globals, true).unwrap();
        let before = layout.clone();
        let (bank, group) = before.anchor_bank();
        assert_eq!(layout.reserve_internal_cells(34), Ok(bank));
        assert_eq!(layout.reserve_internal_cells(3), Ok(bank + 34));
        assert_eq!(layout.anchor_bank(), (bank + 37, group));
        assert_eq!(layout.anchor_head(), before.anchor_head() + 37);
        for global in globals {
            if global.value_type() == ValueType::Cell {
                assert_eq!(
                    layout.scalar_position(global.id()),
                    before.scalar_position(global.id())
                );
            } else {
                assert_eq!(
                    layout.aggregate_base_head(global.id()),
                    before.aggregate_base_head(global.id())
                );
            }
        }
    }

    #[test]
    fn portal_ingress_stays_with_near_aggregate_when_fixed_storage_moves() {
        let descriptors = mixed_descriptors();
        let config = AbiConfig::default()
            .with_bit_pc(true)
            .with_frontier(true)
            .with_array_portal(true);
        for bank in [false, true] {
            for packets in 1..=2 {
                let mut layout = if packets == 1 {
                    StaticLayout::new_with_array_portal_ingress(config, &descriptors, true, bank)
                } else {
                    StaticLayout::new_with_array_portal_packets(
                        config,
                        &descriptors,
                        true,
                        bank,
                        true,
                    )
                }
                .unwrap();
                let root = layout.aggregate_base_head(GlobalId::new(0)).unwrap();
                let large = layout.aggregate_base_head(GlobalId::new(2)).unwrap();
                let start = layout.reserve_internal_cells(37).unwrap();
                let shift = layout.place_internal_before_near_globals(37);
                assert_eq!(start - shift, root - packets * config.stride());
                assert_eq!(
                    layout.aggregate_base_head(GlobalId::new(0)).unwrap(),
                    root + 37
                );
                assert_eq!(layout.aggregate_base_head(GlobalId::new(2)).unwrap(), large);
            }
        }
    }

    #[test]
    fn fixed_storage_can_keep_near_globals_and_scratch_next_to_anchor() {
        let descriptors = mixed_descriptors();
        for bank in [false, true] {
            let mut layout = StaticLayout::new_with_capacity_check(
                AbiConfig::default(),
                &descriptors,
                true,
                bank,
                0,
            )
            .unwrap();
            let before = layout.clone();
            let first = layout.reserve_internal_cells(34).unwrap();
            assert_eq!(layout.reserve_internal_cells(3), Ok(first + 34));
            let anchor = layout.anchor_bank();
            let required = layout.minimum_tape_cells().unwrap();
            let shift = layout.place_internal_before_near_globals(37);
            assert_eq!(
                first - shift,
                before.aggregate_base_head(GlobalId::new(0)).unwrap()
            );
            for descriptor in &descriptors {
                if descriptor.value_type() == ValueType::Cell {
                    assert_eq!(
                        layout.scalar_position(descriptor.id()).unwrap(),
                        before.scalar_position(descriptor.id()).unwrap() + 37
                    );
                } else if descriptor.value_type() == ValueType::Array(3) {
                    assert_eq!(
                        layout.aggregate_base_head(descriptor.id()).unwrap(),
                        before.aggregate_base_head(descriptor.id()).unwrap() + 37
                    );
                    assert_eq!(
                        layout
                            .aggregate_element_position(descriptor.id(), 2)
                            .unwrap(),
                        before
                            .aggregate_element_position(descriptor.id(), 2)
                            .unwrap()
                            + 37
                    );
                } else {
                    assert_eq!(
                        layout.aggregate_base_head(descriptor.id()),
                        before.aggregate_base_head(descriptor.id())
                    );
                }
            }
            assert_eq!(layout.anchor_bank(), anchor);
            assert_eq!(layout.minimum_tape_cells().unwrap(), required);
            assert_eq!(
                layout.remote_copy_scratch_position(8).unwrap() + 1,
                layout.anchor_bank().0
            );
        }
    }

    #[test]
    fn mixed_globals_keep_scalars_near_anchor_and_low_arrays_near_anchor() {
        let descriptors = mixed_descriptors();
        let d16 = StaticLayout::new(AbiConfig::new(16).unwrap(), &descriptors).unwrap();

        assert_eq!(d16.scalar_cells(), 2);
        assert_eq!(d16.scalar_position(GlobalId::new(1)), Ok(85));
        assert_eq!(d16.scalar_position(GlobalId::new(3)), Ok(86));
        assert_eq!(d16.remote_copy_scratch_position(0), Some(87));
        assert_eq!(d16.remote_copy_scratch_position(8), Some(95));
        assert_eq!(d16.remote_copy_scratch_position(9), None);
        assert_eq!(d16.array_base_head(GlobalId::new(0)), Ok(51));
        assert_eq!(d16.array_chunk_count(GlobalId::new(0)), Ok(2));
        assert_eq!(d16.array_base_head(GlobalId::new(2)), Ok(0));
        assert_eq!(d16.array_chunk_count(GlobalId::new(2)), Ok(3));
        assert_eq!(d16.anchor_head(), 96);
    }

    #[test]
    fn small_aggregates_follow_large_regions_without_reordering_either_group() {
        let large = GlobalId::new(7);
        let small = GlobalId::new(3);
        let paged = GlobalId::new(19);
        let one_chunk = GlobalId::new(40);
        let scalar = GlobalId::new(0);
        let empty = GlobalId::new(21);
        let layout = StaticLayout::new(
            AbiConfig::default(),
            &[
                GlobalDescriptor::array(large, 17),
                GlobalDescriptor::aggregate(small, 3),
                GlobalDescriptor::aggregate(paged, 257),
                GlobalDescriptor::array(one_chunk, 16),
                GlobalDescriptor::cell(scalar),
                GlobalDescriptor::aggregate(empty, 0),
            ],
        )
        .unwrap();

        // Declaration order, not numeric GlobalId order, is reversed in each
        // group. The 16/17 boundary applies to both legacy arrays and structs.
        assert_eq!(layout.aggregate_base_head(paged), Ok(0));
        assert_eq!(layout.aggregate_base_head(large), Ok(323));
        assert_eq!(layout.aggregate_base_head(one_chunk), Ok(374));
        assert_eq!(layout.aggregate_base_head(small), Ok(408));
        assert_eq!(layout.aggregate_chunk_count(empty), Ok(0));
        assert_eq!(layout.scalar_position(scalar), Ok(442));
        assert_eq!(layout.anchor_head(), 452);
    }

    #[test]
    fn protocol_and_payload_positions_skip_chunk_heads_for_d16() {
        let global = GlobalId::new(0);
        let descriptor = [GlobalDescriptor::array(global, 17)];
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let layout = StaticLayout::new(config, &descriptor).unwrap();
            let base = layout.array_base_head(global).unwrap();

            assert_eq!(
                layout
                    .array_portal_field_position(global, AbiField::Value)
                    .unwrap(),
                base + 1
            );
            assert_eq!(
                layout
                    .array_portal_field_position(global, AbiField::Branch)
                    .unwrap(),
                base + config.logical_offset_from_head(AbiField::Branch.index())
            );
            assert_eq!(
                layout.array_element_position(global, 0).unwrap(),
                base + config.logical_offset_from_head(PROTOCOL_CELLS)
            );
            assert_eq!(
                layout.array_element_position(global, 16).unwrap(),
                base + config.logical_offset_from_head(PROTOCOL_CELLS + 16)
            );
        }
    }

    #[test]
    fn maximum_length_array_has_checked_boundaries_in_sixteen_cell_chunks() {
        let global = GlobalId::new(4);
        let descriptor = [GlobalDescriptor::array(global, 256)];
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let layout = StaticLayout::new(config, &descriptor).unwrap();
            let expected_chunks = (PROTOCOL_CELLS + 256).div_ceil(chunk_cells);
            let scratch_cells = if chunk_cells >= REMOTE_COPY_SCRATCH_CELLS {
                REMOTE_COPY_SCRATCH_CELLS
            } else {
                0
            };
            assert_eq!(layout.array_chunk_count(global), Ok(expected_chunks));
            assert_eq!(
                layout.array_element_position(global, 255).unwrap(),
                config.logical_offset_from_head(PROTOCOL_CELLS + 255)
            );
            assert_eq!(
                layout.array_element_position(global, 256),
                Err(StaticLayoutError::ArrayElementOutOfBounds {
                    global,
                    index: 256,
                    cells: 256,
                })
            );
            assert_eq!(
                layout.anchor_head(),
                scratch_cells + expected_chunks * config.stride()
            );
        }
    }

    #[test]
    fn rejects_invalid_descriptors_and_wrong_lookup_kinds() {
        let duplicate = GlobalId::new(7);
        assert_eq!(
            StaticLayout::new(
                AbiConfig::default(),
                &[
                    GlobalDescriptor::cell(duplicate),
                    GlobalDescriptor::array(duplicate, 1),
                ],
            ),
            Err(StaticLayoutError::DuplicateGlobalId { global: duplicate })
        );

        for cells in [0, 257] {
            let global = GlobalId::new(cells);
            assert_eq!(
                StaticLayout::new(
                    AbiConfig::default(),
                    &[GlobalDescriptor::array(global, cells)]
                ),
                Err(StaticLayoutError::InvalidArrayLength { global, cells })
            );
        }

        let void = GlobalId::new(9);
        assert_eq!(
            StaticLayout::new(
                AbiConfig::default(),
                &[GlobalDescriptor::new(void, ValueType::Void)]
            ),
            Err(StaticLayoutError::InvalidGlobalType {
                global: void,
                actual: ValueType::Void,
            })
        );

        let layout = StaticLayout::new(
            AbiConfig::default(),
            &[
                GlobalDescriptor::cell(GlobalId::new(0)),
                GlobalDescriptor::array(GlobalId::new(1), 1),
            ],
        )
        .unwrap();
        assert_eq!(
            layout.array_base_head(GlobalId::new(0)),
            Err(StaticLayoutError::ExpectedArray {
                global: GlobalId::new(0)
            })
        );
        assert_eq!(
            layout.scalar_position(GlobalId::new(1)),
            Err(StaticLayoutError::ExpectedScalar {
                global: GlobalId::new(1)
            })
        );
        assert_eq!(
            layout.scalar_position(GlobalId::new(2)),
            Err(StaticLayoutError::UnknownGlobal {
                global: GlobalId::new(2)
            })
        );
    }

    #[test]
    fn capacity_includes_the_complete_anchor_chunk() {
        let layout = StaticLayout::new(
            AbiConfig::default(),
            &[GlobalDescriptor::cell(GlobalId::new(0))],
        )
        .unwrap();
        assert_eq!(layout.anchor_head(), 10);
        assert_eq!(layout.minimum_tape_cells(), Ok(27));
        assert_eq!(layout.validate_capacity_in(27), Ok(()));
        assert_eq!(
            layout.validate_capacity_in(26),
            Err(StaticLayoutError::StaticAreaTooLarge {
                anchor_head: 10,
                required_cells: 27,
                tape_cells: 26,
            })
        );
    }

    #[test]
    fn checked_arithmetic_reports_size_overflow() {
        let config = AbiConfig::new(16).unwrap();
        assert_eq!(
            checked_chunks(usize::MAX, config),
            Err(StaticLayoutError::SizeOverflow)
        );
        assert_eq!(
            checked_position(usize::MAX, config, 0),
            Err(StaticLayoutError::SizeOverflow)
        );
    }

    #[test]
    fn version_one_global_aggregate_crosses_legacy_and_chunk_boundaries() {
        let global = GlobalId::new(4);
        let descriptor = [GlobalDescriptor::aggregate(global, 299)];
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let layout = StaticLayout::new(config, &descriptor).unwrap();
            let base = layout.aggregate_base_head(global).unwrap();

            assert_eq!(
                layout.aggregate_chunk_count(global),
                Ok(aggregate_region_chunks(299, config).unwrap())
            );
            for index in [0, 255, 256, 298] {
                assert_eq!(
                    layout.aggregate_element_position(global, index),
                    base.checked_add(aggregate_element_physical_offset(index, config).unwrap())
                        .ok_or(StaticLayoutError::SizeOverflow)
                );
            }
            assert_eq!(
                layout.aggregate_element_position(global, 299),
                Err(StaticLayoutError::AggregateElementOutOfBounds {
                    global,
                    index: 299,
                    cells: 299,
                })
            );
        }
    }

    #[test]
    fn experimental_global_pages_pack_payload_without_local_allocation_heads() {
        let global = GlobalId::new(0);
        for buffer in [0, 3, 64] {
            let config = AbiConfig::default()
                .with_bit_pc(true)
                .with_frontier(true)
                .with_array_portal(true)
                .with_array_portal_buffer(buffer);
            let header = config.portal_chunks() * config.stride();
            for cells in [0, 1, 15, 16, 17, 255, 256, 257, 512, 65_536] {
                let layout = StaticLayout::new_unbounded(
                    config,
                    &[GlobalDescriptor::aggregate(global, cells)],
                )
                .unwrap();
                if cells == 0 {
                    assert_eq!(layout.aggregate_chunk_count(global), Ok(0));
                    continue;
                }
                let base = layout.aggregate_base_head(global).unwrap();
                let span = header + 256;
                let end = base + layout.aggregate_chunk_count(global).unwrap() * config.stride();
                for index in 0..cells {
                    let position = layout.aggregate_element_position(global, index).unwrap();
                    assert_eq!(position, base + (index / 256) * span + header + index % 256);
                    assert!(position < end);
                    if index > 0 {
                        let previous = layout
                            .aggregate_element_position(global, index - 1)
                            .unwrap();
                        assert_eq!(
                            position - previous,
                            if index % 256 == 0 { header + 1 } else { 1 }
                        );
                    }
                }
                assert_eq!(
                    super::super::frame_layout::aggregate_page_portal_offset(1, config),
                    Ok(span)
                );
            }
            // The same codegen config must not pack activation-owned payload:
            // flag borrowing and stack scans still rely on its 17-cell stride.
            let region = crate::FrameAggregateId::new(0);
            let mut local = super::super::frame_layout::FrameLayout::with_aggregates(
                config,
                0,
                &[crate::FrameAggregateDescriptor::new(region, 257)],
                0,
            )
            .unwrap();
            local
                .set_local_array_portals(&std::collections::BTreeSet::new())
                .unwrap();
            assert_eq!(
                local.aggregate_element_offset(region, 16).unwrap()
                    - local.aggregate_element_offset(region, 15).unwrap(),
                2
            );
            local
                .set_local_array_portals(&std::collections::BTreeSet::from([region]))
                .unwrap();
            assert_eq!(
                local.aggregate_element_offset(region, 256).unwrap()
                    - local.aggregate_element_offset(region, 255).unwrap(),
                config.stride() as isize + 2
            );
        }
    }

    #[test]
    fn zero_sized_global_aggregate_has_identity_without_storage() {
        let empty = GlobalId::new(0);
        let scalar = GlobalId::new(1);
        let full = GlobalId::new(2);
        {
            let chunk_cells = 16;
            let config = AbiConfig::new(chunk_cells).unwrap();
            let mixed = StaticLayout::new(
                config,
                &[
                    GlobalDescriptor::aggregate(empty, 0),
                    GlobalDescriptor::cell(scalar),
                    GlobalDescriptor::aggregate(full, 1),
                ],
            )
            .unwrap();
            let without_empty = StaticLayout::new(
                config,
                &[
                    GlobalDescriptor::cell(scalar),
                    GlobalDescriptor::aggregate(full, 1),
                ],
            )
            .unwrap();

            assert_eq!(mixed.aggregate_chunk_count(empty), Ok(0));
            assert_eq!(mixed.anchor_head(), without_empty.anchor_head());
            assert_eq!(
                mixed.aggregate_base_head(full),
                without_empty.aggregate_base_head(full)
            );
            assert_eq!(
                mixed.aggregate_base_head(empty),
                Err(StaticLayoutError::ZeroSizedAggregate { global: empty })
            );
            assert_eq!(
                mixed.aggregate_portal_field_position(empty, AbiField::Value),
                Err(StaticLayoutError::ZeroSizedAggregate { global: empty })
            );
            assert_eq!(
                mixed.aggregate_element_position(empty, 0),
                Err(StaticLayoutError::AggregateElementOutOfBounds {
                    global: empty,
                    index: 0,
                    cells: 0,
                })
            );
        }
    }

    #[test]
    fn aggregate_static_layout_checks_overflow_and_capacity() {
        let global = GlobalId::new(0);
        assert_eq!(
            StaticLayout::new(
                AbiConfig::default(),
                &[GlobalDescriptor::aggregate(global, usize::MAX)]
            ),
            Err(StaticLayoutError::SizeOverflow)
        );
        assert!(matches!(
            StaticLayout::new(
                AbiConfig::default(),
                &[GlobalDescriptor::aggregate(global, 30_000)]
            ),
            Err(StaticLayoutError::StaticAreaTooLarge { .. })
        ));
    }
    #[test]
    fn wide_stack_geometry_does_not_widen_global_page_headers_or_payloads() {
        let global = GlobalId::new(0);
        for cells in [16, 256] {
            let config = AbiConfig::new(cells)
                .unwrap()
                .with_bit_pc(true)
                .with_frontier(true)
                .with_left_stack(true)
                .with_array_portal(true)
                .with_wide_portal_header(true)
                .with_array_portal_buffer(48);
            let layout = StaticLayout::new_left(
                config,
                &[GlobalDescriptor::aggregate(global, 65536)],
                false,
                false,
                0,
                262144,
            )
            .unwrap();
            let base = layout.aggregate_base_head(global).unwrap();
            assert_eq!(layout.global_config().stride(), 17);
            assert_eq!(
                layout.aggregate_element_position(global, 0).unwrap() - base,
                51
            );
            assert_eq!(
                layout.aggregate_element_position(global, 256).unwrap()
                    - layout.aggregate_element_position(global, 0).unwrap(),
                307
            );
            assert!(
                layout.aggregate_element_position(global, 65535).unwrap()
                    < base
                        + layout.aggregate_chunk_count(global).unwrap()
                            * layout.global_config().stride()
            );
        }
    }
}
