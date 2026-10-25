#!/usr/bin/env python3
"""Check stable stage2 fail IDs and short diagnostic paths; never self-input."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
HEADER = b"@BFCRLE2;"
# Existing equivalent paths share a diagnostic code. Reject new collisions.
SHARED_SITES = {"DG": 2, "DP": 2, "JG": 5, "EH": 2, "KB": 2, "GD": 2,
                "GO": 2, "GS": 2, "GV": 2, "BM": 2, "BT": 2, "EJ": 2}
# EJ covers both constant evaluation and deferred type checking of len operands.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--interpreter", required=True, type=Path)
    parser.add_argument("--check-sites-only", action="store_true")
    parser.add_argument("--internal-only", action="store_true")
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())
    source_dir = ROOT / "selfhost/stage2/compiler"
    sites = {}
    for path in sorted(source_dir.glob("*.bfc")):
        source = path.read_text()
        for match in re.finditer(r"\bfail(?:_named!|_lexical!)?\s*\(\s*([^,()\n]+),\s*([^,()\n]+)", source):
            location = f"{path.relative_to(ROOT)}:{source.count(chr(10), 0, match.start()) + 1}"
            first = re.fullmatch(r"'([A-Z])'", match[1].strip())
            second = re.fullmatch(r"'([A-Z])'", match[2].strip())
            if not first or not second:
                # The common function signature and diagnostic forwarding macros.
                assert path.name in {"01_common.bfc", "01_diagnostics.bfc"}, location
                continue
            key = first[1] + second[1]
            sites.setdefault(key, []).append(location)
    assert sites
    for code, locations in sites.items():
        assert len(locations) <= SHARED_SITES.get(code, 1), (code, locations)
    print(f"{len(sites)} stable fail codes at {sum(map(len, sites.values()))} sites checked.", flush=True)
    if args.check_sites_only:
        return

    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="stage2-fail-", dir=ROOT / "tmp") as directory:
        work = Path(directory)

        def run(command, data=b""):
            result = subprocess.run(command, input=data, capture_output=True, timeout=120)
            assert result.returncode == 0, result.stderr.decode(errors="replace")
            return result.stdout

        cases = [
            (b"/*", b"AB"),
            (b"void main(){cell value;if(value&1);}", b"AS"),
            (b"cell broken(cell value){if(value)return 1;}void main(){}", b"HB"),
        ]
        for entry in (() if args.internal_only else ("main", "compressed", "cir")):
            source = work / f"{entry}.bfc"
            source.write_bytes(run([str(ROOT / "scripts/concat-stage2-compiler.sh"), entry]))
            prefix = HEADER if entry == "compressed" else b""
            bf = work / "compiler.bf"
            if entry == "compressed":
                bf.write_bytes(run([compiler, "--unlimited-tape", "--compressed-bf", str(source)]))
            for data, code in cases:
                expected = prefix + b"BFC_STAGE12_ERROR:" + code + b"\n"
                actual = run([compiler, "--run-ir", str(source)], data)
                assert actual.startswith(expected) and b"error: " in actual, (entry, code, actual)
                if entry == "compressed":
                    actual = run([interpreter, "--unlimited-tape", "--no-progress", str(bf)], data)
                    assert actual.startswith(expected) and b"error: " in actual, (entry, code, actual)
            print(f"{entry}: lexer and semantic diagnostics passed.", flush=True)

        # Exercise internal helper failures and abort without a large compilation.
        source = work / "internal.bfc"
        prelude = run([str(ROOT / "scripts/concat-stage2-compiler.sh"), "profile"]).decode().rsplit("void main() {", 1)[0]
        source.write_text(prelude + """
            void main() {
                cell which = input();
                if (which == 0) { cell ignored = hex_digit_value('x'); }
                WideValue left;
                WideValue right;
                left.high = 255;
                if (which == 1) { right.high = 1; }
                else { left.low = 255; left.mid = 255; right.low = 1; }
                left = wide_add(left, right);
                output('X');
            }
        """)
        bf = work / "internal.bf"
        bf.write_bytes(run([compiler, "--unlimited-tape", "--compressed-bf", str(source)]))
        for which, code in enumerate((b"AA", b"BL", b"BM")):
            expected = b"BFC_STAGE12_ERROR:" + code + b"\n"
            assert run([compiler, "--run-ir", str(source)], bytes([which])).startswith(expected)
            assert run([interpreter, "--unlimited-tape", "--no-progress", str(bf)], bytes([which])).startswith(expected)
    print("Stage2 fail diagnostics and abort passed in IR and BF.")


if __name__ == "__main__":
    main()
