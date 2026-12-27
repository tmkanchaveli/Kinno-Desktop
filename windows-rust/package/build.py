"""Create a private, deterministic x64 preview ZIP from a verified checkpoint."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tomllib
import zipfile

HERE = Path(__file__).resolve().parent
DESKTOP = HERE.parents[1]
RUNS = DESKTOP.parents[1] / 'verification/kinno-2.0/windows/runs'
MPV = '07c68bb211f23a218ded0a36eb12207dc3aeb44e5318ffca6ce9dcc7c3173906'
CRT = 'd5e4d9a3e835fa679450145d6a7d94e36573a509317111904d9b3712c30d9066'
INTER_ARCHIVE = '9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e'
INTER_MEMBERS = {
    'LICENSE.txt': '262481e844521b326f5ecd053e59b98c8b2da78c8ee1bdbb6e8174305e54935a',
    'extras/ttf/Inter-Regular.ttf': '40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82',
    'extras/ttf/Inter-SemiBold.ttf': '78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3',
    'extras/ttf/Inter-Bold.ttf': '288316099b1e0a47a4716d159098005eef7c0066921f34e3200393dbdb01947f',
}
INTER_FILES = {'licenses/Inter-OFL-1.1.txt', 'licenses/fonts.json'}
BASE_FILES = {'START HERE.txt', 'NOTICE.md', 'licenses/Kinno-GPL-3.0.txt', 'licenses/pending.json',
              'licenses/crates.json', 'licenses/mpv.json', 'licenses/mpv-Copyright.txt',
              'licenses/mpv-LICENSE.GPL.txt', 'licenses/mpv-LICENSE.LGPL.txt'}
REDIST = DESKTOP.parents[1] / '.tools/vs-buildtools/VC/Redist/MSVC/14.44.35112/x64/Microsoft.VC143.CRT'
BIN = ('kinno.exe', 'libmpv-2.dll')
TARGET = 'x86_64-pc-windows-msvc'
PREVIEW = 'Kinno Preview'
MPV_REVISION = 'f6c116491a82314332f8ded74fc92b2b5cdf7e25'
JS_REVISION = '65683b3eb73a1818287357ddf2c3fddd23d281d4'
JS_BOOTSTRAP = 'src/integrations/plugins/runtime/engine/bootstrap.js'
# Each digest pins both the source and the nested licensing review. Enabling
# futures, the loader or another target requires a fresh dependency review.
JS_WORKSPACE = {
    'rquickjs': ('', ['default', 'std'], '7a4dcc7db1e888829a16605ecec1c3a9a77aced8f768f2edd8206aabfeeef5eb'),
    'rquickjs-core': ('core', ['std'], '4e1d41096cc0f517c0549e590c4aeca7ddde905b5e8db4a30b184210378f5bc5'),
    'rquickjs-sys': ('sys', [], 'a0204d8d85764c3e52c58764a91cfcd962d4f3eeb7cba6f37f570e86d4c3a940'),
}
FONT_NOTICES = {
    'Hack-Regular.ttf': 'Hack-Regular.txt',
    'emoji-icon-font.ttf': 'emoji-icon-font-mit-license.txt',
    'NotoEmoji-Regular.ttf': 'OFL.txt',
    'Ubuntu-Light.ttf': 'UFL.txt',
}
WINDOWS_DLLS = frozenset("""
advapi32 avicap32 avrt bcrypt bcryptprimitives cfgmgr32 comctl32 comdlg32 crypt32 d2d1 dwmapi dwrite
gdi32 imm32 iphlpapi kernel32 ntdll ole32 oleaut32 opengl32 setupapi shcore shell32 shlwapi
uiautomationcore user32 uxtheme version winhttp winmm ws2_32
""".split())


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sha(path):
    with path.open('rb') as fp:
        return hashlib.file_digest(fp, 'sha256').hexdigest()


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open('xb') as fp:
        fp.write(data)


def encoded(value):
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2) + '\n').encode()


def imports(path):
    """Read PE32+ DLL dependencies and delayed imports without loading any code."""
    image = path.read_bytes()

    def at(fmt, offset):
        return struct.unpack_from('<' + fmt, image, offset)

    pe, = at('I', 60)
    require(image[:2] == b'MZ' and image[pe:pe + 4] == b'PE\0\0', 'Expected a PE image')
    machine, count, size, flags = at('HH12xHH', pe + 4)
    opt = pe + 24
    require(machine == 0x8664 and at('H', opt) == (523,), 'Expected AMD64 PE32+')
    require(bool(flags & 0x2000) == (path.suffix.lower() == '.dll'), 'Wrong binary kind')
    require(size >= 224 and at('I', opt + 108)[0] >= 14, 'Missing data directories')
    if path.suffix.lower() == '.exe':
        require(at('H', opt + 68) == (2,), 'Expected a Windows GUI executable')
    sections = [at('III', opt + size + i * 40 + 12) for i in range(count)]

    def offset(rva):
        for start, length, raw in sections:
            if start <= rva < start + length:
                return raw + rva - start
        raise ValueError('Invalid PE section address')

    result = {}
    for kind, index, stride in [('imports', 1, 20), ('delay', 13, 32)]:
        rva, limit = at('II', opt + 112 + index * 8)
        names = set()
        if rva:
            require(stride <= limit <= len(image), 'Invalid import directory size')
            for pos in range(0, limit, stride):
                entry = offset(rva + pos)
                if image[entry:entry + stride] == bytes(stride):
                    break
                name, = at('I', entry + (12 if index == 1 else 4))
                raw = offset(name)
                dll = image[raw:image.index(0, raw, raw + 256)].decode('ascii').lower()
                require(re.fullmatch(r'[a-z0-9_.-]+\.dll', dll), 'Invalid DLL name')
                require(dll[:-4] in WINDOWS_DLLS or dll.startswith('api-ms-win-')
                        or (dll == 'vcruntime140.dll' and path.name == 'kinno.exe' and index == 1)
                        or (dll == 'vsscript.dll' and path.name == 'libmpv-2.dll' and index == 13),
                        'Unexpected runtime import ' + dll)
                names.add(dll)
            else:
                raise ValueError('Unterminated import table')
        result[kind] = sorted(names)
    require(result['imports'], 'No PE dependencies recorded')
    return result


def verify(checkpoint):
    require(checkpoint.is_dir() and checkpoint.parent == RUNS, 'Expected a Windows run directory')
    with (checkpoint / 'inputs.csv').open(encoding='utf-8-sig', newline='') as fp:
        rows = list(csv.DictReader(fp))
    records = {}
    for row in rows:
        relative = row['file'].replace('\\', '/')
        file = checkpoint / relative
        require(file.resolve().is_relative_to(checkpoint) and file.is_file(), 'Invalid checkpoint file')
        require(relative not in records, 'Duplicate checkpoint entry')
        require(file.stat().st_size == int(row['bytes']) and sha(file) == row['sha256'].lower(),
                f'Changed input {relative}')
        records[relative] = row['sha256'].lower()
    for name in ['Cargo.toml', 'Cargo.lock', 'src/main.rs', 'build.rs', *('bin/' + n for n in BIN)]:
        require(name in records, f'Missing {name}')
    require(records['bin/libmpv-2.dll'] == MPV, 'Unexpected libmpv build')
    return records


def upstream(destination, packages, mac_runtime=None):
    """Attach exact-revision workspace texts when crates exclude their root notices."""
    root = HERE / 'licenses'
    entries = json.loads((root / 'index.json').read_text(encoding='utf-8'))
    if mac_runtime is not None:
        # Same AccessKit revision, with the native accessibility adapter.
        for entry in entries:
            if 'accesskit_windows' in entry['crates']:
                entry['crates'].append('accesskit_macos')
        entries.extend(json.loads((root / 'macos.json').read_text(encoding='utf-8')))
    mpv = {}
    for entry in entries:
        repo, rev = entry['repository'], entry['revision']
        require(re.fullmatch('[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+', repo)
                and re.fullmatch('[0-9a-f]{40}', rev), 'Invalid notice origin')
        engine = repo == 'mpv-player/mpv'
        if engine:
            require(rev == MPV_REVISION and not entry['crates'], 'Unexpected mpv source')
        matching = [p for p in packages if p['name'] in entry['crates'] and p['git_revision'] == rev]
        if not engine and not matching:
            continue
        texts = {}
        for leaf, record in entry['texts'].items():
            require(re.fullmatch(r'[a-zA-Z0-9.-]+', leaf)
                    and re.fullmatch(r'[a-zA-Z0-9.-]+\.txt', record['local']), 'Invalid text name')
            source = root / record['local']
            require(source.resolve().parent == root, 'External notice path')
            content = source.read_bytes()
            ident = digest(content)
            require(ident == record['sha256'], 'Changed notice ' + source.name)
            url = f'https://raw.githubusercontent.com/{repo}/{rev}/{leaf}'
            if engine:
                name = 'mpv-' + leaf + '.txt'
                write(destination / name, content)
                mpv[name] = dict(source=url, sha256=ident)
            else:
                file = destination / 'texts' / (ident + '.txt')
                if not file.exists():
                    write(file, content)
                require(sha(file) == ident, 'Changed notice output')
                texts[url] = ident
        for pkg in matching:
            require(texts and 'upstream_texts' not in pkg, 'Ambiguous notice source')
            pkg['upstream_texts'] = texts
    require(set(mpv) == {'mpv-Copyright.txt', 'mpv-LICENSE.GPL.txt', 'mpv-LICENSE.LGPL.txt'},
            'Incomplete mpv notices')
    if mac_runtime is None:
        record = dict(binary_sha256=MPV, revision=MPV_REVISION, texts=mpv)
    else:
        # A reference notice revision cannot identify a locally supplied Mac build.
        record = dict(runtime=mac_runtime, notice_revision=MPV_REVISION, texts=mpv,
                      source_review_pending=True)
    write(destination / 'mpv.json', encoded(record))
    for pkg in packages:
        if not pkg['texts'] or pkg['name'] == 'epaint_default_fonts':
            require(pkg.get('upstream_texts'), 'Missing upstream notice ' + pkg['name'])


def javascript_sources(tar, item, destination, target=TARGET):
    """Check the reviewed wrapper release and preserve notices embedded in C sources."""
    name = item['name']
    subdir, features, checksum = JS_WORKSPACE[name]
    require(item['version'] == '0.15.0' and item['license'] == 'MIT' and item['features'] == features
            and item['archive_sha256'] == checksum, 'Unreviewed JavaScript dependency ' + name)
    prefix = name + '-0.15.0/'

    def read(member):
        return tar.extractfile(prefix + member).read()

    vcs = json.loads(read('.cargo_vcs_info.json'))
    package = tomllib.loads(read('Cargo.toml').decode())['package']
    require(vcs == {'git': {'sha1': JS_REVISION}, 'path_in_vcs': subdir}
            and package['repository'] == 'https://github.com/DelSkayn/rquickjs.git',
            'Changed JavaScript workspace ' + name)
    if name != 'rquickjs-sys':
        return
    sources = {}
    notices = {}
    script = read('build.rs')
    # The reviewed native build copies exactly these two arrays to OUT_DIR.
    for kind, count in (('source', 4), ('header', 14)):
        body = script.split(b'let ' + kind.encode() + b'_files = [', 1)[1].split(b'];', 1)[0]
        files = re.findall(r'"([\w.-]+\.[ch])"', body.decode())
        require(len(set(files)) == count, 'Unexpected QuickJS build inputs')
        for leaf in files:
            member = 'quickjs/' + leaf
            data = read(member)
            sources[prefix + member] = digest(data)
            if leaf.startswith('builtin-'):
                continue
            blocks = [block for block in re.findall(rb'/\*.*?\*/', data, re.S) if b'Copyright' in block]
            require(len(blocks) == 1 and b'Permission is hereby granted' in blocks[0],
                    'Missing embedded notice ' + member)
            content = blocks[0] + b'\n'
            ident = digest(content)
            notices[prefix + member] = ident
            path = destination / 'texts' / (ident + '.txt')
            if not path.exists():
                write(path, content)
            require(sha(path) == ident, 'Changed embedded notice output')
    binding = 'src/bindings/' + target + '.rs'
    sources[prefix + binding] = digest(read(binding))
    sources[prefix + 'build.rs'] = digest(script)
    sources[prefix + 'quickjs.bind.h'] = digest(read('quickjs.bind.h'))
    license_file = prefix + 'quickjs/LICENSE'
    wasi = prefix + 'vendor/wasi-libc/NOTICE.md'
    require(set(item['texts']) == {license_file, wasi} and len(notices) == 15,
            'Review nested JavaScript notices')
    item['source_notices'] = notices
    item['engine'] = dict(name='QuickJS-NG', version='0.18.0', linkage='static',
                          target=target, license='MIT', notice=license_file, sources=sources,
                          unicode_license='Unicode-3.0', unicode_notice=prefix + 'quickjs/libunicode-table.h',
                          archive_only_notices={wasi: 'wasm32-unknown-unknown only'})


def javascript_workspace(packages):
    """Attach the root Rust license to the two siblings that omit it."""
    wrappers = [p for p in packages if p['name'] in JS_WORKSPACE]
    if not wrappers:
        return
    require(len(wrappers) == 3 and {p['name'] for p in wrappers} == JS_WORKSPACE.keys()
            and all(p['git_revision'] == JS_REVISION for p in wrappers),
            'Incomplete or mixed JavaScript workspace')
    root = next(p for p in wrappers if p['name'] == 'rquickjs')
    member = 'rquickjs-0.15.0/LICENSE'
    require(member in root['texts'], 'Missing JavaScript workspace license')
    url = f'https://raw.githubusercontent.com/DelSkayn/rquickjs/{JS_REVISION}/LICENSE'
    for pkg in wrappers:
        if pkg is not root:
            pkg['upstream_texts'] = {url: root['texts'][member]}
            pkg['workspace_notice'] = dict(source_member=member, archive_sha256=root['archive_sha256'])


def javascript_binary(checkpoint, records, executable):
    """Reject stale binaries paired with a JavaScript-enabled dependency lock."""
    declared = tomllib.loads((checkpoint / 'Cargo.toml').read_text(encoding='utf-8'))['dependencies']
    image = executable.read_bytes()
    engine = b'QuickJS-ng memory usage' in image
    require(engine == ('rquickjs' in declared), 'JavaScript runtime and manifest disagree')
    if engine:
        require(JS_BOOTSTRAP in records, 'Missing JavaScript bootstrap input')
        source = (checkpoint / JS_BOOTSTRAP).read_bytes()
        require(source and digest(source) == records[JS_BOOTSTRAP] and source in image
                and b'\x000.18.0\x00' in image, 'Review embedded JavaScript engine or bootstrap')


def notices(checkpoint, destination, *, target=TARGET, mac_runtime=None):
    """Use only locked production packages for this target. Exclude proc macros and build tooling."""
    require((target == TARGET and mac_runtime is None) or
            (target in {'aarch64-apple-darwin', 'x86_64-apple-darwin'} and mac_runtime),
            'Missing or mismatched native notice inventory')
    command = ['cargo', 'tree', '--manifest-path', str(checkpoint / 'Cargo.toml'), '--offline',
               '--locked', '--target', target, '--edges', 'normal,no-proc-macro',
               '--prefix', 'none', '--no-dedupe', '--format', '{p}|{l}|{f}']
    rows = sorted(set(subprocess.check_output(command, encoding='utf-8').splitlines()))
    registry = Path(os.environ['CARGO_HOME']) / 'registry/cache'
    lock = tomllib.loads((checkpoint / 'Cargo.lock').read_text(encoding='utf-8'))
    checksums = {(p['name'], p['version']): p.get('checksum') for p in lock['package']}
    packages = []
    for row in rows:
        if row.startswith('kinno-windows v'):
            continue
        match = re.fullmatch(r'([\w-]+) v([\w.+-]+)\|([^|]+)\|([^|]*)', row)
        require(match, 'Unrecognized Cargo registry package or missing license')
        name, version, license_id, features = match.groups()
        key = f'{name}-{version}'
        checksum = checksums[name, version]
        archive = next((p for p in registry.glob('*/' + key + '.crate') if sha(p) == checksum), None)
        require(archive, 'Missing verified archive ' + key)
        licenses = {}
        fonts = {}
        revision = None
        with tarfile.open(archive, 'r:gz') as tar:
            for member in tar:
                leaf = Path(member.name).name
                if member.name == key + '/.cargo_vcs_info.json' and member.isfile():
                    revision = json.load(tar.extractfile(member)).get('git', {}).get('sha1')
                    continue
                if not member.isfile():
                    continue
                font_file = name == 'epaint_default_fonts' and member.name.startswith(key + '/fonts/')
                if font_file and leaf.lower().endswith(('.ttf', '.otf', '.ttc')):
                    require(leaf in FONT_NOTICES, 'Unreviewed embedded font ' + leaf)
                    fonts[leaf] = dict(sha256=digest(tar.extractfile(member).read()),
                                       notice=key + '/fonts/' + FONT_NOTICES[leaf])
                if not (font_file and leaf in FONT_NOTICES.values()) and not re.match(
                        r'^(licen[cs]e|unlicense|copying|notice|copyright|ofl|ufl)([._-]|$)', leaf, re.I):
                    continue
                if Path(leaf).suffix.lower() in {'.rs', '.cpp', '.h', '.py', '.toml', '.json'}:
                    continue
                require(0 < member.size < 2_000_000, 'Inspect license file size ' + key)
                content = tar.extractfile(member).read()
                require(b'\0' not in content, 'Inspect binary license file ' + key)
                ident = digest(content)
                licenses[member.name] = ident
                file = destination / 'texts' / (ident + '.txt')
                if not file.exists():
                    write(file, content)
            item = dict(name=name, version=version, license=license_id, features=sorted(filter(None, features.split(','))),
                        archive_sha256=checksum, git_revision=revision, texts=licenses)
            if name in JS_WORKSPACE:
                javascript_sources(tar, item, destination, target)
        if name == 'epaint_default_fonts':
            require(set(fonts) == set(FONT_NOTICES)
                    and all(f['notice'] in licenses for f in fonts.values()), 'Incomplete font notices')
            item['fonts'] = fonts
        packages.append(item)
    require(packages, 'No package notices found')
    declared = tomllib.loads((checkpoint / 'Cargo.toml').read_text(encoding='utf-8'))['dependencies']
    require(('rquickjs' in declared) == any(p['name'] in JS_WORKSPACE for p in packages)
            and declared.get('rquickjs', '=0.15.0') == '=0.15.0', 'Unexpected JavaScript runtime graph or pin')
    javascript_workspace(packages)
    upstream(destination, packages, mac_runtime)
    write(destination / 'crates.json', encoded(packages))
    return [p['name'] for p in packages if not p['texts']], len(packages)


def application_fonts(checkpoint, records, executable):
    """Match unmodified Inter release members to the exact frozen inputs and native image."""
    directory = checkpoint / 'assets/fonts'
    if not directory.exists():
        require('package/NOTICE.md' in records and b'JetBrains Sans' in (checkpoint / 'package/NOTICE.md').read_bytes()
                and 'jetbrains_sans_' in (checkpoint / 'src/theme.rs').read_text(encoding='utf-8'),
                'Missing application font inputs')
        return None
    expected = {Path(k).name for k in INTER_MEMBERS}
    require({p.name for p in directory.iterdir()} == expected, 'Unexpected application font inventory')
    image = executable.read_bytes()
    require(b'JetBrains Sans' not in image and 'JetBrains Sans'.encode('utf-16-be') not in image,
            'Review mixed application fonts')
    members = {}
    for member, checksum in INTER_MEMBERS.items():
        path = directory / Path(member).name
        rel = path.relative_to(checkpoint).as_posix()
        require(path.resolve() == path and records.get(rel) == checksum and sha(path) == checksum,
                'Unverified Inter file ' + rel)
        members[member] = dict(sha256=checksum, bytes=path.stat().st_size)
        if path.suffix == '.ttf':
            require(path.read_bytes() in image, 'Missing embedded face ' + path.name)
    return dict(family='Inter', release='v4.1', license='OFL-1.1', modified=False,
                copyright='Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)',
                license_file='Inter-OFL-1.1.txt', asset_id=206862670, archive_sha256=INTER_ARCHIVE,
                archive_url='https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip', members=members)


def archive(folder, output, allowed):
    # Only descend into the approved notice directories. In particular never
    # inspect, read or package an adjacent data tree even if the EXE was run.
    paths = []
    def visit(root):
        require(root.resolve() == root and root.is_dir(), 'Redirected package folder')
        for item in root.iterdir():
            key = item.relative_to(folder).as_posix()
            if key in ('licenses', 'licenses/texts'):
                visit(item)
            else:
                require(key in allowed and item.resolve() == item and item.is_file()
                        and item.stat().st_nlink == 1, 'Unapproved or linked staging entry')
                paths.append(item)
    visit(folder)
    require({p.relative_to(folder).as_posix() for p in paths} == allowed, 'Missing staging entry')
    records = {}
    with zipfile.ZipFile(output, 'x') as z:
        for file in sorted(paths):
            name = file.relative_to(folder.parent).as_posix()
            content = file.read_bytes()
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.create_system = 0
            info.external_attr = 0x20
            z.writestr(info, content, compress_type=zipfile.ZIP_DEFLATED, compresslevel=6)
            records[name] = dict(bytes=len(content), sha256=digest(content))
    with zipfile.ZipFile(output) as z:
        require(z.namelist() == list(records), 'Unexpected ZIP membership')
        for name, record in records.items():
            require(digest(z.read(name)) == record['sha256'], 'ZIP verification failed ' + name)
    return records


def build(checkpoint, out):
    checkpoint, out = checkpoint.resolve(), out.resolve()
    require(out.parent == RUNS and re.fullmatch(r'release-[\w-]+', out.name), 'Use runs/release-<new-name>')
    require(not out.exists(), 'Output already exists')
    records = verify(checkpoint)
    javascript_binary(checkpoint, records, checkpoint / 'bin/kinno.exe')
    fonts = application_fonts(checkpoint, records, checkpoint / 'bin/kinno.exe')
    out.mkdir()
    folder = out / PREVIEW
    folder.mkdir()
    pe = {}
    for name in BIN:
        file = folder / name
        shutil.copyfile(checkpoint / 'bin' / name, file)
        require(sha(file) == records['bin/' + name], 'Binary changed during copy')
        pe[name] = imports(file)
    if 'vcruntime140.dll' in pe['kinno.exe']['imports']:
        file = folder / 'vcruntime140.dll'
        shutil.copyfile(REDIST / file.name, file)
        require(sha(file) == CRT, 'Unexpected Visual C++ runtime')
        pe[file.name] = imports(file)
    notice = HERE / 'NOTICE.md' if fonts else checkpoint / 'package/NOTICE.md'
    if fonts:
        write(folder / 'licenses/Inter-OFL-1.1.txt', (checkpoint / 'assets/fonts/LICENSE.txt').read_bytes())
        write(folder / 'licenses/fonts.json', encoded(fonts))
    for source, dest in [(DESKTOP / 'LICENSE', 'licenses/Kinno-GPL-3.0.txt'),
                         (notice, 'NOTICE.md'), (HERE / 'PREVIEW.txt', 'START HERE.txt')]:
        write(folder / dest, source.read_bytes())
    supplemented, total = notices(checkpoint, folder / 'licenses')
    require(verify(checkpoint) == records, 'Checkpoint changed during audit')
    write(folder / 'licenses/pending.json', encoded(dict(no_archive_text_with_upstream=supplemented,
          other_reviews=([] if fonts else ['JetBrains Sans']) +
                        ['service marks and artwork', 'libmpv build and linked codecs',
                         'review combined notice and copyright obligations',
                         'Microsoft VC++ redistributable', 'Rust runtime', 'source delivery and attribution'])))
    zip_path = out / 'Kinno-Windows-x64-preview.zip'
    crates = json.loads((folder / 'licenses/crates.json').read_bytes())
    texts = {'licenses/texts/' + ident + '.txt' for entry in crates
             for key in ('texts', 'upstream_texts', 'source_notices') for ident in entry.get(key, {}).values()}
    allowed = BASE_FILES | set(pe) | texts | (INTER_FILES if fonts else set())
    items = archive(folder, zip_path, allowed)
    summary = dict(package_sha256=sha(zip_path), zip_bytes=zip_path.stat().st_size,
                   application_font='Inter v4.1' if fonts else 'JetBrains Sans',
                   extracted_bytes=sum(r['bytes'] for r in items.values()), crate_count=total,
                   no_archive_text_with_upstream=supplemented, missing_notice_text=[], public_release=False)
    write(out / 'manifest.json', encoded(dict(**summary, files=items, pe=pe, target=TARGET,
          checkpoint=checkpoint.name, inputs_sha256=sha(checkpoint / 'inputs.csv'),
          binary_inputs={k: v for k, v in records.items() if k in ('Cargo.lock', 'Cargo.toml', 'build.rs')},
          builder_sha256=sha(Path(__file__)), notice_index_sha256=sha(HERE / 'licenses/index.json'),
          python=sys.version, cargo_tree_tool=subprocess.check_output(
              ['cargo', '--version'], encoding='utf-8').strip())))
    print(encoded(summary).decode())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--checkpoint', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    build(args.checkpoint, args.out)
