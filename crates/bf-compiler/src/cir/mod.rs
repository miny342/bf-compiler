//! Continuation IR, graph transformations, storage allocation, and direct execution.

pub(crate) mod aggregate_fields;
pub(crate) mod analysis;
pub(crate) mod argument_fields;
pub(crate) mod arithmetic_fusion;
pub(crate) mod boundary_copies;
pub(crate) mod computation_graph;
pub(crate) mod constant_transfer;
pub(crate) mod effects;
pub(crate) mod frame_allocation;
pub(crate) mod inline;
pub(crate) mod input;
pub(crate) mod ir;
pub(crate) mod nonzero;
pub(crate) mod operands;
pub(crate) mod optimizer;
pub(crate) mod pipeline;
pub(crate) mod portal_offset;
pub(crate) mod scaled_offset;
pub(crate) mod structure;
pub(crate) mod value_placement;
pub(crate) mod virtual_cleanup;
pub(crate) mod vm;
