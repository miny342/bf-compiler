//! Source syntax and the existing CIR contract, independent of portal batching.
use bf_compiler::{
    AbiCodegenOptions, ContinuationProgram, ContinuationRunOptions, Terminator,
    lower_continuations_with_codegen_options, lower_source, run_continuations_with_io,
};
use bf_interpreter::run_unbounded;

fn check(source: &str, input: &[u8], expected: &[u8]) -> ContinuationProgram {
    let program = lower_source(source).unwrap();
    let mut output = Vec::new();
    run_continuations_with_io(
        &program,
        &mut &input[..],
        &mut output,
        ContinuationRunOptions::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(output, expected, "CIR execution");
    for triple in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                unlimited_tape: true,
                nibble_transfer: triple,
                inplace_compare: triple,
                anchor_bank: triple,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            run_unbounded(bf.to_source().as_bytes(), input).unwrap(),
            expected,
            "BF execution, triple={triple}"
        );
    }
    program
}

#[test]
fn one_cell_aggregate_uses_the_scalar_portal_call_signature() {
    check(
        "cell[256] arena; void main() { cell[1] bytes; \
         bytes[0] = input(); cell i = input(); store(arena[i], bytes); \
         output(bytes[0]); bytes[0] = 0; load(bytes, arena[i]); \
         output(bytes[0]); output(arena[i]); }",
        &[255, 127],
        &[255, 255, 255],
    );
}

#[test]
fn memory_intrinsics_lower_three_cells_and_cross_page_without_loading_the_start() {
    let program = check(
        r#"
        cell[2][256] arena;
        void main() {
            cell[3] bytes;
            bytes[0] = input(); bytes[1] = input(); bytes[2] = input();
            cell page = input(); cell slot = input();
            arena[0][254] = 47; arena[1][2] = 99;
            store(arena[page][slot], bytes);
            output(bytes[0]); output(bytes[1]); output(bytes[2]);
            bytes[0] = 9; bytes[1] = 9; bytes[2] = 9;
            load(bytes, arena[page][slot]);
            output(bytes[0]); output(bytes[1]); output(bytes[2]);
            output(page); output(slot);
            output(arena[0][254]); output(arena[1][2]);
        }
    "#,
        &[0, 255, 127, 0, 255],
        &[0, 255, 127, 0, 255, 127, 0, 255, 47, 99],
    );
    assert_eq!(
        program
            .continuations()
            .iter()
            .filter(|c| matches!(c.terminator(), Terminator::AggregateLoad { cells: 3, .. }))
            .count(),
        1
    );
    assert_eq!(
        program
            .continuations()
            .iter()
            .filter(|c| matches!(c.terminator(), Terminator::AggregateStore { cells: 3, .. }))
            .count(),
        1
    );
}

#[test]
fn memory_intrinsics_transfer_struct_fields_in_declared_order_and_preserve_neighbours() {
    check(
        r#"
        enum Tag { Empty, Full }
        struct Inner { cell value; Tag tag; }
        struct Record { cell first; Inner rest; }
        struct Wrapped { cell before; Record record; cell after; }
        cell[2][256] arena;
        void main() {
            Wrapped w;
            w.before = 81; w.after = 82;
            w.record.first = input(); w.record.rest.value = input();
            w.record.rest.tag = Tag::Full;
            cell p = input(); cell s = input();
            store(arena[p][s], w.record);
            output(w.record.first); output(w.record.rest.value);
            output(w.record.rest.tag == Tag::Full);
            w.record.first = 9; w.record.rest.value = 9;
            w.record.rest.tag = Tag::Empty;
            load(w.record, arena[p][s]);
            output(w.record.first); output(w.record.rest.value);
            output(w.record.rest.tag == Tag::Full);
            output(w.before); output(w.after); output(p); output(s);
        }
        "#,
        &[0, 255, 0, 255],
        &[0, 255, 1, 0, 255, 1, 81, 82, 0, 255],
    );
}

