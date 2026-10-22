#!/usr/bin/env python3
"""Check borrowed local while guards, retained fallbacks, and public CIR loops."""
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


def commands(data):
    data = re.sub(rb'@(?:BFCDBG2|ENDDBG|F[0-9a-fA-F]{4}:[0-9a-fA-F]*|C[0-9a-fA-F]{4}|P[0-9a-fA-F]+);', b'', data)
    if not data.startswith(b'@BFCRLE'):
        return data
    radix = 16 if data.startswith(b'@BFCRLE2;') else 10
    result = bytearray()
    for match in re.finditer(rb'([+<>-])([0-9a-fA-F]*)|([\[\].,])', data[9:]):
        count = int(match[2] or b'1', radix) if match[1] else 1
        assert len(result) + count <= 40_000_000
        result.extend((match[1] or match[3]) * count)
    return bytes(result)


def fixtures():
    cases = runpy.run_path(str(ROOT / 'scripts/verify-selfhost-local-control.py'))['fixtures']()
    stream = b''.join(bytes((1, n)) for n in range(256)) + b'\0'
    cases += [
        ('borrowed-ne-zero', 'void main(){while(input()){cell n=input();cell steps;while(n!=0){steps+=1;n-=1;}output(steps);output(n);}}', [stream], False),
        ('borrowed-wrap', 'void main(){cell n=1;cell steps;while(n!=0){steps+=1;n+=1;}output(steps);output(n);}', [b''], False),
        ('borrowed-field', 'struct S{cell before;cell[2] a;cell after;}void main(){while(input()){S s;s.before=71;s.after=72;s.a[0]=73;s.a[1]=input();while(s.a[1]!=0){s.a[1]-=1;}output(s.before);output(s.a[0]);output(s.a[1]);output(s.after);}}', [stream], False),
        ('borrowed-shadow', 'void main(){cell n=3;cell total;while(n!=0){{cell n=2;while(n){total+=1;n-=1;}}n-=1;}output(n);output(total);}', [b''], False),
        ('borrowed-input-update', 'void main(){cell n=input();while(n!=0){output(n);n=input();}output(input());}', [bytes(range(1,256))+b'\0Z', b'\0Z'], False),
        ('borrowed-body-branch', 'void main(){cell n=input();cell total;while(n!=0){if(n==1){n=0;}else{total+=n;n-=1;}}output(total);output(n);}', [bytes([n]) for n in [0,1,2,255]], False),
        ('retained-global', 'cell g;void main(){g=input();while(g!=0){output(g);g-=1;}output(g);}', [b'\0', b'\3'], False),
        ('retained-nonzero-bound', 'void main(){cell n=input();while(n!=1){output(n);n-=1;}output(n);}', [b'\0', b'\1', b'\xff'], False),
        ('retained-zero-left', 'void main(){cell n=input();while(0!=n){output(n);n-=1;}output(n);}', [b'\0', b'\xff'], False),
        ('retained-named-zero', 'const cell Z=0;void main(){cell n=input();while(n!=Z){n-=1;}output(n);}', [b'\0', b'\xff'], False),
        ('borrowed-neighbor-slots', 'void main(){cell[230] p;cell n=input();p[229]=91;while(n!=0){n-=1;}output(n);output(p[229]);}', [b'\0', b'\xff'], False),
    ]
    return cases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler', required=True, type=Path)
    parser.add_argument('--interpreter', required=True, type=Path)
    parser.add_argument('--selfhost-compiler', required=True, type=Path)
    parser.add_argument('--baseline-compiler', type=Path)
    parser.add_argument('--cir-driver', type=Path)
    args = parser.parse_args()
    compiler = str(args.compiler.resolve())
    interp = [str(args.interpreter.resolve()), '--unlimited-tape', '--no-progress']
    (ROOT / 'tmp').mkdir(exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix='selfhost-loop-guards-', dir=ROOT / 'tmp'))

    def run(cmd, data=b''):
        r = subprocess.run(cmd, input=data, capture_output=True, cwd=ROOT, timeout=180)
        assert r.returncode == 0, (cmd, r.stderr[-2000:])
        return r

    cir_driver = work / 'cir-driver.bf'
    if args.cir_driver:
        cir_driver.write_bytes(run([
            compiler, '--unlimited-tape', '--compressed-bf',
            '--enable-nibble-transfer', '--enable-inplace-compare',
            '--enable-anchor-bank', str(args.cir_driver.resolve()),
        ]).stdout)
    executions = 0
    for name, source, datasets, fallback in fixtures():
        payload = source.encode()
        src = work / (name + '.bfc'); src.write_bytes(payload)
        bf = work / (name + '.bf')
        generated = run([*interp, str(args.selfhost_compiler.resolve())], payload).stdout
        assert b'BFC_STAGE12_ERROR' not in generated, (name, generated[-100:])
        bf.write_bytes(generated)
        if args.baseline_compiler and (fallback or name == 'repeat'):
            baseline = run([*interp, str(args.baseline_compiler.resolve())], payload).stdout
            assert b'BFC_STAGE12_ERROR' not in baseline, name
            if fallback:
                assert commands(generated) == commands(baseline), (name, 'fallback BF changed')
            else:
                before = work / (name + '-before.bf'); before.write_bytes(baseline)
                old = run([*interp, '--stats', *RLE, str(before)], b'\xff')
                new = run([*interp, '--stats', *RLE, str(bf)], b'\xff')
                count = lambda r: int(re.search(rb'(?m)^executed_rle_instructions=(\d+)$', r.stderr)[1])
                assert new.stdout == old.stdout and count(new) < count(old)
        expected = []
        for data in datasets:
            want = run([compiler, '--run-ir', '--no-ir-transitions', str(src)], data).stdout
            expected.append(want)
            counts = []
            for flags in [[], RLE]:
                r = run([*interp, '--stats', *flags, str(bf)], data)
                assert r.stdout == want, (name, data.hex(), r.stdout[:100], want[:100])
                stats = dict(re.findall(rb'(?m)^([a-z_]+)=(\d+)$', r.stderr))
                counts.append((stats[b'executed_instructions'], stats[b'executed_rle_instructions']))
                executions += 1
            assert counts[0] == counts[1], (name, 'logical counters differ')
        if args.cir_driver:
            wire = work / (name + '.cir')
            wire.write_bytes(run([*interp, str(cir_driver)], payload).stdout)
            imported = work / (name + '-imported.bf')
            imported.write_bytes(run([compiler, '--cir-input', str(wire), '--unlimited-tape', '--compressed-bf', '--disable-local-control-flow']).stdout)
            for i in sorted({0, len(datasets)-1}):
                assert run([compiler, '--cir-input', str(wire), '--run-ir'], datasets[i]).stdout == expected[i], (name, 'public CIR VM')
                assert run([*interp, str(imported)], datasets[i]).stdout == expected[i], (name, 'public CIR BF')
        print(name + ': native/RLE, counters, fallback and requested CIR checks passed', flush=True)
    print(json.dumps(dict(executions=executions,artifacts=str(work))), flush=True)


if __name__ == '__main__':
    main()
