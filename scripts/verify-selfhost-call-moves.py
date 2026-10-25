#!/usr/bin/env python3
"""Check owned call/assignment values and direct transport in the selfhost ABI."""
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ["--disable-clear", "--disable-scan", "--disable-transfer",
            "--disable-countdown", "--disable-compare", "--disable-remote-transfer"]
PROGRAM = """
const cell Fixed=255;
enum Mode { First, Second }
struct Triple { cell x; cell y; cell z; }
struct Box { cell pad; Triple value; }
Triple global;
cell hits;
cell side(cell n) { hits+=1; return n; }
cell sum(cell a, cell b) { return a+b; }
Triple make(cell a) { Triple p; p.x=a; p.y=a+1; p.z=a+2; return p; }
Triple identity(Triple p) { return p; }
Triple repeated(Triple a, Triple b, cell n) {
    Triple r; r.x=a.x+b.y+n; r.y=a.y+b.z; r.z=a.z+b.x; return r;
}
Triple tail_repeat(Triple p) { return repeated(p,p,p.x); }
cell overlapping(Triple a, cell v, Triple b) {
    return a.x+a.y+a.z+v+b.x+b.y+b.z;
}
cell tail_overlap(Triple p) { return overlapping(p,p.y,p); }
cell tail_nested(Triple p) { return sum(p.x,scalar_field(p)); }
cell non_tail(Triple p) { return sum(p.x,p.y)+p.x; }
cell scalar_mix(cell v, Triple p) { return v+p.x+p.y+p.z; }
cell reverse_mix(Triple p, cell v) { return v+p.x+p.y+p.z; }
cell change(cell n) { global.x=n; global.y=n+1; global.z=n+2; return n; }
cell first(Triple p, cell n) { output(p.x);output(p.y);output(p.z);return n; }
Triple get_global() { return global; }
Triple recurse(Triple p, cell d) {
    if(d) { Triple q=recurse(p,d-1); q.x+=1; return q; }
    return p;
}
cell recur_scalar(cell a, cell d) { if(d) { return recur_scalar(a+1,d-1); } return a; }
cell even(cell d, cell v) { if(d) { return odd(d-1,v+1); } return v; }
cell odd(cell d, cell v) { if(d) { return even(d-1,v+1); } return v; }
cell[32] echo(cell[32] p) { return p; }
cell[32] tail_echo(cell[32] p) { return echo(p); }
Triple pick_field(Triple p) { Box b; b.value=p; return b.value; }
Triple pick_element(Triple p) { Triple[2] a; a[1]=p; return a[1]; }
Box make_box(Triple p) { Box b; b.pad=255; b.value=p; return b; }
Triple[2] make_pairs(Triple p) { Triple[2] a; a[0]=p; a[1]=make(p.x+1); return a; }
cell scalar_field(Triple p) { return p.y; }
cell pick_byte(cell[32] p) { return p[31]; }
cell pick_dynamic(cell[32] p, cell index) { return p[index]; }
cell global_y() { return global.y; }
void discard(Triple p) {}
void put(Triple p,cell b){output(p.x);output(p.y);output(p.z);output(b);}
void tail_void(Triple p,cell b){put(p,b);}
void overlap_void(Triple p){put(p,p.y);}
void put_two(Triple p,Triple q){output(p.x);output(p.y);output(p.z);
    output(q.x);output(q.y);output(q.z);}
void repeated_void(Triple p){put_two(p,p);}
void put_reversed(cell b,Triple p){output(b);output(p.x);output(p.y);output(p.z);}
void reversed_void(Triple p){put_reversed(p.y,p);}
void non_tail_void(Triple p,cell b){put(p,b);output(p.x);}
void nested_void(Triple p,cell b){{put(p,b);}}
void explicit_void(Triple p,cell b){put(p,b);return;}
void main() {
    while(input()) {
        cell a;a=input();cell b;b=input();
        cell n=sum(a,a);output(n);output(a);
        Triple p=make(a); Triple q=identity(p);
        output(q.x);output(q.y);output(q.z);output(p.x);output(p.y);output(p.z);
        Triple r=repeated(p,p,b);output(r.x);output(r.y);output(r.z);
        output(p.x);output(p.y);output(p.z);
        Triple tail=tail_repeat(p);output(tail.x);output(tail.y);output(tail.z);
        output(tail_overlap(p));output(tail_nested(p));output(non_tail(p));
        output(p.x);output(p.y);output(p.z);
        global=p;
        // The first argument must remain the old snapshot when change runs.
        cell t=first(global,change(b));output(t);
        // A local place survives a later argument call without materializing
        // another snapshot. Scalar and repeated aggregate sources stay live.
        t=first(p,change(b));output(t);
        output(sum(a,side(b)));output(a);output(b);
        Triple g=get_global();output(g.x);output(g.y);output(g.z);
        output(global.x);output(global.y);output(global.z);
        Triple deep=recurse(p,3);output(deep.x);output(deep.y);output(deep.z);
        output(p.x);output(p.y);output(p.z);
        Triple nested=identity(identity(make(b)));
        output(nested.x);output(nested.y);output(nested.z);
        discard(p);output(p.x);output(p.y);output(p.z);
        output(recur_scalar(a,3));output(a);output(b);
        // Reuse the same free frames at different depths, up to 255 calls.
        output(even(a,b));output(a);output(b);
        Triple f=pick_field(p);output(f.x);output(f.y);output(f.z);
        Triple e=pick_element(p);output(e.x);output(e.y);output(e.z);
        output(scalar_field(p));
        cell[32] payload; cell j;
        while(j<32) { payload[j]=a+j; j+=1; }
        cell[32] copy=tail_echo(payload);j=0;
        while(j<32) { output(copy[j]);output(payload[j]);j+=1; }
        output(pick_byte(payload));output(payload[31]);output(global_y());
        cell k;if(a<32){k=a;}
        output(pick_dynamic(payload,k));output(payload[k]);
        { cell a=a+1;output(a); }output(a);
        cell[] text="ok";output(text[0]);output(text[1]);
        cell rounds=2;
        while(rounds){cell reset;output(reset);reset=255;
            cell initialized=a+1;output(initialized);rounds-=1;}
        hits=0;cell andval=a&&side(b);cell orval=a||side(b);
        output(andval);output(orval);output(hits);
        // Assignment owns a snapshot; live sources and overlap remain intact.
        q=p;output(q.x);output(q.y);output(q.z);
        p=p;output(p.x);output(p.y);output(p.z);
        Box box;box.value=p;box.value=box.value;
        output(box.value.x);output(box.value.y);output(box.value.z);
        copy=payload;copy=copy;output(copy[31]);output(payload[31]);
        n=n+1;output(n);
        // Direct receives must snapshot their own destination as an argument.
        n=sum(n,b);output(n);output(b);
        p=identity(p);output(p.x);output(p.y);output(p.z);
        box.value=identity(box.value);
        output(box.value.x);output(box.value.y);output(box.value.z);
        copy=echo(copy);output(copy[31]);output(payload[31]);
        q=get_global();output(q.x);output(q.y);output(q.z);
        q=global;output(q.x);output(q.y);output(q.z);
        // General RHS expressions still need their old destination intact.
        n=b+n;output(n);n=7;n=n;output(n);
        text="hi";output(text[0]);output(text[1]);
        n=len(text);output(n);n=Fixed;output(n);
        Mode mode=Mode::First;mode=Mode::Second;output(mode==Mode::Second);
        // Computed aggregate projections own private temporaries, not p/payload.
        output(make(a).y);output(identity(make(b)).z);
        Triple projected=make_box(p).value;
        output(projected.x);output(projected.y);output(projected.z);
        projected=make_pairs(p)[1];
        output(projected.x);output(projected.y);output(projected.z);
        output(echo(payload)[31]);output(make_pairs(p)[0].z);
        output(make_box(p).value.y);
        output(p.x);output(p.y);output(p.z);output(payload[31]);
        // Repeated projections reuse dirty temporary cells and evaluate once.
        hits=0;output(make(side(a)).y);output(make(side(b)).x);output(hits);
        // A call result overwrites its local source, but later argument
        // readers (including overlapping aggregate views) still see the old value.
        cell v=a;v=sum(v,v);output(v);output(a);
        v=a;v=sum(v,side(v));output(v);output(a);
        Triple alias=p;alias.x=scalar_mix(alias.x,alias);
        output(alias.x);output(alias.y);output(alias.z);
        alias=p;alias.x=reverse_mix(alias,alias.x);
        output(alias.x);output(alias.y);output(alias.z);
        alias=p;alias.x=scalar_mix(alias.x,make(a));
        output(alias.x);output(alias.y);output(alias.z);
        output(p.x);output(p.y);output(p.z);
        // Void tail callers can consume their private parameters, while
        // earlier readers and a caller with subsequent uses must survive.
        tail_void(p,b);overlap_void(p);repeated_void(p);reversed_void(p);
        non_tail_void(p,b);nested_void(p,b);explicit_void(p,b);
        output(p.x);output(p.y);output(p.z);
    }
}
"""