#[test]
fn memory_intrinsics_struct_prefix_reads_indices_before_overwriting_the_buffer() {
    check(
        r#"
        struct Record { cell page; cell slot; cell tail; }
        cell[2][256] arena;
        void main() {
            Record[2] records;
            records[0].tail = 77;
            records[1].page = input(); records[1].slot = input();
            records[1].tail = 99;
            arena[0][255] = 42; arena[1][0] = 43;
            load(records[1], arena[records[1].page][records[1].slot], 2);
            output(records[1].page); output(records[1].slot);
            output(records[1].tail); output(records[0].tail);
            store(arena[0][8], records[1], 2);
            output(arena[0][8]); output(arena[0][9]); output(arena[0][10]);
        }
        "#,
        &[0, 255],
        &[42, 43, 99, 77, 42, 43, 0],
    );
}

#[test]
fn memory_intrinsics_struct_buffer_must_be_static_local_and_fit_the_count() {
    for body in [
        "load(global, arena[0]);",
        "load(records[input()], arena[0]);",
        "store(arena[0], records[input()]);",
        "load(local, arena[0], 4);",
        "store(arena[0], local, 0);",
        "load(records, arena[0]);",
    ] {
        let source = format!(
            "struct R{{cell a;cell b;cell c;}} R global;cell[8] arena; \
             void main(){{R local;R[2] records;{body}}}"
        );
        assert!(lower_source(&source).is_err(), "must reject {body}");
    }
}

#[test]
fn memory_intrinsics_struct_buffer_crosses_local_chunks_and_global_pages() {
    check(
        r#"
        struct Large { cell first; cell[17] bytes; cell last; }
        cell[2][256] arena;
        void main() {
            Large value;
            value.first=71;value.bytes[0]=81;value.bytes[14]=82;
            value.bytes[15]=83;value.bytes[16]=84;value.last=85;
            cell p=input();cell s=input();store(arena[p][s],value);
            Large result;load(result,arena[p][s]);
            output(result.first);output(result.bytes[0]);output(result.bytes[14]);
            output(result.bytes[15]);output(result.bytes[16]);output(result.last);
            output(value.bytes[15]);output(value.last);
        }
        "#,
        &[0, 250],
        &[71, 81, 82, 83, 84, 85, 83, 85],
    );
}

#[test]
fn memory_intrinsics_explicit_length_preserves_buffer_tail_and_neighbour_cells() {
    check(
        r#"
        cell[12] arena;
        struct Buffer { cell head; cell[5] bytes; }
        void main() {
            Buffer b;
            b.head = 88;
            b.bytes[0] = 1; b.bytes[1] = 2; b.bytes[2] = 3;
            b.bytes[3] = 4; b.bytes[4] = 5;
            store(arena[2], b.bytes, 3);
            b.bytes[0] = 9; b.bytes[1] = 9; b.bytes[2] = 9;
            load(b.bytes, arena[2], 3);
            output(b.head);
            output(b.bytes[0]); output(b.bytes[1]); output(b.bytes[2]);
            output(b.bytes[3]); output(b.bytes[4]);
            output(arena[1]); output(arena[5]);
        }
    "#,
        &[],
        &[88, 1, 2, 3, 4, 5, 0, 0],
    );
}

#[test]
fn memory_intrinsics_preserve_index_calls_order_and_recursion() {
    check(
        r#"
        cell[2][256] arena;
        cell calls;
        cell page() { calls += 1; output('p'); return input(); }
        cell slot() { calls += 1; output('s'); return input(); }
        void recurse(cell depth, cell[3] bytes) {
            if (depth != 0) { recurse(depth - 1, bytes); }
            else { store(arena[page()][slot()], bytes, 3); }
            output(bytes[0]);
        }
        void main() {
            cell[3] bytes;
            bytes[0] = 7; bytes[1] = 0; bytes[2] = 255;
            recurse(2, bytes);
            load(bytes, arena[page()][slot()], 3);
            output(bytes[0]); output(bytes[1]); output(bytes[2]);
            output(calls);
        }
    "#,
        &[0, 255, 0, 255],
        b"ps\x07\x07\x07ps\x07\x00\xff\x04",
    );
}

