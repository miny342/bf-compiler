#!/usr/bin/env python3
"""Check load/store spans and the shared triple-read portal against Rust IR."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE = ['--disable-clear', '--disable-scan', '--disable-transfer', '--disable-countdown',
       '--disable-compare', '--disable-remote-transfer']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', type=Path, required=True)
    parser.add_argument('--interpreter', type=Path, required=True)
    parser.add_argument('--selfhost-compiler', type=Path, required=True)
    parser.add_argument('--public-cir', action='store_true')
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())
    selfhost = str(args.selfhost_compiler.resolve())

    def run(command, data=b''):
        r = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=180)
        assert r.returncode == 0, (command, r.stderr[-2000:])
        return r

    def generate(source):
        bf = run([interpreter, '--unlimited-tape', '--no-progress', selfhost], source.encode()).stdout
        assert b'BFC_STAGE12_ERROR' not in bf, bf[-100:]
        return bf

    (ROOT / 'tmp').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='selfhost-memory-', dir=ROOT / 'tmp') as directory:
        work = Path(directory)

        def check(name, source, datasets, rle=True, expected_outputs=None):
            src = work / (name + '.bfc'); src.write_text(source)
            bf = work / (name + '.bf'); bf.write_bytes(generate(source))
            for index, data in enumerate(datasets):
                expected = (expected_outputs[index] if expected_outputs is not None
                            else run([compiler, '--run-ir', str(src)], data).stdout)
                native = run([interpreter, '--unlimited-tape', '--no-progress', '--stats', str(bf)], data)
                assert native.stdout == expected, (name, data, native.stdout, expected)
                if rle:
                    plain = run([interpreter, '--unlimited-tape', '--no-progress', '--stats', *RLE, str(bf)], data)
                    assert plain.stdout == expected, (name, data, 'RLE output')
                    count = lambda log: int(re.search(rb'(?m)^executed_rle_instructions=(\d+)$', log)[1])
                    assert count(native.stderr) == count(plain.stderr), (name, 'RLE counter')
            print(name + ': native/RLE output and counters matched', flush=True)
            if args.public_cir and name in ['page', 'store-only', 'order', 'static', 'wide-cell', 'wide-stride', 'wide-prefix', 'struct-buffer']:
                driver = work / 'cir-driver.bfc'
                driver.write_bytes(run([str(ROOT / 'scripts/concat-stage2-compiler.sh'), 'cir']).stdout)
                wire = work / (name + '.cir')
                wire.write_bytes(run([compiler, '--run-ir', '--no-ir-transitions', str(driver)], source.encode()).stdout)
                for data in datasets[:1]:
                    assert run([compiler, '--cir-input', str(wire), '--run-ir'], data).stdout == run([compiler, '--run-ir', str(src)], data).stdout

        check('struct-buffer', '''struct Record{cell page;cell slot;cell value;}
        struct Wrapped{cell head;Record body;cell tail;}
        cell[3][256] g;
        void tail_store(Record r){store(g[r.page][r.slot],r);return;}
        void keep_store(Record r){store(g[r.page][r.slot],r);output(r.page);output(r.slot);output(r.value);}
        Record return_store(Record r){store(g[r.page][r.slot],r);return r;}
        void nested_store(Record r){{store(g[r.page][r.slot],r);}output(r.value);}
        void constant_store(Record r){store(g[0][8],r,2);return;}
        void main(){while(input()){
          Wrapped w;w.head=81;w.tail=82;
          w.body.page=input();w.body.slot=input();w.body.value=input();
          Record saved=w.body;tail_store(w.body);
          load(w.body,g[w.body.page][w.body.slot]);
          output(w.body.page);output(w.body.slot);output(w.body.value);
          keep_store(saved);Record got=return_store(saved);
          output(got.page);output(got.slot);output(got.value);nested_store(saved);
          constant_store(saved);load(got,g[0][8],2);output(got.page);output(got.slot);output(got.value);
          load(w.body,g[saved.page][saved.slot],2);output(w.body.value);
          output(saved.page);output(saved.slot);output(saved.value);output(w.head);output(w.tail);
        }}''', [b''.join(bytes([1,p,s,v]) for p in [0,1] for s in [0,254,255]
                           for v in [0,1,127,255])+b'\0'])
        check('page', '''cell head;cell[3][256] g;cell tail;
        void main(){head=77;tail=88;while(input()){cell p=input();cell s=input();
          cell[4] b;b[0]=input();b[1]=input();b[2]=input();b[3]=99;
          store(g[p][s],b,3);b[0]=7;b[1]=7;b[2]=7;load(b,g[p][s],3);
          output(b[0]);output(b[1]);output(b[2]);output(b[3]);
          load(b,g[p][s],3);output(b[0]);output(b[1]);output(b[2]);
          output(p);output(s);output(head);output(tail);}}''',
              [b''.join(bytes([1,p,s,v,(v+1)%256,(v+2)%256]) for p in [0,1,2]
                        for s in [0,1,15,16,253,254,255] if p<2 or s<=253
                        for v in [0,1,127,255])+b'\0'])
        check('store-only', '''cell head;cell[3][256] g;cell tail;
        void main(){head=71;tail=72;while(input()){cell p=input();cell s=input();
          cell[3] b;b[0]=input();b[1]=input();b[2]=input();
          store(g[p][s],b);output(b[0]);output(b[1]);output(b[2]);
          output(g[p][s]);cell t=s+1;cell q=p;if(t==0){q+=1;}output(g[q][t]);
          t+=1;if(t==0){q+=1;}output(g[q][t]);output(head);output(tail);}}''',
              [b''.join(bytes([1,p,s,v,(v+1)%256,(v+2)%256]) for p in [0,1,2]
                        for s in [0,1,15,16,253,254,255] if p<2 or s<=253
                        for v in [255,0,127,1])+b'\0'])
        check('static', '''cell[3][256] g;macro read(b,p){load(b,p,3);}
        void main(){cell[2][4] b;b[1][0]=41;b[1][1]=42;b[1][2]=43;b[1][3]=99;
          g[2][0]=81;g[2][1]=82;store(g[0][255],b[1],3);read!(b[0],g[0][255]);
          output(b[0][0]);output(b[0][1]);output(b[0][2]);output(b[1][3]);
          cell s=input();load(b[0],g[1][s],3);output(b[0][0]);output(b[0][1]);output(b[0][2]);}''', [bytes([s]) for s in [0,253,254,255]])
        check('order', '''cell[3][256] g;cell count;
        cell page(){output('p');count+=1;return input();}
        cell slot(){output('s');count+=1;return input();}
        void f(cell n,cell[3] b){if(n){f(n-1,b);}else{store(g[page()][slot()],b);}output(b[0]);}
        void main(){cell[3] b;b[0]=1;b[1]=127;b[2]=255;f(3,b);
          load(b,g[page()][slot()]);output(b[0]);output(b[1]);output(b[2]);output(count);}''', [bytes([0,255,0,255])])
        check('small', '''cell[12] g;void main(){cell[5] b;b[0]=1;b[1]=2;b[2]=3;b[3]=4;b[4]=5;
          cell i=input();store(g[i],b);load(b,g[i]);output(b[0]);output(b[4]);}''', [b'\x03'])
        # Wide global offsets: bank/page/slot select one shared 24-bit region.
        check('wide-cell', '''cell[2][256][256] g;
        void main(){while(input()){cell b=input();cell p=input();cell s=input();cell v=input();
          g[b][p][s]=v;output(g[b][p][s]);g[b][p][s]+=1;output(g[b][p][s]);
          g[b][p][s]-=1;output(g[b][p][s]);output(b);output(p);output(s);}}''',
              [b''.join(bytes([1,b,p,s,v]) for b in [0,1] for p in [0,1,255]
                        for s in [0,254,255] for v in [0,1,127,255])+b'\0'])
        # With span accessors enabled, header7 is a width for load/store but
        # still a full byte addend for +=/-=. Do not truncate it to two bits.
        ops_rows = [(b,p,s,v) for b in [0,1] for p in [0,255] for s in [0,255]
                    for v in [0,1,3,4,15,16,127,128,254,255]]
        check('wide-ops-shared', '''cell before;cell[2][256][256] g;cell after;cell[3][256] trigger;
        void main(){before=81;after=82;cell[3] probe;cell z;load(probe,trigger[z][z]);
          while(input()){cell b=input();cell p=input();cell s=input();cell v=input();
            g[b][p][s]=7;g[b][p][s]+=v;output(g[b][p][s]);
            g[b][p][s]-=v;output(g[b][p][s]);output(v);}output(before);output(after);}''',
              [b''.join(bytes([1,*r]) for r in ops_rows)+b'\0'])
        # Exercise every slot digit, including slot/page/bank carry with a
        # one-cell field prefix. Run both direct and shared-wire requests.
        for shared in [False, True]:
            setup = 'cell[3] probe;cell z;load(probe,trigger[z][z]);' if shared else ''
            trigger = 'cell[3][256] trigger;' if shared else ''
            check('wide-slot-digits-' + str(int(shared)),
                  '''struct S{cell prefix;cell[2][256][256] g;cell suffix;}S object;''' + trigger + '''
                  void main(){object.prefix=81;object.suffix=82;''' + setup + '''
                    while(input()){cell b=input();cell s=input();cell v=input();
                      object.g[b][255][s]=v;output(object.g[b][255][s]);
                      output(b);output(s);output(object.prefix);output(object.suffix);}}''',
                  [b''.join(bytes([1,b,s,(s+127)%256]) for b in [0,1]
                            for s in range(256))+b'\0'])
        check('wide-fixed', '''cell before;cell[2][256][256] g;cell after;
        attribute(fixed) cell get(cell b,cell p,cell s){return g[b][p][s];}
        attribute(fixed) void put(cell b,cell p,cell s,cell v){g[b][p][s]=v;}
        cell rec(cell n){if(n){put(1,255,255,n);cell v=get(1,255,255);return v+rec(n-1);}return 0;}
        void main(){before=81;after=82;output(rec(5));output(before);output(after);}''', [b''])
        # The shared bank route switches at64 banks. Cover both sides and the
        # next bit-width boundary, including spans across page/bank boundaries.
        for banks in [63, 64, 65, 129]:
            check('wide-bank-policy-' + str(banks),
                  'cell head;cell[' + str(banks) + '''][256][256] g;cell tail;
                  void main(){head=81;tail=82;while(input()){
                    cell b=input();cell p=input();cell s=input();cell v=input();
                    cell[3] a;a[0]=v;a[1]=v+1;a[2]=v+2;store(g[b][p][s],a);
                    load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);
                    g[b][p][s]+=v;output(g[b][p][s]);g[b][p][s]-=v;output(g[b][p][s]);
                    output(b);output(p);output(s);output(head);output(tail);}}''',
                  [b''.join(bytes([1,b,p,s,v]) for b in [0,1,31,32,banks-2,banks-1]
                            for p,s in [(0,0),(255,253),(255,255)] for v in [0,127,255]
                            if b*65536+p*256+s+3<=banks*65536)+b'\0'])
        check('wide-tree-scalar', '''cell[64][256][256] g;
        attribute(fixed) cell get(cell b,cell p,cell s){return g[b][p][s];}
        void main(){while(input()){cell b=input();cell s=input();cell v=input();
          g[b][255][s]=v;output(get(b,255,s));g[b][255][s]+=1;
          output(g[b][255][s]);g[b][255][s]-=1;output(g[b][255][s]);}}''',
              [b''.join(bytes([1,b,s,v]) for b in [0,1,31,32,63]
                        for s in [0,255] for v in [0,1,127,255])+b'\0'])
        # A prefix carries the last logical element into bank64. Capacity must
        # include that extra bank rather than infer six bits from the array.
        check('wide-tree-prefix', '''struct S{cell prefix;cell[64][256][256] g;cell suffix;}S object;
        void main(){object.prefix=81;object.suffix=82;cell b=input();cell s=input();
          object.g[b][255][s]=255;output(object.g[b][255][s]);
          object.g[b][255][s]+=1;output(object.g[b][255][s]);
          output(object.prefix);output(object.suffix);}''',
              [bytes([b,s]) for b in [0,31,32,63] for s in [0,254,255]])
        check('wide-tree-global-base', '''cell[2][129] pad;cell[64][256][256] g;
        void main(){pad[0][0]=71;pad[1][128]=72;cell b=input();cell s=input();
          g[b][255][s]=255;output(g[b][255][s]);g[b][255][s]+=1;output(g[b][255][s]);
          output(pad[0][0]);output(pad[1][128]);}''',
              [bytes([b,s]) for b in [0,31,32,63] for s in [0,253,254,255]])
        invalid_tree_rows = [(63,255,255),(64,0,0),(255,255,255),(64,255,255)]
        check('wide-tree-invalid-reuse', '''cell head;cell[64][256][256] g;cell tail;
        void main(){head=71;tail=72;while(input()){cell b=input();cell p=input();cell s=input();
          cell[3] a;a[0]=255;a[1]=255;a[2]=255;store(g[b][p][s],a);
          load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);
          g[0][0][0]=7;output(g[0][0][0]);g[b][p][s]=9;output(g[b][p][s]);
          output(head);output(tail);}}''',
              [b''.join(bytes([1,*row]) for row in invalid_tree_rows)+b'\0'],
              expected_outputs=[b''.join(bytes([0,0,0,7,9 if b==63 else 0,71,72])
                                        for b,p,s in invalid_tree_rows)])
        # Store all addresses before reading them in reverse order, so wrong
        # return digits cannot hide behind an immediate store/read pair.
        # The prefix carries slot255 into the next physical page/bank.
        rows = [(b,p,(b*17+p*37+127)%256) for b in [0,1,15,16,31] for p in range(256)]
        digits_data = (b''.join(bytes([1,b,p,v]) for b,p,v in rows) +
                       b''.join(bytes([2,b,p,0]) for b,p,v in reversed(rows)) + b'\0')
        digits_expected = bytes(v for b,p,v in reversed(rows)) + bytes([81,82])
        for shared in [False, True]:
            setup = 'cell[3] probe;cell z;load(probe,trigger[z][z]);' if shared else ''
            trigger = 'cell[3][256] trigger;' if shared else ''
            check('wide-return-digits-' + str(int(shared)),
                  '''struct S{cell prefix;cell[32][256][256] g;cell suffix;}S object;''' + trigger + '''
                  void main(){object.prefix=81;object.suffix=82;''' + setup + '''
                    cell mode=input();while(mode){cell b=input();cell p=input();cell v=input();
                      if(mode==1){object.g[b][p][255]=v;}else{output(object.g[b][p][255]);}
                      mode=input();}output(object.prefix);output(object.suffix);}''',
                  [digits_data], expected_outputs=[digits_expected])
        check('wide-general-span', '''cell[2][256][256] g;
        void main(){cell b=input();cell p=input();cell s=input();cell[5] a;
          a[0]=1;a[1]=255;a[2]=0;a[3]=127;a[4]=254;store(g[b][p][s],a);
          a[0]=0;a[4]=0;load(a,g[b][p][s]);
          output(a[0]);output(a[1]);output(a[2]);output(a[3]);output(a[4]);
          output(b);output(p);output(s);}''',
              [bytes(row) for row in [(0,255,253),(0,255,255),(1,255,251)]])
        check('wide-invalid-bank', '''cell before;cell[2][256][256] g;cell after;
        void main(){before=71;after=72;cell b=input();cell p=input();cell s=input();
          g[b][p][s]=255;output(g[b][p][s]);output(before);output(after);}''',
              [bytes(row) for row in [(2,0,0),(2,255,255),(255,255,255)]],
              expected_outputs=[bytes([0,71,72])]*3)
        wide_rows = [(b,p,s,v) for b in [0,1] for p in [0,254,255]
                     for s in [0,253,254,255] for v in [0,1,127,255]]
        wide_data = b''.join(bytes([1,b,p,s,v,(v+1)%256,(v+2)%256]) for b,p,s,v in wide_rows)+b'\0'
        wide_expected = b''.join(bytes([v,(v+1)%256,(v+2)%256]) +
                                (bytes([v,(v+1)%256,(v+2)%256]) if b*65536+p*256+s+3<=131072 else bytes(3))
                                for b,p,s,v in wide_rows)
        check('wide-span', '''cell[2][256][256] g;
        void main(){while(input()){cell b=input();cell p=input();cell s=input();cell[3] a;
          a[0]=input();a[1]=input();a[2]=input();store(g[b][p][s],a);
          output(a[0]);output(a[1]);output(a[2]);a[0]=7;a[1]=7;a[2]=7;
          load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);}}''',
              [wide_data], expected_outputs=[wide_expected])
        check('wide-stride', '''cell[3][200][200] g;cell[3][256] small;
        void main(){cell b=input();cell p=input();cell s=input();g[b][p][s]=255;
          small[1][255]=17;output(g[b][p][s]);g[b][p][s]+=2;output(g[b][p][s]);
          output(small[1][255]);output(b);output(p);output(s);}''',
              [bytes([b,p,s]) for b in [0,1,2] for p in [0,199] for s in [0,199]])
        check('wide-prefix', '''struct S{cell prefix;cell[2][256][256] g;cell suffix;}S object;
        cell bank(){output('b');return input();}cell page(){output('p');return input();}
        cell slot(){output('s');return input();}
        void main(){object.prefix=81;object.suffix=82;
          object.g[bank()][page()][slot()]=127;
          cell b=input();cell p=input();cell s=input();output(object.g[b][p][s]);
          output(object.prefix);output(object.suffix);}''',
              [bytes([b,p,s,b,p,s]) for b in [0,1] for p in [0,255] for s in [0,255]])
        check('aggregate', '''struct S{cell a;cell b;cell c;}S[100] g;
        void main(){cell i=input();S v;v.a=255;v.b=0;v.c=127;g[i]=v;
          S r=g[i];output(r.a);output(r.b);output(r.c);S q=g[i];output(q.a);output(q.c);}''', [bytes([i]) for i in [0,84,85,99]])
        check('fixed', '\n'.join([
            'cell[2][256] g;struct S{cell a;cell b;cell c;}',
            'attribute(fixed) S get(cell p,cell s){cell[3] b;load(b,g[p][s]);S r;r.a=b[0];r.b=b[1];r.c=b[2];return r;}',
            'cell rec(cell n){if(n){S r=get(0,255);return r.a+r.b+r.c+rec(n-1);}return 0;}',
            'void main(){g[0][255]=1;g[1][0]=2;g[1][1]=255;output(rec(5));}'
        ]), [b''])
        # Invalid spans have the BF portal's bounded-access semantics: a load
        # returns zeros and a store changes nothing. Rust IR rejects them, so
        # model those cases independently. Alternate valid/invalid requests and
        # scalar/triple reads to expose stale index, buffer or dispatch state.
        requests = [(2, 253, (255, 127, 1)), (2, 254, (0, 0, 0)),
                    (255, 255, (255, 255, 255)), (0, 15, (0, 1, 0)),
                    (0, 15, (0, 0, 0)), (0, 255, (1, 0, 255)),
                    (3, 0, (1, 1, 1)), (2, 253, (0, 0, 0))]
        memory = bytearray(768)
        expected = bytearray()
        for page, slot, value in requests:
            start = page * 256 + slot
            if start + 3 <= len(memory):
                memory[start:start + 3] = bytes(value)
                expected.extend(memory[start:start + 3])
            else:
                expected.extend(bytes(3))
            expected.append(memory[start] if start < len(memory) else 0)
            expected.extend((81, 82))
        data = b''.join(bytes((1, page, slot, *value))
                        for page, slot, value in requests) + b'\0'
        check('invalid-span-reuse', '''cell before;cell[3][256] g;cell after;
        void main(){before=81;after=82;while(input()){cell p=input();cell s=input();
          cell[3] b;b[0]=input();b[1]=input();b[2]=input();store(g[p][s],b);
          load(b,g[p][s]);output(b[0]);output(b[1]);output(b[2]);
          output(g[p][s]);output(before);output(after);}}''',
              [data], expected_outputs=[bytes(expected)])
        # Invalid wide requests retain index/width fields. A scalar read and
        # a collected triple must both reset that state before the next call.
        requests = [(0, 0, 0, (255, 127, 1)), (1, 255, 253, (1, 2, 3)),
                    (1, 255, 254, (127, 128, 255)), (2, 0, 0, (255, 255, 255)),
                    (255, 255, 255, (1, 1, 1)), (0, 0, 255, (0, 1, 255)),
                    (1, 255, 255, (81, 82, 83)), (0, 0, 0, (0, 0, 0))]
        memory = bytearray(2 * 65536)
        expected = bytearray()
        for bank, page, slot, value in requests:
            start = bank * 65536 + page * 256 + slot
            if start + 3 <= len(memory):
                memory[start:start + 3] = bytes(value)
            expected.extend(memory[start:start + 3] if start + 3 <= len(memory) else bytes(3))
            expected.append(memory[start] if start < len(memory) else 0)
            if start < len(memory):
                memory[start] = value[0]
            expected.append(memory[start] if start < len(memory) else 0)
            expected.extend(memory[start:start + 3] if start + 3 <= len(memory) else bytes(3))
            expected.extend((81, 82))
        data = b''.join(bytes((1, bank, page, slot, *value))
                        for bank, page, slot, value in requests) + b'\0'
        check('wide-invalid-collection-reuse', '''
        cell[2][129] pad;cell[2][256][256] g;cell tail;
        attribute(fixed) cell get(cell b,cell p,cell s){return g[b][p][s];}
        void main(){pad[0][0]=81;tail=82;while(input()){
          cell b=input();cell p=input();cell s=input();cell[3] a;
          a[0]=input();a[1]=input();a[2]=input();cell v=a[0];store(g[b][p][s],a);
          load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);output(get(b,p,s));
          g[b][p][s]=v;output(get(b,p,s));
          load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);
          output(pad[0][0]);output(tail);}}''', [data],
              expected_outputs=[bytes(expected)])
        # Exercise the production arena helper through the actual BF compiler,
        # including all banks, bank-crossing spans and the absolute arena end.
        arena = (ROOT / 'selfhost/stage2/compiler/06_arena.bfc').read_text()
        def section(first, after):
            start = arena.index(first)
            return arena[start:arena.index(after, start)]
        minimal = section('// AST', 'WideValue wide_from_cell(')
        minimal += section('cell[32][256][256] arena_cells;', 'NodeId arena_next;')
        minimal += "void fail(cell a,cell b){output(a);output(b);abort();}"
        minimal += section('macro arena_advance_in_place(', 'cell arena_read(')
        minimal += section('cell arena_cell_read(', 'void reset_ast_arena(')
        minimal += section('NodeId arena_node_read(', 'NodeId node_name(')
        minimal += """void main(){cell mode=input();while(mode){NodeId id;id.bank=input();id.page=input();id.slot=input();
            NodeId value;value.page=0;value.slot=255;value.bank=127;
            if(mode==1){arena_node_write(id,0,value);}
            NodeId r=arena_node_read(id,0);output(r.page);output(r.slot);output(r.bank);
            output(id.bank);output(id.page);output(id.slot);
            output(value.page);output(value.slot);output(value.bank);mode=input();}}"""
        last_bank=int(re.search(r'ARENA_LAST_BANK = (\d+)',arena)[1])
        last_page=int(re.search(r'ARENA_LAST_PAGE = (\d+)',arena)[1])
        data = b''.join(bytes([1,b,p,s]) for b in range(last_bank+1) for p in [0,last_page]
                        for s in [0,15,16,253,254,255] if b<last_bank or p<last_page or s<=253) + b'\0'
        check('arena-banks', minimal, [data, bytes([2,last_bank,last_page,254,0])])
        for body in ['load(b,g[0],0);', 'load(b,g[0],4);', 'load(b,g[7]);',
                     'load(g,g[0]);', 'load(b,b[0]);', 'load(b,input());',
                     'load(b,g);', 'load(b,g[0],n);', 'store(g[0],b,0);']:
            source = 'cell[8] g;void main(){cell[3] b;cell n;'+body+'}'
            assert b'BFC_STAGE12_ERROR' in run([interpreter,'--unlimited-tape','--no-progress',selfhost],source.encode()).stdout, body
        print('invalid operands and lengths rejected', flush=True)


if __name__ == '__main__':
    main()
