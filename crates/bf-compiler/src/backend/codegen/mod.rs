//! Public ABI code-generation entry points and shared emitter state.
//!
//! Planning, dispatch, instructions, calls, portals, transport, and provenance
//! live in child modules. Each emitter keeps a single pointer/context state.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::fmt;

use crate::backend::frame_layout::{
    AbiConfig, AbiField, FrameLayoutError, FunctionScratchLayout,
    aggregate_element_physical_offset, aggregate_page_portal_offset,
};
use crate::backend::regions::{Region, RegionFlow, RegionNode, RegionPlan};
use crate::backend::static_layout::{StaticLayout, StaticLayoutError};
use crate::bf::optimizer::{optimize_annotated_bf, optimize_bf};
use crate::cir::ir::{
    Address, AggregateRegion, ArrayRegion, Continuation, ContinuationId, ContinuationProgram,
    FrameInstruction, FrameSlot, FrameTransferTarget, FunctionDescriptor, FunctionId, GlobalId,
    LogicalOffset, ParameterLocation, SourceSpan, Terminator, ValueOperand, ValueType,
};
use crate::{
    AnnotatedBfInstruction, AnnotatedBfOperation, AnnotatedBfProgram, BfProgram, ProfileSiteTable,
};

mod array_portal;
mod bit_pc;
mod bit_portal;
mod constant_bounds;
mod control;
mod direct_regions;
mod global_pool;
mod uniform;
mod wide_array;
use direct_regions::{DirectCallSetup, DirectRegionState};
mod dispatch;
mod instructions;
mod known_zero;
mod lifetime;
mod portal;
mod portal_nibble;
mod portal_page;
mod portal_plan;
mod provenance;
mod region_emission;
mod retained_aggregates;
mod retained_results;
mod return_buffer;
mod selection;
mod static_frames;
mod transport;
#[cfg(test)]
use crate::backend::layout_plan::build_layouts_with_regions;
use crate::backend::layout_plan::{
    FunctionLayout, GLOBAL_ROUTE_NIBBLE_CELLS, build_layouts_for_codegen,
};
use dispatch::DispatchEncoding;
use portal_plan::*;
use static_frames::{StaticFramePlan, StaticResume};

#[cfg(test)]
mod tests;

/// Selects how much compiler provenance is emitted into a profile map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileGranularity {
    /// ABI templates only.
    Abi,
    /// ABI templates plus functions and continuations.
    Continuation,
    /// Continuation provenance plus frame instructions and terminators.
    Instruction,
    /// Instruction sites with source spans and source-file metadata when the
    /// program originated in the BFC frontend.
    Source,
}

/// BF backend choices independent of source/CIR lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiCodegenOptions {
    /// Experimental selfhost-style persistent activation with one program-wide
    /// width. Selects left stack, pooled portals and dynamic calls without
    /// region emission. Hierarchical anchors remain independently selectable.
    pub uniform_frames: bool,
    /// Reserve a bounded stack before static storage and grow activations left.
    /// Enabled by default; requires the frontier bit-PC ABI.
    pub left_stack: bool,
    /// Reserved physical cells for the left-growing stack.
    pub stack_cells: usize,
    /// Share global aggregate storage and bank Scan accessors in left-stack
    /// mode. Disable for comparisons with per-array portals.
    pub shared_global_pool: bool,
    /// Check the original slice before accessing pooled global aggregates.
    /// On by default. When false, the whole requested span must be in bounds;
    /// out-of-bounds pooled accesses have undefined behavior in generated BF.
    /// This does not change the source/CIR validator or the CIR VM.
    pub pool_bounds_checks: bool,
    /// Fixed global contexts for closed nonrecursive call graphs that
    /// access globals. Functions reaching recursion keep dynamic activations.
    /// Unrelated activation paths share storage; callers and descendants never
    /// overlap. Enabled by default; capacity limits fall back to dynamic
    /// activations. Does not change CIR or inlining decisions.
    pub static_frames: bool,
    /// Execute bounded soft CFG regions during one dispatcher visit. Enabled
    /// by default; oversized regions retain ordinary dispatcher edges.
    pub region_emission: bool,
    /// Skip the standard tape capacity check during code generation (default).
    pub unlimited_tape: bool,
    /// Bound byte-wise frame/global crossings using nibble counters, or bit
    /// lanes for dynamic wide-portal responses.
    /// Also permits directly consumed aggregate return leaves in the dynamic
    /// left ABI; that RLE tradeoff may cost native interpreter time.
    /// Off by default: RemoteTransfer can execute unary loops directly.
    /// This does not change offset decomposition or portal window jumps.
    pub nibble_transfer: bool,
    /// Compare distinct frame operands in their own cells. Reserves private
    /// zero/flag cells only for slots used by Compare or SubWithBorrow.
    /// Reuse those guards for preserving copies consumed by a following Branch,
    /// including a constant adjustment used to test equality.
    /// Off by default; changes physical frame sizes, not CIR/inlining.
    /// Aggregate elements (including imported flat CIR) retain scratch staging.
    pub inplace_compare: bool,
    /// Use 16 static anchors and scan 16 allocation units for global crossings
    /// (272 cells for D16, or 16 whole activations for uniform frames).
    /// Off by default; also supported at fixed/dynamic boundaries.
    pub anchor_bank: bool,
    /// Compile-time bit PCs with destructive binary selection; on by default.
    /// Supports both dynamically allocated and fixed global contexts.
    pub bit_pc: bool,
    /// Array-local accessors with a shared resolver and compact request/response
    /// transport. Enabled by default for the frontier bit-PC ABI; legacy byte
    /// contexts retain the old portal. Local and oversized aggregate operations
    /// keep their compatible fallback. Set false to select the old portal.
    pub array_portal: bool,
}

