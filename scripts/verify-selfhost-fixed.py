#!/usr/bin/env python3
"""Check explicit fixed contexts across dynamic callers, CFG joins and portals."""
import argparse
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
RLE_ONLY = ['--disable-clear', '--disable-scan', '--disable-transfer',
            '--disable-countdown', '--disable-compare', '--disable-remote-transfer']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', type=Path, required=True)
    parser.add_argument('--interpreter', type=Path, required=True)
    parser.add_argument('--enable-nibble-transfer', action='store_true')
    parser.add_argument('--byte-dispatch', action='store_true')
    parser.add_argument('--disable-left-stack', action='store_true')
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())
    flags = ['--disable-bit-dispatch'] if args.byte_dispatch else []
    if args.disable_left_stack:
        flags.append('--disable-left-stack')
    if args.enable_nibble_transfer:
        flags.append('--enable-nibble-transfer')

    def run(cmd, data=b''):
        r = subprocess.run(cmd, input=data, capture_output=True, cwd=ROOT, timeout=300)
        assert r.returncode == 0, r.stderr.decode(errors='replace')
        return r.stdout

    spec = importlib.util.spec_from_file_location('call_cases', ROOT / 'scripts/verify-selfhost-call-moves.py')
    calls = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(calls)
    program = calls.PROGRAM
    for name in ['sum', 'make', 'identity', 'repeated', 'tail_repeat', 'change',
                 'first', 'get_global', 'echo', 'tail_echo', 'pick_dynamic',
                 'discard', 'tail_void', 'nested_void', 'explicit_void', 'put_two']:
        # One definition per line; preserve the return type and declaration.
        import re
        program, count = re.subn(r'(?m)^(.*\b' + name + r'\([^\n]*\)\s*\{)',
                                  r'attribute(fixed) \1', program, count=1)
        assert count == 1, name
    portal = '''cell[255][256] g; struct P{cell x;cell y;cell z;}
attribute(fixed) void put(cell p,cell s,cell v){g[p][s]=v;}
attribute(fixed) cell get(cell p,cell s){return g[p][s];}
attribute(fixed) P triple(cell p,cell s){P v;v.x=get(p,s);v.y=get(p,s+1);v.z=255;return v;}
cell recursive(cell n){if(n){put(n,255,n+1);P v=triple(n,255);return recursive(n-1)+v.x+v.y;}return 0;}
void main(){put(254,255,42);output(get(254,255));put(0,0,77);output(get(0,0));output(recursive(3));}
'''
    fixed_main = '''cell g=7;attribute(fixed) cell child(cell a){cell dirty;dirty+=a;return dirty+g;}
attribute(fixed) void main(){cell fixed=input();output(child(fixed));output(child(1));}
'''
    # The normal edge to an empty void-call resume must not execute its return gate.
    joins = '''cell g; attribute(fixed) void leaf(cell a){g+=a;}
attribute(fixed) void maybe(cell a){if(a){g+=1;}else{leaf(2);}}
void main(){maybe(1);maybe(0);output(g);cell i;while(i<3){if(i==1){leaf(i);}i+=1;}output(g);}
'''
    (ROOT / 'tmp').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='selfhost-fixed-', dir=ROOT / 'tmp') as directory:
        work = Path(directory)
        driver = work / 'driver.bfc'
        driver.write_bytes(run([str(ROOT / 'scripts/concat-stage2-compiler.sh'), 'profile', *flags]))
        # This is the actual BF compiler used for every fixture below.
        self_bf = work / 'compiler.bf'
        self_bf.write_bytes(run([compiler, '--run-ir', '--no-ir-transitions', str(driver)], driver.read_bytes()))
        for name, source, datasets in [
            ('calls', program, [(calls.fixture(range(256)), []), (calls.fixture([0,255]), RLE_ONLY)]),
            ('portal', portal, [(None, []), (None, RLE_ONLY)]),
            ('fixed-main', fixed_main, [(bytes([n]), []) for n in [0,1,127,255]]),
            ('joins', joins, [(None, []), (None, RLE_ONLY)]),
            ('deep', 'attribute(fixed) cell leaf(cell n){return n+1;} cell r(cell d){if(d){cell saved=leaf(d);return r(d-1)+saved;}return leaf(0);} void main(){output(r(input()));}', [(bytes([n]), []) for n in [0,1,127,255]] + [(bytes([255]), RLE_ONLY)]),
            ('zero-local', 'attribute(fixed) void noop(){} attribute(fixed) void main(){noop();noop();}', [(None, []), (None, RLE_ONLY)]),
            ('abort', 'attribute(fixed) void stop(){abort();} void main(){output(65);stop();output(66);}', [(None, []), (None, RLE_ONLY)]),
        ]:
            src = work / (name + '.bfc');src.write_text(source)
            bf = work / (name + '.bf')
            actual = run([interpreter, '--unlimited-tape', '--no-progress', str(self_bf)], source.encode())
            assert b'BFC_STAGE12_ERROR' not in actual, (name, actual)
            oracle = run([compiler, '--run-ir', '--no-ir-transitions', str(driver)], source.encode())
            assert actual == oracle, (name, 'actual stage2 differs from IR generator')
            bf.write_bytes(actual)
            for data, interpreter_flags in datasets:
                if isinstance(data, tuple):
                    data, expected = data
                else:
                    data = data or b''
                    expected = run([compiler, '--run-ir', str(src)], data)
                assert run([interpreter, '--unlimited-tape', '--no-progress', *interpreter_flags, str(bf)], data) == expected, name
            print(name + ': actual BF compiler, dynamic/fixed returns and RLE checks passed', flush=True)
            if name in ['joins', 'portal']:
                cir_driver = work / 'cir-driver.bfc'
                cir_driver.write_bytes(run([str(ROOT / 'scripts/concat-stage2-compiler.sh'), 'cir', *flags]))
                cir = work / (name + '.cir')
                cir.write_bytes(run([compiler, '--run-ir', '--no-ir-transitions', str(cir_driver)], source.encode()))
                expected = run([compiler, '--run-ir', str(src)])
                assert run([compiler, '--cir-input', str(cir), '--run-ir']) == expected
                cir_bf = work / (name + '-cir.bf')
                cir_bf.write_bytes(run([compiler, '--cir-input', str(cir), '--unlimited-tape', '--compressed-bf']))
                assert run([interpreter, '--unlimited-tape', '--no-progress', str(cir_bf)]) == expected
                print(name + ': public CIR attribute record, IR and Rust BF passed', flush=True)
        bad = [
            'attribute() void main(){}',
            'attribute(unknown) void main(){}',
            'attribute(fixed,fixed) void main(){}',
            'attribute(fixed) attribute(fixed) void main(){}',
            'attribute(fixed) cell g;void main(){}',
            'attribute(fixed) void f(){f();}void main(){}',
            'attribute(fixed) void f(){g();}void g(){f();}void main(){f();}',
            'attribute(fixed) void f(){g();}void g(){g();}void main(){f();}',
        ]
        for source in bad:
            output = run([interpreter, '--unlimited-tape', '--no-progress', str(self_bf)], source.encode())
            assert b'BFC_STAGE12_ERROR:' in output, source
            src = work / 'bad.bfc';src.write_text(source)
            r = subprocess.run([compiler, '--run-ir', str(src)], capture_output=True, cwd=ROOT)
            assert r.returncode != 0, (source, 'Rust accepted invalid attribute')
        print('invalid/duplicate attributes and direct/mutual/transitive recursion rejected', flush=True)


if __name__ == '__main__':
    main()
