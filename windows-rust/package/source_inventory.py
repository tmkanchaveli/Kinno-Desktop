"""Review a frozen Windows ZIP and its exact local source inputs. No build or distribution."""
import argparse
import csv
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib
from zipfile import ZipFile

from build import RUNS, TARGET, MPV, CRT, PREVIEW, digest, encoded, require, sha, write

RASTERS = 'release-type-assets-02/resources.json'
RASTERS_SHA = '0ee22e8957a387705d2c66e9b4f0fe169e3074b18bc71633a69387ef72a1341a'
APACHE = '8173d5c29b4f956d532781d2b86e4e30f83e6b7878dce18c919451d6ba707c90'
HEADERS = {
    'gl_generator-0.14.0': '1a95dfc23a2b4a9a2f5ab41d194f8bfda3cabec42af4e39f08c339eb2a0c124d',
    'khronos_api-3.1.0': 'e2db585e1d738fc771bf08a151420d3ed193d9d895a36df7f6f8a9456b911ddc',
}
DRAW = 'composeApp/src/commonMain/composeResources/drawable/'
RUST = 'windows-rust/'


def checked(root, relative):
    require(re.fullmatch(r'[\w./ -]+', relative) and '..' not in Path(relative).parts and
            not Path(relative).is_absolute(), 'Invalid inventory path')
    p = root / relative
    require(p.resolve() == p and p.is_file() and p.is_relative_to(root), f'Missing or redirected {relative}')
    return p


def inventory(root, name):
    files = {}
    with checked(root, name).open(encoding='utf-8-sig', newline='') as fp:
        for row in csv.DictReader(fp):
            relative = row['file'].replace('\\', '/')
            p = checked(root, relative)
            require(relative not in files and p.stat().st_size == int(row['bytes']) and
                    sha(p) == row['sha256'].lower(), f'Changed source input {relative}')
            files[relative] = row['sha256'].lower()
    return files


def compare(source, checkpoint, meta):
    require(meta['target'] == TARGET and meta['public_release'] is False, 'Not a private x64 preview')
    require(meta['inputs_sha256'] == sha(checked(checkpoint, 'inputs.csv')), 'Different checkpoint')
    copied = inventory(source, 'source-hashes.csv')
    frozen = inventory(checkpoint, 'inputs.csv')
    rust = {k[len(RUST):]: v for k, v in copied.items() if k.startswith(RUST)}
    require(rust and all(k.startswith((RUST, DRAW)) for k in copied), 'Unexpected source root')
    binaries = {k: meta['files'][PREVIEW + '/' + k]['sha256'] for k in ['kinno.exe', 'libmpv-2.dll']}
    require(binaries['libmpv-2.dll'] == MPV, 'Foreign libmpv')
    require(frozen == {**rust, **{'bin/' + k: v for k, v in binaries.items()}}, 'Mixed source checkpoints')
    require(meta['binary_inputs'] == {k: rust[k] for k in ('Cargo.toml', 'Cargo.lock', 'build.rs')}
            and meta['builder_sha256'] == rust['package/build.py']
            and meta['notice_index_sha256'] == rust['package/licenses/index.json'], 'Builder input mismatch')
    for path, output in [('package/NOTICE.md', 'NOTICE.md'), ('package/PREVIEW.txt', 'START HERE.txt'),
                         ('assets/fonts/LICENSE.txt', 'licenses/Inter-OFL-1.1.txt')]:
        require(meta['files'][PREVIEW + '/' + output]['sha256'] == rust[path], 'Different notice ' + path)
    return copied


