#!/usr/bin/env python3
"""Split optimized plain BF by continuation provenance, without rewriting it.

Produce the input with bfc --profile-granularity continuation
--profile-map-output program.map.json (without --compressed-bf).
Disjoint fragments remain separate; their offsets refer to the original BF.
"""
import argparse
from bisect import bisect_right
from functools import lru_cache
import hashlib
import json
import mmap
from pathlib import Path
import re


class Sources:
    def __init__(self, files, manifest):
        self.files = {f['id']: f['path'] for f in files}
        self.manifest = {str(Path(m['generated']).resolve()): m['segments'] for m in manifest}
        self.cache = {}

    def location(self, span):
        if not span:
            return None
        path = Path(self.files[span['file_id']]).resolve()
        offset = span['start_byte']
        for segment in self.manifest.get(str(path), []):
            if segment['start_byte'] <= offset < segment['end_byte']:
                path = Path(segment['path']).resolve()
                offset += segment.get('original_start_byte', 0) - segment['start_byte']
                break
        if path not in self.cache:
            try:
                data = path.read_bytes()
                starts = [0] + [m.end() for m in re.finditer(b'\n', data)]
                self.cache[path] = (data, starts)
            except OSError:
                self.cache[path] = (None, [])
        data, starts = self.cache[path]
        result = {'path': str(path), 'byte': offset}
        if data is not None and 0 <= offset <= len(data):
            row = bisect_right(starts, offset) - 1
            line_end = data.find(b'\n', offset)
            result.update(line=row + 1, column=len(data[starts[row]:offset].decode('utf-8')) + 1,
                          text=data[starts[row]:line_end if line_end >= 0 else len(data)].decode('utf-8').strip())
        return result


def compact(data):
    result = bytearray(b'@BFCRLE1;')
    for match in re.finditer(rb'>+|<+|\++|-+|[.,\[\]]', data):
        result.append(data[match.start()])
        count = match.end() - match.start()
        if count > 1:
            result.extend(str(count).encode())
    return bytes(result)


