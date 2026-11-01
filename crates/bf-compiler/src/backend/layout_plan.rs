//! Shared frame-layout planning and cost estimation, independent of BF emission.

use super::frame_layout::{AbiConfig, FrameLayout, FrameLayoutError};
use super::regions::{RegionPlan, maximum_branch_depth};
use crate::{
    Address, AggregateRegion, ContinuationProgram, FrameInstruction, FrameSlot, FunctionId,
    Terminator,
};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(crate) const GLOBAL_ROUTE_NIBBLE_CELLS: usize = 16;

/// Local regions whose runtime index requires the legacy page header.
/// Statically addressed structs and arrays need only their payload chunks.
pub(crate) fn local_portal_regions(
    program: &ContinuationProgram,
) -> HashMap<FunctionId, BTreeSet<crate::FrameAggregateId>> {
    let mut regions = HashMap::<_, BTreeSet<_>>::new();
    for c in program.continuations() {
        let region = match *c.terminator() {
            Terminator::ArrayLoad { array, .. } | Terminator::ArrayStore { array, .. } => array,
            Terminator::AggregateLoad { source, .. } => source,
            Terminator::AggregateStore { destination, .. } => destination,
            Terminator::AggregateExchange { region, .. } => region,
            _ => continue,
        };
        if let AggregateRegion::Frame(aggregate) = region {
            regions.entry(c.function()).or_default().insert(aggregate);
        }
    }
    regions
}

#[derive(Debug)]
pub(crate) struct FunctionLayout {
    pub(crate) frame: FrameLayout,
    pub(crate) branch_temporary_start: usize,
    pub(crate) region_selector: Option<FrameSlot>,
    pub(crate) portal_temporary_start: usize,
    pub(crate) portal_temporary_cells: usize,
    pub(crate) portal_response: Option<FrameSlot>,
}

#[cfg(test)]
pub(crate) fn build_layouts(
    program: &ContinuationProgram,
    config: AbiConfig,
) -> Result<HashMap<FunctionId, FunctionLayout>, FrameLayoutError> {
    build_layouts_with_regions(program, config, None)
}

#[cfg(test)]
pub(crate) fn build_layouts_with_regions(
    program: &ContinuationProgram,
    config: AbiConfig,
    regions: Option<&RegionPlan>,
) -> Result<HashMap<FunctionId, FunctionLayout>, FrameLayoutError> {
    build_layouts_for_codegen(program, config, regions, false, &HashSet::new(), false)
}

/// Apply optional physical guards after compact planning. Inlining cost
/// estimates keep using build_layouts_with_route and therefore do not change.
pub(crate) fn build_layouts_for_codegen(
    program: &ContinuationProgram,
    config: AbiConfig,
    regions: Option<&RegionPlan>,
    inplace_compare: bool,
    boundary_nibbles: &HashSet<FunctionId>,
    static_frames: bool,
) -> Result<HashMap<FunctionId, FunctionLayout>, FrameLayoutError> {
    // Return payloads use a caller-independent prefix. Keep that prefix for
    // functions receiving call results; leaf functions without transport can reclaim
    // the route chunk in the left layout. Keep the established right layout
    // and legacy shared portals uniform: their return transport benefits from
    // callee-local scratch even when that leaf has no outgoing transfers.
    let uniform_route =
        has_global_portal(program) || (!config.left_stack() && !boundary_nibbles.is_empty());
    let mut route_functions = boundary_nibbles.clone();
    if !route_functions.is_empty() {
        route_functions.insert(program.main());
        route_functions.extend(
            program
                .continuations()
                .iter()
                .filter_map(|c| c.terminator().callee().is_some().then_some(c.function())),
        );
        route_functions.extend(
            program
                .functions()
                .iter()
                .filter_map(|f| (f.outbox_cells() != 0).then_some(f.id())),
        );
    }
    let mut layouts = build_layouts_with_route_selection(program, config, regions, |function| {
        uniform_route || route_functions.contains(&function)
    })?;
    if inplace_compare {
        let mut operands: HashMap<FunctionId, BTreeSet<usize>> = HashMap::new();
        // Extra truth banks would widen dynamic activations and every scan
        // through them. Only grow frames selected for fixed global contexts.
        let fixed = if static_frames {
            crate::cir::analysis::call_graph::global_context_functions(program)
        } else {
            Default::default()
        };
        for continuation in program.continuations() {
            if fixed.contains(&continuation.function()) {
                collect_truth_slots(
                    continuation.body(),
                    operands.entry(continuation.function()).or_default(),
                );
            }
            collect_compare_slots(
                continuation.body(),
                operands.entry(continuation.function()).or_default(),
            );
        }
        for (function, slots) in operands {
            let frame = &mut layouts
                .get_mut(&function)
                .expect("validated continuation function")
                .frame;
            let mut augmented = frame.clone();
            if augmented.reserve_compare_slots(&slots).is_ok() {
                *frame = augmented;
            } else {
                // New guards must not reject a previously valid compare bank.
                let mut original = BTreeSet::new();
                for c in program
                    .continuations()
                    .iter()
                    .filter(|c| c.function() == function)
                {
                    collect_compare_slots(c.body(), &mut original);
                }
                frame.reserve_compare_slots(&original)?;
            }
        }
    }
    Ok(layouts)
}

