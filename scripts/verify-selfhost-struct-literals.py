#!/usr/bin/env python3
"""Check selfhost-only struct literals through BF and existing public CIR."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import re

ROOT = Path(__file__).resolve().parents[1]
RLE = ['--disable-clear', '--disable-scan', '--disable-transfer', '--disable-countdown',
       '--disable-compare', '--disable-remote-transfer']


def positives():
    yield 'basic', '''struct S{cell a;cell b;cell c;}
void main(){S s=S{b:input(),a:input(),};output(s.a);output(s.b);output(s.c);
s=S{};output(s.a);output(s.b);output(s.c);}''', [(b'AB', b'BA\0\0\0\0')]
    yield 'nested', '''enum E{Zero,One}
struct P{cell a;cell b;}struct W{cell tag;P pair;cell[3] bytes;E e;}
void main(){W w=W{bytes:"ABC",pair:P{b:input()},e:E::One};
output(w.tag);output(w.pair.a);output(w.pair.b);output(w.bytes[2]);
if(w.e==E::One){output(1);}W z=W{};if(z.e==E::Zero){output(2);}}''', [(b'Z', b'\0\0ZC\1\2')]
    yield 'order', '''struct P{cell a;cell b;}cell count;
cell f(cell c){output(c);count+=1;return count;}
void main(){P p=P{b:f('B'),a:f('A')};output(p.a);output(p.b);output(count);}''', [(b'', b'BA\2\1\2')]
    yield 'snapshot', '''struct P{cell a;cell b;}void main(){P p=P{a:1,b:2};
p=P{a:p.b,b:p.a};output(p.a);output(p.b);
cell n=2;while(n){p=P{a:input()};output(p.a);output(p.b);n-=1;}}''', [(b'AZ', b'\2\1A\0Z\0')]
    yield 'global-order', '''struct P{cell a;cell b;}P g;
cell change(){output('x');g.a=77;return 1;}
P h=P{a:change(),b:g.a};
void main(){output(h.a);output(h.b);g=P{a:change(),b:g.a};output(g.a);output(g.b);}''', [(b'', b'x\1Mx\1M')]
    yield 'call-return', '''struct P{cell a;cell b;}
P make(cell n){return P{b:n};}P rotate(P p){return P{a:p.b,b:p.a};}
void emit(P p){output(p.a);output(p.b);}
void main(){emit(make(input()));emit(rotate(P{a:7,b:9}));output(make(8).a);}''', [(b'Z', b'\0Z\11\7\0')]
    yield 'call-snapshot', '''struct P{cell a;cell b;}P g;
cell change(){g.a=99;return 7;}void f(P first,P second){output(first.a);output(second.b);}
void main(){g=P{a:42};f(g,P{b:change()});output(g.a);}''', [(b'', b'*\7c')]
    yield 'macro', '''struct P{cell a;cell b;}const cell Z=7;
macro set(a,dst){dst=P{a:a,b:Z};}macro copy(src,dst){dst=src;}
void main(){cell Z=9;P p;set!(input(),p);output(p.a);output(p.b);
copy!(P{b:input()},p);output(p.a);output(p.b);}''', [(b'AB', b'A\7\0B')]
    yield 'global-target', '''struct P{cell a;cell b;}P[2] items;
void main(){cell i=input();items[i]=P{b:input()};output(items[i].a);output(items[i].b);
P[2] local;local[i]=P{a:input()};output(local[i].a);output(local[i].b);}''', [(b'\1AB', b'\0AB\0')]
    yield 'large-return', '''struct S{cell[33] a;cell last;}cell[33] data;
S make(){return S{a:data,last:77};}
void main(){data[0]=65;data[32]=90;S s=make();output(s.a[0]);output(s.a[32]);output(s.last);}''', [(b'', b'AZM')]
    yield 'len', '''struct S{cell[2] bytes;cell marker;}
S make(){output('X');return S{};}
const cell N=len(S{bytes:"AB"}.bytes);
void main(){output(N);output(len(S{marker:input()}.bytes));output(input());
output(len(make().bytes));}''', [(b'Z', b'\2\2Z\2')]
    yield 'len-constant-size', '''const cell K=2;struct S{cell[K] bytes;}
const cell N=len(S{bytes:"AB"}.bytes);void main(){output(N);}''', [(b'', b'\2')]
    yield 'len-deferred-size', '''struct S{cell[N] bytes;cell[2] other;}
const cell N=len(S{bytes:"AB"}.other);void main(){output(N);}''', [(b'', b'\2')]
    yield 'value-projection', '''struct P{cell a;cell b;}struct Z{cell[0] empty;cell v;}
void main(){output(P{b:input(),a:input()}.a);output(input());
Z z=Z{empty:"",v:input()};output(z.v);}''', [(b'AZQR', b'ZQR')]
    yield 'shadow', '''struct P{cell a;cell b;}void main(){P p=P{a:1,b:2};
{P p=P{b:p.a,a:p.b};output(p.a);output(p.b);}output(p.a);output(p.b);}''', [(b'', b'\2\1\1\2')]


def negatives():
    pre = 'struct P{cell a;cell b;}'
    yield 'duplicate', pre + 'void main(){P p=P{a:1,a:2};}', 'LB'
    yield 'unknown-field', pre + 'void main(){P p=P{x:1};}', 'LC'
    yield 'unknown-type', 'void main(){cell n=Missing{}.a;}', 'LD'
    yield 'enum-type', 'enum E{Z}void main(){E e=E{};}', 'LD'
    yield 'scalar-type', 'void main(){cell n=cell{};}', 'LD'
    yield 'field-type', 'enum E{Z}struct P{E e;}void main(){P p=P{e:1};}', 'LE'
    yield 'array-field-type', 'struct P{cell[2] a;}void main(){P p=P{a:"A"};}', 'LE'
    yield 'missing-colon', pre + 'void main(){P p=P{a 1};}', 'AZ'
    yield 'missing-value', pre + 'void main(){P p=P{a:};}', 'CG'
    yield 'missing-field', pre + 'void main(){P p=P{,};}', 'LA'
    yield 'readonly', pre + 'void main(){(P{a:1}).a=2;}', 'GE'
    yield 'bad-macro-type', pre + 'macro m(P,dst){dst=P{a:1};}void main(){P p;m!(p,p);}', 'LF'
    yield 'unevaluated-unknown-field', 'struct P{cell[2] a;}const cell N=len(P{x:1}.a);void main(){}', 'LC'
    yield 'unevaluated-bad-value', 'enum E{Z}struct P{E e;cell[2] a;}const cell N=len(P{e:E::Missing}.a);void main(){}', 'FM'
    yield 'unevaluated-bad-call', 'cell f(cell x){return x;}struct P{cell x;cell[2] a;}const cell N=len(P{x:f()}.a);void main(){}', 'FZ'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', required=True, type=Path)
    parser.add_argument('--interpreter', required=True, type=Path)
    parser.add_argument('--selfhost-compiler', required=True, type=Path)
    parser.add_argument('--cir-compiler', type=Path)
    parser.add_argument('--output-dir', type=Path)
    args = parser.parse_args()
    (ROOT / 'tmp').mkdir(exist_ok=True)
    if args.output_dir:
        args.output_dir.mkdir(parents=True, exist_ok=False)
        check(args, args.output_dir.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix='selfhost-struct-literals-', dir=ROOT / 'tmp') as directory:
            check(args, Path(directory))


def check(args, work):
    compiler, interpreter = str(args.compiler.resolve()), str(args.interpreter.resolve())
    executions = 0
    def run(command, data=b''):
        result = subprocess.run(command, input=data, capture_output=True, cwd=ROOT, timeout=240)
        assert result.returncode == 0, (command, result.stderr.decode(errors='replace')[-2000:])
        return result

    def generate(kernel, source):
        return run([interpreter, '--unlimited-tape', '--no-progress', str(kernel.resolve())], source.encode()).stdout

    for name, source, datasets in positives():
        (work / f'{name}.bfc').write_text(source)
        product = generate(args.selfhost_compiler, source)
        assert b'BFC_STAGE12_ERROR:' not in product, (name, product[-1000:])
        bf = work / f'{name}.bf'; bf.write_bytes(product)
        for data, expected in datasets:
            previous = None
            for flags in ([], RLE):
                result = run([interpreter, '--unlimited-tape', '--no-progress', '--stats', *flags, str(bf)], data)
                assert result.stdout == expected, (name, flags, result.stdout, expected)
                count = int(re.search(rb'(?m)^executed_rle_instructions=(\d+)$', result.stderr)[1])
                assert previous is None or previous == count, (name, 'logical counter differs')
                previous = count; executions += 1
        if args.cir_compiler:
            wire = generate(args.cir_compiler, source)
            assert wire.startswith(b'BFCIR\0\x02\n'), (name, wire[-1000:])
            cir = work / f'{name}.cir'; cir.write_bytes(wire)
            lowered = run([compiler, '--cir-input', str(cir), '--unlimited-tape', '--compressed-bf']).stdout
            target = work / f'{name}-rust.bf'; target.write_bytes(lowered)
            for data, expected in datasets:
                assert run([compiler, '--cir-input', str(cir), '--run-ir'], data).stdout == expected, name
                assert run([interpreter, '--unlimited-tape', '--no-progress', str(target)], data).stdout == expected, name
                executions += 2
        print(f'{name}: BF/native/RLE' + ('/CIR/IR/Rust BF' if args.cir_compiler else '') + ' passed', flush=True)
    for name, source, code in negatives():
        product = generate(args.selfhost_compiler, source)
        assert b'BFC_STAGE12_ERROR:' in product, (name, product[-1000:])
        if code is not None:
            assert ('BFC_STAGE12_ERROR:' + code).encode() in product, (name, product[-1000:])
        if args.cir_compiler:
            wire = generate(args.cir_compiler, source)
            assert b'BFC_STAGE12_ERROR:' in wire, (name, wire[-1000:])
            if code is not None:
                assert ('BFC_STAGE12_ERROR:' + code).encode() in wire, (name, wire[-1000:])
        print(f'{name}: rejected', flush=True)
    (work / 'completion.json').write_text(json.dumps(dict(positive_cases=len(list(positives())),
        negative_cases=len(list(negatives())),executions=executions,cir=bool(args.cir_compiler)),indent=2)+'\n')
    print(f'All struct literal checks passed: {executions} executions', flush=True)


if __name__ == '__main__':
    main()