def fixture(values):
    data, expected = bytearray(), bytearray()
    for a in values:
        b = (a * 17 + 255) & 255
        p = [a, (a+1) & 255, (a+2) & 255]
        g = [b, (b+1) & 255, (b+2) & 255]
        data.extend((1, a, b))
        result = [2*a, a, *p, *p, p[0]+p[1]+b, p[1]+p[2], p[2]+p[0], *p,
                  3*a+1, 2*a+3, 2*a+2, 7*a+7, 2*a+1, 3*a+1, *p,
                  *p, b, *p, b, a+b, a, b, *g, *g, a+3, p[1], p[2], *p, *g, *p, a+3, a, b,
                  a+b, a, b, *p, *p, p[1]]
        result.extend(x for j in range(32) for x in (a+j, a+j))
        k = a if a < 32 else 0
        result.extend((a+31, a+31, g[1], a+k, a+k))
        result.extend((a+1, a, 111, 107, 0, a+1, 0, a+1,
                       a != 0 and b != 0, a != 0 or b != 0, 1))
        result.extend((*p, *p, *p, a+31, a+31, 2*a+1))
        result.extend((2*a+b+1, b, *p, *p, a+31, a+31, *g, *g, 2*a+2*b+1, 7, 104, 105, 2, 255, 1))
        result.extend((a+1,b+2,*p,a+1,a+2,a+3,a+31,a+2,a+1,*p,a+31,a+1,b,2))
        result.extend((2*a,a,2*a,a,4*a+3,a+1,a+2,4*a+3,a+1,a+2,
                       4*a+3,a+1,a+2,*p))
        result.extend((*p,b,*p,p[1],*p,*p,p[1],*p,*p,b,p[0],*p,b,*p,b,*p))
        expected.extend(x & 255 for x in result)
    data.append(0)
    return bytes(data), bytes(expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--interpreter", required=True, type=Path)
    parser.add_argument("--selfhost-compiler", type=Path)
    parser.add_argument("--enable-nibble-transfer", action="store_true")
    dispatch = parser.add_mutually_exclusive_group()
    dispatch.add_argument("--enable-bit-dispatch", action="store_true", dest="enable_bit_dispatch")
    dispatch.add_argument("--disable-bit-dispatch", action="store_false", dest="enable_bit_dispatch")
    parser.set_defaults(enable_bit_dispatch=True)
    parser.add_argument("--disable-left-stack", action="store_true")
    args = parser.parse_args()
    compiler, interpreter = str(args.compiler.resolve()), str(args.interpreter.resolve())
    flags = ["--enable-nibble-transfer"] if args.enable_nibble_transfer else []
    if not args.enable_bit_dispatch:
        flags.append("--disable-bit-dispatch")
    if args.disable_left_stack:
        flags.append("--disable-left-stack")

    def run(command, data=b""):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=300)
        assert result.returncode == 0, result.stderr.decode(errors="replace")
        return result.stdout

    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-call-moves-", dir=ROOT / "tmp") as directory:
        work = Path(directory)
        source = work / "program.bfc"
        source.write_text(PROGRAM)
        data, expected = fixture(range(256))
        small_data, small_expected = fixture([0, 255])
        assert run([compiler, "--run-ir", str(source)], data) == expected
        variants = []
        for entry in ["profile", "cir"]:
            driver = work / (entry + "-compiler.bfc")
            driver.write_bytes(run([str(ROOT / "scripts/concat-stage2-compiler.sh"), entry, *flags]))
            generated = run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], PROGRAM.encode())
            output = work / ("program.bf" if entry == "profile" else "program.cir")
            output.write_bytes(generated)
            if entry == "profile":
                assert generated.startswith(b"@BFCRLE2;@BFCDBG2;")
                variants.append(output)
                if args.selfhost_compiler:
                    assert generated == run([interpreter, "--unlimited-tape", "--no-progress",
                                             str(args.selfhost_compiler.resolve())], PROGRAM.encode())
            else:
                assert generated.startswith(b"BFCIR\0\x02\n")
                assert run([compiler, "--cir-input", str(output), "--run-ir"], data) == expected
                for name, codegen in [("default", []), ("triple", ["--enable-nibble-transfer",
                                     "--enable-inplace-compare", "--enable-anchor-bank"])]:
                    bf = work / ("cir-" + name + ".bf")
                    bf.write_bytes(run([compiler, "--cir-input", str(output), "--unlimited-tape",
                                        "--compressed-bf", *codegen]))
                    variants.append(bf)
            print(entry + ": generated and checked", flush=True)
        for bf in variants:
            command = [interpreter, "--unlimited-tape", "--no-progress"]
            assert run([*command, str(bf)], data) == expected, bf.name
            assert run([*command, *RLE_ONLY, str(bf)], small_data) == small_expected, bf.name
            print(f"{bf.name}: 256 inputs and RLE-only 0/255 passed", flush=True)
        # Removing a void receiver can make both caller and callee have no
        # logical locals. Public CIR must accept that without padding a slot.
        empty = b"void noop(){} void main(){noop();noop();}"
        for entry in ["profile", "cir"]:
            driver = work / (entry + "-compiler.bfc")
            generated = run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], empty)
            artifact = work / ("empty.bf" if entry == "profile" else "empty.cir")
            artifact.write_bytes(generated)
            if entry == "cir":
                assert run([compiler, "--cir-input", str(artifact), "--run-ir"]) == b""
                lowered = run([compiler, "--cir-input", str(artifact), "--compressed-bf"])
                artifact = work / "empty-cir.bf"
                artifact.write_bytes(lowered)
            for extra in ([], RLE_ONLY):
                assert run([interpreter, "--unlimited-tape", "--no-progress", *extra,
                            str(artifact)]) == b""
        print("Zero-local void caller/callee: BF, CIR/IR, Rust BF and RLE-only passed", flush=True)
        print("Call moves: duplicate arguments, late global mutation, nested/recursive calls, "
              "mutual recursion through depth 255 and frame reuse, "
              "static field/index returns and dynamic/global fallbacks, "
              "shadowed/string/short-circuit initializers and uninitialized loop resets, "
              "aggregate/scalar/self/overlapping assignment snapshots, "
              "direct call receives into argument sources and general RHS fallbacks, "
              "computed aggregate field/index and nested projections with dirty temporary reuse, "
              "single evaluation and live-source preservation, "
              "global/local/scalar/32-cell returns, source preservation, and void returns passed.", flush=True)


if __name__ == "__main__":
    main()
