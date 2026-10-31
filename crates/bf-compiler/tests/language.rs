//! End-to-end language behavior, independent of implementation milestones.
#[path = "language/globals_and_arrays.rs"]
mod globals_and_arrays;
#[path = "language/types_and_macros.rs"]
mod types_and_macros;

#[path = "language/attributes.rs"]
mod attributes;

#[path = "language/memory_intrinsics.rs"]
mod memory_intrinsics;

#[path = "language/layout_queries.rs"]
mod layout_queries;

#[path = "language/struct_literals.rs"]
mod struct_literals;

#[path = "language/left_stack.rs"]
mod left_stack;

#[path = "language/stack_geometry.rs"]
mod stack_geometry;

#[path = "language/uniform_frames.rs"]
mod uniform_frames;

#[path = "language/pool_bounds.rs"]
mod pool_bounds;