fn collect_compare_slots(body: &[FrameInstruction], slots: &mut BTreeSet<usize>) {
    for instruction in body {
        match instruction {
            FrameInstruction::Compare {
                left: Address::Frame(left),
                right: Address::Frame(right),
                ..
            }
            | FrameInstruction::SubWithBorrow {
                left: Address::Frame(left),
                right: Address::Frame(right),
                ..
            } if left != right => {
                slots.insert(left.index());
                slots.insert(right.index());
            }
            FrameInstruction::Loop { body, .. } => collect_compare_slots(body, slots),
            FrameInstruction::Branch {
                then_body,
                else_body,
                ..
            } => {
                collect_compare_slots(then_body, slots);
                collect_compare_slots(else_body, slots);
            }
            _ => {}
        }
    }
}

pub(crate) fn has_global_portal(program: &ContinuationProgram) -> bool {
    program
        .continuations()
        .iter()
        .any(|c| is_global_portal(c.terminator()))
}

fn is_global_portal(terminator: &Terminator) -> bool {
    matches!(
        terminator,
        Terminator::ArrayLoad {
            array: AggregateRegion::Global(_),
            ..
        } | Terminator::ArrayStore {
            array: AggregateRegion::Global(_),
            ..
        } | Terminator::AggregateLoad {
            source: AggregateRegion::Global(_),
            ..
        } | Terminator::AggregateStore {
            destination: AggregateRegion::Global(_),
            ..
        } | Terminator::AggregateExchange {
            region: AggregateRegion::Global(_),
            ..
        }
    )
}

pub(crate) fn build_layouts_with_route(
    program: &ContinuationProgram,
    config: AbiConfig,
    regions: Option<&RegionPlan>,
    global_portal: bool,
) -> Result<HashMap<FunctionId, FunctionLayout>, FrameLayoutError> {
    build_layouts_with_route_selection(program, config, regions, |_| global_portal)
}