def verify_zip(file, meta):
    require(sha(file) == meta['package_sha256'] and file.stat().st_size == meta['zip_bytes'], 'Changed ZIP')
    with ZipFile(file) as archive:
        require(sorted(archive.namelist()) == sorted(meta['files']), 'Missing or duplicate ZIP members')
        for path, item in meta['files'].items():
            require(re.fullmatch(r'Kinno Preview/(?:licenses/(?:texts/)?)?[A-Za-z0-9 ._-]+', path)
                    and not path.endswith(('.', ' ')), 'Invalid ZIP path')
            require(archive.getinfo(path).file_size == item['bytes'] <= 150_000_000 and
                    digest(archive.read(path)) == item['sha256'], f'Changed member {path}')
            if path.lower().endswith(('.exe', '.dll')):
                require(path in {PREVIEW + '/' + n for n in ('kinno.exe', 'libmpv-2.dll', 'vcruntime140.dll')},
                        'Unexpected runtime')
        require(meta['files'][PREVIEW + '/vcruntime140.dll']['sha256'] == CRT, 'Unverified VC runtime')
        def read(name):
            return archive.read(PREVIEW + '/' + name)
        return read('kinno.exe'), json.loads(read('licenses/crates.json')), json.loads(read('licenses/fonts.json'))


def graph(checkpoint, edges):
    command = ['cargo', 'tree', '--manifest-path', str(checkpoint / 'Cargo.toml'), '--offline', '--locked',
               '--target', TARGET, '--edges', edges, '--prefix', 'none', '--no-dedupe', '--format', '{p}|{l}|{f}']
    rows = set(subprocess.check_output(command, encoding='utf8').splitlines())
    packages = {}
    for row in sorted(rows):
        if row.startswith('kinno-windows v0.0.0 '):
            continue
        m = re.fullmatch(r'([\w-]+) v([\w.+-]+)( \(proc-macro\))?\|([^|]+)\|([^|]*)', row)
        require(m, 'Review unexpected Cargo entry')
        name, version, macro, license_id, features = m.groups()
        item = packages.setdefault((name, version), dict(license=license_id, macro=bool(macro), feature_sets=[]))
        require(item['license'] == license_id and item['macro'] == bool(macro), 'Conflicting crate metadata')
        item['feature_sets'].append(sorted(filter(None, features.split(','))))
    return packages


def text_file(out, data):
    require(0 < len(data) < 2_000_000 and b'\0' not in data, 'Review non-text notice')
    ident = digest(data)
    file = out / 'texts' / (ident + '.txt')
    if not file.exists():
        write(file, data)
    require(sha(file) == ident, 'Changed notice text')
    return ident


def source_header(path, data):
    """Keep the exact source copyright blocks even where Cargo omitted LICENSE."""
    if path.endswith(('.rs', '.idl')):
        block = re.search(rb'(?m)^// Copyright[^\n]*\n(?://[^\n]*\n)*', data)
    elif path.endswith('.xml'):
        block = re.search(rb'(?:<comment>.*?</comment>|<!--.*?-->)', data, re.S)
    else:
        return None
    if block and b'Copyright' in block[0]:
        return block[0]


def supplement(archive, key, checkpoint, out):
    item = dict(texts={}, source_notices={})
    if key in HEADERS:
        require(sha(archive) == HEADERS[key], 'Changed OpenGL generator archive')
        apache = checked(checkpoint, 'package/licenses/egui-LICENSE-APACHE.txt').read_bytes()
        require(digest(apache) == APACHE, 'Changed standard Apache text')
        item['apache_license_companion'] = text_file(out, apache)
    with tarfile.open(archive, 'r:gz') as tar:
        for member in tar:
            if not member.isfile():
                continue
            name, leaf = member.name, Path(member.name).name
            require(name.startswith(key + '/'), 'Foreign archive prefix')
            if leaf == '.cargo_vcs_info.json':
                item['git_revision'] = json.load(tar.extractfile(member))['git']['sha1']
            if re.match(r'^(licen[cs]e|unlicense|copying|notice|copyright|ofl|ufl)([._-]|$)', leaf, re.I):
                require(0 < member.size < 2_000_000, 'Review notice size')
                item['texts'][name] = text_file(out, tar.extractfile(member).read())
            if key in HEADERS:
                content = source_header(name, tar.extractfile(member).read(8192))
                if content:
                    item['source_notices'][name] = text_file(out, content)
    if key in HEADERS:
        require(len(item['source_notices']) == (9 if key.startswith('gl_') else 13), 'Changed header inventory')
    require(item['texts'] or item['source_notices'], 'No attribution found for ' + key)
    return item