impl Default for AbiCodegenOptions {
    fn default() -> Self {
        Self {
            uniform_frames: false,
            left_stack: true,
            stack_cells: 256 * 1024,
            shared_global_pool: true,
            pool_bounds_checks: true,
            static_frames: true,
            region_emission: true,
            unlimited_tape: true,
            nibble_transfer: false,
            inplace_compare: false,
            anchor_bank: false,
            bit_pc: true,
            array_portal: true,
        }
    }
}

/// Lower BF with explicit backend options, without profiling metadata.
pub fn lower_continuations_with_codegen_options(
    program: &ContinuationProgram,
    options: AbiCodegenOptions,
) -> Result<BfProgram, AbiCodegenError> {
    Ok(lower_continuations_with_profile_and_codegen_options(
        program,
        ProfileGranularity::Abi,
        options,
    )?
    .into_plain())
}

/// Lower annotated BF using the same backend options as ordinary output.
pub fn lower_continuations_with_profile_and_codegen_options(
    program: &ContinuationProgram,
    granularity: ProfileGranularity,
    options: AbiCodegenOptions,
) -> Result<AnnotatedBfProgram, AbiCodegenError> {
    lower_continuations_annotated_with_options(program, AbiConfig::default(), granularity, options)
}

/// Lower with explicit stack geometry and backend choices. Global portal
/// storage retains its own 16-cell wire geometry. Wider chunks are currently
/// experimental; pooled globals avoid mixing legacy global/local selectors.
pub fn lower_continuations_with_config_and_codegen_options(
    program: &ContinuationProgram,
    config: AbiConfig,
    options: AbiCodegenOptions,
) -> Result<BfProgram, AbiCodegenError> {
    Ok(lower_continuations_annotated_with_options(
        program,
        config,
        ProfileGranularity::Abi,
        options,
    )?
    .into_plain())
}

/// A normal BF artifact plus its sidecar profile map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledProfileArtifact {
    pub source: String,
    pub map: bf_profiling::ProfileMap,
}

impl CompiledProfileArtifact {
    pub fn embedded_source(&self) -> Result<String, bf_profiling::EmbeddedProfileError> {
        bf_profiling::embed_profile_markers(&self.source, &self.map)
    }
}

/// Compile continuation IR with the default ABI configuration.
pub fn compile_continuations(program: &ContinuationProgram) -> Result<String, AbiCodegenError> {
    Ok(optimize_bf(&lower_continuations(program)?).to_source())
}

/// Compile an artifact with provenance sidecar metadata.
pub fn compile_continuations_with_profile(
    program: &ContinuationProgram,
    granularity: ProfileGranularity,
) -> Result<CompiledProfileArtifact, AbiCodegenError> {
    let annotated = lower_continuations_with_profile(program, granularity)?;
    let optimized = optimize_annotated_bf(&annotated);
    Ok(optimized.profile_artifact(false))
}

/// Compile an unbounded-tape artifact with provenance sidecar metadata.
pub fn compile_continuations_unbounded_with_profile(
    program: &ContinuationProgram,
    granularity: ProfileGranularity,
) -> Result<CompiledProfileArtifact, AbiCodegenError> {
    let annotated = lower_continuations_unbounded_with_profile(program, granularity)?;
    let optimized = optimize_annotated_bf(&annotated);
    Ok(optimized.profile_artifact(false))
}

/// Compile continuation IR without enforcing the standard 30,000-cell tape.
pub fn compile_continuations_unbounded(
    program: &ContinuationProgram,
) -> Result<String, AbiCodegenError> {
    Ok(optimize_bf(&lower_continuations_unbounded(program)?).to_source())
}

/// Lower continuation IR to BF IR with the default ABI configuration.
pub fn lower_continuations(program: &ContinuationProgram) -> Result<BfProgram, AbiCodegenError> {
    lower_continuations_with_options(program, AbiConfig::default(), false)
}

/// Lower continuation IR to provenance-carrying BF IR.
pub fn lower_continuations_with_profile(
    program: &ContinuationProgram,
    granularity: ProfileGranularity,
) -> Result<AnnotatedBfProgram, AbiCodegenError> {
    lower_continuations_annotated_with_options(
        program,
        AbiConfig::default(),
        granularity,
        AbiCodegenOptions::default(),
    )
}

/// Lower continuation IR to provenance-carrying BF IR without the standard
/// tape-capacity check.
pub fn lower_continuations_unbounded_with_profile(
    program: &ContinuationProgram,
    granularity: ProfileGranularity,
) -> Result<AnnotatedBfProgram, AbiCodegenError> {
    lower_continuations_annotated_with_options(
        program,
        AbiConfig::default(),
        granularity,
        AbiCodegenOptions {
            unlimited_tape: true,
            ..Default::default()
        },
    )
}

/// Lower continuation IR without enforcing the standard 30,000-cell tape.
pub fn lower_continuations_unbounded(
    program: &ContinuationProgram,
) -> Result<BfProgram, AbiCodegenError> {
    lower_continuations_with_options(program, AbiConfig::default(), false)
}

/// Lower continuation IR using an explicitly selected ABI chunk geometry.
pub fn lower_continuations_with_config(
    program: &ContinuationProgram,
    config: AbiConfig,
) -> Result<BfProgram, AbiCodegenError> {
    lower_continuations_with_options(program, config, false)
}

fn lower_continuations_with_options(
    program: &ContinuationProgram,
    config: AbiConfig,
    check_capacity: bool,
) -> Result<BfProgram, AbiCodegenError> {
    Ok(lower_continuations_annotated_with_options(
        program,
        config,
        ProfileGranularity::Abi,
        AbiCodegenOptions {
            unlimited_tape: !check_capacity,
            ..Default::default()
        },
    )?
    .into_plain())
}

