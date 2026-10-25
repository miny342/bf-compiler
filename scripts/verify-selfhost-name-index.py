#!/usr/bin/env python3
"""Check file-name indexing without changing resolution or diagnostic order."""
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DEFINITIONS = ["const cell x=1;", "cell x;", "void x(){}",
               "struct x{cell z;}", "enum x{Z}"]
CONFLICT_CODES = [
    ["GO", "GQ", "GR", "GP", "GP"],
    ["GQ", "GS", "GU", "GT", "GT"],
    ["GR", "GU", "GV", "GW", "GW"],
    ["GP", "GT", "GW", "CZ", "CV"],
    ["GP", "GT", "GW", "CZ", "CV"],
]
ERRORS = [
    ("void main(){missing();}", "EH"),
    ("void main(){output(missing);}", "FN"),
    ("const cell A=B;const cell B=A;void main(){}", "EI"),
    ("const cell A=A;const cell A=1;void main(){}", "EI"),
    ("const cell A=A;cell A;void main(){}", "GQ"),
    ("cell x;void x(){}void x(){}void main(){}", "GU"),
    ("const cell x=1;const cell x=2;struct x{cell v;}void main(){}", "GP"),
    ("macro x(){}cell x;void main(){}", "DS"),
    # Constant promotion must not bypass the original enum operand checks.
    ("enum E{A}void main(){E v=E::A;output(v==0);}", "FV"),
    ("const cell Z=0;enum E{A}void main(){E v=E::A;output(v==Z);}", "FV"),
]
PROGRAM = """
const cell N=M+1;
const cell M=2;
cell[N] a;
cell g=7;
cell f(cell v){return later(v);}
cell later(cell v){return v+1;}
macro m(){cell g=11;output(g);}
macro free(){output(g);}
void main(){
    cell g=9;
    output(g);
    {cell N=11;output(N);}
    output(N);output(f(20));output(g);
    m!();free!();output(g);
}
"""
EXPECTED = bytes([9, 11, 3, 21, 9, 11, 7, 9])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--interpreter", type=Path, required=True)
    parser.add_argument("--selfhost-compiler", type=Path, required=True)
    parser.add_argument("--reference-compiler", type=Path,
                        help="Optionally compare the complete output with an older stage2 BF")
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = [str(args.interpreter.resolve()), "--unlimited-tape", "--no-progress"]
    stage2 = str(args.selfhost_compiler.resolve())

    def run(command, data=b""):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=300)
        assert result.returncode == 0, result.stderr.decode(errors="replace")
        return result.stdout

    def compile_source(source):
        generated = run([*interpreter, stage2], source.encode())
        if args.reference_compiler:
            reference = run([*interpreter, str(args.reference_compiler.resolve())], source.encode())
            if b"BFC_STAGE12_ERROR:" in generated or b"BFC_STAGE12_ERROR:" in reference:
                # Text can improve while the selected stable error code stays fixed.
                assert generated.splitlines()[0] == reference.splitlines()[0]
            else:
                assert generated == reference
        return generated

    for i, left in enumerate(DEFINITIONS):
        for j, right in enumerate(DEFINITIONS):
            generated = compile_source(left + right + "void main(){}")
            assert generated.startswith(("@BFCRLE2;BFC_STAGE12_ERROR:" + CONFLICT_CODES[i][j] + "\n").encode()), (i, j)
            assert b"error: " in generated
    for source, code in ERRORS:
        actual = compile_source(source)
        assert actual.startswith(("@BFCRLE2;BFC_STAGE12_ERROR:" + code + "\n").encode())
        assert b"error: " in actual

    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-name-index-", dir=ROOT / "tmp") as directory:
        work = Path(directory)
        source = work / "program.bfc"
        source.write_text(PROGRAM)
        assert run([compiler, "--run-ir", str(source)]) == EXPECTED
        bf = work / "program.bf"
        bf.write_bytes(compile_source(PROGRAM))
        assert run([*interpreter, str(bf)]) == EXPECTED
        driver = work / "cir-compiler.bfc"
        driver.write_bytes(run([str(ROOT / "scripts/concat-stage2-compiler.sh"), "cir"]))
        cir = work / "program.cir"
        cir.write_bytes(run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], PROGRAM.encode()))
        assert run([compiler, "--cir-input", str(cir), "--run-ir"]) == EXPECTED
    print("Name index: 25 declaration conflicts, diagnostic precedence, forward references, "
          "scope rollback, shadowing, macro hygiene/free names, BF and public CIR passed.")


if __name__ == "__main__":
    main()
