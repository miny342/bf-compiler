#!/usr/bin/env python3
"""Check selfhost diagnostics in actual BF, including native/RLE agreement."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ["--disable-clear", "--disable-scan", "--disable-transfer",
            "--disable-countdown", "--disable-compare", "--disable-remote-transfer"]


def cases():
    # Expected locations refer to bytes, with a 1-based line and column.
    yield "semicolon", b"void main(){\n cell value = 1\n output(value);\n}", \
        ["BFC_STAGE12_ERROR:AZ", "input:3:2: error: unexpected token",
         "expected ; but found identifier 'output'"]
    yield "paren", b"void main(){output(1;}", \
        ["input:1:21:", "expected ) but found ;"]
    yield "block-eof", b"void main(){\n", \
        ["input:2:1:", "unexpected end of input in block", "found end of input"]
    yield "crlf", b"/* first\r\nsecond */\r\nvoid main(){\r\n  @\r\n}", \
        ["input:4:3:", "unexpected source byte"]
    yield "cr", b"void main(){\r @", ["input:2:2:", "unexpected source byte"]
    yield "comment", b"void main(){}\n/* missing", ["input:2:11:", "unterminated block comment"]
    yield "hex", b"void main(){output(0xZ);}", ["expected a hexadecimal digit after 0x"]
    yield "decimal", b"void main(){output(257);}", ["integer literal exceeds 256"]
    yield "escape", b"void main(){output('\\q');}", ["unknown escape sequence"]
    yield "string", b'void main(){output_str("oops\n);}', ["unterminated string literal"]
    yield "identifier", b"void main(){cell " + b"x" * 65 + b";}", ["identifier exceeds 64 bytes"]
    for name, prefix in [("column-300", b" " * 300), ("line-300", b"\n" * 300),
                         ("line-65536", b"\n" * 65536)]:
        source = prefix + b"void main(){output(1)}"
        offset = len(source) - 1
        line = source[:offset].count(b"\n") + 1
        column = offset - source.rfind(b"\n", 0, offset)
        yield name, source, [f"input:{line}:{column}:", "expected ; but found }"]
    yield "variable", b"void main(){output(missing_value);}", \
        ["unknown variable or constant: missing_value", "in function main"]
    yield "function", b"void main(){missing_function();}", \
        ["unknown function: missing_function", "in function main"]
    yield "type", b"Unknown value;void main(){}", ["unknown type: Unknown"]
    yield "field", b"struct S{cell a;}void main(){S s;output(s.absent);}", \
        ["unknown struct field: absent", "in function main"]
    yield "duplicate", b"void main(){cell x;cell x;}", \
        ["duplicate local variable: x", "in function main"]
    yield "arity", b"void f(cell a){}void main(){f();}", \
        ["wrong number of function arguments", "in function main"]
    yield "bounds", b"void main(){cell[2] a;output(a[2]);}", ["array index is out of bounds"]
    yield "return", b"cell f(){return;}void main(){output(f());}", \
        ["return value type mismatch", "in function f"]
    yield "missing-return", b"cell f(cell a){if(a){return 1;}}void main(){output(f(1));}", \
        ["non void function may reach its end without returning", "in function f"]
    yield "macro", b"void main(){missing_macro!();}", ["unknown macro: missing_macro"]
    yield "main", b"cell f(){return 0;}", ["program must define void main with no parameters"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, required=True)
    parser.add_argument("--interpreter", type=Path, required=True)
    parser.add_argument("--selfhost-compiler", type=Path)
    parser.add_argument("--baseline-compiler", type=Path)
    parser.add_argument("--output-dir", type=Path)
    args = parser.parse_args()
    (ROOT / "tmp").mkdir(exist_ok=True)
    if args.output_dir:
        args.output_dir.mkdir(parents=True, exist_ok=False)
        check(args, args.output_dir.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="selfhost-diagnostics-", dir=ROOT / "tmp") as directory:
            check(args, Path(directory))


def check(args, work):
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())

    def run(command, data=b"", tag=None):
        result = subprocess.run(command, input=data, capture_output=True, timeout=300, cwd=ROOT)
        assert result.returncode == 0, result.stderr.decode(errors="replace")[-2000:]
        if tag:
            (work / f"{tag}.log").write_bytes(result.stderr)
        return result

    if args.selfhost_compiler:
        stage2 = args.selfhost_compiler.resolve()
    else:
        source = run([str(ROOT / "scripts/concat-stage2-compiler.sh"), "profile"]).stdout
        path = work / "compiler.bfc"
        path.write_bytes(source)
        bf = run([compiler, "--run-ir", "--no-ir-transitions", str(path)], source, "build").stdout
        assert b"BFC_STAGE12_ERROR" not in bf, bf[-2000:]
        stage2 = work / "compiler.bf"
        stage2.write_bytes(bf)

    results = []
    for name, source, expected in cases():
        previous = None
        for flags in ([], RLE_ONLY):
            result = run([interpreter, "--unlimited-tape", "--no-progress", "--stats",
                          *flags, str(stage2)], source, f"{name}-{len(flags)}")
            (work / f"{name}-{len(flags)}.txt").write_bytes(result.stdout)
            text = result.stdout.decode("ascii")
            assert text.count("BFC_STAGE12_ERROR:") == 1, (name, text)
            for fragment in expected:
                assert fragment in text, (name, fragment, text)
            if "input:" not in expected[0] and name in {"variable", "function", "type", "field",
                                                        "duplicate", "arity", "bounds", "return",
                                                        "missing-return", "macro", "main"}:
                assert "input:" not in text, (name, "misleading post-parse location", text)
            count = int(re.search(rb"(?m)^executed_rle_instructions=(\d+)$", result.stderr)[1])
            current = result.stdout, count
            if previous is not None:
                assert current == previous, (name, "native/RLE counters or output differ")
            previous = current
            results.append(dict(case=name, rle_only=bool(flags), rle=count))
        print(f"{name}: diagnostic and native/RLE counters matched", flush=True)

    for example in ("hello", "stage5_functions", "stage8_snapshots", "stage12_macros_abort"):
        path = ROOT / "selfhost/stage2/examples" / f"{example}.bfc"
        if not path.exists():
            continue
        bf = run([interpreter, "--unlimited-tape", "--no-progress", str(stage2)], path.read_bytes()).stdout
        assert b"BFC_STAGE12_ERROR" not in bf, (example, bf[-1000:])
        if args.baseline_compiler:
            before = run([interpreter, "--unlimited-tape", "--no-progress",
                          str(args.baseline_compiler.resolve())], path.read_bytes()).stdout
            assert bf == before, (example, "successful compilation changed BF")
        artifact = work / f"{example}.bf"
        artifact.write_bytes(bf)
        expected = run([compiler, "--run-ir", str(path)]).stdout
        for flags in ([], RLE_ONLY):
            assert run([interpreter, "--unlimited-tape", "--no-progress", *flags, str(artifact)]).stdout == expected
        print(f"{example}: successful compilation/execution unchanged", flush=True)
    (work / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"All diagnostics checks passed; {len(results)} invalid-program executions", flush=True)


if __name__ == "__main__":
    main()