#[test]
fn memory_intrinsics_expand_hygienic_macros() {
    check(
        r#"
        cell[8] arena;
        macro copy(target, source) { load(target, source, 3); }
        macro save(target, source) { store(target, source); }
        void main() {
            cell[3] bytes;
            bytes[0] = 3; bytes[1] = 4; bytes[2] = 5;
            save!(arena[2], bytes);
            cell[3] result;
            copy!(result, arena[2]);
            output(result[0]); output(result[1]); output(result[2]);
        }
    "#,
        &[],
        &[3, 4, 5],
    );
}

#[test]
fn memory_intrinsics_accept_a_literal_256_length() {
    // The length is syntax, not a wrapped runtime cell expression.
    let source = r#"
        cell[2][256] arena;
        void main() {
            cell[256] bytes;
            bytes[0] = 1; bytes[255] = 255;
            store(arena[0][1], bytes, 256);
            load(bytes, arena[0][1], 256);
            output(bytes[0]); output(bytes[255]);
        }
    "#;
    let program = lower_source(source).unwrap();
    let mut output = Vec::new();
    run_continuations_with_io(
        &program,
        &mut &b""[..],
        &mut output,
        ContinuationRunOptions::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(output, &[1, 255]);
    assert!(program.continuations().iter().all(|c| !matches!(
        c.terminator(),
        Terminator::AggregateLoad { .. } | Terminator::AggregateStore { .. }
    )));
}

#[test]
fn memory_intrinsics_reject_invalid_types_lengths_and_syntax() {
    for body in [
        "load(bytes, arena[0], 0);",
        "store(arena[0], bytes, 4);",
        "load(bytes, arena[6]);",
        "load(bytes, arena);",
        "load(arena, arena[0]);",
        "load(scalar, arena[0]);",
        "load(bytes, bytes[0]);",
        "store(bytes[0], bytes);",
        "load(bytes, input());",
        "load(bytes, arena[0], scalar);",
        "load(bytes, arena[0], 1 + 2);",
        "load(bytes);",
        "store(arena[0], bytes, 3, 1);",
        "load(bytes, arena[0])",
        "cell result = load(bytes, arena[0]);",
    ] {
        let source = format!("cell[8] arena; void main() {{ cell[3] bytes; cell scalar; {body} }}");
        assert!(lower_source(&source).is_err(), "must reject {body}");
    }
}

#[test]
fn memory_intrinsics_infer_other_lengths_and_accept_constant_local_subarrays() {
    check(
        r#"
        cell[16] arena;
        void main() {
            cell[1] one;
            one[0] = 255;
            store(arena[0], one);
            load(one, arena[0]);
            output(one[0]);
            cell[2][2] pair;
            pair[1][0] = 3; pair[1][1] = 4;
            store(arena[1], pair[1]);
            load(pair[0], arena[1]);
            output(pair[0][0]); output(pair[0][1]);
            cell[5] five;
            five[0] = 1; five[1] = 2; five[2] = 3;
            five[3] = 4; five[4] = 5;
            store(arena[8], five);
            five[0] = 0;
            load(five, arena[8]);
            output(five[0]); output(five[4]);
        }
    "#,
        &[],
        &[255, 3, 4, 1, 5],
    );
}

#[test]
fn memory_intrinsics_constant_spans_use_static_copies_including_page_crossings() {
    let program = check(
        r#"
        cell[2][256] arena;
        void main() {
            cell[3] bytes;
            arena[0][255] = input(); arena[1][0] = input(); arena[1][1] = input();
            load(bytes, arena[0][255]);
            output(bytes[0]); output(bytes[1]); output(bytes[2]);
            bytes[0] += 1;
            store(arena[0][3], bytes);
            output(arena[0][3]); output(arena[0][4]); output(arena[0][5]);
        }
    "#,
        &[0, 255, 7],
        &[0, 255, 7, 1, 255, 7],
    );
    assert!(
        program.continuations().iter().all(|c| !matches!(
            c.terminator(),
            Terminator::AggregateLoad { .. } | Terminator::AggregateStore { .. }
        )),
        "known spans must not generate portals"
    );
}
