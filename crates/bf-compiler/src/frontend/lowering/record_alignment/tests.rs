use super::*;

fn lower(source: &str, aligned: bool) -> ContinuationProgram {
    let ast = crate::frontend::parser::parse(crate::frontend::lexer::lex(source).unwrap()).unwrap();
    let hir = crate::frontend::semantic::analyze(&ast).unwrap();
    let program = lower_hir_unallocated_with_alignment(&hir, aligned).unwrap();
    crate::cir::pipeline::optimize_and_allocate(&program, Default::default())
        .unwrap()
        .0
}

fn run(program: &ContinuationProgram, input: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    crate::run_continuations_with_io(
        program,
        &mut &input[..],
        &mut output,
        Default::default(),
        |_| {},
    )
    .unwrap();
    output
}

#[test]
fn aligned_global_storage_preserves_local_types_and_uses_flat_cir() {
    let source = "struct P { cell a; cell b; cell c; } P[256] g; P f(P p) { g[input()]=p; return p; } void main(){P p; p.a=1;p.b=255;p.c=17; P q=f(p);output(q.b);}";
    let plain = lower(source, false);
    let aligned = lower(source, true);
    assert_eq!(
        plain.globals()[0].value_type(),
        ValueType::Aggregate { cells: 768 }
    );
    assert_eq!(
        aligned.globals()[0].value_type(),
        ValueType::Aggregate { cells: 1024 }
    );
    assert!(
        aligned
            .functions()
            .iter()
            .any(|f| f.return_type() == ValueType::Aggregate { cells: 3 })
    );
    for index in [0, 63, 64, 85, 127, 128, 254, 255] {
        assert_eq!(run(&plain, &[index]), run(&aligned, &[index]));
    }
    let json = serde_json::to_value(&aligned).unwrap();
    assert!(json["globals"].is_array());
}

#[test]
fn aligned_globals_preserve_whole_copies_nested_fields_and_side_effects() {
    let source = r"
struct S { cell[2] a; cell b; }
S[8] g; S[8] h; cell calls;
cell next(){ calls+=1; return input(); }
S make(cell x){S s;s.a[0]=x;s.a[1]=255;s.b=17;return s;}
void recurse(cell n, cell i){
 S[8] local; local[i]=make(n); g[i]=local[i];
 if(n){recurse(n-1, i+1);}
 S value=g[i];output(value.a[0]);output(value.a[1]);output(value.b);
 output(local[i].a[0]);
}
void main(){
 g[next()]=make(3);g[3].a[input()]=211;
 h=g;g[3].b=93;g=h;
 S[8] local=g; h=local;
 output(h[3].a[0]);output(h[3].a[1]);output(h[3].b);output(calls);
 recurse(1, 1);
}
";
    let plain = lower(source, false);
    let aligned = lower(source, true);
    for input in [[3, 0], [3, 1]] {
        let expected = run(&plain, &input);
        assert_eq!(run(&aligned, &input), expected);
        for nibble_transfer in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &aligned,
                crate::AbiCodegenOptions {
                    array_portal: true,
                    nibble_transfer,
                    anchor_bank: nibble_transfer,
                    unlimited_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut compressed = Vec::new();
            bf.write_compressed_source(&mut compressed).unwrap();
            let result = bf_interpreter::run_with_options(
                &compressed,
                &input,
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result.output, expected);
        }
    }
}

