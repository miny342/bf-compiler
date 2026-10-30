use bf_compiler::{compile_source, lower_source, run_continuations_with_io};
use bf_interpreter::run;

fn check(source: &str, input: &[u8], expected: &[u8]) {
    let program = lower_source(source).unwrap();
    let mut output = Vec::new();
    run_continuations_with_io(
        &program,
        &mut &input[..],
        &mut output,
        Default::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(output, expected, "CIR VM");
    assert_eq!(
        run(compile_source(source).unwrap().as_bytes(), input).unwrap(),
        expected,
        "BF"
    );
}

#[test]
fn struct_literals_zero_omitted_nested_fields_and_preserve_source_order() {
    check(
        "enum E{Zero,One}struct P{cell a;cell b;}struct W{E e;P pair;cell[3] bytes;}
           W make(cell n){return W{bytes:\"ABC\",pair:P{b:n},e:E::One};}
           void main(){W w=make(input());output(w.pair.a);output(w.pair.b);output(w.bytes[2]);
             if(w.e==E::One){output(1);}w=W{};output(w.bytes[0]);
             P p=P{b:input(),a:input(),};output(p.a);output(p.b);}",
        b"ZAB",
        b"\0ZC\x01\0BA",
    );
}

#[test]
fn struct_literal_snapshots_survive_assignment_calls_and_loops() {
    check(
        "struct P{cell a;cell b;}P g;
           cell change(){g.a=99;return 7;}
           void f(P first,P second){output(first.a);output(second.b);}
           void main(){P p=P{a:1,b:2};p=P{a:p.b,b:p.a};output(p.a);output(p.b);
             g=P{a:42};f(g,P{b:change()});output(g.a);
             cell n=2;while(n){p=P{a:input()};output(p.a);output(p.b);n-=1;}}",
        b"AZ",
        b"\x02\x01*\x07cA\0Z\0",
    );
}

#[test]
fn struct_literal_global_initializers_evaluate_field_calls_once_in_order() {
    check(
        "struct P{cell a;cell b;}P g;
           cell change(){output('x');g.a=77;return 1;}
           P h=P{a:change(),b:g.a};
           void main(){output(h.a);output(h.b);g=P{a:change(),b:g.a};output(g.a);output(g.b);}",
        b"",
        b"x\x01Mx\x01M",
    );
}

#[test]
fn struct_literal_macros_preserve_field_labels_and_definition_site_types() {
    check(
        "struct P{cell a;cell b;}const cell Z=7;
           macro set(a,dst){dst=P{a:a,b:Z};}macro copy(src,dst){dst=src;}
           void main(){cell Z=9;cell P=4;P p;set!(input(),p);output(p.a);output(p.b);
             copy!(P{b:input()},p);output(p.a);output(p.b);}",
        b"AB",
        b"A\x07\0B",
    );
}

#[test]
fn len_checks_struct_initializers_without_evaluating_them_or_false_layout_cycles() {
    check(
        "struct S{cell[N] bytes;cell[2] other;}
           const cell N=len(S{bytes:\"AB\"}.other);
           S make(){output('X');return S{};}
           void main(){output(N);output(len(S{bytes:\"AB\"}.bytes));
             output(len(make().bytes));output(input());}",
        b"Z",
        b"\x02\x02\x02Z",
    );
    check(
        "struct I{cell[N] bytes;cell[2] other;}struct O{I inner;}
           const cell N=len(O{inner:I{}}.inner.other);
           void main(){output(N);}",
        b"",
        b"\x02",
    );
}

#[test]
fn zero_sized_fields_large_returns_and_value_projections_work() {
    check(
        "struct Z{cell[0] empty;cell v;}struct S{cell[33] a;cell last;}cell[33] data;
           S make(){return S{a:data,last:77};}
           void main(){Z z=Z{empty:\"\",v:input()};output(z.v);
             output(Z{v:input()}.v);data[0]=65;data[32]=90;
             S s=make();output(s.a[0]);output(s.a[32]);output(s.last);}",
        b"PQ",
        b"PQAZM",
    );
}

#[test]
fn struct_literal_errors_include_unevaluated_constant_operands() {
    for source in [
        "struct P{cell a;}void main(){P p=P{a:1,a:2};}",
        "struct P{cell a;}void main(){P p=P{x:1};}",
        "void main(){cell n=Missing{}.a;}",
        "enum E{Z}void main(){E e=E{};}",
        "void main(){cell n=cell{};}",
        "enum E{Z}struct P{E e;}void main(){P p=P{e:1};}",
        "struct P{cell[2] a;}void main(){P p=P{a:\"A\"};}",
        "struct P{cell a;}void main(){P p=P{a 1};}",
        "struct P{cell a;}void main(){(P{a:1}).a=2;}",
        "struct P{cell a;}macro m(P,dst){dst=P{a:1};}void main(){P p;m!(p,p);}",
        "struct P{cell[2] a;}const cell N=len(P{x:1}.a);void main(){}",
        "enum E{Z}struct P{E e;cell[2] a;}const cell N=len(P{e:E::Missing}.a);void main(){}",
        "cell f(cell x){return x;}struct P{cell x;cell[2] a;}const cell N=len(P{x:f()}.a);void main(){}",
    ] {
        assert!(lower_source(source).is_err(), "accepted {source}");
    }
}
