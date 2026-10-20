use bf_compiler as bfc;

fn arena_source() -> String {
    let source = include_str!("../../../../selfhost/stage2/compiler/06_arena.bfc");
    // Exercise the production function without allocating the million-cell
    // arena: arithmetic only needs the type and constant declarations.
    let declarations = source.split_once("WideValue wide_from_cell(").unwrap().0;
    let start = source.find("macro arena_advance_in_place(").unwrap();
    let end = source[start..].find("\ncell arena_read(").unwrap() + start;
    format!(
        "{declarations}
         void fail(cell group, cell detail){{output(group);output(detail);abort();}}
         {}
         void main(){{while(input()){{
             NodeId position;position.bank=input();position.page=input();position.slot=input();
             cell amount=input();NodeId result=arena_advance(position,amount);
             output(result.bank);output(result.page);output(result.slot);
             output(position.bank);output(position.page);output(position.slot);output(amount);
         }}}}",
        &source[start..end]
    )
}

fn check(program: &bfc::ContinuationProgram, bf: &[u8], input: &[u8], expected: &[u8]) {
    let mut actual = Vec::new();
    bfc::run_continuations_with_io(
        program,
        &mut &input[..],
        &mut actual,
        bfc::ContinuationRunOptions::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(bf_interpreter::run_unbounded(bf, input).unwrap(), expected);
}

#[test]
fn arena_advance_covers_all_byte_pairs_and_page_bank_boundaries() {
    let program = bfc::lower_source(&arena_source()).unwrap();
    let bf = bfc::compile_continuations(&program).unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for (bank, page) in [(7, 237), (30, 255)] {
        for slot in 0..=255u8 {
            for amount in 0..=255u8 {
                let sum = u16::from(slot) + u16::from(amount);
                let carry = u8::from(sum >= 256);
                let bank_carry = u8::from(page == 255) * carry;
                input.extend([1, bank, page, slot, amount]);
                expected.extend([
                    bank + bank_carry,
                    if bank_carry != 0 { 0 } else { page + carry },
                    sum as u8,
                    bank,
                    page,
                    slot,
                    amount,
                ]);
            }
        }
    }
    input.push(0);
    check(&program, bf.as_bytes(), &input, &expected);

    // The final valid cell can still be reached, and advancing by zero is valid.
    check(
        &program,
        bf.as_bytes(),
        &[1, 31, 255, 0, 255, 1, 31, 255, 255, 0, 0],
        &[31, 255, 255, 31, 255, 0, 255, 31, 255, 255, 31, 255, 255, 0],
    );
    // Crossing beyond the last bank retains the production failure code.
    for (slot, amount) in [(255, 1), (1, 255), (255, 255)] {
        check(
            &program,
            bf.as_bytes(),
            &[1, 31, 255, slot, amount, 0],
            b"BP",
        );
    }
}

#[test]
fn node_next_loads_a_span_across_pages_and_banks_without_mutating_its_caller() {
    let source = include_str!("../../../../selfhost/stage2/compiler/06_arena.bfc");
    let declarations = source.split_once("WideValue wide_from_cell(").unwrap().0;
    let globals_start = source.find("cell[32][256][256] arena_cells;").unwrap();
    let globals_end = source[globals_start..].find("NodeId arena_next;").unwrap() + globals_start;
    let advance_start = source.find("macro arena_advance_in_place(").unwrap();
    let advance_end = source[advance_start..].find("\ncell arena_read(").unwrap() + advance_start;
    let io_start = source.find("cell arena_cell_read(").unwrap();
    let io_end = source[io_start..].find("void reset_ast_arena(").unwrap() + io_start;
    let helper_start = source.find("NodeId arena_node_read(").unwrap();
    let helper_end = source[helper_start..].find("NodeId node_name(").unwrap() + helper_start;
    let next_start = source.find("NodeId node_next(").unwrap();
    let next_end = source[next_start..].find("\nvoid node_set_next(").unwrap() + next_start;
    let fixture = format!(
        "{declarations}
        void fail(cell a,cell b){{output(a);output(b);abort();}}
        {} {} {} {} {}
        void main(){{cell mode=input();while(mode){{NodeId id;id.bank=input();id.page=input();id.slot=input();
            NodeId cursor; if(mode==1){{cursor=arena_advance(id,1);
            arena_cell_write(cursor,0);cursor=arena_advance(cursor,1);
            arena_cell_write(cursor,255);cursor=arena_advance(cursor,1);
            arena_cell_write(cursor,127);}}
            NodeId result=node_next(id);output(result.page);output(result.slot);output(result.bank);
            output(id.bank);output(id.page);output(id.slot);
            cursor=arena_advance(id,1);output(arena_cell_read(cursor));
            cursor=arena_advance(cursor,1);output(arena_cell_read(cursor));
            cursor=arena_advance(cursor,1);output(arena_cell_read(cursor));mode=input();
        }}}}",
        &source[globals_start..globals_end],
        &source[advance_start..advance_end],
        &source[io_start..io_end],
        &source[helper_start..helper_end],
        &source[next_start..next_end]
    );
    let program = bfc::lower_source(&fixture).unwrap();
    let bf = bfc::lower_continuations_with_codegen_options(
        &program,
        bfc::AbiCodegenOptions {
            unlimited_tape: true,
            nibble_transfer: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut bf_source = Vec::new();
    bf.write_compressed_source(&mut bf_source).unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for bank in 0..32u8 {
        for page in [0, 255u8] {
            for slot in [0, 1, 15, 16, 252, 253, 254, 255u8] {
                if bank == 31 && page == 255 && slot > 252 {
                    continue;
                }
                input.extend([1, bank, page, slot]);
                expected.extend([0, 255, 127, bank, page, slot, 0, 255, 127]);
            }
        }
    }
    input.push(0);
    check(&program, &bf_source, &input, &expected);
    for slot in [253, 254, 255u8] {
        check(&program, &bf_source, &[2, 31, 255, slot, 0], b"BP");
    }
}

#[test]
fn node_set_next_stores_a_span_preserving_its_caller_and_source() {
    let source = include_str!("../../../../selfhost/stage2/compiler/06_arena.bfc");
    let declarations = source.split_once("WideValue wide_from_cell(").unwrap().0;
    let globals_start = source.find("cell[32][256][256] arena_cells;").unwrap();
    let globals_end = source[globals_start..].find("NodeId arena_next;").unwrap() + globals_start;
    let advance_start = source.find("macro arena_advance_in_place(").unwrap();
    let advance_end = source[advance_start..].find("\ncell arena_read(").unwrap() + advance_start;
    let io_start = source.find("cell arena_cell_read(").unwrap();
    let io_end = source[io_start..].find("void reset_ast_arena(").unwrap() + io_start;
    let helper_start = source.find("NodeId arena_node_read(").unwrap();
    let helper_end = source[helper_start..].find("NodeId node_name(").unwrap() + helper_start;
    let next_start = source.find("void node_set_next(").unwrap();
    let next_end = source[next_start..]
        .find("\ncell token_matches_name(")
        .unwrap()
        + next_start;
    let fixture = format!(
        "{declarations}
        void fail(cell a,cell b){{output(a);output(b);abort();}}
        {} {} {} {} {}
        void main(){{cell mode=input();while(mode){{NodeId id;id.bank=input();id.page=input();id.slot=input();
            NodeId value;value.page=0;value.slot=255;value.bank=127;
            node_set_next(id,value);
            output(value.page);output(value.slot);output(value.bank);
            output(id.bank);output(id.page);output(id.slot);
            NodeId cursor=arena_advance(id,1);output(arena_cell_read(cursor));
            cursor=arena_advance(cursor,1);output(arena_cell_read(cursor));
            cursor=arena_advance(cursor,1);output(arena_cell_read(cursor));mode=input();
        }}}}",
        &source[globals_start..globals_end],
        &source[advance_start..advance_end],
        &source[io_start..io_end],
        &source[helper_start..helper_end],
        &source[next_start..next_end]
    );
    let program = bfc::lower_source(&fixture).unwrap();
    let bf = bfc::lower_continuations_with_codegen_options(
        &program,
        bfc::AbiCodegenOptions {
            unlimited_tape: true,
            nibble_transfer: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut bf_source = Vec::new();
    bf.write_compressed_source(&mut bf_source).unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for bank in 0..32u8 {
        for page in [0, 255u8] {
            for slot in [0, 1, 15, 16, 252, 253, 254, 255u8] {
                if bank == 31 && page == 255 && slot > 252 {
                    continue;
                }
                input.extend([1, bank, page, slot]);
                expected.extend([0, 255, 127, bank, page, slot, 0, 255, 127]);
            }
        }
    }
    input.push(0);
    check(&program, &bf_source, &input, &expected);
    for slot in [253, 254, 255u8] {
        check(&program, &bf_source, &[2, 31, 255, slot, 0], b"BP");
    }
}
