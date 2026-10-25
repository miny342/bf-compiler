#!/usr/bin/env python3
"""Check arena advance, cold/reused allocation, bank boundaries and exhaustion."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ["--disable-clear", "--disable-scan", "--disable-transfer",
            "--disable-countdown", "--disable-compare", "--disable-remote-transfer"]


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
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())
    codegen_flags = ["--enable-nibble-transfer"] if args.enable_nibble_transfer else []
    if not args.enable_bit_dispatch:
        codegen_flags.append("--disable-bit-dispatch")
    if args.disable_left_stack:
        codegen_flags.append("--disable-left-stack")
    arena = (ROOT / "selfhost/stage2/compiler/06_arena.bfc").read_text()
    last_bank = int(re.search(r"ARENA_LAST_BANK = (\d+)", arena)[1])
    last_page = int(re.search(r"ARENA_LAST_PAGE = (\d+)", arena)[1])
    start = arena.index("macro arena_advance_in_place(")
    end = arena.index("\ncell arena_cell_read(", start)
    allocation_start = arena.index("NodeId allocate_cells(")
    allocation_end = arena.index("\ncell node_cell_count(", allocation_start)
    program = (f"const cell ARENA_LAST_BANK={last_bank};"
               f"const cell ARENA_LAST_PAGE={last_page};"
               "struct NodeId{cell bank;cell page;cell slot;}"
               "NodeId arena_next;cell arena_exhausted;cell arena_reused;"
               "void fail(cell a,cell b){output(250);output(a);output(b);abort();}"
               + arena[start:end] + arena[allocation_start:allocation_end] + """