fn build_layouts_with_route_selection(
    program: &ContinuationProgram,
    config: AbiConfig,
    regions: Option<&RegionPlan>,
    needs_route: impl Fn(FunctionId) -> bool,
) -> Result<HashMap<FunctionId, FunctionLayout>, FrameLayoutError> {
    let mut layouts = HashMap::with_capacity(program.functions().len());
    for function in program.functions() {
        let route_cells = if needs_route(function.id()) {
            GLOBAL_ROUTE_NIBBLE_CELLS
        } else {
            0
        };
        let branch_temporaries = program
            .continuations()
            .iter()
            .filter(|continuation| continuation.function() == function.id())
            .map(|continuation| maximum_branch_depth(continuation.body()))
            .max()
            .unwrap_or(0);
        let region_depth = regions.and_then(|plan| plan.branch_temporaries.get(&function.id()));
        let branch_temporaries = branch_temporaries.max(region_depth.copied().unwrap_or(0));
        let selector_cells = usize::from(region_depth.is_some());
        let selector_start = function
            .frame_slots()
            .checked_add(branch_temporaries)
            .ok_or(FrameLayoutError::SizeOverflow)?;
        let region_selector = region_depth.map(|_| FrameSlot::new(selector_start));
        let portal_temporary_start = selector_start
            .checked_add(selector_cells)
            .ok_or(FrameLayoutError::SizeOverflow)?;
        let value_cells = {
            let portal_temporaries = program
                .continuations()
                .iter()
                .filter(|continuation| continuation.function() == function.id())
                .filter_map(|continuation| match continuation.terminator() {
                    Terminator::AggregateLoad { cells, .. }
                    | Terminator::AggregateStore { cells, .. }
                        if !config.frontier() || *cells > 1 =>
                    {
                        Some(*cells)
                    }
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            portal_temporary_start.checked_add(portal_temporaries)
        }
        .ok_or(FrameLayoutError::SizeOverflow)?;
        let portal_temporary_cells = value_cells - portal_temporary_start;
        let portal_response = (config.frontier()
            && program.continuations().iter().any(|c| {
                c.function() == function.id()
                    && matches!(
                        c.terminator(),
                        Terminator::ArrayLoad {
                            array: AggregateRegion::Frame(_),
                            ..
                        } | Terminator::AggregateLoad {
                            source: AggregateRegion::Frame(_),
                            ..
                        } | Terminator::AggregateExchange {
                            region: AggregateRegion::Frame(_),
                            ..
                        }
                    )
            }))
        .then(|| FrameSlot::new(value_cells));
        let value_cells = value_cells + usize::from(portal_response.is_some());
        let frame = FrameLayout::with_aggregates_and_route(
            config,
            value_cells,
            function.frame_aggregates(),
            function.outbox_cells(),
            route_cells,
        )?;
        layouts.insert(
            function.id(),
            FunctionLayout {
                frame,
                branch_temporary_start: function.frame_slots(),
                region_selector,
                portal_temporary_start,
                portal_temporary_cells,
                portal_response,
            },
        );
    }
    Ok(layouts)
}

/// Use the actual B1 layout, including selectors, loop gates and portal scratch.
pub(crate) fn estimated_frame_chunks(
    program: &ContinuationProgram,
) -> Result<HashMap<FunctionId, usize>, FrameLayoutError> {
    estimated_frame_chunks_with_route(program, has_global_portal(program))
}

pub(crate) fn estimated_frame_chunks_with_route(
    program: &ContinuationProgram,
    global_portal: bool,
) -> Result<HashMap<FunctionId, usize>, FrameLayoutError> {
    let regions = RegionPlan::new(program);
    let layouts =
        build_layouts_with_route(program, AbiConfig::default(), Some(&regions), global_portal)?;
    Ok(layouts
        .into_iter()
        .map(|(id, layout)| (id, layout.frame.frame_chunks()))
        .collect())
}

/// Match the preserving truth-copy emitter without expanding control flow.
/// Only fixed contexts may pay for new banks; compact inline estimates stay
/// independent of this optional physical layout.
fn collect_truth_slots(body: &[FrameInstruction], slots: &mut BTreeSet<usize>) {
    for (i, instruction) in body.iter().enumerate() {
        if let FrameInstruction::Copy {
            src: Address::Frame(source),
            dst: Address::Frame(destination),
        } = instruction
        {
            let next = if matches!(body.get(i+1),Some(FrameInstruction::AddConst{dst,..}) if *dst==Address::Frame(*destination))
            {
                i + 2
            } else {
                i + 1
            };
            if source != destination
                && matches!(body.get(next),Some(FrameInstruction::Branch{condition,..}) if *condition==Address::Frame(*destination))
            {
                slots.insert(source.index());
            }
        }
        match instruction {
            FrameInstruction::Loop { body, .. } => collect_truth_slots(body, slots),
            FrameInstruction::Branch {
                then_body,
                else_body,
                ..
            } => {
                collect_truth_slots(then_body, slots);
                collect_truth_slots(else_body, slots);
            }
            _ => {}
        }
    }
}

/// Static aggregate predicates can retain their cheap non-destructive test
/// while moving the payload out of its dedicated, rounded allocation chunk.
pub(crate) fn aggregate_truth_regions(
    program: &ContinuationProgram,
) -> HashMap<FunctionId, BTreeSet<crate::FrameAggregateId>> {
    fn collect(body: &[FrameInstruction], regions: &mut BTreeSet<crate::FrameAggregateId>) {
        for (i, instruction) in body.iter().enumerate() {
            if let FrameInstruction::Copy {
                src:
                    Address::ArrayElement {
                        array: AggregateRegion::Frame(source),
                        ..
                    },
                dst: Address::Frame(destination),
            } = instruction
            {
                let next = if matches!(body.get(i + 1), Some(FrameInstruction::AddConst { dst, value })
                    if *dst == Address::Frame(*destination) && *value != 0)
                {
                    i + 2
                } else {
                    i + 1
                };
                if matches!(body.get(next), Some(FrameInstruction::Branch { condition, .. })
                    if *condition == Address::Frame(*destination))
                {
                    regions.insert(*source);
                }
            }
            match instruction {
                FrameInstruction::Loop { body, .. } => collect(body, regions),
                FrameInstruction::Branch {
                    then_body,
                    else_body,
                    ..
                } => {
                    collect(then_body, regions);
                    collect(else_body, regions);
                }
                _ => {}
            }
        }
    }
    let mut regions = HashMap::new();
    for continuation in program.continuations() {
        collect(
            continuation.body(),
            regions.entry(continuation.function()).or_default(),
        );
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Continuation, ContinuationId, FunctionDescriptor, GlobalDescriptor, GlobalId, ValueType,
    };

    #[test]
    fn boundary_routes_do_not_widen_transport_free_left_stack_leaves() {
        let program = crate::lower_source_with_options(
            "cell leaf(cell n){return n+1;}cell caller(cell n){return leaf(n);}
             void main(){output(caller(input()));}",
            crate::ContinuationOptimizationOptions {
                inline_functions: false,
                ..Default::default()
            },
        )
        .unwrap()
        .0;
        let named = |name| {
            program
                .functions()
                .iter()
                .find(|f| f.name() == Some(name))
                .unwrap()
                .id()
        };
        let caller = named("caller");
        let leaf = named("leaf");
        for left in [false, true] {
            let config = AbiConfig::default()
                .with_bit_pc(true)
                .with_frontier(true)
                .with_left_stack(left);
            let layouts = build_layouts_for_codegen(
                &program,
                config,
                None,
                false,
                &HashSet::from([caller]),
                false,
            )
            .unwrap();
            assert_eq!(layouts[&leaf].frame.route_chunks(), usize::from(!left));
            assert_eq!(layouts[&caller].frame.route_chunks(), 1);
            assert_eq!(layouts[&program.main()].frame.route_chunks(), 1);
        }
    }

    #[test]
    fn frontier_portals_reserve_snapshots_only_for_multi_cell_operations() {
        let function = FunctionId::new(0);
        let aggregate = crate::FrameAggregateId::new(0);
        let entry = ContinuationId::new(1).unwrap();
        let resume = ContinuationId::new(2).unwrap();
        let low = Address::Frame(FrameSlot::new(0));
        let high = Address::Frame(FrameSlot::new(1));
        for cells in [1, 3] {
            let program = ContinuationProgram::new_with_globals(
                function,
                vec![GlobalDescriptor::aggregate(GlobalId::new(0), 256)],
                vec![FunctionDescriptor::new_aggregates(
                    function,
                    vec![],
                    3,
                    vec![crate::FrameAggregateDescriptor::new(aggregate, 3)],
                    0,
                    ValueType::Void,
                    entry,
                )],
                vec![
                    Continuation::new(
                        entry,
                        function,
                        vec![],
                        Terminator::AggregateLoad {
                            source: AggregateRegion::Global(GlobalId::new(0)),
                            offset: crate::LogicalOffset::new(low, high),
                            destination: if cells == 1 {
                                crate::ValueOperand::Cell(Address::Frame(FrameSlot::new(2)))
                            } else {
                                crate::ValueOperand::Aggregate {
                                    region: AggregateRegion::Frame(aggregate),
                                    offset: 0,
                                    cells,
                                }
                            },
                            cells,
                            return_to: resume,
                        },
                    ),
                    Continuation::new(resume, function, vec![], Terminator::Halt),
                ],
            )
            .unwrap();
            let config = AbiConfig::default().with_bit_pc(true).with_frontier(true);
            let layouts =
                build_layouts_for_codegen(&program, config, None, false, &HashSet::new(), false)
                    .unwrap();
            assert_eq!(
                layouts[&function].portal_temporary_cells,
                if cells == 1 { 0 } else { 3 }
            );
        }
    }

    #[test]
    fn extra_truth_banks_fall_back_before_exceeding_the_frame_limit() {
        let function = FunctionId::new(0);
        let entry = ContinuationId::new(1).unwrap();
        let condition = Address::Frame(FrameSlot::new(9000));
        let mut body = vec![FrameInstruction::Output {
            src: Address::Global(GlobalId::new(0)),
        }];
        for i in 0..9000 {
            let source = Address::Frame(FrameSlot::new(i));
            body.extend([
                FrameInstruction::Copy {
                    src: source,
                    dst: condition,
                },
                FrameInstruction::Branch {
                    condition,
                    then_body: vec![FrameInstruction::Output { src: source }],
                    else_body: vec![],
                },
            ]);
        }
        let program = ContinuationProgram::new_with_globals(
            function,
            vec![GlobalDescriptor::cell(GlobalId::new(0))],
            vec![FunctionDescriptor::new(
                function,
                vec![],
                9001,
                ValueType::Void,
                entry,
            )],
            vec![Continuation::new(entry, function, body, Terminator::Halt)],
        )
        .unwrap();
        let layouts = build_layouts_for_codegen(
            &program,
            AbiConfig::default(),
            None,
            true,
            &HashSet::new(),
            true,
        )
        .unwrap();
        assert!(
            layouts[&function]
                .frame
                .truth_guards(FrameSlot::new(0))
                .is_none()
        );
        assert_eq!(
            layouts[&function].frame.frame_chunks(),
            build_layouts(&program, AbiConfig::default()).unwrap()[&function]
                .frame
                .frame_chunks()
        );
    }
}
