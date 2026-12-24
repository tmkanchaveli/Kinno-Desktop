"""Offline cross-checks for a completed private inventory. No app launches or installations."""
import copy
import json
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import source_inventory as review
from build import RUNS, PREVIEW, sha, digest

PACKAGE = REPORT = None


class Inventory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not PACKAGE or not REPORT:
            raise unittest.SkipTest('Run test_source_inventory.py with a private package name and its inventory')
        cls.package = RUNS / PACKAGE
        cls.output = RUNS / REPORT
        cls.manifest = json.loads((cls.package / 'manifest.json').read_bytes())
        cls.archive = cls.package / 'Kinno-Windows-x64-preview.zip'
        cls.source = RUNS / (cls.manifest['checkpoint'] + '-inputs')
        cls.checkpoint = RUNS / cls.manifest['checkpoint']
        cls.resources = json.loads((cls.output / 'assets.json').read_bytes())
        cls.report = json.loads((cls.output / 'source-inventory.json').read_bytes())
        cls.result = json.loads((cls.output / 'review.json').read_bytes())
        cls.scratch = Path(tempfile.mkdtemp(prefix='release-license-tests-', dir=RUNS))

    def test_copy_matches_source_and_checkpoint(self):
        rows = review.compare(self.source, self.checkpoint, self.manifest)
        self.assertEqual(rows, self.report['source_inputs'])
        self.assertEqual(sha(self.archive), self.report['package_sha256'])
        self.assertFalse(self.result['public_release'])
        for name, ident in self.result['checksums'].items():
            self.assertEqual(sha(self.output / name), ident)
        self.assertEqual(sha(Path(review.__file__)), self.result['auditor_sha256'])

    def test_bad_source_paths_and_duplicates(self):
        with self.assertRaises(ValueError):
            review.checked(self.scratch, '../unrelated')
        file = self.scratch / 'data.txt'
        file.write_bytes(b'isolated')
        row = 'data.txt,8,' + sha(file) + '\n'
        for label, rows in [('duplicate', row + row), ('changed', row.replace(',8,', ',7,'))]:
            with (self.scratch / label).open('x') as fp:
                fp.write('file,bytes,sha256\n' + rows)
            with self.assertRaisesRegex(ValueError, 'Changed source'):
                review.inventory(self.scratch, label)

    def test_mismatched_notices_and_missing_zip_member(self):
        bad = copy.deepcopy(self.manifest)
        bad['files'][PREVIEW + '/NOTICE.md']['sha256'] = 'a' * 64
        with self.assertRaisesRegex(ValueError, 'Different notice'):
            review.compare(self.source, self.checkpoint, bad)
        del bad['files'][PREVIEW + '/NOTICE.md']
        with self.assertRaisesRegex(ValueError, 'Missing or duplicate'):
            review.verify_zip(self.archive, bad)

    def test_host_features_are_distinct(self):
        rows = ('same v1.2.3|MIT|std\nsame v1.2.3|MIT|alloc,std\n'
                'proc v0.1.2 (proc-macro)|Apache-2.0|derive\n')
        with patch.object(review.subprocess, 'check_output', return_value=rows):
            items = review.graph(self.checkpoint, 'normal,build')
        self.assertEqual(len(items['same', '1.2.3']['feature_sets']), 2)
        self.assertTrue(items['proc', '0.1.2']['macro'])
        with patch.object(review.subprocess, 'check_output', return_value=rows + 'same v1.2.3|BSD|std\n'):
            with self.assertRaisesRegex(ValueError, 'Conflicting'):
                review.graph(self.checkpoint, 'normal,build')

    def test_build_texts_and_generated_code(self):
        identifiers = set()
        crates = self.report['crates']
        for crate in crates.values():
            if crate['role'] == 'target':
                self.assertEqual(crate['notice'], 'licenses/crates.json')
                continue
            before = list(crate['source_notices'].values()) + list(crate['texts'].values())
            self.assertTrue(before)
            identifiers.update(before)
            if 'apache_license_companion' in crate:
                identifiers.add(crate['apache_license_companion'])
        self.assertEqual(identifiers, {f.stem for f in (self.output / 'texts').iterdir()})
        for ident in identifiers:
            self.assertEqual(sha(self.output / 'texts' / (ident + '.txt')), ident)
        clients = [v['bindings'] for v in crates.values() if 'bindings' in v]
        self.assertEqual({Path(v['registry']).stem for v in clients}, {'egl', 'wgl'})
        self.assertTrue(all(not v['angle_extensions_requested'] and v['notice'] in identifiers for v in clients))
        self.assertEqual(sum(len(v.get('source_notices', {})) for v in crates.values()), 22)

    def test_header_after_preface_preserved(self):
        raw = b'// GENERATED\n\n// Copyright 2018\n// Permission starts here.\n\nstruct Test;\n'
        self.assertEqual(review.source_header('example.idl', raw), b'// Copyright 2018\n// Permission starts here.\n')
        self.assertIsNone(review.source_header('example.rs', b'// no attribution\n'))

    def test_all_resource_offsets_and_changed_raster(self):
        with ZipFile(self.archive) as archive:
            image = archive.read(PREVIEW + '/kinno.exe')
            fonts = json.loads(archive.read(PREVIEW + '/licenses/fonts.json'))
        self.assertEqual(digest(image), self.report['executable_sha256'])
        assets = self.resources
        files = [*assets['direct'].values()]
        for item in assets['masters'].values():
            self.assertEqual(len(item['rasters']), 8)
            files.extend(item['rasters'].values())
        for asset in files:
            start = asset['offset']
            self.assertEqual(digest(image[start:start + asset['bytes']]), asset['sha256'])
        original = assets['masters']['213']['rasters']['16']
        at = original['offset']
        damaged = image[:at] + b'X' + image[at + 1:]
        with self.assertRaisesRegex(ValueError, 'Missing generated raster'):
            review.assets(self.source, self.report['source_inputs'], damaged, fonts)

    def test_foreign_input_and_output_names(self):
        with self.assertRaises(ValueError):
            review.audit('../outside', REPORT)
        with self.assertRaises(ValueError):
            review.audit(PACKAGE, 'release-other')


if __name__ == '__main__':
    PACKAGE, REPORT = sys.argv[1:]
    if not all(re.fullmatch(r'release-license-[\w-]+', arg) for arg in (PACKAGE, REPORT)):
        raise ValueError('Provide private release-license-* input and inventory names')
    unittest.main(argv=sys.argv[:1], verbosity=2)