fn lower_continuations_annotated_with_options(
    program: &ContinuationProgram,
    config: AbiConfig,
    granularity: ProfileGranularity,
    options: AbiCodegenOptions,
) -> Result<AnnotatedBfProgram, AbiCodegenError> {
    let options = if options.uniform_frames {
        AbiCodegenOptions {
            left_stack: true,
            bit_pc: true,
            shared_global_pool: true,
            array_portal: true,
            static_frames: false,
            region_emission: false,
            ..options
        }
    } else {
        options
    };
    match lower_continuations_annotated_with_plans(program, config, granularity, options) {
        Err(
            AbiCodegenError::ContinuationIdsExhausted
            | AbiCodegenError::Layout(
                FrameLayoutError::FrameTooLarge { .. }
                | FrameLayoutError::MainFrameDoesNotFit { .. },
            )
            | AbiCodegenError::StaticLayout(StaticLayoutError::StaticAreaTooLarge { .. }),
        ) if options.static_frames => lower_continuations_annotated_with_plans(
            program,
            config,
            granularity,
            AbiCodegenOptions {
                static_frames: false,
                ..options
            },
        ),
        result => result,
    }
}

fn lower_continuations_annotated_with_plans(
    program: &ContinuationProgram,
    config: AbiConfig,
    granularity: ProfileGranularity,
    options: AbiCodegenOptions,
) -> Result<AnnotatedBfProgram, AbiCodegenError> {
    let config = config
        .with_frame_capacity_check(!options.unlimited_tape)
        .with_left_stack(options.left_stack)
        .with_bit_pc(options.bit_pc)
        .with_frontier(
            options.bit_pc
                && std::env::var("BFC_EVAL_FRONTIER_ABI").as_deref() != Ok("0")
                && std::env::var("BFC_EVAL_UNIFIED_OUTBOX").as_deref() != Ok("0"),
        );
    if options.left_stack && !config.frontier() {
        return Err(AbiCodegenError::InvalidStackLayout(
            "left stack requires frontier bit-PC",
        ));
    }
    let exit_zeros = if std::env::var("BFC_EVAL_ZERO_CLEANUP").as_deref() != Ok("0")
        && config.frontier()
        && options.left_stack
        && !options.uniform_frames
        && !options.static_frames
        && !options.region_emission
        && !matches!(
            std::env::var("BFC_EVAL_DIRECT_BINDINGS").as_deref(),
            Ok("1" | "2")
        ) {
        known_zero::Plan::new(program)
    } else {
        known_zero::Plan::default()
    };
    let pooled = (options.left_stack && options.shared_global_pool && options.array_portal)
        .then(|| global_pool::lower(program, options.pool_bounds_checks))
        .transpose()?;
    let program = pooled.as_ref().unwrap_or(program);
    let wide_array = wide_array::Plan::new(program, pooled.is_some())?;
    let program = &wide_array.program;
    // The default follows the selected ABI. A legacy byte/context ablation
    // must stay usable without requiring callers to override two options.
    let array_portal = (options.array_portal && config.frontier() && !options.uniform_frames)
        .then(|| {
            array_portal::Plan::new(
                program,
                options.nibble_transfer,
                options.static_frames,
                options.left_stack,
            )
        })
        .transpose()?;
    let program = array_portal.as_ref().map_or(program, |p| &p.program);
    // Normalize imported/direct and private generated CIR before layout and
    // liveness, so the emitter never needs to infer a test from a byte copy.
    let predicates = crate::cir::nonzero::recognize(program);
    let program = predicates.as_ref();
    // Old global portals retain route metadata across dispatch. Pooled paths
    // use only decomposition scratch, which fits in the consumed PC packet.
    let config = config.with_transient_route(
        config.frontier()
            && options.left_stack
            && !options.uniform_frames
            && !crate::backend::layout_plan::has_global_portal(program),
    );
    let config = config.with_array_portal(
        array_portal
            .as_ref()
            .is_some_and(|p| !p.accessors.is_empty())
            || !wide_array.accessors.is_empty(),
    );
    // With no legacy/array accessor sharing the global pages, wide helpers
    // keep all control on the ordinary stack. Reclaim unused PC header cells.
    let config = config.with_wide_portal_header(
        pooled.is_some()
            && !wide_array.accessors.is_empty()
            && array_portal
                .as_ref()
                .is_none_or(|p| p.accessors.iter().all(|a| a.owner.is_some())),
    );
    if config.chunk_cells() != 16
        && (array_portal
            .as_ref()
            .is_some_and(|p| p.accessors.iter().any(|a| a.owner.is_none()))
            || crate::backend::layout_plan::has_global_portal(program))
    {
        return Err(AbiCodegenError::InvalidStackLayout(
            "wide stack chunks require pooled global portals",
        ));
    }
    let config = config.with_array_portal_buffer(
        array_portal
            .as_ref()
            .and_then(|p| {
                p.accessors
                    .iter()
                    .filter(|a| a.width > 1 && !p.iterative_aggregate)
                    .map(|a| a.width)
                    .max()
                    .map(|width| {
                        if p.slide_aggregate {
                            let dense_cells = width + if width > 8 { width + 1 } else { 0 };
                            // Dense page buffers may use their internal chunk
                            // heads too. Include the first unused head, then
                            // reserve exactly enough physical chunks.
                            (dense_cells + 1).div_ceil(config.stride()) * config.chunk_cells()
                        } else {
                            width
                        }
                    })
            })
            .unwrap_or(0)
            .max(wide_array.buffer_cells(config.global_storage())),
    );
    let config = config.with_array_portal_root_buffer(
        array_portal
            .as_ref()
            .filter(|p| p.iterative_aggregate)
            .and_then(|p| {
                p.accessors
                    .iter()
                    .filter(|a| a.width > 1)
                    .map(|a| a.width + 32)
                    .max()
            })
            .unwrap_or(0),
    );
    let check_capacity = !options.unlimited_tape;
    let mut regions = options.region_emission.then(|| RegionPlan::new(program));
    if let (Some(regions), Some(plan)) = (&mut regions, &array_portal) {
        for accessor in &plan.accessors {
            regions.entries.insert(accessor.resume);
            regions.regions.remove(&accessor.entry);
        }
    }
    if let Some(regions) = &mut regions {
        for a in &wide_array.accessors {
            regions.entries.insert(a.entry);
            regions.regions.remove(&a.entry);
        }
    }
    let static_layout = if options.left_stack {
        let ingress = if array_portal
            .as_ref()
            .is_some_and(|p| p.dedicated && p.accessors.iter().any(|a| a.owner.is_none()))
        {
            1 + usize::from(options.nibble_transfer) + config.array_portal_root_chunks()
        } else if options.nibble_transfer
            && array_portal
                .as_ref()
                .is_some_and(|p| p.accessors.iter().any(|a| a.owner.is_none()))
        {
            1
        } else {
            0
        };
        StaticLayout::new_left(
            config,
            program.globals(),
            check_capacity,
            options.anchor_bank,
            ingress + 2,
            options.stack_cells,
        )?
    } else if array_portal
        .as_ref()
        .is_some_and(|p| p.dedicated && p.accessors.iter().any(|a| a.owner.is_none()))
    {
        StaticLayout::new_with_array_portal_packets(
            config,
            program.globals(),
            check_capacity,
            options.anchor_bank,
            options.nibble_transfer,
        )?
    } else if options.nibble_transfer
        && array_portal
            .as_ref()
            .is_some_and(|p| p.accessors.iter().any(|a| a.owner.is_none()))
    {
        StaticLayout::new_with_array_portal_ingress(
            config,
            program.globals(),
            check_capacity,
            options.anchor_bank,
        )?
    } else if options.anchor_bank {
        StaticLayout::new_with_anchor_bank(config, program.globals(), check_capacity)?
    } else if check_capacity {
        StaticLayout::new(config, program.globals())?
    } else {
        StaticLayout::new_unbounded(config, program.globals())?
    };
    let mut fixed_functions = if options.static_frames {
        crate::cir::analysis::call_graph::global_context_functions(program)
    } else {
        HashSet::new()
    };
    if let Some(plan) = &array_portal {
        for accessor in &plan.accessors {
            if accessor
                .owner
                .is_some_and(|owner| fixed_functions.contains(&owner))
            {
                fixed_functions.insert(accessor.function);
            }
        }
        if plan.local_return
            && let Some(regions) = &mut regions
        {
            // These returns are selected inside the portal kernel. Keep the
            // private CIR node for planning, but never emit an unreachable
            // second copy as a global dispatcher destination.
            for accessor in &plan.accessors {
                if accessor.owner.is_none() && fixed_functions.contains(&accessor.function) {
                    regions.entries.remove(&accessor.resume);
                }
            }
        }
    }
    // Reserve transport scratch only in activations that cross into a static
    // context. A wide helper must not widen unrelated recursive/leaf frames.
    let mut boundary_nibbles = HashSet::new();
    if options.nibble_transfer && config.chunk_cells() >= GLOBAL_ROUTE_NIBBLE_CELLS {
        let mut global_helpers = wide_array
            .accessors
            .iter()
            .map(|a| a.function)
            .collect::<HashSet<_>>();
        if let Some(plan) = &array_portal {
            global_helpers.extend(
                plan.accessors
                    .iter()
                    .filter(|a| a.owner.is_none())
                    .map(|a| a.function),
            );
        }
        boundary_nibbles.extend(
            global_helpers
                .iter()
                .copied()
                .filter(|f| !fixed_functions.contains(f)),
        );
        for c in program.continuations() {
            if !fixed_functions.contains(&c.function())
                && c.terminator().callee().is_some_and(|callee| {
                    fixed_functions.contains(&callee) || global_helpers.contains(&callee)
                })
            {
                boundary_nibbles.insert(c.function());
            }
        }
    }
    if !boundary_nibbles.is_empty() {
        // Fixed callees can reuse route scratch for replies to dynamic callers.
        // An otherwise transport-free leaf still benefits on that return path.
        boundary_nibbles.extend(fixed_functions.iter().copied());
    }
    let return_buffers = (options.bit_pc
        && std::env::var("BFC_EVAL_UNIFIED_OUTBOX").as_deref() != Ok("0"))
    .then(|| {
        if let Some(plan) = &array_portal {
            return_buffer::ReturnBufferPlan::with_portal_requests(program, &plan.dedicated_requests)
        } else {
            return_buffer::ReturnBufferPlan::new(program)
        }
    });
    let local_headers = (config.frontier() && array_portal.is_none())
        .then(|| crate::backend::layout_plan::local_portal_regions(program));
    let make_layouts = |regions: Option<&RegionPlan>| {
        let mut layouts = build_layouts_for_codegen(
            program,
            config,
            regions,
            options.inplace_compare,
            &boundary_nibbles,
            options.static_frames,
        )?;
        if let Some(plan) = &array_portal {
            for (function, layout) in &mut layouts {
                layout.frame.set_local_array_portals(
                    plan.legacy_locals
                        .get(function)
                        .unwrap_or(&Default::default()),
                )?;
            }
        } else if let Some(local_headers) = &local_headers {
            for (function, layout) in &mut layouts {
                layout.frame.set_local_array_portals(
                    local_headers.get(function).unwrap_or(&Default::default()),
                )?;
            }
        }
        if let Some(plan) = &return_buffers {
            for (function, layout) in &mut layouts {
                layout.frame.unify_return_buffer(
                    plan.outbox_cells.get(function).copied().unwrap_or(0),
                    plan.scalar_functions.contains(function),
                    if fixed_functions.contains(function) {
                        match program.function(*function).unwrap().return_type() {
                            ValueType::Cell => 1,
                            ValueType::Array(cells) | ValueType::Aggregate { cells }
                                if cells > 0 =>
                            {
                                cells + plan.aggregate_prefix
                            }
                            _ => 0,
                        }
                    } else {
                        0
                    },
                    plan.aggregate_prefix,
                    plan.portal_functions.contains(function),
                )?;
            }
        }
        if check_capacity && !config.left_stack() {
            layouts[&program.main()]
                .frame
                .validate_main_capacity(static_layout.anchor_head())?;
        }
        Ok::<_, AbiCodegenError>(layouts)
    };
    let mut layouts = match make_layouts(regions.as_ref()) {
        Ok(layouts) => layouts,
        Err(_) if regions.is_some() => {
            // Region scratch must not make previously valid programs fail to
            // fit. Use the ordinary backend and retain its precise errors.
            regions = None;
            make_layouts(None)?
        }
        Err(error) => return Err(error),
    };
    let function_scratch = if config.frontier() {
        FunctionScratchLayout::Packet
    } else if !options.bit_pc || std::env::var("BFC_EVAL_RESUME_LOCALS").as_deref() == Ok("1") {
        // Resume-padding locals may occupy the future callee's bottom PC
        // packet during argument transport. Keep this older layout ablation
        // separate from borrowing that packet for ordinary scratch.
        FunctionScratchLayout::Fixed
    } else {
        match std::env::var("BFC_EVAL_FUNCTION_SCRATCH").as_deref() {
            Ok("0") => FunctionScratchLayout::Fixed,
            Ok("restore") => FunctionScratchLayout::PacketRestore,
            _ => FunctionScratchLayout::Packet,
        }
    };
    for layout in layouts.values_mut() {
        layout.frame.set_function_scratch(function_scratch);
    }
    let make_plans = |shared: bool, layouts: &HashMap<FunctionId, FunctionLayout>| {
        let mut portal = if options.uniform_frames {
            PortalPlan::empty()
        } else if shared && !options.bit_pc {
            PortalPlan::with_fixed_contexts(program, true, &fixed_functions)?
        } else {
            PortalPlan::with_frame_returns(program, false)?
        };
        if options.bit_pc {
            portal.specialize_bit_accessors(program, &fixed_functions)?;
        }
        // Static planning reserves tape and may allocate caller return gates
        // after portal IDs. Retry from the original layout on ID exhaustion.
        let mut storage = static_layout.clone();
        let fixed = options
            .static_frames
            .then(|| {
                StaticFramePlan::new(
                    program,
                    layouts,
                    &portal,
                    &mut storage,
                    check_capacity,
                    &fixed_functions,
                )
            })
            .transpose()?;
        Ok::<_, AbiCodegenError>((portal, fixed, storage))
    };
    let (mut portal, mut fixed, mut planned_storage) =
        make_plans(true, &layouts).or_else(|error| {
            if matches!(error, AbiCodegenError::ContinuationIdsExhausted) {
                // Shared transport must not reject a program whose generic portal
                // and fixed call/return gates fit the hidden-ID budget together.
                make_plans(false, &layouts)
            } else {
                Err(error)
            }
        })?;
    let mut dispatch_encoding =
        DispatchEncoding::with_fixed_frames(program, &portal, regions.as_ref(), fixed.as_ref());
    if options.bit_pc {
        dispatch_encoding.enable_bits();
        // Resolve the private bit width after portal and fixed-resume IDs exist.
        // Frontier functions reserve those bits plus one zero and pack the
        // remaining lanes. The older context layout remains an ablation.
        let packing = std::env::var("BFC_EVAL_RESUME_LOCALS").unwrap_or_else(|_| "header".into());
        if config.frontier() && !options.uniform_frames {
            let mut dynamic = crate::backend::layout_plan::local_portal_regions(program);
            let mut indexed_arrays =
                HashMap::<FunctionId, BTreeSet<crate::FrameAggregateId>>::new();
            let predicates = if options.inplace_compare {
                crate::backend::layout_plan::aggregate_truth_regions(program)
            } else {
                Default::default()
            };
            if let Some(plan) = &array_portal {
                for accessor in &plan.accessors {
                    if let (Some(owner), AggregateRegion::Frame(aggregate)) =
                        (accessor.owner, accessor.region)
                    {
                        dynamic.entry(owner).or_default().insert(aggregate);
                        // A single-page countdown addresses fields statically
                        // and never touches its virtual base head. Multi-page
                        // scans and legacy headers retain aligned geometry.
                        if accessor.width == 1 && accessor.cells <= 256 {
                            indexed_arrays.entry(owner).or_default().insert(aggregate);
                        }
                    }
                }
            }
            for (function, layout) in &mut layouts {
                layout
                    .frame
                    .pack_frontier_locals(dispatch_encoding.bit_width)?;
                // Accessor aggregates are physical wire packets, including
                // markers in their padding. Ordinary static fields are not.
                if !array_portal
                    .as_ref()
                    .is_some_and(|plan| plan.accessors.iter().any(|a| a.function == *function))
                {
                    layout.frame.pack_frame_aggregates(
                        dynamic.get(function).unwrap_or(&Default::default()),
                        predicates.get(function).unwrap_or(&Default::default()),
                        indexed_arrays.get(function).unwrap_or(&Default::default()),
                    )?;
                    layout.frame.pack_resume_outbox();
                }
            }
            (portal, fixed, planned_storage) = make_plans(false, &layouts)?;
            let mut encoding = DispatchEncoding::with_fixed_frames(
                program,
                &portal,
                regions.as_ref(),
                fixed.as_ref(),
            );
            encoding.enable_bits();
            assert_eq!(encoding.bit_width, dispatch_encoding.bit_width);
            dispatch_encoding = encoding;
        } else if !options.uniform_frames && matches!(packing.as_str(), "1" | "header") {
            let mut changed = false;
            let header = std::env::var("BFC_EVAL_HEADER_LOCALS").as_deref() != Ok("0")
                && std::env::var("BFC_EVAL_TRANSIENT_COMPARE").as_deref() != Ok("0");
            let pc_locals = std::env::var("BFC_EVAL_PC_LOCALS").unwrap_or_else(|_| "1".into());
            for (function, layout) in &mut layouts {
                changed |= if header {
                    let bits = if packing == "header" {
                        16
                    } else {
                        dispatch_encoding.bit_width
                    };
                    // Reuse retired PC fields even on dynamic Anchor16 routes.
                    // Phase wraps can cost short scans, but smaller frames
                    // reduce coarse scans at every recursive depth. "auto"
                    // retains the former conservative policy for evaluation.
                    let extra_pc_fields = pc_locals == "1"
                        || (pc_locals == "auto"
                            && (!options.anchor_bank || fixed_functions.contains(function)));
                    if extra_pc_fields {
                        layout.frame.pack_bit_context_locals(
                            bits,
                            std::env::var("BFC_EVAL_HEAD_ACTIVE").as_deref() != Ok("0"),
                        )?
                    } else {
                        layout.frame.pack_abi_locals(bits, true)?
                    }
                } else if packing == "1" {
                    layout
                        .frame
                        .pack_resume_locals(dispatch_encoding.bit_width)?
                } else {
                    false
                };
            }
            if changed {
                // Hidden IDs and therefore bit width do not depend on frame
                // sizes. Recompute fixed addresses after shrinking activations.
                (portal, fixed, planned_storage) = make_plans(false, &layouts)?;
                let mut packed_encoding = DispatchEncoding::with_fixed_frames(
                    program,
                    &portal,
                    regions.as_ref(),
                    fixed.as_ref(),
                );
                packed_encoding.enable_bits();
                assert_eq!(packed_encoding.bit_width, dispatch_encoding.bit_width);
                dispatch_encoding = packed_encoding;
            }
        }
    }
    let (config, static_layout) = if options.uniform_frames {
        uniform::configure(
            program,
            &mut layouts,
            config,
            dispatch_encoding.bit_width,
            options,
        )?
    } else {
        (config, planned_storage)
    };
    // Results may live in the consumed packet tail only for ordinary dynamic
    // left activations. Fixed/region/uniform and portal wire ABIs stay separate.
    let retain_callee_results = config.left_stack()
        && config.frontier()
        && !config.uniform_frames()
        && fixed.is_none()
        && regions.is_none()
        && std::env::var("BFC_EVAL_CALLEE_RESULTS").as_deref() != Ok("0")
        && !matches!(
            std::env::var("BFC_EVAL_DIRECT_BINDINGS").as_deref(),
            Ok("1" | "2")
        );
    if retain_callee_results {
        for (&function, layout) in &mut layouts {
            if let Some(slot) = retained_results::preferred_source(program, function) {
                layout.frame.prefer_resume_result(slot);
            }
        }
    }
    let mut emitter = AbiEmitter::new(
        program,
        &layouts,
        &static_layout,
        &portal,
        config,
        granularity,
    );
    emitter.return_buffers = return_buffers;
    emitter.array_portal = array_portal.as_ref();
    emitter.wide_array = Some(&wide_array);
    if let Some(plan) = &array_portal {
        let indices = plan
            .shifted_indices
            .iter()
            .map(|(&id, index)| (id, index.source))
            .collect();
        let payloads = program
            .continuations()
            .iter()
            .filter_map(|c| {
                let Terminator::Call { callee, .. } = c.terminator() else {
                    return None;
                };
                plan.accessors
                    .iter()
                    .find(|a| a.function == *callee && a.owner == Some(c.function()))
                    .map(|a| (c.id(), a.region))
            })
            .collect();
        emitter.lifetime = lifetime::Plan::with_portal_payload_reads(
            program,
            &plan.dedicated_requests,
            &indices,
            &payloads,
        );
    }
    emitter.nibble_transfer = options.nibble_transfer;
    emitter.exit_zeros = exit_zeros;
    emitter.inplace_compare = options.inplace_compare;
    emitter.regions = regions.as_ref();
    emitter.fixed = fixed.as_ref();
    emitter.dispatch_encoding = dispatch_encoding;
    if retain_callee_results && std::env::var("BFC_EVAL_CALLEE_RESULTS").as_deref() != Ok("swap") {
        emitter.retained_results = retained_results::Plan::new(&emitter);
        let aggregate_mode = std::env::var("BFC_EVAL_CALLEE_AGGREGATES");
        if aggregate_mode.as_deref() != Ok("0")
            && (options.nibble_transfer || aggregate_mode.as_deref() == Ok("1"))
        {
            emitter.retained_aggregates = retained_aggregates::Plan::new(&emitter);
        }
    }
    let mut initialization_attributes = fixed
        .as_ref()
        .map_or_else(BTreeMap::new, StaticFramePlan::profile_attributes);
    if !emitter.retained_results.callees.is_empty() {
        initialization_attributes.insert(
            "retained_result_callees".into(),
            emitter.retained_results.callees.len().to_string(),
        );
        initialization_attributes.insert(
            "retained_result_resumes".into(),
            emitter.retained_results.resumes.len().to_string(),
        );
    }
    if !emitter.retained_aggregates.callees.is_empty() {
        initialization_attributes.insert(
            "retained_aggregate_callees".into(),
            emitter.retained_aggregates.callees.len().to_string(),
        );
        initialization_attributes.insert(
            "retained_aggregate_leaves".into(),
            emitter
                .retained_aggregates
                .callees
                .values()
                .flatten()
                .filter(|v| v.is_some())
                .count()
                .to_string(),
        );
    }
    if config.uniform_frames() {
        initialization_attributes.insert("uniform_frame_cells".into(), config.stride().to_string());
        initialization_attributes.insert(
            "resume_pc_bits".into(),
            emitter.dispatch_encoding.bit_width.to_string(),
        );
    }
    emitter.with_profile_attributes(
        "abi",
        "abi.initialization",
        "ABI initialization",
        initialization_attributes,
        |emitter| emitter.initialize_main(check_capacity),
    )?;
    emitter.output = crate::bf::optimizer::optimize_initialization(&emitter.output);
    emitter.with_profile_site("abi", "abi.dispatcher", "ABI dispatcher", |emitter| {
        emitter.emit_dispatcher()
    })?;
    Ok(AnnotatedBfProgram::new(emitter.output, emitter.sites))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiCodegenError {
    GlobalPoolValidation(crate::ContinuationIrError),
    InvalidStackLayout(&'static str),
    Layout(FrameLayoutError),
    StaticLayout(StaticLayoutError),
    MissingFunctionLayout {
        function: FunctionId,
    },
    ContinuationIdsExhausted,
    /// The private byte-PC encoding must contain contiguous high-byte pages.
    SparseDispatchPages,
    /// Each occupied byte-PC page must contain contiguous low-byte entries.
    SparseDispatchPage {
        page: u8,
    },
    /// Legacy diagnostic retained for API compatibility; this combination is supported.
    AnchorBankWithStaticFrames,
    /// Legacy diagnostic retained for API compatibility; this combination is supported.
    BitPcWithStaticFrames,
    /// Legacy diagnostic retained for API compatibility; non-frontier contexts
    /// now select the legacy portal automatically.
    ArrayPortalRequiresFrontier,
}

impl fmt::Display for AbiCodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GlobalPoolValidation(error) => {
                write!(f, "invalid shared global pool lowering: {error}")
            }
            Self::InvalidStackLayout(detail) => write!(f, "invalid stack layout: {detail}"),
            Self::Layout(error) => error.fmt(f),
            Self::StaticLayout(error) => error.fmt(f),
            Self::MissingFunctionLayout { function } => {
                write!(f, "function {} has no ABI frame layout", function.index())
            }
            Self::ContinuationIdsExhausted => {
                write!(f, "ABI helpers exhaust the 16-bit continuation ID space")
            }
            Self::SparseDispatchPages => {
                write!(f, "internal ABI error: sparse dispatcher high-byte pages")
            }
            Self::SparseDispatchPage { page } => {
                write!(
                    f,
                    "internal ABI error: sparse dispatcher low-byte entries in page {page}"
                )
            }
            Self::BitPcWithStaticFrames => write!(
                f,
                "experimental bit PC currently requires --disable-static-frames"
            ),
            Self::ArrayPortalRequiresFrontier => {
                write!(f, "experimental array portals require frontier bit-PC")
            }
            Self::AnchorBankWithStaticFrames => {
                write!(
                    f,
                    "anchor bank cannot be combined with experimental static frames"
                )
            }
        }
    }
}