// Trace the actual wrapper address without allocating the million-cell arena.
cell arena_cell_read(NodeId p){output(p.bank);output(p.page);return p.slot;}
void arena_cell_write(NodeId p,cell v){output(p.bank);output(p.page);output(p.slot);output(v);}
void main(){cell mode=input();while(mode){
    NodeId p;p.bank=input();p.page=input();p.slot=input();cell amount=input();
    if(mode==4||mode==5||mode==6){
        arena_next=p;arena_reused=mode==5;arena_exhausted=mode==6;
        NodeId allocated=allocate_cells(amount);
        output(allocated.bank);output(allocated.page);output(allocated.slot);
        output(arena_next.bank);output(arena_next.page);output(arena_next.slot);
        output(arena_exhausted);output(amount);
    }
    else if(mode==2){output(arena_read(p,amount));}
    else if(mode==3){arena_write(p,amount,177);}
    else {
        NodeId q=arena_advance(p,amount);
        output(q.bank);output(q.page);output(q.slot);
        output(p.bank);output(p.page);output(p.slot);
        output(arena_read(p,amount));arena_write(p,amount,177);
        output(p.bank);output(p.page);output(p.slot);
    }
    mode=input();
}}
""")
    span = (last_page + 1) * 256

    def fixture(cases):
        data, expected = bytearray(), bytearray()
        for bank, page, slot, amount in cases:
            total = bank * span + page * 256 + slot + amount
            result_bank, remainder = divmod(total, span)
            assert result_bank <= last_bank
            result_page, result_slot = divmod(remainder, 256)
            data.extend((1, bank, page, slot, amount))
            expected.extend((result_bank, result_page, result_slot, bank, page, slot,
                             result_bank, result_page, result_slot,
                             result_bank, result_page, result_slot, 177, bank, page, slot))
        data.append(0)
        return bytes(data), bytes(expected)

    cases = []
    for slot in range(256):
        for amount in range(256):
            bank = (slot + amount) % (last_bank + 1)
            page = (slot * 37 + amount * 13) % (last_page + 1)
            if bank == last_bank and page == last_page and slot + amount >= 256:
                bank -= 1
            cases.append((bank, page, slot, amount))
    cases += [(b, last_page, 255, 1) for b in range(last_bank)]
    cases += [(last_bank, last_page, 255, 0), (0, 0, 0, 255)]
    data, expected = fixture(cases)
    small_data, small_expected = fixture([(0, 0, 0, 0), (0, 0, 255, 1),
                                          (0, last_page, 255, 255),
                                          (last_bank, last_page, 255, 0)])

    def allocation_fixture(rows):
        payload, result = bytearray(), bytearray()
        capacity = (last_bank + 1) * span
        for mode, bank, page, slot, count in rows:
            first = bank * span + page * 256 + slot
            assert count and first + count <= capacity
            payload.extend((mode, bank, page, slot, count))
            if mode == 5:
                # Reused storage must be cleared exactly once per requested cell;
                # cold storage must not trigger any arena writes.
                for location in range(first, first + count):
                    b, offset = divmod(location, span)
                    p, s = divmod(offset, 256)
                    result.extend((b, p, s, 0))
            exhausted = first + count == capacity
            cursor = capacity - 1 if exhausted else first + count
            b, offset = divmod(cursor, span)
            p, s = divmod(offset, 256)
            result.extend((bank, page, slot, b, p, s, exhausted, count))
        return bytes(payload + b"\0"), bytes(result)

    allocation_cases = [(mode, bank, page, slot, count)
                        for mode in (4, 5) for bank in (0, 1, last_bank)
                        for page in (0, last_page - 1, last_page)
                        for slot in (0, 1, 15, 16, 127, 128, 254, 255)
                        for count in (1, 2, 3, 15, 16, 17, 127, 128, 254, 255)
                        if bank * span + page * 256 + slot + count <= (last_bank + 1) * span]
    allocation_data, allocation_expected = allocation_fixture(allocation_cases)
    allocation_small, allocation_small_expected = allocation_fixture([
        (4, 0, last_page, 255, 17), (5, 0, last_page, 255, 17),
        (4, last_bank, last_page, 1, 255), (5, last_bank, last_page, 255, 1)])

    def run(command, input_data=b""):
        result = subprocess.run(command, input=input_data, capture_output=True,
                                cwd=ROOT, check=True, timeout=180)
        return result.stdout

    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-advance-", dir=ROOT / "tmp") as directory:
        work = Path(directory)
        source = work / "program.bfc"
        source.write_text(program)
        assert run([compiler, "--run-ir", str(source)], data) == expected
        assert run([compiler, "--run-ir", str(source)], allocation_data) == allocation_expected
        variants = []
        for entry in ["profile", "cir"]:
            driver = work / (entry + "-compiler.bfc")
            driver.write_bytes(run([str(ROOT / "scripts/concat-stage2-compiler.sh"), entry,
                                    *codegen_flags]))
            generated = run([compiler, "--run-ir", "--disable-function-inline", str(driver)],
                            program.encode())
            path = work / ("program.bf" if entry == "profile" else "program.cir")
            path.write_bytes(generated)
            if entry == "profile":
                variants.append(path)
                if args.selfhost_compiler:
                    assert generated == run([interpreter, "--unlimited-tape", "--no-progress",
                                             str(args.selfhost_compiler.resolve())], program.encode())
            else:
                assert run([compiler, "--cir-input", str(path), "--run-ir"], data) == expected
                for name, flags in [("default", []), ("triple", ["--enable-nibble-transfer",
                                     "--enable-inplace-compare", "--enable-anchor-bank"])]:
                    bf = work / (name + ".bf")
                    bf.write_bytes(run([compiler, "--cir-input", str(path), "--unlimited-tape",
                                        "--compressed-bf", *flags]))
                    variants.append(bf)
        for bf in variants:
            command = [interpreter, "--unlimited-tape", "--no-progress"]
            assert run([*command, str(bf)], data) == expected, bf.name
            assert run([*command, *RLE_ONLY, str(bf)], small_data) == small_expected, bf.name
            assert run([*command, str(bf)], allocation_data) == allocation_expected, bf.name
            assert run([*command, *RLE_ONLY, str(bf)], allocation_small) == allocation_small_expected, bf.name
            for mode in (4, 5, 6):
                # Empty/exhausted allocations preserve B/S. Overflow preserves
                # B/T; warm allocation clears its valid prefix before failing.
                empty = bytes((mode, last_bank, last_page, 255, 0, 0))
                assert run([*command, str(bf)], empty) == bytes((250, ord("B"), ord("S")))
                overflow = bytes((mode, last_bank, last_page, 255, 2, 0))
                prefix = bytes((last_bank, last_page, 255, 0)) if mode == 5 else b""
                code = "S" if mode == 6 else "T"
                assert run([*command, str(bf)], overflow) == prefix + bytes((250, ord("B"), ord(code)))
            for slot, amount in [(255, 1), (128, 128)]:
                for mode in (1, 2, 3):
                    invalid = bytes((mode, last_bank, last_page, slot, amount, 0))
                    assert run([*command, str(bf)], invalid) == bytes((250, ord("B"), ord("P")))
            print(f"{bf.name}: all 65,536 additions, bank carries, source preservation, "
                  "read/write traces, cold/warm allocations, exhaustion and RLE-only edges passed.", flush=True)


if __name__ == "__main__":
    main()
