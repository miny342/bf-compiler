use super::*;
use crate::GlobalDescriptor;

#[test]
fn saved_page_constants_are_consumed_at_their_own_block() {
    let main = FunctionId::new(0);
    let global = GlobalId::new(0);
    let entry = ContinuationId::new(1).unwrap();
    let cells = 131_072;
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![GlobalDescriptor::aggregate(global, cells)],
        vec![FunctionDescriptor::new(
            main,
            vec![],
            0,
            ValueType::Void,
            entry,
        )],
        vec![Continuation::new(entry, main, vec![], Terminator::Halt)],
    )
    .unwrap();
    let config = AbiConfig::default()
        .with_bit_pc(true)
        .with_frontier(true)
        .with_left_stack(true)
        .with_array_portal(true)
        .with_array_portal_buffer(36);
    let layouts = crate::backend::layout_plan::build_layouts(&program, config).unwrap();
    let storage = StaticLayout::new_unbounded(config, program.globals()).unwrap();
    let portal = PortalPlan::new(&program).unwrap();
    let wide = Plan {
        program: program.clone(),
        accessors: vec![],
        scan_banks: true,
    };
    for nibble in [false, true] {
        let mut e = AbiEmitter::new(
            &program,
            &layouts,
            &storage,
            &portal,
            config,
            ProfileGranularity::Abi,
        );
        e.wide_array = Some(&wide);
        e.nibble_transfer = nibble;
        let indices = [4099, 7940, 65535, 69639, 131071, 0];
        for (n, index) in indices.into_iter().enumerate() {
            e.set(
                aggregate_element_physical_offset(index, config).unwrap() as isize,
                41 + n as u8,
            );
        }
        let a = Accessor {
            entry,
            function: main,
            region: global,
            operation: Operation::Load,
            cells,
            width: 1,
        };
        for index in indices {
            e.set(LOW, index as u8);
            e.set(MID, (index >> 8) as u8);
            e.set(BANK, (index >> 16) as u8);
            e.wide_resolve(a).unwrap();
            e.move_to(DATA + 1);
            e.emit_operation(AnnotatedBfOperation::Output);
            e.clear(DATA + 1);
        }
        for page in 0..cells / 256 {
            let base = aggregate_page_portal_offset(page, config).unwrap() as isize;
            for field in [RETURN_PAGE_LOW, RETURN_PAGE_HIGH] {
                e.move_to(base + field);
                e.emit_operation(AnnotatedBfOperation::Output);
            }
        }
        let bf = optimize_bf(&AnnotatedBfProgram::new(e.output, e.sites).into_plain());
        let mut source = Vec::new();
        bf.write_compressed_source(&mut source).unwrap();
        let mut expected = vec![41, 42, 43, 44, 45, 46];
        expected.resize(expected.len() + cells / 256 * 2, 0);
        let mut counts = None;
        for rle in [false, true] {
            let result = bf_interpreter::run_with_options(
                &source,
                b"",
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    collect_stats: true,
                    disable_clear: rle,
                    disable_scan: rle,
                    disable_transfer: rle,
                    disable_countdown: rle,
                    disable_remote_transfer: rle,
                    disable_compare: rle,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result.output, expected, "nibble={nibble} rle={rle}");
            if let Some(previous) = counts {
                assert_eq!(previous, result.stats.executed_rle_instructions);
            }
            counts = Some(result.stats.executed_rle_instructions);
        }
    }
}