#[test]
fn aligned_widths_and_large_record_fallback_preserve_global_resets() {
    for width in [3usize, 5, 17, 33, 65, 129, 255, 256, 257] {
        let fields = if width > 256 {
            "cell[256] data; cell tail;".into()
        } else {
            format!("cell[{width}] data;")
        };
        let last = if width > 256 {
            "tail".into()
        } else {
            format!("data[{}]", width - 1)
        };
        let source = format!(
            "struct S {{ {fields} }} cell init=seed(); S[2] g; cell seed(){{g[1].data[0]=93;return 1;}} void main(){{cell i=input();output(g[i].data[0]);g[i].{last}=255;output(g[i].{last});output(g[1].{last});}}"
        );
        let plain = lower(&source, false);
        let aligned = lower(&source, true);
        let storage = if width > 256 {
            width
        } else {
            width.next_power_of_two()
        };
        assert_eq!(
            aligned.globals()[1].value_type(),
            ValueType::Aggregate { cells: 2 * storage }
        );
        for index in [0, 1] {
            assert_eq!(run(&plain, &[index]), run(&aligned, &[index]));
        }
    }
}

#[test]
fn aligned_records_survive_page_boundaries_and_legacy_aggregate_resolvers() {
    for width in [3usize, 17, 65, 255] {
        let source = format!(
            "struct S {{cell[{width}] data;}} S[256] g; void main(){{while(input()){{cell i=input();S s;s.data[0]=input();s.data[{last}]=input();g[i]=s;S r=g[i];output(r.data[0]);output(r.data[{last}]);output(g[i].data[{last}]);}}}}",
            last = width - 1
        );
        let plain = lower(&source, false);
        let aligned = lower(&source, true);
        let mut input = Vec::new();
        for index in [0, 1, 7, 8, 15, 16, 63, 64, 85, 127, 128, 254, 255] {
            input.extend([1, index, 255, index]);
        }
        input.push(0);
        let expected = run(&plain, &input);
        assert_eq!(run(&aligned, &input), expected);
        for nibble_transfer in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &aligned,
                crate::AbiCodegenOptions {
                    array_portal: true,
                    nibble_transfer,
                    anchor_bank: nibble_transfer,
                    unlimited_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut compressed = Vec::new();
            bf.write_compressed_source(&mut compressed).unwrap();
            let result = bf_interpreter::run_with_options(
                &compressed,
                &input,
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                result.output, expected,
                "width={width}, nibble={nibble_transfer}"
            );
        }
    }
}

#[test]
fn aligned_global_exchange_retains_its_old_value_and_new_input() {
    let program = lower(
        "struct S {cell a;cell b;cell c;} S[256] g; void main(){g[85].a=123;cell i=input();g[i].a=17;output(g[85].a);}",
        true,
    );
    let mut resume = None;
    let mut nodes = Vec::new();
    for c in program.continuations() {
        let terminal = match *c.terminator() {
            Terminator::AggregateStore {
                destination,
                offset,
                source,
                cells: 1,
                return_to,
            } => {
                resume = Some(return_to);
                Terminator::AggregateExchange {
                    region: destination,
                    offset,
                    source: match source {
                        ValueOperand::Cell(address) => address,
                        _ => panic!("scalar source"),
                    },
                    destination: Address::AbiValue,
                    return_to,
                }
            }
            _ => c.terminator().clone(),
        };
        nodes.push(Continuation::new(
            c.id(),
            c.function(),
            c.body().to_vec(),
            terminal,
        ));
    }
    let resume = resume.expect("dynamic store survives lowering");
    for c in &mut nodes {
        if c.id() == resume {
            let mut body = vec![FrameInstruction::Output {
                src: Address::AbiValue,
            }];
            body.extend_from_slice(c.body());
            *c = Continuation::new(c.id(), c.function(), body, c.terminator().clone());
        }
    }
    let program = ContinuationProgram::new_with_globals(
        program.main(),
        program.globals().to_vec(),
        program.functions().to_vec(),
        nodes,
    )
    .unwrap();
    assert_eq!(run(&program, &[85]), [123, 17]);
    for array_portal in [false, true] {
        for nibble_transfer in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &program,
                crate::AbiCodegenOptions {
                    array_portal,
                    nibble_transfer,
                    anchor_bank: nibble_transfer,
                    unlimited_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let result = bf_interpreter::run_with_options(
                &source,
                &[85],
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result.output, [123, 17]);
        }
    }
}