def graphics_inputs(archives, packages, lock):
    """Trace both Windows OpenGL binding generators to their selected build inputs."""
    scripts = {
        'glutin_egl_sys-0.7.1': ('Egl', 'api_egl/api/egl.xml',
            '04a7b908bf38a5fa63603b00f3f4816cb3fc6eeb9f09aba58c930412333e0b90'),
        'glutin_wgl_sys-0.6.1': ('Wgl', 'api/xml/wgl.xml',
            '816c30510acbe1a67a2e398cc6aa1766a8ad27fb1d428bb17f2c0cfffac08b14'),
    }
    callers = {p['name'] + '-' + p['version'] for p in lock if
               any(x.split()[0] == 'gl_generator' for x in p.get('dependencies', []))}
    require(callers & set(archives) == set(scripts), 'Review binding generator clients')
    gen, api = 'gl_generator-0.14.0', 'khronos_api-3.1.0'
    def data(key, path):
        with tarfile.open(archives[key], 'r:gz') as tar:
            return tar.extractfile(key + '/' + path).read()
    registry = data(gen, 'registry/mod.rs').decode()
    xml = data(api, 'src/lib.rs').decode()
    require('starts_with("GL_ANGLE_")' in registry and 'starts_with("EGL_ANGLE_")' in registry,
            'Review changed extension selection')
    for key, (kind, selected, expected) in scripts.items():
        script = data(key, 'build.rs')
        require(digest(script) == expected and b'target.contains("windows")' in script
                and ('Api::' + kind).encode() in script and b'ANGLE_' not in script, 'Changed API request ' + key)
        constant = kind.upper() + '_XML'
        require(f'Api::{kind} => khronos_api::{constant}' in registry and
                f'{constant}: &\'static [u8] = include_bytes!("../{selected}")' in xml, 'Changed binding input')
        member = api + '/' + selected
        template = 'generators/templates/types/' + kind.lower() + '.rs'
        packages[key]['bindings'] = dict(script_sha256=expected, registry=member,
            registry_sha256=digest(data(api, selected)), notice=packages[api]['source_notices'][member],
            template=gen + '/' + template, template_sha256=digest(data(gen, template)),
            angle_extensions_requested=False)


def crates(checkpoint, meta, runtime, out):
    target = graph(checkpoint, 'normal,no-proc-macro')
    all_packages = graph(checkpoint, 'normal,build')
    require(target.keys() <= all_packages.keys(), 'Missing target dependency')
    sources = tomllib.loads((checkpoint / 'Cargo.lock').read_text(encoding='utf8'))['package']
    checksums = {(r['name'], r['version']): r['checksum'] for r in sources
                 if r.get('source') == 'registry+https://github.com/rust-lang/crates.io-index'}
    production = {(r['name'], r['version']): r for r in runtime}
    require(len(production) == len(runtime) == meta['crate_count'] and
            production.keys() == target.keys(), 'Package target graph mismatch')
    result, archives = {}, {}
    registry = Path(os.environ['CARGO_HOME']) / 'registry/cache'
    for pair, props in sorted(all_packages.items()):
        name, version = pair
        key = name + '-' + version
        checksum = checksums[pair]
        archive = next((f for f in registry.glob('*/' + key + '.crate') if sha(f) == checksum), None)
        require(archive and archive.resolve() == archive, 'Missing locked archive ' + key)
        archives[key] = archive
        item = dict(**props, name=name, version=version, archive_sha256=checksum,
                    source_url=f'https://static.crates.io/crates/{name}/{key}.crate')
        if pair in target:
            entry = production[pair]
            require(entry['archive_sha256'] == checksum and entry['license'] == props['license']
                    and target[pair]['feature_sets'] == [entry['features']], 'Manifest drift ' + key)
            for group in ('texts', 'upstream_texts', 'source_notices'):
                for ident in entry.get(group, {}).values():
                    require(meta['files'][PREVIEW + '/licenses/texts/' + ident + '.txt']['sha256'] == ident,
                            'Missing runtime notice')
            require(entry['texts'] or entry.get('upstream_texts'), 'Missing runtime license ' + key)
            item.update(role='target', target_features=entry['features'], notice='licenses/crates.json')
        else:
            item.update(role='macro' if props['macro'] else 'build', **supplement(archive, key, checkpoint, out))
        result[key] = item
    graphics_inputs(archives, result, sources)
    return result


