//! Split small by-value arguments into existing scalar parameter locations.
//!
//! A packed argument otherwise pins the caller's snapshot as a whole region,
//! even when each field already exists in another virtual scalar. Expanding
//! after inline selection lets scalar replacement and available-copy analysis
//! forward those fields without changing evaluation order or return storage.

use std::collections::HashMap;

use crate::{
    Address, Continuation, ContinuationIrError, ContinuationProgram, FunctionDescriptor,
    ParameterLocation as P, Terminator, ValueOperand as V,
};

const MAX_FIELDS: usize = 16;

pub(crate) fn expand(
    program: &ContinuationProgram,
) -> Result<ContinuationProgram, ContinuationIrError> {
    let mut shapes = HashMap::new();
    let functions = program
        .functions()
        .iter()
        .map(|f| {
            let shape: Vec<_> = f
                .parameter_locations()
                .iter()
                .map(|p| match *p {
                    P::Array(id) | P::Aggregate(id) => {
                        let cells = f.frame_aggregate(id).unwrap().cells();
                        // Public CIR can initialize overlapping parameters.
                        // Keep that ordered whole-region write intact.
                        let overlaps = f.parameter_locations().iter().any(|p| {
                            matches!(p, P::AggregateElement { aggregate, .. } if *aggregate == id)
                        });
                        (cells > 0 && cells <= MAX_FIELDS && !overlaps).then_some(cells)
                    }
                    _ => None,
                })
                .collect();
            let parameters = f
                .parameter_locations()
                .iter()
                .zip(&shape)
                .flat_map(|(&p, &cells)| match (p, cells) {
                    (P::Array(id) | P::Aggregate(id), Some(cells)) => (0..cells)
                        .map(|index| P::AggregateElement {
                            aggregate: id,
                            index,
                        })
                        .collect(),
                    _ => vec![p],
                })
                .collect();
            shapes.insert(f.id(), shape);
            let descriptor = FunctionDescriptor::new_aggregates(
                f.id(),
                parameters,
                f.frame_slots(),
                f.frame_aggregates().to_vec(),
                f.outbox_cells(),
                f.return_type(),
                f.entry(),
            )
            .with_fixed_context(f.fixed_context());
            if let Some(name) = f.name() {
                descriptor.with_name(name)
            } else {
                descriptor
            }
        })
        .collect();
    let nodes = program
        .continuations()
        .iter()
        .map(|c| {
            let mut terminal = c.terminator().clone();
            if let Terminator::Call {
                callee, arguments, ..
            } = &mut terminal
            {
                *arguments = arguments
                    .iter()
                    .zip(&shapes[callee])
                    .flat_map(|(&value, &cells)| {
                        let Some(cells) = cells else {
                            return vec![value];
                        };
                        let (region, offset) = match value {
                            V::Array(region) => (region, 0),
                            V::Aggregate { region, offset, .. } => (region, offset),
                            V::Cell(_) => unreachable!("validated aggregate argument"),
                        };
                        (0..cells)
                            .map(|index| {
                                V::Cell(Address::ArrayElement {
                                    array: region,
                                    index: offset + index,
                                })
                            })
                            .collect()
                    })
                    .collect();
            }
            Continuation::new(c.id(), c.function(), c.body().to_vec(), terminal)
                .with_source_spans(c.body_sources().to_vec(), c.terminator_source())
        })
        .collect();
    ContinuationProgram::new_with_globals(
        program.main(),
        program.globals().to_vec(),
        functions,
        nodes,
    )
    .map(|p| p.with_source_files(program.source_files().to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AggregateRegion, ContinuationId, FrameAggregateDescriptor, FrameAggregateId,
        FrameInstruction as I, FrameSlot, FunctionId, ValueType, run_continuations_with_io,
    };

    fn fixture(cells: usize, overlap: bool) -> ContinuationProgram {
        let main = FunctionId::new(0);
        let callee = FunctionId::new(1);
        let id = |n| ContinuationId::new(n).unwrap();
        let aggregate = FrameAggregateId::new(0);
        let field = |index| Address::ArrayElement {
            array: AggregateRegion::Frame(aggregate),
            index,
        };
        let slot = |index| Address::Frame(FrameSlot::new(index));
        let mut parameters = vec![P::Aggregate(aggregate)];
        let mut arguments = vec![V::Array(AggregateRegion::Frame(aggregate))];
        if overlap {
            parameters.push(P::AggregateElement {
                aggregate,
                index: 1,
            });
            arguments.push(V::Cell(slot(0)));
        }
        let mut body: Vec<_> = (0..cells)
            .map(|index| I::Input { dst: slot(index) })
            .collect();
        body.extend((0..cells).map(|index| I::Copy {
            src: slot(index),
            dst: field(index),
        }));
        ContinuationProgram::new(
            main,
            vec![
                FunctionDescriptor::new_aggregates(
                    main,
                    vec![],
                    cells,
                    vec![FrameAggregateDescriptor::new(aggregate, cells)],
                    0,
                    ValueType::Void,
                    id(1),
                ),
                FunctionDescriptor::new_aggregates(
                    callee,
                    parameters,
                    0,
                    vec![FrameAggregateDescriptor::new(aggregate, cells)],
                    0,
                    ValueType::Void,
                    id(3),
                ),
            ],
            vec![
                Continuation::new(
                    id(1),
                    main,
                    body,
                    Terminator::Call {
                        callee,
                        arguments,
                        return_to: id(2),
                    },
                ),
                Continuation::new(
                    id(2),
                    main,
                    (0..cells)
                        .map(|index| I::Output { src: slot(index) })
                        .collect(),
                    Terminator::Halt,
                ),
                Continuation::new(
                    id(3),
                    callee,
                    (0..cells)
                        .map(|index| I::Output { src: field(index) })
                        .collect(),
                    Terminator::Return { value: None },
                ),
            ],
        )
        .unwrap()
    }

    fn run(p: &ContinuationProgram, input: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        run_continuations_with_io(p, &mut &input[..], &mut output, Default::default(), |_| {})
            .unwrap();
        output
    }

    #[test]
    fn forwards_scattered_fields_without_consuming_live_sources() {
        let original = fixture(3, false);
        let expanded = expand(&original).unwrap();
        assert_eq!(expanded.functions()[1].parameter_locations().len(), 3);
        let optimized = crate::cir::pipeline::allocate(&expanded, true).unwrap();
        let entry = optimized
            .continuations()
            .iter()
            .find(|c| c.id().get() == 1)
            .unwrap();
        assert!(!entry.body().iter().any(|i| matches!(i, I::Copy { .. })));
        for input in [[0, 255, 1], [255, 0, 83], [1, 1, 1]] {
            let expected = input.repeat(2);
            assert_eq!(run(&original, &input), expected);
            assert_eq!(run(&optimized, &input), expected);
            for static_frames in [false, true] {
                let bf = crate::lower_continuations_with_codegen_options(
                    &optimized,
                    crate::AbiCodegenOptions {
                        static_frames,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    bf_interpreter::run(bf.to_source().as_bytes(), &input).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn retains_ordered_overlapping_parameters_and_unbounded_shapes() {
        for (cells, overlap) in [(3, true), (0, false), (17, false)] {
            let original = fixture(cells, overlap);
            let expanded = expand(&original).unwrap();
            assert_eq!(expanded, original);
            let input: Vec<_> = (0..cells).map(|i| (i * 71) as u8).collect();
            assert_eq!(run(&expanded, &input), run(&original, &input));
        }
    }

    #[test]
    fn forwards_an_interior_slice_without_reading_its_padding() {
        let original = fixture(3, false);
        let mut functions = original.functions().to_vec();
        let main = &functions[0];
        functions[0] = FunctionDescriptor::new_aggregates(
            main.id(),
            vec![],
            3,
            vec![FrameAggregateDescriptor::new(FrameAggregateId::new(0), 5)],
            0,
            ValueType::Void,
            main.entry(),
        );
        let nodes = original
            .continuations()
            .iter()
            .map(|c| {
                if c.id().get() != 1 {
                    return c.clone();
                }
                let mut body = c.body().to_vec();
                for i in &mut body {
                    if let I::Copy {
                        dst: Address::ArrayElement { index, .. },
                        ..
                    } = i
                    {
                        *index += 1;
                    }
                }
                let mut terminal = c.terminator().clone();
                if let Terminator::Call { arguments, .. } = &mut terminal {
                    arguments[0] = V::Aggregate {
                        region: AggregateRegion::Frame(FrameAggregateId::new(0)),
                        offset: 1,
                        cells: 3,
                    };
                }
                Continuation::new(c.id(), c.function(), body, terminal)
            })
            .collect();
        let original = ContinuationProgram::new(original.main(), functions, nodes).unwrap();
        let optimized = crate::cir::pipeline::allocate(&expand(&original).unwrap(), true).unwrap();
        let input = [255, 17, 83];
        assert_eq!(run(&original, &input), input.repeat(2));
        assert_eq!(run(&optimized, &input), input.repeat(2));
        let bf = crate::lower_continuations(&optimized).unwrap();
        assert_eq!(
            bf_interpreter::run(bf.to_source().as_bytes(), &input).unwrap(),
            input.repeat(2)
        );
    }

    #[test]
    fn preserves_recursive_returns_and_earlier_argument_snapshots() {
        let source = "struct T{cell a;cell b;cell c;} T global;
            T recurse(T t,cell n){if(n){t.a+=n;return recurse(t,n-1);}return t;}
            cell mutate(){global.a=99;return 7;}
            void emit(T t,cell v){output(t.a);output(t.b);output(t.c);output(v);}
            void main(){global.a=input();global.b=input();global.c=input();
                T result=recurse(global,3);output(result.a);output(global.a);
                emit(global,mutate());output(global.a);}";
        let original = crate::lower_source(source).unwrap();
        let expanded = expand(&original).unwrap();
        for input in [[0u8, 255, 1], [255, 0, 83]] {
            let expected = [
                input[0].wrapping_add(6),
                input[0],
                input[0],
                input[1],
                input[2],
                7,
                99,
            ];
            assert_eq!(run(&original, &input), expected);
            assert_eq!(run(&expanded, &input), expected);
            for nibble_transfer in [false, true] {
                let bf = crate::lower_continuations_with_codegen_options(
                    &expanded,
                    crate::AbiCodegenOptions {
                        nibble_transfer,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    bf_interpreter::run(bf.to_source().as_bytes(), &input).unwrap(),
                    expected
                );
            }
        }
    }
}
