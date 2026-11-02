#!/usr/bin/env python3
"""Prepare the production concat source and a verified original-file manifest."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess


def prepare(repo, output, entry='profile', nibble=True):
    compiler = repo / 'selfhost/stage2/compiler'
    command = ['bash', str(repo / 'scripts/concat-stage2-compiler.sh'), entry]
    if nibble:
        command.append('--enable-nibble-transfer')
    generated = subprocess.run(command, cwd=repo, stdout=subprocess.PIPE, check=True).stdout
    skip = {'00_legacy_stage4.bfc', '03_legacy_symbols.bfc', '04_legacy_codegen.bfc',
            '05_parser.bfc', '11_cir_serialization.bfc', '10_dispatch_bytes.bfc'}
    paths = [p for p in sorted(compiler.glob('[0-9][0-9]_*.bfc')) if p.name not in skip]
    paths.append(compiler / f'{entry}_main.bfc' if entry != 'main' else compiler / 'main.bfc')
    pieces, segments, cursor = [], [], 0
    for path in paths:
        original = path.read_bytes()
        transformed = original.replace(b'const cell NIBBLE_BF_TRANSFER = 0;',
                                       b'const cell NIBBLE_BF_TRANSFER = ' + (b'1;' if nibble else b'0;'))
        segments.append(dict(start_byte=cursor, end_byte=cursor + len(transformed),
                             path=str(path.resolve()),
                             original_sha256=hashlib.sha256(original).hexdigest()))
        pieces.append(transformed + b'\n')
        cursor += len(transformed) + 1
    if b''.join(pieces) != generated:
        raise ValueError('concat output differs from the source pieces; inspect the current concat script')
    output.mkdir(parents=True, exist_ok=False)
    source = output / 'compiler.bfc'
    source.write_bytes(generated)
    (output / 'source-map.json').write_text(json.dumps([
        dict(generated=str(source.resolve()), segments=segments)
    ], indent=2) + '\n')
    (output / 'source-info.json').write_text(json.dumps(dict(
        command=command, sha256=hashlib.sha256(generated).hexdigest(), bytes=len(generated)
    ), indent=2) + '\n')
    return source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', type=Path, default=Path.cwd())
    parser.add_argument('--output-dir', type=Path, required=True)
    parser.add_argument('--entry', choices=['main', 'compressed', 'profile'], default='profile')
    parser.add_argument('--disable-nibble-transfer', action='store_true')
    args = parser.parse_args()
    print(prepare(args.repo.resolve(), args.output_dir, args.entry, not args.disable_nibble_transfer))


if __name__ == '__main__':
    main()
