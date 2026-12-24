"""Offline tests for private release gates. Run with python -B package/test_build.py."""
import hashlib
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock
import zipfile

import build


class PackageTests(unittest.TestCase):
    def setUp(self):
        sandbox = tempfile.TemporaryDirectory()
        self.addCleanup(sandbox.cleanup)
        self.temp = Path(sandbox.name)
        self.source = build.RUNS / '08-upnext-checkpoint'
        self.preview = self.temp / build.PREVIEW
        self.preview.mkdir()

    def test_pe_manifest_and_optional_engine_import(self):
        dependencies = build.imports(self.source / 'bin/kinno.exe')
        self.assertIn('vcruntime140.dll', dependencies['imports'])
        self.assertEqual(dependencies['delay'], [])
        engine = build.imports(self.source / 'bin/libmpv-2.dll')
        self.assertEqual(engine['delay'], ['vsscript.dll'])
        self.assertEqual(build.sha(self.source / 'bin/libmpv-2.dll'), build.MPV)
        self.assertEqual(build.sha(build.REDIST / 'vcruntime140.dll'), build.CRT)

    def test_wrong_architecture_and_unapproved_dll(self):
        # Never start these files. Exercise the metadata reader only.
        source = (self.source / 'bin/kinno.exe').read_bytes()
        path = self.preview / 'kinno.exe'
        wrong = bytearray(source)
        pe = int.from_bytes(source[60:64], 'little')
        wrong[pe + 4:pe + 6] = b'\x4c\x01'
        path.write_bytes(wrong)
        with self.assertRaisesRegex(ValueError, 'AMD64'):
            build.imports(path)
        unexpected = source.replace(b'VCRUNTIME140.dll', b'unreviewed00.dll')
        self.assertNotEqual(source, unexpected)
        path.write_bytes(unexpected)
        with self.assertRaisesRegex(ValueError, 'Unexpected runtime'):
            build.imports(path)

    def test_pinned_input_hash_and_reject_changed_checkpoint(self):
        records = build.verify(self.source)
        self.assertEqual(records['bin/libmpv-2.dll'], build.MPV)
        # A private synthetic checkpoint tests integrity without changing the reference.
        broken = self.temp / 'checkpoint'
        broken.mkdir()
        (broken / 'Cargo.lock').write_bytes(b'changed')
        (broken / 'inputs.csv').write_text('file,bytes,sha256\nCargo.lock,7,' + '0' * 64 + '\n')
        with mock.patch.object(build, 'RUNS', self.temp):
            with self.assertRaisesRegex(ValueError, 'Changed input'):
                build.verify(broken)

    def test_output_guards_prevent_merge(self):
        with self.assertRaisesRegex(ValueError, 'Use runs'):
            build.build(self.source, self.temp / 'not-allowed')
        with mock.patch.object(build, 'RUNS', self.temp):
            existing = self.temp / 'release-old'
            existing.mkdir()
            proof = existing / 'preserve'
            proof.write_bytes(b'unchanged')
            with self.assertRaisesRegex(ValueError, 'already exists'):
                build.build(self.source, existing)
            self.assertEqual(proof.read_bytes(), b'unchanged')

    def test_exact_upstream_notices_and_no_revision_fallback(self):
        catalog = json.loads((build.HERE / 'licenses/index.json').read_text())
        packages = [dict(name=name, git_revision=group['revision'], texts={})
                    for group in catalog for name in group['crates']]
        self.assertEqual(len(packages), 14)
        self.assertEqual(len({p['name'] for p in packages}), len(packages))
        build.upstream(self.preview, packages)
        for pkg in packages:
            for url, ident in pkg['upstream_texts'].items():
                self.assertIn('/' + pkg['git_revision'] + '/', url)
                self.assertEqual(build.sha(self.preview / 'texts' / (ident + '.txt')), ident)
        self.assertEqual(build.sha(self.preview / 'mpv-Copyright.txt'),
                         build.sha(build.RUNS / '00-reference/Copyright'))
        bad = dict(name='egui', git_revision='0' * 40, texts={})
        with self.assertRaisesRegex(ValueError, 'Missing upstream notice egui'):
            build.upstream(self.temp / 'changed', [bad])

    def test_notice_hash_and_source_path_guard(self):
        directory = self.temp / 'licenses'
        shutil.copytree(build.HERE / 'licenses', directory)
        catalog = json.loads((directory / 'index.json').read_text())
        mpv = next(group for group in catalog if group['repository'] == 'mpv-player/mpv')
        record = mpv['texts']['Copyright']
        (directory / record['local']).write_bytes(b'corrupt')
        with mock.patch.object(build, 'HERE', self.temp):
            with self.assertRaisesRegex(ValueError, 'Changed notice'):
                build.upstream(self.preview, [])
            record['local'] = '../external.txt'
            (directory / 'index.json').write_text(json.dumps(catalog))
            with self.assertRaisesRegex(ValueError, 'Invalid text name'):
                build.upstream(self.temp / 'invalid', [])

    def test_locked_font_notices_include_named_files(self):
        supplemented, count = build.notices(self.source, self.preview)
        manifest = json.loads((self.preview / 'crates.json').read_text(encoding='utf-8'))
        self.assertEqual(len(manifest), count)
        self.assertEqual(len(supplemented), 13)
        fonts, = [row for row in manifest if row['name'] == 'epaint_default_fonts']
        self.assertEqual(set(fonts['fonts']), set(build.FONT_NOTICES))
        for name, record in fonts['fonts'].items():
            source = record['notice']
            self.assertEqual(Path(source).name, build.FONT_NOTICES[name])
            ident = fonts['texts'][source]
            self.assertEqual(build.sha(self.preview / 'texts' / (ident + '.txt')), ident)

    def test_javascript_workspace_is_distinct_from_vendor_licenses(self):
        root, core, sys = [dict(name=name, git_revision=build.JS_REVISION, texts={})
                           for name in build.JS_WORKSPACE]
        sys['texts'] = {'quickjs/LICENSE': 'engine', 'vendor/wasi-libc/NOTICE.md': 'wasm'}
        with self.assertRaisesRegex(ValueError, 'Incomplete or mixed'):
            build.javascript_workspace([core, sys])
        with self.assertRaisesRegex(ValueError, 'Incomplete or mixed'):
            build.javascript_workspace([root, core, dict(sys, git_revision='a' * 40)])
        with self.assertRaisesRegex(ValueError, 'Missing JavaScript workspace'):
            build.javascript_workspace([root, core, sys])
        root.update(archive_sha256='b' * 64, texts={'rquickjs-0.15.0/LICENSE': 'wrapper'})
        build.javascript_workspace([root, core, sys])
        for package in (core, sys):
            self.assertEqual(list(package['upstream_texts'].values()), ['wrapper'])
            self.assertEqual(package['workspace_notice']['archive_sha256'], root['archive_sha256'])
        self.assertEqual(sys['texts']['quickjs/LICENSE'], 'engine')

    def test_javascript_source_review_rejects_feature_version_or_archive_drift(self):
        for name, (_, features, checksum) in build.JS_WORKSPACE.items():
            original = dict(name=name, features=features, archive_sha256=checksum, version='0.15.0', license='MIT')
            for changed in [dict(license='unknown'), dict(version='0.15.1'),
                            dict(features=[*features, 'futures']), dict(archive_sha256='0' * 64)]:
                with self.subTest(name=name, changed=changed), self.assertRaisesRegex(ValueError, 'Unreviewed'):
                    build.javascript_sources(None, original | changed, self.preview)

    def test_javascript_binary_rejects_stale_executable_or_bootstrap(self):
        build.write(self.temp / 'Cargo.toml', b'[dependencies]\nrquickjs = "=0.15.0"\n')
        body = b'(function syntheticTest(){})'
        build.write(self.temp / build.JS_BOOTSTRAP, body)
        records = {build.JS_BOOTSTRAP: build.digest(body)}
        build.write(self.temp / 'old', b'Old preview')
        with self.assertRaisesRegex(ValueError, 'runtime and manifest disagree'):
            build.javascript_binary(self.temp, records, self.temp / 'old')
        marker = b'QuickJS-ng memory usage\x000.18.0\x00'
        build.write(self.temp / 'stale', marker + b'wrong bootstrap')
        with self.assertRaisesRegex(ValueError, 'embedded JavaScript'):
            build.javascript_binary(self.temp, records, self.temp / 'stale')
        build.write(self.temp / 'current', marker + body)
        with self.assertRaisesRegex(ValueError, 'Missing JavaScript bootstrap'):
            build.javascript_binary(self.temp, {}, self.temp / 'current')
        build.javascript_binary(self.temp, records, self.temp / 'current')

    def test_zip_is_deterministic_and_portable(self):
        files = {'kinno.exe': b'Synthetic', 'licenses/texts/abc.txt': b'Notice'}
        for name, content in files.items():
            build.write(self.preview / name, content)
        outputs = [self.temp / 'first.zip', self.temp / 'second.zip']
        for archive in outputs:
            manifest = build.archive(self.preview, archive, set(files))
            with zipfile.ZipFile(archive) as z:
                self.assertEqual(z.namelist(), sorted(build.PREVIEW + '/' + name for name in files))
                for name, content in files.items():
                    entry = build.PREVIEW + '/' + name
                    self.assertEqual(z.read(entry), content)
                    self.assertEqual(manifest[entry]['sha256'], hashlib.sha256(content).hexdigest())
        self.assertEqual(build.sha(outputs[0]), build.sha(outputs[1]))

    def test_zip_refuses_adjacent_data_unexpected_files_and_incomplete_staging(self):
        output = self.temp / 'unsafe.zip'
        build.write(self.preview / 'kinno.exe', b'preview')
        with self.assertRaisesRegex(ValueError, 'Missing staging'):
            build.archive(self.preview, output, {'kinno.exe', 'NOTICE.md'})
        for n, leaf in enumerate(['Kinno Preview Data/kinno.state', 'kinno.state', 'session.log',
                                  'licenses/unknown.txt', 'licenses/texts/extra.txt', 'JRE/bin/java.exe']):
            directory = self.temp / str(n)
            build.write(directory / 'kinno.exe', b'preview')
            build.write(directory / leaf, b'private')
            with self.subTest(leaf=leaf), self.assertRaisesRegex(ValueError, 'Unapproved'):
                build.archive(directory, output, {'kinno.exe'})
            self.assertFalse(output.exists())
            self.assertEqual((directory / leaf).read_bytes(), b'private')

    def test_inter_requires_every_verified_face_and_the_exact_license(self):
        checkpoint = build.RUNS / '08-type-checkpoint'
        records = build.verify(checkpoint)
        image = checkpoint / 'bin/kinno.exe'
        self.assertEqual(build.application_fonts(checkpoint, records, image)['license'], 'OFL-1.1')
        for member in build.INTER_MEMBERS:
            key = 'assets/fonts/' + Path(member).name
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, 'Unverified Inter'):
                build.application_fonts(checkpoint, {**records, key: '0' * 64}, image)
        build.write(self.temp / 'missing', b'preview')
        with self.assertRaisesRegex(ValueError, 'Missing embedded'):
            build.application_fonts(checkpoint, records, self.temp / 'missing')
        with self.assertRaisesRegex(ValueError, 'mixed application fonts'):
            build.application_fonts(checkpoint, records, self.source / 'bin/kinno.exe')
        shutil.copytree(checkpoint / 'assets/fonts', self.temp / 'assets/fonts')
        build.write(self.temp / 'assets/fonts/extra.ttf', b'unreviewed font')
        with self.assertRaisesRegex(ValueError, 'Unexpected application'):
            build.application_fonts(self.temp, records, image)


if __name__ == '__main__':
    unittest.main(verbosity=2)