def assets(source, rows, image, fonts):
    baseline = checked(RUNS, RASTERS)
    require(sha(baseline) == RASTERS_SHA, 'Changed reference raster set')
    known = json.loads(baseline.read_bytes())
    original = checked(RUNS, known['checkpoint'] + '/bin/kinno.exe').read_bytes()
    require(digest(original) == known['executable_sha256'], 'Changed raster reference binary')
    require(rows[RUST + 'build.rs'] == sha(checked(RUNS, known['checkpoint'] + '/build.rs')),
            'Regenerate and review raster baselines for the changed build script')
    direct = {}
    for rel in rows:
        if not rel.startswith('windows-rust/src/') or not rel.endswith('.rs'):
            continue
        file = checked(source, rel)
        text = file.read_text(encoding='utf8')
        includes = re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)', text)
        require(len(includes) == len(re.findall(r'include_(?:str|bytes)!', text)), 'Review dynamic include ' + rel)
        for name in includes:
            path = (file.parent / name).resolve().relative_to(source).as_posix()
            require(path in rows, f'Missing embedded asset {path}')
            data = checked(source, path).read_bytes()
            offset = image.find(data)
            require(data and offset >= 0, f'Unexpected embedded asset {path}')
            direct[path] = dict(sha256=digest(data), bytes=len(data), offset=offset, referenced_by=rel)
    require({Path(k).name for k in direct} == set(known['direct']) | {'bootstrap.js', 'waterline.frag'},
            'Review new direct inputs')
    require(fonts['family'] == 'Inter' and fonts['license'] == 'OFL-1.1', 'Changed typeface')
    for name, info in fonts['members'].items():
        require(rows[RUST + 'assets/fonts/' + Path(name).name] == info['sha256'], 'Changed Inter source')
    masters = {}
    for key, checksum in known['svg_inputs'].items():
        path = (RUST if key.startswith('assets/') else DRAW) + key
        require(rows.get(path) == checksum, f'Changed master {path}')
        stem = Path(key).stem
        label = {'kinno_symbol_vector': 'mark', 'kinno_wordmark_vector': 'word',
                 'trakt_tv_favicon': 'trakt', 'simkl_logo_glyph': 'simkl', 'mdblist_logo': 'mdblist'}.get(stem, stem)
        masters[label] = dict(source=path, sha256=checksum, rasters={})
    require(set(masters) == set(known['brands']) and len(masters) == 23, 'Changed brand mapping')
    require({v['source'] for v in masters.values()} == {k for k in rows if k.endswith('.svg')}, 'Unexpected SVG')
    require({k for k in rows if k.startswith(DRAW)} ==
            {k for k in direct if k.startswith(DRAW)} | {v['source'] for v in masters.values() if v['source'].startswith(DRAW)},
            'Unaccounted desktop art')
    networks = dict(re.findall(r'\((\d+), "([^"]+)"\)', checked(source, RUST + 'src/labels.rs').read_text(encoding='utf8')))
    for label, record in masters.items():
        if label.isdigit():
            record['service'] = networks[label]
        for scale in known['scales']:
            name = f'raster/brand_{label}_{scale}.png'
            old = known['matches'][name]
            start = old['offset']
            data = original[start:start + old['bytes']]
            require(digest(data) == old['sha256'] and data.startswith(b'\x89PNG\r\n\x1a\n'), 'Changed raster input')
            offset = image.find(data)
            require(offset >= 0, f'Missing generated raster {name}')
            record['rasters'][scale] = dict(bytes=len(data), offset=offset, sha256=digest(data))
    return dict(direct=direct, masters=masters, reference=RASTERS, reference_sha256=RASTERS_SHA)


