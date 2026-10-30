use bf_compiler::{compile_source, lower_source, run_continuations_with_io};
use bf_interpreter::run;

fn check(source: &str, expected: &[u8]) {
    let program = lower_source(source).unwrap();
    let mut output = Vec::new();
    run_continuations_with_io(
        &program,
        &mut &b""[..],
        &mut output,
        Default::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(output, expected);
    assert_eq!(
        run(compile_source(source).unwrap().as_bytes(), b"").unwrap(),
        expected
    );
}

#[test]
fn layout_queries_are_logical_cell_constants_with_forward_types() {
    check(
        "const cell N=sizeof(P); const cell O=offsetof(S,tail); cell[N] data;
           struct S{P pair;cell tail;} struct P{cell a;cell b;cell c;}
           enum E{Zero,Size=sizeof(P)}
           void main(){output(N);output(O);output(len(data));output(sizeof(E));
             output(sizeof(cell[3][4]));output(sizeof(cell[0]));}",
        &[3, 3, 3, 1, 12, 0],
    );
}

#[test]
fn small_offsets_in_large_types_and_zero_sized_types_are_allowed() {
    check(
        "struct S{cell[255] a;cell last;} struct Z{cell[0] a;cell b;}
           void main(){output(sizeof(cell[255]));output(offsetof(S,last));
             output(offsetof(Z,b));output(sizeof(cell[256][0]));}",
        &[255, 255, 0, 0],
    );
}

#[test]
fn query_types_inside_expressions_and_macros_are_resolved() {
    check(
        "struct P{cell a;cell b;}const cell N=3;
           macro show(dst){dst=sizeof(P);output(offsetof(P,b));output(sizeof(cell[N]));}
           void main(){cell P=9;cell N=8;cell b=7;cell x;show!(x);output(x);
             if(sizeof(cell[2][3])==6){output(4);}output(P);output(N);output(b);}",
        &[1, 3, 2, 4, 9, 8, 7],
    );
}

#[test]
fn layout_queries_reject_wide_results_bad_operands_and_cycles() {
    for source in [
        "void main(){output(sizeof(cell[256]));}",
        "const cell N=sizeof(cell[256][256]);void main(){}",
        "struct S{cell[256] a;cell b;}void main(){output(offsetof(S,b));}",
        "void main(){output(sizeof(cell[256])-1);}",
        "const cell N=0 && sizeof(cell[256]);void main(){}",
        "enum E{Z,One=1 || sizeof(cell[256])}void main(){}",
        "void main(){output(offsetof(cell,x));}",
        "void main(){output(offsetof(cell[2],x));}",
        "enum E{Zero}void main(){output(offsetof(E,x));}",
        "void main(){output(sizeof(Missing));}",
        "struct S{cell a;}void main(){output(offsetof(S,no));}",
        "void main(){output(sizeof(void));}",
        "void main(){output(sizeof(cell[]));}",
        "struct S{S value;}void main(){output(sizeof(S));}",
        "const cell N=sizeof(cell[N]);void main(){}",
        "struct S{cell[N] a;}const cell N=sizeof(S);void main(){}",
        "struct S{cell a;}void main(){output(offsetof(S,));}",
        "struct P{cell x;}struct S{P p;}void main(){output(offsetof(S,p.x));}",
        "void main(){cell sizeof;}",
        "cell offsetof(){return 1;}void main(){}",
        "struct P{cell a;}macro m(P){output(sizeof(P));}void main(){m!(0);}",
        "const cell N=2;macro m(N){output(sizeof(cell[N]));}void main(){m!(1);}",
        "struct P{cell a;}macro m(a){output(offsetof(P,a));}void main(){m!(0);}",
    ] {
        assert!(lower_source(source).is_err(), "accepted {source}");
    }
}
