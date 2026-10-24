#!/usr/bin/env python3
"""Exercise production name comparison at every mismatch and page/bank boundary."""
import argparse
from pathlib import Path
import random
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ["--disable-clear", "--disable-scan", "--disable-transfer",
            "--disable-countdown", "--disable-compare", "--disable-remote-transfer"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True, type=Path)
    parser.add_argument("--interpreter", required=True, type=Path)
    parser.add_argument("--selfhost-compiler", required=True, type=Path)
    parser.add_argument("--cir-compiler", type=Path)
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = [str(args.interpreter.resolve()), "--unlimited-tape", "--no-progress"]
    arena = (ROOT / "selfhost/stage2/compiler/06_arena.bfc").read_text()

    def function(prefix):
        start = arena.index(prefix)
        return arena[start:arena.index("\n}\n", start)+3]

    source = ("const cell ARENA_LAST_BANK=31;const cell ARENA_LAST_PAGE=255;"
              "struct NodeId{cell page;cell slot;cell bank;}"
              "cell[32][256][256] arena_cells;cell[64] token_text;cell token_length;"
              "NodeId fixture_start;cell fixture_length;"
              "void fail(cell a,cell b){output(250);output(a);output(b);abort();}"
              "cell node_value(NodeId unused){return fixture_length;}"
              "NodeId node_a(NodeId unused){return fixture_start;}"
              + function("macro arena_advance_in_place(")
              + function("cell arena_cell_read(")
              + function("void arena_cell_write(")
              + function("cell token_matches_name(") + """
void main(){cell mode=input();while(mode){
    fixture_length=input();token_length=input();
    fixture_start.bank=input();fixture_start.page=input();fixture_start.slot=input();
    cell mismatch=input();cell seed=input();NodeId p=fixture_start;cell i;
    if(mode==1){
        while(i<fixture_length){
            cell value=seed+i;arena_cell_write(p,value);token_text[i]=value;
            if(i==mismatch){token_text[i]+=1;}
            i+=1;if(i<fixture_length){arena_advance_in_place!(p,1);}
        }
    }
    NodeId unused;output(token_matches_name(unused));
    // A comparison must preserve every source byte and the caller's cursor.
    p=fixture_start;i=0;
    if(mode==1){
        while(i<fixture_length){
            output(arena_cell_read(p));output(token_text[i]);i+=1;
            if(i<fixture_length){arena_advance_in_place!(p,1);}
        }
    }
    output(fixture_start.bank);output(fixture_start.page);output(fixture_start.slot);
    mode=input();}}
""")
    rng = random.Random(2464)
    lengths = [1, 2, 3, 4, 5, 6, 7, 15, 16, 17, 31, 32, 33, 63, 64]
    cases = []
    for length in lengths:
        starts = sorted({0, 1, 253, 254, 255, 256, 65533, 65534, 65535, 65536,
                         2097152-length})
        for start in starts:
            for mismatch in [*range(length), 255]:
                cases.append((1, length, length, start, mismatch, rng.randrange(256)))
            cases.append((1, length, length-1, start, 255, rng.randrange(256)))
    # Unequal lengths must reject before touching even an invalid arena cursor.
    cases += [(2, 3, 2, 2097152, 255, 0), (2, 64, 63, 2097152, 255, 255)]

    def stream(rows):
        data, expected = bytearray(), bytearray()
        for mode, length, token_length, start, mismatch, seed in rows:
            bank, low = divmod(start, 65536)
            page, slot = divmod(low, 256)
            data += bytes([mode, length, token_length, bank, page, slot, mismatch, seed])
            expected.append(int(length == token_length and mismatch >= length))
            if mode == 1:
                for i in range(length):
                    value = (seed+i) & 255
                    expected += bytes([value, (value+(i == mismatch)) & 255])
            expected += bytes([bank, page, slot])
        return bytes(data)+b"\0", bytes(expected)

    def run(command, data):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=300)
        assert result.returncode == 0, (command, result.stderr[-1500:])
        return result.stdout

    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-name-chunks-", dir=ROOT / "tmp") as directory:
        work = Path(directory)
        program = work / "program.bfc"
        program.write_text(source)
        bf = work / "program.bf"
        generated = run([*interpreter, str(args.selfhost_compiler.resolve())], source.encode())
        assert b"BFC_STAGE12_ERROR" not in generated, generated[-100:]
        bf.write_bytes(generated)
        data, expected = stream(cases)
        assert run([compiler, "--run-ir", str(program)], data) == expected
        assert run([*interpreter, str(bf)], data) == expected
        edges = [(1, n, n, 2097152-n, mismatch, 255)
                 for n in [1, 2, 3, 4, 63, 64] for mismatch in [0, n-1, 255]] + cases[-2:]
        edge_data, edge_expected = stream(edges)
        assert run([*interpreter, *RLE_ONLY, str(bf)], edge_data) == edge_expected
        if args.cir_compiler:
            cir = work / "program.cir"
            cir.write_bytes(run([*interpreter, str(args.cir_compiler.resolve())], source.encode()))
            assert b"BFC_STAGE12_ERROR" not in cir.read_bytes()
            assert run([compiler, "--cir-input", str(cir), "--run-ir"], data) == expected
        print(f"{len(cases)} name comparisons and {len(edges)} RLE-only cases: all mismatch positions, "
              "length rejection before invalid access, source preservation, page/bank/arena end passed",
              flush=True)


if __name__ == "__main__":
    main()
