#!/usr/bin/env python3
"""Exercise selfhost frontier layout, full-width PCs and native/RLE agreement."""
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
    args = parser.parse_args()
    compiler, interpreter = str(args.compiler.resolve()), str(args.interpreter.resolve())

    def run(command, data=b"", timeout=300):
        result = subprocess.run(command, input=data, capture_output=True, timeout=timeout, cwd=ROOT)
        assert result.returncode == 0, result.stderr.decode(errors="replace")
        return result

    # These low-level portal fixtures assert legacy right-stack bank offsets.
    source = run([str(ROOT / "scripts/concat-stage2-compiler.sh"), "profile",
                  "--enable-bit-dispatch", "--disable-left-stack", "--enable-nibble-transfer"]).stdout.decode()
    prefix = source.rsplit("void main() {", 1)[0]
    (ROOT / "tmp").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="selfhost-bit-dispatch-", dir=ROOT / "tmp") as directory:
        work = Path(directory)

        def build(name, body, data=b""):
            driver = work / (name + ".bfc")
            driver.write_text(prefix + "void main(){\n" + body + "\n}\n")
            return run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], data).stdout

        def check(name, bf, data, expected):
            artifact = work / (name + ".bf")
            artifact.write_bytes(bf)
            counts = []
            for extra in ([], RLE_ONLY):
                result = run([interpreter, "--unlimited-tape", "--no-progress", "--stats",
                              *extra, str(artifact)], data)
                assert result.stdout == expected, (name, result.stdout[:100], expected[:100])
                counts.append(int(re.search(rb"(?m)^executed_rle_instructions=(\d+)$",
                                            result.stderr)[1]))
            assert counts[0] == counts[1], (name, counts)

        limits = [1, 2, 3, 7, 8, 15, 16, 31, 32, 63, 64, 127, 128, 255, 256,
                  257, 1023, 1024, 4095, 4096, 8191, 8192, 32767, 32768, 65535]
        data = b"".join(n.to_bytes(2, "little") for n in limits)
        actual = build("widths", f"""reset_ast_arena();
            last_continuation=allocate_cells(CONTINUATION_CELLS);cell count;
            while(count<{len(limits)}){{NodeId id;id.slot=input();id.page=input();
                set_continuation_dispatch_id(last_continuation,id);configure_dispatch_layout();
                output(stage8_pc_bits);output(stage8_data_base);
                output(dispatch_local_capacity());output(portal_header_cells());count+=1;}}""", data)
        expected = b"".join(bytes((n.bit_length(), n.bit_length() + 2,
                                   min(239, 253 - n.bit_length()),
                                   64 if n.bit_length() <= 13 else 128)) for n in limits)
        assert actual == expected, (actual, expected)
        print("All width boundaries through 16 bits and persistent capacity passed", flush=True)

        # Span-only operations share the scalar accessor mode; their IR tags
        # are not adjacent to scalar tags. Unused bodies retain dense IDs.
        fixture = b"""cell[3][256] small;cell[2][256][256] large;
            void main(){cell i=input();cell[3] b;
                load(b,small[0][i]);store(large[0][0][i],b);}"""
        actual = build("portal-used-modes", """parse_ast_program();expand_ast_macros();analyze_ast_program();
            lower_ast_program();prepare_array_portals();
            cell i;while(i<8){output(stage12_portal_used[i]);i+=1;}
            output(portal_accessor_count());""", fixture)
        assert actual == bytes((1,0,0,0,0,1,0,0,8)), actual
        print("Span-only narrow/wide accessor usage and dense reservation passed", flush=True)

        # Selection uses the accessed extent, including an unaligned global
        # base. The last case reaches bank64 despite the array having64 banks.
        for banks, pad, maximum, bits in [(32,False,31,0),(63,False,62,0),
                                         (64,False,63,6),(65,False,64,7),
                                         (64,True,64,7)]:
            fixture = ("cell[2][129] pad;" if pad else "")
            fixture += "cell[" + str(banks) + "][256][256] g;void main(){cell b=input();cell s=input();output(g[b][255][s]);}"
            actual = build("bank-policy", """parse_ast_program();expand_ast_macros();analyze_ast_program();
                lower_ast_program();prepare_array_portals();
                output(stage12_bank_tree_maximum);output(stage12_bank_tree_bits);""", fixture.encode())
            assert actual == bytes([maximum,bits]), (banks,pad,actual)
        print("Bank routing threshold, width and unaligned global base passed",flush=True)

        ids = list(range(256)) + [(n << 8) | 255 for n in range(256)]
        data = b"".join(value.to_bytes(2, "little") for value in ids)
        bf = build("constants", """output_str("@BFCRLE2;");stage8_pc_bits=16;
            cell batch=2;cell count;cell position;
            while(batch){NodeId id;id.slot=input();id.page=input();cell bit=1;
                while(bit<=16){position=emit_constant(position,bit,255);bit+=1;}
                bit=1;while(bit<=16){position=emit_packet_clear(position,bit);bit+=1;}
                position=emit_pc_bits(position,1,id);
                bit=1;while(bit<=16){position=emit_raw_move(position,bit);
                    compiler_output!('.');bit+=1;}
                count+=1;if(count==0){batch-=1;}}""", data)
        expected = bytes(1 - ((value >> bit) & 1) for value in ids for bit in range(16))
        check("constants", bf, b"", expected)
        print("512 dirty PC vectors including 65535, native/RLE counters passed", flush=True)

        # Persistent frame 255 + scratch offset 15 exceeds the compiler's cell
        # coordinate range. Its split moves must still touch the right cells.
        # Resume/zero/head and a live unified return value must survive scratch.
        bf = build("wide-coordinates", """output_str("@BFCRLE2;");
            stage8_pc_bits=16;stage8_data_base=18;stage8_frame_cells=255;
            stage8_outbox_base=236;stage8_outbox_cells=1;
            cell position=emit_packet_one(0,0);cell bit=1;
            while(bit<=16){position=emit_packet_one(position,bit);bit+=1;}
            position=emit_raw_move(position,0);set_dispatch_context!(1);
            position=emit_constant(position,physical_frame_slot(0),173);
            position=emit_constant(position,FRAME_VALUE,91);
            position=emit_frame_copy(position,physical_frame_slot(0),physical_frame_slot(1));
            position=emit_move_to(position,physical_frame_slot(1));compiler_output!('.');
            position=emit_constant(position,FRAME_SCRATCH_3,81);
            position=emit_transfer(position,FRAME_SCRATCH_3,physical_frame_slot(2),0);
            position=emit_move_to(position,physical_frame_slot(2));compiler_output!('.');
            position=emit_move_to(position,FRAME_VALUE);compiler_output!('.');
            position=emit_move_to(position,0);set_dispatch_context!(0);
            bit=0;while(bit<18){position=emit_raw_move(position,bit);compiler_output!('.');bit+=1;}
            position=emit_raw_move(position,0);emit_repeat_character('>',255);
            position=0;bit=0;while(bit<19){position=emit_raw_move(position,bit);
                compiler_output!('.');bit+=1;}""")
        check("wide-coordinates", bf, b"", bytes((173, 81, 91)) + bytes([1] * 17 + [0]) + bytes(19))
        print("255-cell frame, scratch beyond 255, saved PC/zero/outbox separation passed", flush=True)

        # Scratch is in the frontier only for an ordinary matching stride.
        # Independent raw marker placement catches an extra/missing frame jump,
        # including VALUE, whose abstract ABI number otherwise looks scratch-like.
        saved_prefix = prefix
        for declaration in ('const cell LEFT_STACK = 0;', "const cell STACK_NEXT = '>';",
                            "const cell STACK_PREVIOUS = '<';"):
            assert saved_prefix.count(declaration) == 1, declaration
        for left in (False, True):
            prefix = saved_prefix.replace('const cell LEFT_STACK = 0;',
                                          'const cell LEFT_STACK = ' + str(int(left)) + ';')
            if left:
                prefix = prefix.replace("const cell STACK_NEXT = '>';", "const cell STACK_NEXT = '<';")
                prefix = prefix.replace("const cell STACK_PREVIOUS = '<';", "const cell STACK_PREVIOUS = '>';")
            bf = build("frontier-entry", """output_str("@BFCRLE2;");
                stage8_pc_bits=16;stage8_data_base=18;stage8_frame_cells=255;
                stage8_outbox_base=235;stage8_outbox_cells=1;
                emit_repeat_65536('>');cell position;cell test;
                while(test<12){cell width=255;if(test>=6){width=254;}
                    position=emit_raw_move(position,0);
                    position=emit_constant(position,0,11);
                    emit_repeat_character(STACK_NEXT,width);
                    position=emit_constant(0,0,22);
                    emit_repeat_character(STACK_PREVIOUS,width);position=0;
                    cell slot;cell selected=test;if(selected>=6){selected-=6;}
                    if(selected==1){slot=FRAME_PC_LOW;}
                    else if(selected==2){slot=FRAME_VALUE;}
                    else if(selected==3){slot=FRAME_RESTORE;}
                    else if(selected==4){slot=FRAME_SCRATCH_3;}
                    else if(selected==5){slot=physical_frame_slot(236);}
                    set_dispatch_context!(1);
                    position=emit_move_to(position,slot);
                    position=emit_next_context(position,width);compiler_output!('.');
                    set_dispatch_context!(0);
                    emit_repeat_character(STACK_PREVIOUS,width);compiler_output!('.');
                    position=0;test+=1;}""")
            check("frontier-entry", bf, b"", bytes([22,11])*12)
        prefix = saved_prefix
        print("Left/right frontier entry, scratch/VALUE/local and stride mismatch passed", flush=True)

        # First/last persistent cells -> opposite callee local -> outbox.
        # Displacements can exceed 255; bit-mode Restore is at W+1.
        for preserve, caller, callee in ((p, s, d) for p in (0, 1)
                                        for s, d in ((236, 0), (0, 236))):
            bf = build("frame255-transport", """output_str("@BFCRLE2;");
                stage8_pc_bits=16;stage8_data_base=18;stage8_frame_cells=255;
                stage8_outbox_base=235;stage8_outbox_cells=2;
                cell position=emit_packet_one(0,0);cell bit=1;
                while(bit<=16){position=emit_packet_one(position,bit);bit+=1;}
                position=emit_raw_move(position,0);set_dispatch_context!(1);
                cell source=physical_frame_slot(""" + str(caller) + """);
                cell target=physical_frame_slot(""" + str(callee) + """);
                position=emit_input(position,source);
                position=emit_transfer_to_next_context(position,source,target,255,""" + str(preserve) + """);
                position=emit_move_to(position,source);compiler_output!('.');
                position=emit_next_context(position,255);
                position=emit_move_to(position,target);compiler_output!('.');
                position=emit_transfer_to_previous_context(position,target,FRAME_VALUE,255);
                position=emit_move_to(position,target);compiler_output!('.');
                position=emit_previous_context(position,255);
                position=emit_move_to(position,FRAME_VALUE);compiler_output!('.');
                position=emit_move_to(position,0);set_dispatch_context!(0);
                bit=0;while(bit<18){position=emit_raw_move(position,bit);compiler_output!('.');bit+=1;}
                position=emit_raw_move(position,0);emit_repeat_character('>',255);position=0;
                bit=0;while(bit<18){position=emit_raw_move(position,bit);compiler_output!('.');bit+=1;}""")
            for value in (0, 1, 127, 255):
                check("frame255-transport", bf, bytes([value]),
                      bytes([value if preserve else 0, value, 0, value])
                      + bytes([1] * 17 + [0]) + bytes(18))
        print("255-cell frame cross-call/return, preserve/consume, 16-bit saved PCs and counters passed", flush=True)

        bf = build("tree16", """reset_ast_arena();first_continuation=null_node();
            last_continuation=null_node();cell high;cell low;
            while(high<128){NodeId c=new_continuation();node_set_tag(c,TERM_HALT);
                low+=1;if(low==0){high+=1;}}
            NodeId instruction=allocate_node(NODE_SCALAR_INSTRUCTION);
            node_set_tag(instruction,IR_OUTPUT_CONSTANT);
            arena_write(instruction,IR_FIELD_SOURCE,88);node_set_a(last_continuation,instruction);
            configure_dispatch_layout();calculate_stage8_frame_size();
            output_str("@BFCRLE2;@BFCDBG2;@ENDDBG;");
            cell position=emit_packet_one(0,0);position=emit_raw_move(position,0);
            emit_repeat_character('>',stage8_frame_cells);position=0;cell bit=1;
            while(bit<=16){position=emit_input(position,bit);bit+=1;}
            position=emit_raw_move(position,0);
            NodeId after=emit_bit_dispatch_level(first_continuation,16,1);
            bit=0;while(bit<19){position=emit_raw_move(position,bit);
                compiler_output!('.');bit+=1;}""")
        for value in (0, 1, 255, 256, 32767, 32768, 32769, 65535):
            data = bytes(1 - ((value >> bit) & 1) for bit in range(16))
            check("tree16", bf, data, (b"X" if value == 32768 else b"") + bytes(19))
        print("32,768-entry/16-bit tree, unused PCs, zero unwind and RLE counts passed", flush=True)

        bf = build("call16", """reset_ast_arena();first_continuation=null_node();
            last_continuation=null_node();cell high;cell low;
            while(high<128){NodeId c=new_continuation();node_set_tag(c,TERM_HALT);
                low+=1;if(low==0){high+=1;}}
            main_function=allocate_node(NODE_FUNCTION);node_set_tag(main_function,AST_TYPE_VOID);
            NodeId main_desc=allocate_node(NODE_FUNCTION_DESCRIPTOR);
            node_set_c(main_function,main_desc);node_set_a(main_desc,first_continuation);
            NodeId callee=allocate_node(NODE_FUNCTION);node_set_tag(callee,AST_TYPE_VOID);
            NodeId desc=allocate_node(NODE_FUNCTION_DESCRIPTOR);node_set_c(callee,desc);
            NodeId entry=node_next(first_continuation);node_set_a(desc,entry);
            first_function=main_function;node_set_next(main_function,callee);
            node_set_tag(first_continuation,TERM_CALL);node_set_name(first_continuation,callee);
            node_set_b(first_continuation,last_continuation);
            node_set_tag(entry,TERM_RETURN);node_set_value(entry,VOID_RETURN_SLOT);node_set_b(entry,callee);
            NodeId instruction=allocate_node(NODE_SCALAR_INSTRUCTION);node_set_tag(instruction,IR_OUTPUT_CONSTANT);
            arena_write(instruction,IR_FIELD_SOURCE,82);node_set_a(last_continuation,instruction);
            configure_dispatch_layout();calculate_stage8_frame_size();
            output_str("@BFCRLE2;@BFCDBG2;@ENDDBG;");
            cell position=emit_dispatch_program(0);""")
        check("call16", bf, b"", b"R")
        print("16-bit saved resume (ID 32768), call/return without PC copy passed", flush=True)

        # The one-guard unwind window extends to packet+33 at 16 bits.
        # Keep it out of live page payload even for the accessor entry packet.
        fixture = """cell before;cell[2][256] data;cell after;
            void main(){before=81;after=82;
                while(input()){cell p=input();cell i=input();cell v=input();
                    data[p][i]=v;output(data[p][i]);}
                output(before);output(after);}"""
        bf = build("portal16", """parse_ast_program();expand_ast_macros();analyze_ast_program();
            lower_ast_program();prepare_array_portals();
            NodeId id=continuation_dispatch_id(last_continuation);
            while(id.page<128){NodeId c=new_continuation();node_set_tag(c,TERM_HALT);
                id=continuation_dispatch_id(c);}
            configure_dispatch_layout();output_str("@BFCRLE2;@BFCDBG2;@ENDDBG;");
            cell position=emit_continuation_program(0);""", fixture.encode())
        check("portal16", bf, bytes((1,1,255,255,1,0,0,1,1,1,255,0,0)), bytes((255,1,0,81,82)))
        print("16-bit portal with live payload and both packet/zero windows passed", flush=True)

        # An unaligned base carries slot255/page255 into the next bank.
        # Slot digits in 3/4 must survive the temporary 53/54 carry work, and
        # those temporary cells must be zero before 16-bit dispatch unwinds.
        for banks, shared in [(2,False),(2,True),(64,False),(64,True)]:
            trigger = "cell[3][256] trigger;" if shared else ""
            setup = "cell[3] probe;cell z;load(probe,trigger[z][z]);" if shared else ""
            fixture = "cell before;cell[" + str(banks) + "][256][256] data;cell after;" + trigger + """
                void main(){before=81;after=82;""" + setup + """
                    cell b=input();cell p=input();cell s=input();
                    data[b][p][s]=127;output(data[b][p][s]);
                    data[b][p][s]+=1;output(data[b][p][s]);
                    data[b][p][s]-=1;output(data[b][p][s]);output(before);output(after);}"""
            bf=build("wide-portal16-"+str(int(shared)), """parse_ast_program();expand_ast_macros();analyze_ast_program();
                lower_ast_program();prepare_array_portals();
                NodeId id=continuation_dispatch_id(last_continuation);
                while(id.page<128){NodeId c=new_continuation();node_set_tag(c,TERM_HALT);
                    id=continuation_dispatch_id(c);}
                configure_dispatch_layout();output_str("@BFCRLE2;@BFCDBG2;@ENDDBG;");
                cell position=emit_continuation_program(0);""",fixture.encode())
            check("wide-portal16",bf,bytes([banks-1,255,255]),bytes([127,128,127,81,82]))
        print("16-bit wide portal preserves slot digits, bank carry and landing-window zeros",flush=True)

        # The block splitter borrows packet16..20 after the current PC is
        # consumed. Cover all bytes and six output lanes at maximum width.
        bf=build("wire-block-split", '''stage8_pc_bits=16;stage8_data_base=18;stage8_frame_cells=255;
            set_dispatch_context!(1);output_str("@BFCRLE2;");
            cell position=emit_move_to(0,0);compiler_output!(',');compiler_output!('[');
            cell i;while(i<6){cell target=34+i+i+i+i+i+i;if(i==5){target=84;}
                position=emit_move_to(position,FRAME_DATA_BASE);compiler_output!(',');
                position=emit_wire_argument_byte(position,FRAME_DATA_BASE,target,1);
                position=emit_wire_enter(position);position=emit_move_to(position,target);compiler_output!('.');
                position=emit_clear(position,target);position=emit_move_to(position,target+4);compiler_output!('.');
                position=emit_clear(position,target+4);cell scratch=16;while(scratch<=20){
                    position=emit_move_to(position,scratch);compiler_output!('.');scratch+=1;}
                position=emit_wire_leave(position);i+=1;}
            position=emit_move_to(position,0);compiler_output!(',');compiler_output!(']');''')
        data=b''.join(bytes([1]+[v]*6) for v in range(256))+b'\0'
        expected=b''.join((bytes([v%16,v//16])+bytes(5))*6 for v in range(256))
        check("wire-block-split",bf,data,expected)
        print("All byte-to-nibble blocks, six lanes and zero scratch matched native/RLE",flush=True)

        # Bounded conversion must leave Boolean bits, drain the source and
        # preserve both live PC packets. Reuse the scratch for every byte.
        bf=build("bank-byte-split", '''set_dispatch_context!(0);
            output_str("@BFCRLE2;");cell position;
            position=emit_constant(position,16,73);position=emit_constant(position,33,91);
            position=emit_move_to(position,0);compiler_output!(',');compiler_output!('[');
            cell field=3;cell count;
            while(count<4){if(count==1){field=12;}if(count==2){field=7;}if(count==3){field=128;}
                cell bits=8;if(count<2){bits=4;}
                position=emit_move_to(position,field);compiler_output!(',');
                position=emit_bank_split(position,field,89,bits);
                cell bit=89;while(bit<97){position=emit_move_to(position,bit);compiler_output!('.');
                    position=emit_clear(position,bit);bit+=1;}
                position=emit_move_to(position,field);compiler_output!('.');count+=1;}
            cell scratch=88;while(scratch<99){position=emit_move_to(position,scratch);
                compiler_output!('.');scratch+=1;}
            position=emit_move_to(position,16);compiler_output!('.');
            position=emit_move_to(position,33);compiler_output!('.');
            position=emit_move_to(position,0);compiler_output!(',');compiler_output!(']');''')
        values=list(range(256))+[255,0,1,0]
        rows=[(value%16,15-value%16,value,255-value) for value in values]
        data=b''.join(bytes([1,*row]) for row in rows)+b'\0'
        expected=b''.join(b''.join(bytes((value>>bit)&1 for bit in range(8))+b'\0'
                                  for value in row)+bytes(11)+bytes([73,91]) for row in rows)
        check("bank-byte-split",bf,data,expected)
        print("All byte/nibble thresholds, drained scratch, live PCs and reuse passed",flush=True)

        # Exercise the bank protocol independently with a small physical
        # stride: every byte bank, scratch/flag reuse and an occupied next
        # bank. Scans must stop at the selected bank, without overshooting.
        for route,bits in [('scan',0),('tree',8)]:
            bf=build("bank-"+route, f'''stage12_bank_tree_bits={bits};''' + '''stage12_span_portals=1;set_dispatch_context!(0);
                output_str("@BFCRLE2;");WideValue stride;stride.mid=1;cell position;
                position=emit_constant(position,16,73);position=emit_constant(position,33,91);
                WideValue end;end.high=1;
                emit_repeat_wide('>',end);position=emit_constant(position,81,77);
                position=emit_constant(position,82,88);position=emit_move_to(position,0);
                emit_repeat_wide('<',end);position=0;
                compiler_output!(',');compiler_output!('[');
                position=emit_move_to(position,80);compiler_output!(',');
                cell field=3;cell count;
                while(count<8){if(count==2){field=12;}if(count==4){field=7;}if(count==5){field=128;}
                    position=emit_move_to(position,field);compiler_output!(',');field+=1;count+=1;}
                position=emit_wide_bank_out(position,stride,IR_WIDE_ARRAY_STORE);
                count=0;field=3;while(count<5){if(count==2){field=12;}if(count==4){field=7;}
                    position=emit_move_to(position,field);compiler_output!('.');
                    position=emit_clear(position,field);field+=1;count+=1;}
                position=emit_wide_bank_in(position,stride,IR_WIDE_ARRAY_LOAD);
                field=128;while(field<131){position=emit_move_to(position,field);compiler_output!('.');
                    position=emit_clear(position,field);field+=1;}
                position=emit_move_to(position,16);compiler_output!('.');
                position=emit_move_to(position,33);compiler_output!('.');
                cell remaining=255;cell last;
                while(!last){field=81;while(field<=120){if(field<=82||field==85||field==86||field>=88){
                        position=emit_move_to(position,field);compiler_output!('.');}field+=1;}
                    position=emit_move_to(position,0);emit_repeat_wide('>',stride);position=0;
                    if(remaining){remaining-=1;}else{last=1;}}
                position=emit_move_to(position,81);compiler_output!('.');
                position=emit_move_to(position,82);compiler_output!('.');
                position=emit_move_to(position,0);emit_repeat_wide('<',end);position=0;
                compiler_output!(',');compiler_output!(']');''')
            rows = [(b, b%16, (b//16)%16, 15, b%16, 3, b, 255-b, 128)
                    for b in list(range(256)) + [0,255,1,0]]
            data=b''.join(bytes([1,*row]) for row in rows)+b'\0'
            expected=b''.join(bytes(row[1:])+bytes([73,91])+bytes(37*256)+bytes([77,88]) for row in rows)
            check("bank-"+route,bf,data,expected)
            print(route+": all256 banks, zero flags/scratch, live PCs and no overshoot matched native/RLE",flush=True)

        # A small PC leaves the old Restore offset inside future argument
        # storage. Duplicated live arguments catch that overlap immediately.
        program = """cell sum(cell a,cell b){return a+b;}
            void main(){while(input()){cell a=input();output(sum(a,a));output(a);
                output(sum(a,a));output(a);}}"""
        driver = work / "compiler.bfc"
        driver.write_text(source)
        bf = run([compiler, "--run-ir", "--no-ir-transitions", str(driver)], program.encode()).stdout
        data = b"".join(bytes((1, n)) for n in range(256)) + b"\0"
        expected = b"".join(bytes((2*n % 256, n, 2*n % 256, n)) for n in range(256))
        check("small-pc-live-arguments", bf, data, expected)
        print("Small-PC live duplicate arguments, frame reuse and RLE counts passed", flush=True)


if __name__ == "__main__":
    main()