def audit(package, output):
    require(re.fullmatch(r'release-[\w-]+', package) and re.fullmatch(r'release-license-[\w-]+', output),
            'Use an existing release-* package and a fresh release-license-* output')
    root = RUNS / package
    meta = json.loads(checked(root, 'manifest.json').read_bytes())
    require(re.fullmatch(r'[\w-]+', meta['checkpoint']), 'Invalid checkpoint name')
    checkpoint = RUNS / meta['checkpoint']
    source = RUNS / (meta['checkpoint'] + '-inputs')
    home = Path(os.environ['CARGO_HOME']).resolve()
    require(home.is_relative_to(RUNS) and home.relative_to(RUNS).parts[0].startswith('release-license-'),
            'Use a dedicated release-license-* Cargo cache with registry files only')
    rows = compare(source, checkpoint, meta)
    image, runtime, fonts = verify_zip(checked(root, 'Kinno-Windows-x64-preview.zip'), meta)
    resources = assets(source, rows, image, fonts)
    out = RUNS / output
    out.mkdir()
    all_packages = crates(checkpoint, meta, runtime, out)
    counts = {role: sum(p['role'] == role for p in all_packages.values()) for role in ('target', 'macro', 'build')}
    counts.update(source_inputs=len(rows), direct_inputs=len(resources['direct']), svg_masters=len(resources['masters']),
                  raster_matches=sum(len(m['rasters']) for m in resources['masters'].values()),
                  supplementary_texts=len(list((out / 'texts').glob('*.txt'))))
    write(out / 'assets.json', encoded(resources))
    write(out / 'SOURCE-NOTICES.md', Path(__file__).with_name('SOURCE-NOTICES.md').read_bytes())
    write(out / 'source-inventory.json', encoded(dict(package_sha256=meta['package_sha256'],
          checkpoint=meta['checkpoint'], executable_sha256=digest(image), cargo_target=TARGET,
          source_root=source.name, source_inputs=rows, crates=all_packages,
          source_manifest_sha256=sha(source / 'source-hashes.csv'), cargo_lock_sha256=sha(checkpoint / 'Cargo.lock'),
          target_notices_sha256=meta['files'][PREVIEW + '/licenses/crates.json']['sha256'])))
    holds = [
        'Review artwork permissions, including media, third-party marks and credited Waterline reference.',
        'Resolve ANGLE BSD cross-references in the archived build inputs and review generated binding attribution.',
        'Review libmpv binary, exact build configuration, linked codecs and corresponding source.',
        'Resolve VC redistributable permissions and compiler runtime notices for the actual toolchain.',
        'Assemble and independently verify a source delivery bundle and build instructions before distribution.',
    ]
    summary = dict(counts=counts, public_release=False, holds=holds, version=1, auditor_sha256=sha(Path(__file__)),
                   checksums={n: sha(out / n) for n in ('assets.json', 'source-inventory.json', 'SOURCE-NOTICES.md')})
    write(out / 'review.json', encoded(summary))
    print(json.dumps(summary, indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package')
    parser.add_argument('output')
    options = parser.parse_args()
    audit(options.package, options.output)