def dump(bf_path, map_path, output, manifest=()):
    profile = json.loads(map_path.read_text())
    if profile.get('format') != 'bfc-bf-profile-map' or profile.get('version') != 1:
        raise ValueError('expected a v1 compiler profile sidecar')
    sites = {s['id']: s for s in profile['sites']}
    sources = Sources(profile.get('files', []), manifest)
    groups = {}
    normal_ids = {int(s['stable_key'].rsplit('.', 1)[1]) for s in sites.values()
                  if s['kind'] == 'continuation'}

    @lru_cache(None)
    def owner(site_id):
        site = sites[site_id]
        if site['kind'] == 'continuation':
            match = re.fullmatch(r'function\.(\d+)\.continuation\.(\d+)', site['stable_key'])
            if not match:
                raise ValueError(f'unrecognized continuation key: {site["stable_key"]}')
            function_id, cid = map(int, match.groups())
            key = (function_id, cid)
            attributes = site.get('attributes', {})
            name = attributes.get('function_name', f'function_{function_id}')
            group = groups.setdefault(key, dict(function_id=function_id, continuation_id=cid,
                                                function_name=name, sources=[], parts=[]))
            location = sources.location(site.get('source'))
            if location and location not in group['sources']:
                group['sources'].append(location)
            return key
        case = re.fullmatch(r'abi\.dispatch\.case\.(\d+)', site['stable_key'])
        if case and int(case[1]) not in normal_ids:
            cid = int(case[1])
            attributes = site.get('attributes', {})
            kind = attributes.get('entry_kind', 'shared_entry')
            function_id = int(attributes.get('function_id', -1))
            key = (function_id, cid)
            groups.setdefault(key, dict(function_id=function_id, continuation_id=cid,
                                        function_name=attributes.get('function_name', f'generated:{kind}'),
                                        generated=True, sources=[], parts=[]))
            return key
        return owner(site['parent']) if site['parent'] is not None else None

    for site_id in sites:
        owner(site_id)
    blocks = []
    end = 0
    for item in profile['ranges']:
        if item['start'] != end or item['end'] <= end:
            raise ValueError('profile ranges must cover BF in order without gaps')
        key = owner(item['site'])
        if blocks and blocks[-1][2] == key:
            blocks[-1] = (blocks[-1][0], item['end'], key)
        else:
            blocks.append((item['start'], item['end'], key))
        end = item['end']
    if end != profile['bf']['instruction_count'] or bf_path.stat().st_size != end:
        raise ValueError('BF size does not match the expanded instruction count')
    output.mkdir(parents=True, exist_ok=False)
    (output / 'parts').mkdir()
    shared = 0
    with bf_path.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as bf:
        if re.search(rb'[^<>+\-.,\[\]]', bf):
            raise ValueError('input must be plain BF containing only the eight commands')
        sha256 = hashlib.sha256(bf).hexdigest()
        for start, end, key in blocks:
            if key is None:
                shared += end - start
                continue
            group = groups[key]
            stem = f'c{key[1]:05d}-f{key[0]:04d}-p{len(group["parts"]):03d}'
            raw_path = f'parts/{stem}.bf'
            encoded_path = f'parts/{stem}.rle.bf'
            data = bf[start:end]
            (output / raw_path).write_bytes(data)
            (output / encoded_path).write_bytes(compact(data))
            group['parts'].append(dict(start=start, end=end, raw_bf=raw_path, counted_bf=encoded_path))
    entries = sorted(groups.values(), key=lambda g: (g['function_name'], g['continuation_id']))
    for entry in entries:
        cid = entry['continuation_id']
        filename = f'c{cid:05d}-f{entry["function_id"]:04d}.md'
        entry['listing'] = filename
        entry['raw_bytes'] = sum(p['end'] - p['start'] for p in entry['parts'])
        lines = [f'# {entry["function_name"]} — c{cid}', '',
                 'Logical continuation/entry ID; parts are exact slices of the optimized BF.',
                 'Disjoint parts must not be concatenated for execution. Entry pointer and tape state come from the caller.', '']
        for loc in entry['sources']:
            suffix = f':{loc["line"]}:{loc["column"]}' if 'line' in loc else f' byte {loc["byte"]}'
            lines += [f'Source: [{Path(loc["path"]).name}{suffix}]({loc["path"]}:{loc.get("line", 1)})', '']
            if 'text' in loc:
                lines += ['```c', loc['text'], '```', '']
        if not entry['parts']:
            lines += ['No BF is attributed to this continuation after optimization.', '']
        for i, part in enumerate(entry['parts']):
            encoded = (output / part['counted_bf']).read_text()
            preview = encoded[:2400]
            lines += [f'## Part {i}: BF bytes [{part["start"]}, {part["end"]})', '',
                      f'[Raw BF]({part["raw_bf"]}) · [Complete counted BF]({part["counted_bf"]})', '',
                      'Counted preview (the raw link contains literal BF commands):', '', '```text', preview, '```', '']
            if len(encoded) > len(preview):
                lines += ['Preview truncated; use the complete links above.', '']
        (output / filename).write_text('\n'.join(lines))
    index = ['# Continuation BF listing', '',
             f'Full optimized BF: [{bf_path.name}]({bf_path.resolve()})', '',
             f'Raw bytes: {bf_path.stat().st_size:,}; shared/init/dispatcher/unattributed bytes: {shared:,}.',
             'These shared bytes remain in the full BF and are omitted from the listings.',
             'Generated portal/accessor/resume entries have separate rows with their logical entry IDs.',
             'IDs are logical CIR continuation IDs; nested region copies may have multiple parts.', '',
             '| Function | Continuation | Raw bytes | Parts | Source |',
             '|---|---:|---:|---:|---|']
    for entry in entries:
        loc = entry['sources'][0] if entry['sources'] else None
        source = f'{Path(loc["path"]).name}:{loc.get("line", "?")}' if loc else 'generated / unknown'
        index.append(f'| {entry["function_name"]} | [c{entry["continuation_id"]}]({entry["listing"]}) | {entry["raw_bytes"]:,} | {len(entry["parts"])} | {source} |')
    (output / 'README.md').write_text('\n'.join(index) + '\n')
    result = dict(bf=str(bf_path.resolve()), map=str(map_path.resolve()), sha256=sha256,
                  raw_bytes=bf_path.stat().st_size, shared_bytes=shared, continuations=entries)
    (output / 'index.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bf', type=Path, required=True)
    parser.add_argument('--map', type=Path, required=True)
    parser.add_argument('--output-dir', type=Path, required=True)
    parser.add_argument('--source-map', type=Path, help='JSON segment manifest for concatenated BFC sources')
    args = parser.parse_args()
    manifest = json.loads(args.source_map.read_text()) if args.source_map else []
    result = dump(args.bf, args.map, args.output_dir, manifest)
    print(f'{len(result["continuations"])} continuations; {result["raw_bytes"]:,} raw bytes; {args.output_dir / "README.md"}')


if __name__ == '__main__':
    main()
