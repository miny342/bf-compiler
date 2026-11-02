import importlib.util
import json
from pathlib import Path
import re
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.dont_write_bytecode = True
SPEC = importlib.util.spec_from_file_location('listing', ROOT / 'scripts/dump-continuation-bf.py')
LISTING = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LISTING)


class ContinuationListingTests(unittest.TestCase):
    def test_nested_owners_keep_disjoint_raw_slices_separate(self):
        with tempfile.TemporaryDirectory(dir=ROOT / 'tmp') as name:
            root = Path(name)
            source = root / 'source.bfc'
            source.write_text('void f() {}\n')
            bf = b'+[>+<-].'
            (root / 'program.bf').write_bytes(bf)
            sites = [dict(id=0, parent=None, kind='artifact', stable_key='root')]
            for index, parent, function, cid in [(1, 0, 0, 1), (2, 1, 1, 2)]:
                sites.append(dict(id=index, parent=parent, kind='continuation',
                                  stable_key=f'function.{function}.continuation.{cid}',
                                  attributes={'function_name': f'f{function}'},
                                  source=dict(file_id=0, start_byte=0, end_byte=1)))
            sites.append(dict(id=3, parent=2, kind='abi', stable_key='copy'))
            profile = dict(format='bfc-bf-profile-map', version=1, bf=dict(instruction_count=len(bf)),
                           files=[dict(id=0, path=str(source))], sites=sites,
                           ranges=[dict(start=a, end=b, site=s) for a, b, s in
                                   [(0, 1, 0), (1, 2, 1), (2, 6, 3), (6, 8, 1)]])
            (root / 'program.json').write_text(json.dumps(profile))
            output = root / 'listing'
            result = LISTING.dump(root / 'program.bf', root / 'program.json', output)
            self.assertEqual(result['shared_bytes'], 1)
            outer, inner = result['continuations']
            self.assertEqual([(p['start'], p['end']) for p in outer['parts']], [(1, 2), (6, 8)])
            self.assertEqual([(p['start'], p['end']) for p in inner['parts']], [(2, 6)])
            for entry in result['continuations']:
                for part in entry['parts']:
                    self.assertEqual((output / part['raw_bf']).read_bytes(), bf[part['start']:part['end']])
            profile['sites'].append(dict(id=4, parent=0, kind='abi',
                                         stable_key='abi.dispatch.case.50',
                                         attributes={'entry_kind': 'portal_accessor'}))
            profile['ranges'][0]['site'] = 4
            (root / 'program.json').write_text(json.dumps(profile))
            with_portal = LISTING.dump(root / 'program.bf', root / 'program.json', root / 'portal')
            portal = next(e for e in with_portal['continuations'] if e['continuation_id'] == 50)
            self.assertEqual(portal['function_name'], 'generated:portal_accessor')
            self.assertEqual(portal['raw_bytes'], 1)
            self.assertEqual(with_portal['shared_bytes'], 0)
            profile['ranges'][1]['start'] = 0
            (root / 'program.json').write_text(json.dumps(profile))
            with self.assertRaises(ValueError):
                LISTING.dump(root / 'program.bf', root / 'program.json', root / 'invalid')

    def test_source_segments_resolve_utf8_byte_offsets_to_original_lines(self):
        with tempfile.TemporaryDirectory(dir=ROOT / 'tmp') as name:
            root = Path(name)
            original = root / 'original.bfc'
            original.write_text('// あ\nvoid f() {}\n')
            generated = root / 'combined.bfc'
            prefix = b'// prefix\n'
            generated.write_bytes(prefix + original.read_bytes())
            source = LISTING.Sources([dict(id=0, path=str(generated))],
                                     [dict(generated=str(generated), segments=[dict(
                                         start_byte=len(prefix), end_byte=generated.stat().st_size,
                                         path=str(original))])])
            loc = source.location(dict(file_id=0, start_byte=len(prefix) + len('// あ\n'.encode())))
            self.assertEqual((loc['path'], loc['line'], loc['column'], loc['text']),
                             (str(original), 2, 1, 'void f() {}'))

    def test_counted_view_expands_to_the_same_literal_bf(self):
        bf = b'>' * 65536 + b'+++[-<+>],,.'
        encoded = LISTING.compact(bf).removeprefix(b'@BFCRLE1;')
        decoded = b''.join(op * int(count or b'1') for op, count in
                           re.findall(rb'([<>+\-.,\[\]])(\d*)', encoded))
        self.assertEqual(decoded, bf)


if __name__ == '__main__':
    unittest.main()
