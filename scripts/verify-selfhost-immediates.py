#!/usr/bin/env python3
"""Check selfhost immediate arithmetic, live operands, and public CIR expansion."""
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ["--disable-clear", "--disable-scan", "--disable-transfer",
            "--disable-countdown", "--disable-compare", "--disable-remote-transfer"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--interpreter", type=Path, required=True)
    parser.add_argument("--enable-nibble-transfer", action="store_true")
    dispatch = parser.add_mutually_exclusive_group()
    dispatch.add_argument("--enable-bit-dispatch", action="store_true", dest="enable_bit_dispatch")
    dispatch.add_argument("--disable-bit-dispatch", action="store_false", dest="enable_bit_dispatch")
    parser.set_defaults(enable_bit_dispatch=True)
    parser.add_argument("--disable-left-stack", action="store_true")
    parser.add_argument("--selfhost-compiler", type=Path)
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = [str(args.interpreter.resolve()), "--unlimited-tape", "--no-progress"]

    def run(command, data=b""):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=300)
        assert result.returncode == 0, result.stderr.decode(errors="replace")
        return result.stdout

    statements = []
    for value in range(256):
        statements.append(f"output(a+{value});output(a-{value});"
                          f"b=a;b+={value};output(b);b=a;b-={value};output(b);output(a);"
                          f"output(a<{value});output(a<={value});"
                          f"output(a>{value});output(a>={value});"
                          f"output(a=={value});output(a!={value});")
    # Named constants and side effects retain their existing evaluation rules.
    named = [("Z", 0), ("K", 16), ("C", 255)]
    named_statements = "".join(f"output(a<{name});output(a<={name});"
                               f"output(a>{name});output(a>={name});" for name, _ in named)
    source = ("const cell C=255;const cell Z=0;const cell K=16;enum E{A,B}"
              "cell hits;cell side(){hits+=1;return 1;}"
              "cell[7] ignored(){hits+=99;cell[7] a;return a;}"
              "void main(){while(input()){cell a=input();cell b;"
              + "".join(statements)
              + "output(a+C);b=a;b+=C;output(b);output(a+side());output(hits);"
              + "output(side()<1);output(hits);"
              + "output(side()>255);output(hits);output(side()<=255);output(hits);"
              + named_statements
              + "output(a<len(ignored()));output(a>=len(ignored()));output(hits);"
              + "E mode=E::A;output(mode==E::A);output(mode!=E::B);"
              + "{cell C=a;output(a<C);output(a>=C);}hits=0;}}")
    data = b"".join(bytes([1, a]) for a in range(256)) + b"\0"
    expected = bytearray()
    for a in range(256):
        for value in range(256):
            expected.extend([(a+value) & 255, (a-value) & 255,
                             (a+value) & 255, (a-value) & 255, a,
                             a < value, a <= value, a > value, a >= value,
                             a == value, a != value])
        expected.extend([(a+255) & 255, (a+255) & 255, (a+1) & 255, 1, 0, 2, 0, 3, 1, 4])
        for _, value in named:
            expected.extend([a < value, a <= value, a > value, a >= value])
        expected.extend([a < 7, a >= 7, 4, 1, 1, 0, 1])
    small_data = bytes([1, 0, 1, 255, 0])
    width = 256 * 11 + 10 + len(named) * 4 + 7
    small_expected = expected[:width] + expected[-width:]
    flags = ["--enable-nibble-transfer"] if args.enable_nibble_transfer else []
    if not args.enable_bit_dispatch:
        flags.append("--disable-bit-dispatch")
    if args.disable_left_stack:
        flags.append("--disable-left-stack")
    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-immediates-", dir=ROOT / "tmp") as directory:
        work = Path(directory)
        program = work / "program.bfc"
        program.write_text(source)
        assert run([compiler, "--run-ir", str(program)], data) == expected
        for entry in ["profile", "cir"]:
            driver = work / (entry + ".bfc")
            driver.write_bytes(run([str(ROOT / "scripts/concat-stage2-compiler.sh"), entry, *flags]))
            generated = run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], source.encode())
            output = work / ("program.bf" if entry == "profile" else "program.cir")
            output.write_bytes(generated)
            if entry == "cir":
                assert run([compiler, "--cir-input", str(output), "--run-ir"], data) == expected
                bf = work / "cir.bf"
                bf.write_bytes(run([compiler, "--cir-input", str(output), "--unlimited-tape", "--compressed-bf"]))
            else:
                bf = output
                if args.selfhost_compiler:
                    assert generated == run([*interpreter, str(args.selfhost_compiler.resolve())], source.encode())
            assert run([*interpreter, str(bf)], data) == expected
            assert run([*interpreter, *RLE_ONLY, str(bf)], small_data) == small_expected
            print(f"{entry}: all 65,536 byte pairs, live operand, named constants, "
                  "side effects, and RLE-only edges passed", flush=True)


if __name__ == "__main__":
    main()
