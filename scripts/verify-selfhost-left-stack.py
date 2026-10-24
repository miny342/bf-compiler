#!/usr/bin/env python3
"""Exercise finite left stacks, shared global roots, fixed contexts and overflow."""
import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE = ['--disable-clear', '--disable-scan', '--disable-transfer',
       '--disable-countdown', '--disable-compare', '--disable-remote-transfer']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', required=True, type=Path)
    parser.add_argument('--interpreter', required=True, type=Path)
    parser.add_argument('--selfhost-compiler', required=True, type=Path)
    parser.add_argument('--cir-compiler', type=Path,
                        help='optional BF compiler emitting public CIR')
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interp = [str(args.interpreter.resolve()), '--unlimited-tape', '--no-progress']
    calls = runpy.run_path(str(ROOT / 'scripts/verify-selfhost-call-moves.py'))
    (ROOT / 'tmp').mkdir(exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix='selfhost-left-stack-', dir=ROOT / 'tmp'))

    def run(cmd, data=b''):
        r = subprocess.run(cmd, input=data, capture_output=True, cwd=ROOT, timeout=180)
        assert r.returncode == 0, (cmd, r.stderr[-2000:])
        return r

    def generate(name, source):
        bf = run([*interp, str(args.selfhost_compiler.resolve())], source.encode()).stdout
        assert bf.startswith(b'@BFCRLE2;') and b'BFC_STAGE12_ERROR' not in bf, (name, bf[-200:])
        path = work / (name + '.bf'); path.write_bytes(bf)
        return path

    # Exercise real layout helpers at the 24-bit edge without allocating a
    # near-16MiB tape or constructing a huge selector just to test padding.
    arena = (ROOT / 'selfhost/stage2/compiler/06_arena.bfc').read_text()
    arithmetic = arena[arena.index('struct WideValue {'):arena.index('WideValue wide_multiply_length(')]
    semantic = (ROOT / 'selfhost/stage2/compiler/08_semantic.bfc').read_text()
    align = semantic[semantic.index('void align_large_global('):].split('\n}\n', 1)[0] + '\n}\n'
    layout_source = ('const cell LEFT_STACK=1;WideValue stage7_static_cells;WideValue stage7_layout_spare;'
        'void fail(cell a,cell b){output(69);abort();}' + arithmetic + align +
        'void check(cell l,cell m,cell h,cell sl,cell sm,cell sh,cell cl,cell cm,cell ch){'
        'stage7_static_cells.low=l;stage7_static_cells.mid=m;stage7_static_cells.high=h;'
        'stage7_layout_spare.low=sl;stage7_layout_spare.mid=sm;stage7_layout_spare.high=sh;'
        'WideValue c;c.low=cl;c.mid=cm;c.high=ch;align_large_global(c);'
        'output(stage7_static_cells.low);output(stage7_static_cells.mid);output(stage7_static_cells.high);'
        'output(stage7_layout_spare.low);output(stage7_layout_spare.mid);output(stage7_layout_spare.high);}'
        'void main(){'
        'check(5,2,1,255,0,0,0,1,0);'   # page padding fits
        'check(5,2,1,250,0,0,0,1,0);'   # one byte short: retain packed base
        'check(5,2,1,255,255,0,0,0,1);' # bank padding
        'check(5,2,1,251,253,0,0,0,1);' # exact bank padding budget
        'check(1,255,255,0,0,0,0,1,0);'# near upper edge: no available padding
        'check(5,2,1,255,255,0,16,0,0);'# small aggregate remains packed
        'check(0,0,2,255,255,0,0,0,1);}' )
    layout_expected = bytes([0,3,1,4,0,0, 5,2,1,250,0,0,
        0,0,2,4,2,0, 0,0,2,0,0,0, 1,255,255,0,0,0,
        5,2,1,255,255,0, 0,0,2,255,255,0])

    cases = [
        ('alignment-budget', layout_source, [(b'', layout_expected)]),
        ('calls', calls['PROGRAM'], [(calls['fixture'](range(256)))]),
        ('outbox-width-reuse', '''cell[33] make(cell seed){cell[33] a;cell i;
              while(i<33){a[i]=seed+i;i+=1;}return a;}
            cell[33] forward(cell seed){return make(seed);}
            cell scalar(cell seed){return seed+1;}void empty(cell unused){}
            void main(){while(input()){cell seed=input();cell[33] a=forward(seed);
              output(scalar(seed));empty(seed);cell i;while(i<33){output(a[i]);i+=1;}
              a=make(seed+1);output(scalar(seed+1));i=0;
              while(i<33){output(a[i]);i+=1;}}}''',
         [(b''.join(bytes((1,n)) for n in [0,1,127,255])+b'\0', None)]),
        # Both arrays have relative base zero and the same capacity, but
        # belong to different roots. Shared wire identity must remain absolute.
        ('compact-root-identity', '''cell[256] a;cell[128][256] padding;cell[256] b;
            void main(){while(input()){cell i=input();cell v=input();
              a[i]=v;b[i]=v+1;output(a[i]);output(b[i]);
              if(i<254){cell[3] t;t[0]=v;t[1]=v+1;t[2]=v+2;
                store(a[i],t);t[0]+=7;store(b[i],t);
                load(t,a[i]);output(t[0]);output(t[1]);output(t[2]);
                load(t,b[i]);output(t[0]);output(t[1]);output(t[2]);}
              padding[127][255]=91;output(padding[127][255]);}}''',
         [(b''.join(bytes((1,i,v)) for i in [0,1,253,254,255]
                    for v in [0,1,127,255])+b'\0', None)]),
        ('compact-full-bank', '''cell[256][256] a;cell[256][256] b;
            void main(){while(input()){cell p=input();cell s=input();cell v=input();
              a[p][s]=v;b[p][s]=v+1;output(a[p][s]);output(b[p][s]);
              if(p!=255 || s<254){cell[3] t;t[0]=v;t[1]=v+1;t[2]=v+2;
                store(a[p][s],t);t[0]+=7;store(b[p][s],t);
                load(t,a[p][s]);output(t[0]);output(t[1]);output(t[2]);
                load(t,b[p][s]);output(t[0]);output(t[1]);output(t[2]);}}}''',
         [(b''.join(bytes((1,p,s,v)) for p in [0,1,255]
                    for s in [0,254,255] for v in [0,1,255])+b'\0', None)]),
        # Invalid spans must not cross from the final compact page to the
        # physically adjacent heap root. Invalid reads return a cleared value.
        ('compact-root-bounds', '''cell[256][256] a;cell[256][256] b;
            void main(){cell p=input();cell s=input();
              a[255][254]=41;a[255][255]=42;b[0][0]=43;
              cell[3] t;t[0]=1;t[1]=2;t[2]=3;store(a[p][s],t);
              load(t,a[p][s]);output(t[0]);output(t[1]);output(t[2]);
              output(a[255][254]);output(a[255][255]);output(b[0][0]);}''',
         [(bytes((255,s)), bytes((0,0,0,41,42,43))) for s in [254,255]]),
        ('compact-partial-page', '''cell marker;cell[17] a;cell[2][256][256] b;
            void main(){marker=71;while(input()){cell i=input();cell v=input();
              a[i]=v;b[0][0][i]=v+1;output(a[i]);output(b[0][0][i]);
              b[1][255][255]=v+2;output(b[1][255][255]);output(marker);}}''',
         [(b''.join(bytes((1,i,v)) for i in [0,1,16]
                    for v in [0,1,255])+b'\0', None)]),
        ('compact-static-only', '''cell[2][256][256] b;cell g=7;
            void main(){b[1][255][255]=42;output(g);output(b[1][255][255]);}''',
         [(b'', bytes((7,42)))]),
        ('pool-bases', '''cell[2][129] pad;cell[2][256][256] a;
            cell[2][256][256] b;cell[3][256] c;cell before;cell after;
            void main(){before=71;after=72;pad[0][0]=73;pad[1][128]=74;
              while(input()){cell bank=input();cell page=input();cell slot=input();cell v=input();
                a[bank][page][slot]=v;b[bank][page][slot]=v+1;
                output(a[bank][page][slot]);output(b[bank][page][slot]);
                a[bank][page][slot]+=v;b[bank][page][slot]-=v;
                output(a[bank][page][slot]);output(b[bank][page][slot]);
                cell[3] t;t[0]=v;t[1]=v+1;t[2]=v+2;
                store(c[0][slot],t);load(t,c[0][slot]);output(t[0]);output(t[1]);output(t[2]);
                output(before);output(after);output(pad[0][0]);output(pad[1][128]);}}
            ''', [(b''.join(bytes((1,b,p,s,v)) for b in [0,1] for p in [0,1,255]
                            for s in [0,254,255] for v in [0,1,127,255])+b'\0', None)]),
        ('pool-page-carry', '''cell marker;cell[255][256] pad;cell[256] g;
            void main(){marker=71;pad[0][0]=72;while(input()){
              cell s=input();cell v=input();g[s]=v;output(g[s]);
              if(s<254){cell[3] b;b[0]=v;b[1]=v+1;b[2]=v+2;
                store(g[s],b);load(b,g[s]);output(b[0]);output(b[1]);output(b[2]);}
              output(g[255]);output(marker);output(pad[0][0]);}}''',
         [(b''.join(bytes((1,s,v)) for s in [0,1,253,254,255]
                    for v in [0,1,127,255])+b'\0', None)]),
        ('pool-aligned-digits', '''cell marker;cell[13][256] pad;
            cell[3][256] a;cell[3][256] b;
            void main(){marker=77;pad[0][0]=78;while(input()){
              cell p=input();cell s=input();cell v=input();
              a[p][s]=v;b[p][s]=v+1;output(a[p][s]);output(b[p][s]);
              if(p != 2 || s < 254){cell[3] t;t[0]=v;t[1]=v+1;t[2]=v+2;
              store(a[p][s],t);load(t,a[p][s]);output(t[0]);output(t[1]);output(t[2]);
              store(b[p][s],t);load(t,b[p][s]);output(t[0]);output(t[1]);output(t[2]);
              output(marker);output(pad[0][0]);}}}''',
         [(b''.join(bytes((1,p,s,v)) for p in [0,1,2]
                    for s in [0,254,255] for v in [0,1,255])+b'\0', None)]),
        ('local-aggregates', '''struct T{cell x;cell y;cell z;}void main(){T[4] a;T b;
            cell i=input();b.x=1;b.y=127;b.z=255;a[i]=b;
            b.x=0;b.y=0;b.z=0;b=a[i];output(b.x);output(b.y);output(b.z);
            a[0].x=65;a[0].y=66;a[0].z=67;a[i]=a[0];
            b=a[i];output(b.x);output(b.y);output(b.z);}''',
         [(bytes([n]), None) for n in [0,1,2,3]]),
        ('fixed-main', '''cell g=7;attribute(fixed) cell child(cell a){cell dirty;dirty+=a;return dirty+g;}
            attribute(fixed) void main(){cell a=input();output(child(a));output(child(1));}''',
         [(bytes([n]), None) for n in [0,1,127,255]]),
        ('fixed-joins', '''cell g;attribute(fixed) void leaf(cell a){g+=a;}
            attribute(fixed) void maybe(cell a){if(a){g+=1;}else{leaf(2);}}
            void main(){maybe(1);maybe(0);output(g);cell i;while(i<3){if(i==1){leaf(i);}i+=1;}output(g);}''', [(b'', None)]),
        ('fixed-recursive', '''attribute(fixed) cell leaf(cell n){return n+1;}
            cell r(cell d){if(d){cell saved=leaf(d);return r(d-1)+saved;}return leaf(0);}
            void main(){output(r(input()));}''', [(bytes([n]), None) for n in [0,1,127,255]]),
        ('fixed-portal', '''cell[2][256][256] g;struct P{cell x;cell y;cell z;}
            attribute(fixed) void put(cell p,cell s,cell v){g[1][p][s]=v;}
            attribute(fixed) P get(cell p,cell s){P v;load(v,g[1][p][s]);return v;}
            cell r(cell n){if(n){put(n,255,n+1);P v=get(n,255);return r(n-1)+v.x+v.y;}return 0;}
            void main(){put(254,255,42);P p=get(254,255);output(p.x);output(r(3));}''', [(b'', None)]),
        ('empty-fixed', 'attribute(fixed) void f(){}attribute(fixed) void main(){f();f();}', [(b'', b'')]),
        ('fixed-abort', 'attribute(fixed) void stop(){abort();}void main(){output(65);stop();output(66);}', [(b'', b'A')]),
    ]
    executions = 0
    for name, source, datasets in cases:
        path = generate(name, source)
        src = path.with_suffix('.bfc'); src.write_text(source)
        for data, expected in datasets:
            if expected is None:
                expected = run([compiler, '--run-ir', '--no-ir-transitions', str(src)], data).stdout
            counts = []
            for flags in [[], RLE]:
                r = run([*interp, '--stats', *flags, str(path)], data)
                assert r.stdout == expected, (name, data[:30], r.stdout[:100], expected[:100])
                stats = dict(re.findall(rb'(?m)^([a-z_]+)=(\d+)$', r.stderr))
                counts.append((stats[b'executed_instructions'], stats[b'executed_rle_instructions']))
                executions += 1
            assert counts[0] == counts[1], (name, 'logical counters')
        print(name + ': native/RLE and counters passed', flush=True)
        # Zero-slot function import is a pre-existing Rust CIR limitation.
        # CIR VM traps invalid spans; the selfhost BF portal returns zero.
        if args.cir_compiler and name not in ['empty-fixed', 'fixed-abort', 'compact-root-bounds']:
            wire = path.with_suffix('.cir')
            wire.write_bytes(run([*interp, str(args.cir_compiler.resolve())], source.encode()).stdout)
            imported = work / (name + '-imported.bf')
            imported.write_bytes(run([compiler, '--cir-input', str(wire),
                                      '--unlimited-tape', '--compressed-bf',
                                      '--disable-local-control-flow']).stdout)
            for i in sorted({0, len(datasets)-1}):
                data, expected = datasets[i]
                if expected is None:
                    expected = run([compiler, '--run-ir', '--no-ir-transitions', str(src)], data).stdout
                assert run([compiler, '--cir-input', str(wire), '--run-ir'], data).stdout == expected, (name, 'CIR VM')
                assert run([*interp, str(imported)], data).stdout == expected, (name, 'CIR BF')
            print(name + ': public CIR VM/BF passed', flush=True)

    if args.cir_compiler:
        # Total payload exactly 0xffffff: neither a virtual 64KiB gap nor
        # alignment padding may reduce the existing logical address capacity.
        # BF adds protocol headers; exercise this logical edge through CIR VM.
        source = '''cell small;cell[255][256][256] huge;
            cell[255][256] tail;cell[254] bytes;
            void main(){small=65;bytes[253]=66;
              huge[254][255][255]=67;tail[254][255]=68;
              output(small);output(bytes[253]);
              output(huge[254][255][255]);output(tail[254][255]);}'''
        wire = work / 'full-logical-capacity.cir'
        wire.write_bytes(run([*interp, str(args.cir_compiler.resolve())], source.encode()).stdout)
        assert run([compiler, '--cir-input', str(wire), '--run-ir']).stdout == b'ABCD'
        print('24-bit logical capacity: public CIR VM passed', flush=True)

    # Capacity only shifts the starting anchor; relative navigation is the
    # same. Shrink one generated program to 1 KiB and cross its left edge.
    source = 'cell f(cell n){if(n){return f(n-1)+1;}return 65;}void main(){output(f(input()));}'
    path = generate('overflow', source)
    data = path.read_bytes()
    tokens = re.finditer(rb'@[^;]*;|[<>+-][0-9a-f]*|[\[\].,]', data)
    first = next(m for m in tokens if not m[0].startswith(b'@'))
    assert first[0].startswith(b'>')
    path.write_bytes(data[:first.start()] + b'>400' + data[first.end():])
    for flags in [[], RLE]:
        assert run([*interp, *flags, str(path)], b'\0').stdout == b'A'
        failed = subprocess.run([*interp, *flags, str(path)], input=b'\x20', capture_output=True, cwd=ROOT, timeout=30)
        assert failed.returncode != 0 and b'moved left of the tape' in failed.stderr, failed.stderr
    print('1 KiB capacity: ordinary call succeeds, overflow traps in native/RLE', flush=True)
    print(json.dumps(dict(executions=executions, artifacts=str(work))), flush=True)


if __name__ == '__main__':
    main()
