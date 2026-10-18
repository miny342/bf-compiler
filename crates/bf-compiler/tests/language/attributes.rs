use bf_compiler::{
    AbiCodegenOptions, compile_source, lower_continuations_with_codegen_options, lower_source,
};
use bf_interpreter::run;

#[test]
fn fixed_attribute_survives_allocation_and_executes_with_normal_local_initialization() {
    let source = "cell g; attribute(fixed) cell f(cell a){cell x;x+=a;g+=1;return x+g;} void main(){output(f(3));output(f(3));}";
    let p = lower_source(source).unwrap();
    assert!(p.functions().iter().any(|f| f.fixed_context()));
    assert_eq!(
        run(compile_source(source).unwrap().as_bytes(), b"").unwrap(),
        [4, 5]
    );
    for static_frames in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &p,
            AbiCodegenOptions {
                static_frames,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(run(bf.to_source().as_bytes(), b"").unwrap(), [4, 5]);
    }
}

#[test]
fn fixed_attribute_rejects_unknown_duplicate_misplaced_and_recursive_requests() {
    for source in [
        "attribute() void main(){}",
        "attribute(unknown) void main(){}",
        "attribute(fixed,fixed) void main(){}",
        "attribute(fixed) attribute(fixed) void main(){}",
        "attribute(fixed) cell g;void main(){}",
        "attribute(fixed) void f(){f();}void main(){}",
        "attribute(fixed) void f(){g();}void g(){f();}void main(){f();}",
        "attribute(fixed) void f(){g();}void g(){g();}void main(){f();}",
    ] {
        assert!(lower_source(source).is_err(), "{source}");
    }
}

#[test]
fn fixed_attribute_allows_shared_acyclic_descendants_and_fixed_identifier() {
    let source = "cell child(cell fixed){return fixed+1;} attribute(fixed) cell a(cell n){return child(n);} attribute(fixed) cell b(cell n){return child(n);} attribute(fixed) void main(){output(a(1));output(b(2));}";
    assert_eq!(
        run(compile_source(source).unwrap().as_bytes(), b"").unwrap(),
        [2, 3]
    );
}