impl Error for AbiCodegenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::GlobalPoolValidation(error) => Some(error),
            Self::InvalidStackLayout(_) => None,
            Self::Layout(error) => Some(error),
            Self::StaticLayout(error) => Some(error),
            Self::MissingFunctionLayout { .. }
            | Self::ContinuationIdsExhausted
            | Self::SparseDispatchPages
            | Self::SparseDispatchPage { .. }
            | Self::AnchorBankWithStaticFrames
            | Self::BitPcWithStaticFrames
            | Self::ArrayPortalRequiresFrontier => None,
        }
    }
}

impl From<FrameLayoutError> for AbiCodegenError {
    fn from(error: FrameLayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<StaticLayoutError> for AbiCodegenError {
    fn from(error: StaticLayoutError) -> Self {
        Self::StaticLayout(error)
    }
}

const ROUTE_OFFSET_LOW: usize = 0;
// Separate lanes distinguish the canonical anchor from the return phase.
const ANCHOR_BREADCRUMB: isize = 1;
const ANCHOR_GUIDE: isize = 2;

/// Resolve one digit of the phase within the sixteen-anchor bank. Each level
/// has immutable guide flags and a private return breadcrumb; the coarse
/// stack heads remain untouched. The legacy sixteen-way scan is one level.
#[derive(Clone, Copy)]
struct AnchorLevel {
    step: usize,
    radix: usize,
    breadcrumb: isize,
    guide: isize,
}

fn anchor_levels(radix: usize) -> Vec<AnchorLevel> {
    assert!(matches!(radix, 2 | 4 | 16));
    let mut levels = Vec::new();
    let mut step = 1;
    while step < 16 {
        let breadcrumb = ANCHOR_BREADCRUMB + 2 * levels.len() as isize;
        levels.push(AnchorLevel {
            step,
            radix,
            breadcrumb,
            guide: breadcrumb + ANCHOR_GUIDE - ANCHOR_BREADCRUMB,
        });
        step *= radix;
    }
    levels
}
const ROUTE_OFFSET_HIGH: usize = 1;
const ROUTE_VALUE: usize = 2;
const ROUTE_ACCESSOR_LOW: usize = 3;
const ROUTE_ACCESSOR_HIGH: usize = 4;
const ROUTE_RESUME_LOW: usize = 5;
const ROUTE_RESUME_HIGH: usize = 6;
const ROUTE_SCRATCH_START: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Location {
    /// Offset from the current function's dispatch-context base.
    Relative(isize),
    /// Absolute position in the static prefix.
    Global(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavigationOrigin {
    Frontier,
    ContextHead,
}

impl NavigationOrigin {
    fn for_config(config: AbiConfig) -> Self {
        if config.frontier() {
            Self::Frontier
        } else {
            Self::ContextHead
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PcPacket {
    KnownZero,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UniformLanding {
    Body,
    Packet,
}

struct AbiEmitter<'a> {
    program: &'a ContinuationProgram,
    lifetime: lifetime::Plan<'a>,
    exit_zeros: known_zero::Plan,
    zero_return: Option<ContinuationId>,
    return_buffers: Option<return_buffer::ReturnBufferPlan>,
    retained_results: retained_results::Plan,
    retained_value: Option<(FunctionId, isize)>,
    retained_aggregates: retained_aggregates::Plan,
    retained_outbox: Option<(FunctionId, Vec<Option<isize>>)>,
    layouts: &'a HashMap<FunctionId, FunctionLayout>,
    static_layout: &'a StaticLayout,
    portal: &'a PortalPlan,
    array_portal: Option<&'a array_portal::Plan>,
    wide_array: Option<&'a wide_array::Plan>,
    shared_array_requests: HashMap<FunctionId, Option<Vec<array_portal::SharedRequest>>>,
    regions: Option<&'a RegionPlan>,
    fixed: Option<&'a StaticFramePlan>,
    /// Known absolute origin of function-relative operations in this entry.
    /// Dispatcher and dynamic recursive entries retain the common relative ABI.
    fixed_context: Option<usize>,
    dispatch_encoding: DispatchEncoding,
    config: AbiConfig,
    output: Vec<AnnotatedBfInstruction>,
    sites: ProfileSiteTable,
    site_stack: Vec<bf_profiling::ProfileSiteId>,
    /// Structural path of the frame instruction currently being emitted.
    ///
    /// Frame instructions do not have IDs of their own, so their position in
    /// the continuation body is part of the stable profile identity.  The
    /// named segments distinguish nested loop and branch bodies that would
    /// otherwise share the same numeric index.
    instruction_path: Vec<String>,
    granularity: ProfileGranularity,
    /// Physical during initialization; context-base-relative in dispatcher.
    position: isize,
    branch_temporary_depth: usize,
    /// Active native soft loops; all close before a terminal changes context.
    region_loops: Vec<(ContinuationId, Location)>,
    direct_regions: DirectRegionState,
    nibble_transfer: bool,
    /// Opt-in size experiment; moving payload loops add runtime guards.
    wide_payload_slide: bool,
    anchor_levels: Vec<AnchorLevel>,
    /// Proven only at a consumed bit dispatch leaf. Any PC write invalidates
    /// this fact conservatively, including writes in captured alternate paths.
    pc_packet: PcPacket,
    /// The allocated context head doubles as the dispatch-loop guard.
    head_active: bool,
    /// Ordinary frontier versus the separate temporary portal header.
    navigation_origin: NavigationOrigin,
    /// A bound bit accessor knows the size of its selected payload region.
    bit_portal_cells: Option<usize>,
    /// A shared bit accessor executes above two temporary chunks while its
    /// request and nibble scratch still belong to the original caller.
    bit_route_bias: isize,
    nibble_portals: bool,
    fixed_nibble_portals: bool,
    direct_fixed_portal_requests: bool,
    shared_fixed_portal_requests: bool,
    inplace_compare: bool,
    current_source: Option<SourceSpan>,
    uniform_body: bool,
    uniform_landing: UniformLanding,
}

impl<'a> AbiEmitter<'a> {
    fn new(
        program: &'a ContinuationProgram,
        layouts: &'a HashMap<FunctionId, FunctionLayout>,
        static_layout: &'a StaticLayout,
        portal: &'a PortalPlan,
        config: AbiConfig,
        granularity: ProfileGranularity,
    ) -> Self {
        let dispatch_encoding = DispatchEncoding::new(program, portal);
        let mut sites = ProfileSiteTable::with_root("BFC artifact");
        if !matches!(granularity, ProfileGranularity::Abi) {
            sites.set_source_files(
                program
                    .source_files()
                    .iter()
                    .map(|file| bf_profiling::ProfileFile {
                        id: file.id,
                        path: file.path.clone(),
                    })
                    .collect(),
            );
        }
        Self {
            program,
            lifetime: lifetime::Plan::new(program),
            exit_zeros: known_zero::Plan::default(),
            zero_return: None,
            return_buffers: None,
            retained_results: retained_results::Plan::default(),
            retained_value: None,
            retained_aggregates: retained_aggregates::Plan::default(),
            retained_outbox: None,
            layouts,
            static_layout,
            portal,
            array_portal: None,
            wide_array: None,
            shared_array_requests: HashMap::new(),
            regions: None,
            fixed: None,
            fixed_context: None,
            dispatch_encoding,
            config,
            output: Vec::new(),
            sites,
            site_stack: vec![bf_profiling::ProfileSiteId(0)],
            instruction_path: Vec::new(),
            granularity,
            position: 0,
            branch_temporary_depth: 0,
            region_loops: Vec::new(),
            direct_regions: DirectRegionState::default(),
            nibble_transfer: false,
            wide_payload_slide: std::env::var("BFC_EVAL_WIDE_PAYLOAD_SLIDE").as_deref() == Ok("1"),
            anchor_levels: anchor_levels(match std::env::var("BFC_EVAL_ANCHOR_RADIX").as_deref() {
                Ok("2") => 2,
                Ok("4") => 4,
                Ok("16" | "0") => 16,
                _ if config.bit_pc() => 4,
                _ => 16,
            }),
            pc_packet: PcPacket::Unknown,
            head_active: config.bit_pc()
                && (config.frontier()
                    || std::env::var("BFC_EVAL_HEAD_ACTIVE").as_deref() != Ok("0")),
            navigation_origin: NavigationOrigin::for_config(config),
            bit_portal_cells: None,
            bit_route_bias: 0,
            // Retain offset digits only when request transport already splits
            // them. The forced fixed-context path is an evaluation ablation;
            // adding decomposition there costs more than countdown saves.
            nibble_portals: std::env::var("BFC_EVAL_PORTAL_NIBBLES").as_deref() != Ok("0"),
            fixed_nibble_portals: std::env::var("BFC_EVAL_PORTAL_NIBBLES")
                .is_ok_and(|v| v == "global"),
            direct_fixed_portal_requests: std::env::var("BFC_EVAL_PORTAL_DIRECT_STAGE").as_deref()
                == Ok("1"),
            // Shared fixed-origin pulls avoid both route transport and
            // callsite duplication. Keep route/callsite forms for ablation.
            shared_fixed_portal_requests: !matches!(
                std::env::var("BFC_EVAL_PORTAL_DIRECT_STAGE").as_deref(),
                Ok("0" | "1")
            ),
            inplace_compare: false,
            current_source: None,
            uniform_body: false,
            uniform_landing: UniformLanding::Body,
        }
    }
}
