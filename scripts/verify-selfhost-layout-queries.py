#!/usr/bin/env python3
"""Check selfhost sizeof/offsetof constants, errors, BF and public CIR."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RLE = ['--disable-clear', '--disable-scan', '--disable-transfer',
       '--disable-countdown', '--disable-compare', '--disable-remote-transfer']


def positives():
    yield 'types', '''enum E{Zero,One}struct P{cell x;cell y;}
struct S{E tag;P pair;cell[3] bytes;}
void main(){output(sizeof(cell));output(sizeof(E));output(sizeof(P));output(sizeof(S));
output(sizeof(cell[3][4]));output(sizeof(cell[0]));
output(offsetof(S,tag));output(offsetof(S,pair));output(offsetof(S,bytes));}''', bytes([1, 1, 2, 6, 12, 0, 0, 1, 3])
    yield 'constants-forward', '''const cell Width=sizeof(P);
const cell Tail=offsetof(S,tail);const cell N=Width+Tail;
cell[N] data;struct S{P pair;cell tail;}struct P{cell a;cell b;cell c;}
enum E{Zero,Size=sizeof(P),End=offsetof(S,tail)+1}
void main(){output(Width);output(Tail);output(len(data));if(E::Size!=E::Zero){output(4);}}''', bytes([3, 3, 6, 4])
    yield 'limits', '''struct S{cell[255] a;cell last;}struct Z{cell[0] a;cell b;}
void main(){output(sizeof(cell[255]));output(offsetof(S,last));
output(offsetof(Z,b));output(sizeof(cell[256][0]));}''', bytes([255, 255, 0, 0])
    yield 'expressions', '''struct P{cell a;cell b;}cell g=sizeof(P)+offsetof(P,b);
cell f(cell n){return n+sizeof(P);}void main(){cell a=sizeof(P);a=offsetof(P,b);
output(a);output(g);output(f(sizeof(P)));if(sizeof(P)==2){output(7);}
cell n;while(n<sizeof(P)){output(n);n+=1;}}''', bytes([1, 3, 4, 7, 0, 1])
    yield 'macros', '''struct P{cell a;cell b;}const cell N=3;
macro show(dst){dst=sizeof(P);output(offsetof(P,b));output(sizeof(cell[N]));}
macro wrap(x){show!(x);}void main(){cell P=9;cell N=8;cell b=7;cell x;
wrap!(x);output(x);output(P);output(N);output(b);}''', bytes([1, 3, 2, 9, 8, 7])
    yield 'same-as-literals', '''struct P{cell a;cell b;}
void main(){output(sizeof(P));output(offsetof(P,b));}''', bytes([2, 1])


def negatives():
    yield 'size-256', 'void main(){output(sizeof(cell[256]));}', 'MC'
    yield 'size-wide', 'const cell N=sizeof(cell[256][256]);void main(){}', 'MC'
    yield 'offset-256', 'struct S{cell[256] a;cell b;}void main(){output(offsetof(S,b));}', 'MC'
    yield 'offset-wide', 'struct S{cell[256][256] a;cell b;}const cell N=offsetof(S,b);void main(){}', 'MC'
    yield 'narrow-before-arithmetic', 'void main(){output(sizeof(cell[256])-1);}', 'MC'
    yield 'non-struct', 'void main(){output(offsetof(cell,x));}', 'MB'
    yield 'array-not-struct', 'void main(){output(offsetof(cell[2],x));}', 'MB'
    yield 'enum-not-struct', 'enum E{Zero}void main(){output(offsetof(E,x));}', 'MB'
    yield 'unknown-type', 'void main(){output(sizeof(Missing));}', 'EY'
    yield 'unknown-field', 'struct S{cell a;}void main(){output(offsetof(S,no));}', 'FJ'
    yield 'void', 'void main(){output(sizeof(void));}', 'BW'
    yield 'inferred', 'void main(){output(sizeof(cell[]));}', 'BZ'
    yield 'type-cycle', 'struct S{S value;}void main(){output(sizeof(S));}', 'EX'
    yield 'constant-cycle', 'const cell N=sizeof(cell[N]);void main(){}', 'EI'
    yield 'layout-cycle', 'struct S{cell[N] a;}const cell N=sizeof(S);void main(){}', None
    yield 'field-required', 'struct S{cell a;}void main(){output(offsetof(S,));}', 'MA'
    yield 'no-field-path', 'struct P{cell x;}struct S{P p;}void main(){output(offsetof(S,p.x));}', 'AZ'
    yield 'reserved-sizeof', 'void main(){cell sizeof;}', None
    yield 'reserved-offsetof', 'cell offsetof(){return 1;}void main(){}', None
    yield 'macro-type-parameter', 'struct P{cell a;}macro m(P){output(sizeof(P));}void main(){m!(0);}', 'MD'
    yield 'macro-length-parameter', 'const cell N=2;macro m(N){output(sizeof(cell[N]));}void main(){m!(1);}', 'MD'
    yield 'macro-field-parameter', 'struct P{cell a;}macro m(a){output(offsetof(P,a));}void main(){m!(0);}', 'MD'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', required=True, type=Path)
    parser.add_argument('--interpreter', required=True, type=Path)
    parser.add_argument('--selfhost-compiler', required=True, type=Path)
    parser.add_argument('--cir-compiler', required=True, type=Path)
    parser.add_argument('--output-dir', type=Path)
    args = parser.parse_args()
    (ROOT / 'tmp').mkdir(exist_ok=True)
    if args.output_dir:
        args.output_dir.mkdir(parents=True, exist_ok=False)
        check(args, args.output_dir.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix='selfhost-layout-', dir=ROOT / 'tmp') as directory:
            check(args, Path(directory))


def check(args, work):
    compiler = str(args.compiler.resolve())
    interpreter = str(args.interpreter.resolve())

    def run(command, data=b''):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=240)
        assert result.returncode == 0, (command, result.stderr[-2000:])
        return result

    def generate(kernel, source):
        return run([interpreter, '--unlimited-tape', '--no-progress', str(kernel.resolve())], source.encode()).stdout

    executions = 0
    for name, source, expected in positives():
        (work / f'{name}.bfc').write_text(source)
        product = generate(args.selfhost_compiler, source)
        assert b'BFC_STAGE12_ERROR:' not in product, (name, product[-1000:])
        bf = work / f'{name}.bf'
        bf.write_bytes(product)
        count = None
        for flags in ([], RLE):
            result = run([interpreter, '--unlimited-tape', '--no-progress', '--stats', *flags, str(bf)])
            assert result.stdout == expected, (name, flags, result.stdout, expected)
            current = int(re.search(rb'(?m)^executed_rle_instructions=(\d+)$', result.stderr)[1])
            assert count is None or count == current, (name, 'logical counter mismatch')
            count = current
            executions += 1
        wire = generate(args.cir_compiler, source)
        assert wire.startswith(b'BFCIR\0\x02\n'), (name, wire[-1000:])
        cir = work / f'{name}.cir'
        cir.write_bytes(wire)
        assert run([compiler, '--cir-input', str(cir), '--run-ir']).stdout == expected, name
        target = work / f'{name}-rust.bf'
        target.write_bytes(run([compiler, '--cir-input', str(cir), '--unlimited-tape', '--compressed-bf']).stdout)
        assert run([interpreter, '--unlimited-tape', '--no-progress', str(target)]).stdout == expected, name
        executions += 2
        if name == 'same-as-literals':
            assert product == generate(args.selfhost_compiler, 'void main(){output(2);output(1);}'), name
        print(f'{name}: BF/native/RLE/CIR/IR passed', flush=True)
    for name, source, code in negatives():
        for kernel in (args.selfhost_compiler, args.cir_compiler):
            product = generate(kernel, source)
            assert b'BFC_STAGE12_ERROR:' in product, (name, product[-1000:])
            assert code is None or ('BFC_STAGE12_ERROR:' + code).encode() in product, (name, product[-1000:])
        print(f'{name}: rejected', flush=True)
    (work / 'completion.json').write_text(json.dumps(dict(positive_cases=len(list(positives())),
        negative_cases=len(list(negatives())), executions=executions), indent=2) + '\n')


if __name__ == '__main__':
    main()
