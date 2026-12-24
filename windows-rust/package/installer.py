"""Author a deliberately noninstallable Windows database fixture from a frozen Kinno ZIP.

The production sequence is data in KinnoPlan. There is no live packaging mode.
"""
import argparse
from hashlib import sha256
import json
from pathlib import PurePosixPath
import re
from uuid import UUID, uuid4, uuid5
from zipfile import ZipFile

from build import (CRT, DESKTOP, HERE, INTER_FILES, INTER_MEMBERS, MPV, PREVIEW, RUNS, TARGET,
                   application_fonts, encoded, imports, require, sha, verify, write)
import msi_fixture as msi


FAMILY = '{CCA6EC60-5CBA-407F-B773-25973A88F165}'
PRIOR = '1.1.54'
HISTORY = {
    '1.1.53': ('{69281076-F4D8-3DC5-ABF5-E574F6EBE9CD}',
               '53e34771f0ce2de45f59edbb9e4b55d3ee3ce22e265e4b56835943086f5b30b7'),
    PRIOR: ('{CEB05B1F-8C29-304D-9124-4FCA0ED56608}',
            '83e21c8beb0be6f9483c71c77f348e4a3d55c7fb2d63df1ff3c54c2d930d7206'),
}
RECOVERY_FILES = {'1.1.53': 'Kinno-Windows-x64-0.1.53-kinno.30.msi',
                  PRIOR: 'Kinno-Windows-x64-0.1.54-kinno.31.msi'}
# IDs in the MSI fixture never identify the installed app, even if its file is copied elsewhere.
FIXTURE_FAMILY = '{38826947-EDCB-4DF6-805C-16EAEBC56AD6}'
GATES = ('ApprovedNumericVersion', 'FunctionalParity', 'VisualAndAccessibilityApproval',
         'RuntimeDataOutsideInstallTree', 'AuthorizedSigningAndDistribution', 'ProvenanceAndNotices',
         'ProcessAndProtocolInventory', 'RollbackBackupVerified', 'CleanHostRehearsal',
         'FailureRecoveryRehearsal', 'ExplicitReplacementApproval')
# The ZIP startup handout is preview-specific. NOTICE.md links the pending
# license inventory, so keep that inventory with the other package notices.
EXCLUDED = {'START HERE.txt'}
BINARIES = {'kinno.exe', 'libmpv-2.dll', 'vcruntime140.dll'}
REQUIRED = BINARIES | EXCLUDED | {'NOTICE.md', 'licenses/Kinno-GPL-3.0.txt', 'licenses/crates.json',
                                'licenses/pending.json',
                                'licenses/mpv.json', 'licenses/mpv-Copyright.txt',
                                'licenses/mpv-LICENSE.GPL.txt', 'licenses/mpv-LICENSE.LGPL.txt'}
# This projected sequence is not imported into any operational sequence table.
PLAN = [('FindRelatedProducts', '', 25), ('LaunchConditions', '', 100), ('CostInitialize', '', 800),
        ('FileCost', '', 900), ('CostFinalize', '', 1000), ('InstallValidate', '', 1400),
        ('InstallInitialize', '', 1500), ('RemoveExistingProducts', 'KINNO_PRIOR AND NOT Installed', 1501),
        ('ProcessComponents', '', 1600), ('UnpublishFeatures', '', 1800), ('RemoveShortcuts', '', 3200),
        ('RemoveFiles', '', 3500), ('InstallFiles', '', 4000), ('CreateShortcuts', '', 4500),
        ('RegisterUser', '', 6000), ('RegisterProduct', '', 6100), ('PublishFeatures', '', 6300),
        ('PublishProduct', '', 6400), ('InstallFinalize', '', 6600)]
RETURNS = {'anilist': 'nuviofork://auth/anilist', 'trakt': 'nuvio://auth/trakt',
           'simkl': 'nuvio://auth/simkl'}
RULES = {
    'scope': 'machine-x64', 'root': 'ProgramFiles64Folder/Kinno',
    'product': 'Kinno', 'manufacturer': 'Kinno contributors', 'upgrade_code': FAMILY,
    'eligible_prior_product': HISTORY[PRIOR][0], 'eligible_prior_version': PRIOR,
    'default_shortcuts': ['ProgramMenuFolder/Kinno/Kinno', 'DesktopFolder/Kinno'],
    'callback': RETURNS['anilist'], 'callbacks': RETURNS,
    'accepted_input_schemes': ['nuviofork', 'nuvio', 'stremio'],
    'stremio_owner': 'never-claim', 'unknown_or_orphaned_file_target': 'block',
    'repair': 'verified owned files only, preserve shortcut choices',
    'uninstall': 'verify inventory, block orphaned handlers, retain external data',
    'existing_callback_target_required_if_present': '"[INSTALLDIR]Kinno.exe" "%1"',
    'registry_or_association_writes': False, 'upstream_updater': False,
    'unknown_or_other_protocol_owner': 'block', 'preserve_absent_handler': True,
    'process_policy': 'block-active-or-unknown', 'force_close': False, 'automatic_restart': False,
    'user_data_in_install_tree': False, 'write_legacy_data': False, 'recursive_cleanup': False,
    'rollback': 'transaction plus independently verified original MSI and separate same-user backup',
}


def version(value):
    require(isinstance(value, str) and re.fullmatch(r'(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}',
                                                   value), 'Expected canonical major.minor.build')
    parts = tuple(map(int, value.split('.')))
    require(all(x <= bound for x, bound in zip(parts, (255, 255, 65535))), 'MSI version out of bounds')
    return parts


def test_version(value):
    require(version(value) > version(PRIOR), 'Test version must exceed the preserved product')


def process_check(inventory):
    require(inventory.get('process_inventory_complete') is True, 'Unknown process inventory')
    require(inventory.get('writers_stopped') is True and inventory.get('active_processes') == [],
            'Close the app and all related writers first')
    require(inventory.get('owner_lock_free') is True, 'A data owner is active or unresolved')


def shortcut_properties(observed):
    """A disabled MSI condition requires the property to be absent, including on repair."""
    require(isinstance(observed, dict) and set(observed) == {'STARTMENU', 'DESKTOP'},
            'Incomplete shortcut ownership inventory')
    result = {}
    for which in ('STARTMENU', 'DESKTOP'):
        owner = observed.get(which)
        require(owner in ('absent', 'verified-Kinno'), 'Shortcut ownership requires review')
        if owner == 'verified-Kinno':
            result['JP_INSTALL_' + which + '_SHORTCUT'] = '1'
    return result


def check_owners(host, operation):
    """Check each supplied fact without acquiring or changing any handler."""
    require(operation in ('clean', 'upgrade', 'repair', 'uninstall'), 'Unknown lifecycle action')
    require('protocol_owner' not in host and 'callback_target' not in host,
            'One aggregate callback flag cannot establish ownership for both schemes')
    owners = host.get('protocols')
    require(isinstance(owners, dict) and set(owners) == set(RULES['accepted_input_schemes']),
            'Incomplete protocol inventory')
    for scheme in ('nuviofork', 'nuvio'):
        if owners[scheme] == {'owner': 'absent'}:
            continue
        require(operation in ('upgrade', 'repair') and owners[scheme] == {
            'owner': 'unchanged-verified-Kinno', 'target': RULES['existing_callback_target_required_if_present']},
            'Conflicting, redirected or orphaned callback handler')
    require(owners['stremio'] in ('absent', 'verified-independent'),
            'Do not claim an invitation scheme or orphan a handler')
    require(host.get('file_associations') in ('absent', 'verified-independent'),
            'Unknown file associations or affected targets require review')
    selected = shortcut_properties(host.get('shortcut_owners'))
    require(operation != 'clean' or not selected, 'Orphaned shortcut requires review')
    return selected


def preconditions(host):
    process_check(host)
    required = {'machine_x64': True, 'scope_verified': True, 'rollback_enabled': True, 'verified_backup': True,
                'foreign_files': False, 'data_in_install_tree': False, 'protected_store_readable': True,
                'source_outside_install_tree': True, 'disk_space_verified': True, 'pending_reboot': False}
    for field, expected in required.items():
        require(host.get(field) is expected, 'Unverified host condition ' + field)


def host_check(host):
    """Evaluate a supplied synthetic inventory. A pass can only authorize the simulation."""
    preconditions(host)
    products = host.get('related_products')
    if products == []:
        check_owners(host, 'clean')
        return 'clean'
    check_owners(host, 'upgrade')
    require(products == [dict(product_code=HISTORY[PRIOR][0], version=PRIOR, upgrade_code=FAMILY,
                              all_users=True, original_msi_sha256=HISTORY[PRIOR][1])] and products[0]['all_users'] is True,
            'Unsupported, ambiguous or unverified predecessor')
    return 'upgrade'


def maintenance(host, operation, expected):
    """Bind a simulated maintenance request to one exact, already verified receipt."""
    require(operation in ('repair', 'uninstall'), 'Unknown maintenance request')
    preconditions(host)
    require(isinstance(expected, dict) and set(expected) == {
                'product_code', 'upgrade_code', 'version', 'root', 'all_users', 'source_sha256'}
            and all(isinstance(expected[field], str) for field in expected if field != 'all_users')
            and host.get('related_products') == [expected] and host['related_products'][0]['all_users'] is True
            and expected.get('upgrade_code') == FAMILY
            and expected.get('all_users') is True and expected.get('root') == RULES['root']
            and expected.get('product_code') not in {FAMILY, FIXTURE_FAMILY, *(v[0] for v in HISTORY.values())}
            and guid(UUID(expected['product_code'])) == expected['product_code']
            and re.fullmatch('[a-f0-9]{64}', expected['source_sha256']),
            'Missing or mismatched ownership receipt')
    test_version(expected['version'])
    return check_owners(host, operation)


def related(rows, installed):
    """Classify the range projection using the SDK's inclusive-boundary bits."""
    value = version(installed)
    matches = []
    for family, lower, upper, attributes, action in rows:
        mask = int(attributes)
        require(family == FAMILY and mask & ~(2 | 256 | 512) == 0, 'Unexpected upgrade behavior')
        if lower and (value < version(lower) or (value == version(lower) and not mask & 256)):
            continue
        if upper and (value > version(upper) or (value == version(upper) and not mask & 512)):
            continue
        matches.append((action, bool(mask & 2)))
    require(len(matches) == 1, 'Ambiguous upgrade range')
    return matches[0]


def directory(name, *, new=False):
    require(re.fullmatch(r'release-[A-Za-z0-9_-]+', name), 'Expected release-<name>')
    path = RUNS / name
    require(path.resolve() == path and path.parent == RUNS, 'Redirected evidence path')
    require(not path.exists() if new else path.is_dir(), 'Missing input or reused output')
    return path


def reference(report, manifest, package):
    reference = report['preview']
    require(reference['package'] == package and reference['checkpoint'] == manifest['checkpoint']
            and reference['sha256'] == manifest['package_sha256']
            and reference['index_sha256'] == manifest['inputs_sha256']
            and reference['media_dispatch_in_source'] is True, 'Wrong preflight snapshot')
    require(report['updater_disabled_in_control'] is True and report['original_callback_observed'] is False
            and report['installer_or_registry_changes'] is False, 'Unknown updater or callback baseline')
    require(len(report['previous_installers']) == 2, 'Expected both preserved MSI records')
    for release, item in zip(HISTORY, report['previous_installers']):
        prop = item['product']
        require((prop['ProductCode'], item['sha256']) == HISTORY[release] and prop['ProductVersion'] == release
                and prop['UpgradeCode'] == FAMILY and prop['ALLUSERS'] == '1' and prop['ProductName'] == 'Kinno',
                'Historical identity drift')
        require(not item['protocol_rows'] and not any(item['association_tables'].values()),
                'Reconcile existing protocol and file owners')
        require(len(item['shortcuts']) == 2 and item['removal_before_initialization']
                and item['removal_storage'][0]['Value'] == '[INSTALLDIR]', 'Changed removal/shortcut contract')


def members(manifest):
    require(manifest['target'] == TARGET and manifest['public_release'] is False, 'Expected private x64 ZIP')
    require(set(manifest['pe']) == BINARIES, 'Unexpected executable set')
    family = manifest.get('application_font', 'JetBrains Sans')
    require(family in {'Inter v4.1', 'JetBrains Sans'}, 'Unreviewed application font')
    required = REQUIRED | (INTER_FILES if family == 'Inter v4.1' else set())
    names = {}
    for member, record in manifest['files'].items():
        require(member.startswith(PREVIEW + '/'), 'Wrong archive root')
        name = member[len(PREVIEW) + 1:]
        require(name in required or re.fullmatch(r'licenses/texts/[a-f0-9]{64}\.txt', name),
                'Unexpected payload member')
        require(name not in names and 0 < record['bytes'] <= 150_000_000
                and re.fullmatch(r'[0-9a-f]{64}', record['sha256']), 'Invalid inventory')
        if name.startswith('licenses/texts/'):
            require(PurePosixPath(name).stem == record['sha256'], 'License digest mismatch')
        names[name] = record
    require(required <= names.keys() and len(names) > len(required), 'Incomplete package inventory')
    if family == 'Inter v4.1':
        require(names['licenses/Inter-OFL-1.1.txt']['sha256'] == INTER_MEMBERS['LICENSE.txt'],
                'Changed Inter license')
    require(names['libmpv-2.dll']['sha256'] == MPV and names['vcruntime140.dll']['sha256'] == CRT,
            'Unpinned engine or runtime')
    return names


def inspect(package, report):
    folder = directory(package)
    manifest = json.loads((folder / 'manifest.json').read_bytes())
    reference(report, manifest, package)
    for release, filename in RECOVERY_FILES.items():
        media = DESKTOP / 'composeApp/build/compose/release-msis' / filename
        require(media.resolve() == media and sha(media) == HISTORY[release][1],
                'Recovery MSI missing, redirected or changed')
    names = members(manifest)
    checkpoint = (RUNS / manifest['checkpoint']).resolve()
    require(checkpoint.parent == RUNS and sha(checkpoint / 'inputs.csv') == manifest['inputs_sha256'],
            'Input index mismatch')
    inputs = verify(checkpoint)
    require(inputs['bin/kinno.exe'] == names['kinno.exe']['sha256'] == report['preview']['exe'],
            'Wrong native executable')
    require(inputs['package/NOTICE.md'] == names['NOTICE.md']['sha256'], 'Wrong notice')
    fonts = application_fonts(checkpoint, inputs, checkpoint / 'bin/kinno.exe')
    require(bool(fonts) == ('licenses/fonts.json' in names), 'Missing or stale font record')
    if fonts:
        require(sha256(encoded(fonts)).hexdigest() == names['licenses/fonts.json']['sha256'],
                'Wrong font release or attribution')
    bridge = (checkpoint / 'src/instance.rs').read_text(encoding='utf-8').split('#[cfg(test)]')[0]
    route = checkpoint / 'src/instance/route.rs'
    callback = checkpoint / 'src/integrations/callback.rs'
    if route.is_file() or callback.is_file():
        require(route.is_file() and callback.is_file() and 'callback::parse(raw)' in route.read_text('utf-8')
                and all(address in callback.read_text('utf-8') for address in RETURNS.values()),
                'Verify the three routed account returns')
    else:
        require('"/anilist"' in bridge, 'Review the historical callback contract')
    require(all('"' + scheme + '"' in bridge for scheme in RULES['accepted_input_schemes'])
            and 'try_lock(' in bridge and 'Ipv4Addr::LOCALHOST' in bridge,
            'Review the callback and single-writer contracts')
    archive = folder / 'Kinno-Windows-x64-preview.zip'
    require(sha(archive) == manifest['package_sha256'] and archive.stat().st_size == manifest['zip_bytes'],
            'Archive changed')
    required_members = set(manifest['files'])
    actual = {f.relative_to(folder).as_posix() for f in (folder / PREVIEW).rglob('*') if f.is_file()}
    require(actual == required_members, 'Unpacked file set changed')
    with ZipFile(archive) as z:
        require(sorted(z.namelist()) == sorted(required_members), 'ZIP inventory changed')
        for name, record in manifest['files'].items():
            local = folder / name
            require(local.resolve() == local and local.stat().st_size == z.getinfo(name).file_size == record['bytes'],
                    'Wrong file type, location or size')
            require(sha(local) == record['sha256'] == sha256(z.read(name)).hexdigest(), 'Member changed')
        crates = json.loads(z.read(PREVIEW + '/licenses/crates.json'))
        texts = {digest for entry in crates for key in ('texts', 'upstream_texts', 'source_notices')
                 for digest in entry.get(key, {}).values()}
        require({key for key in names if key.startswith('licenses/texts/')} ==
                {'licenses/texts/' + d + '.txt' for d in texts}, 'Unexpected license text inventory')
    for name in BINARIES:
        require(imports(folder / PREVIEW / name) == manifest['pe'][name], 'Dependency mismatch')
    return names, manifest


def guid(value):
    return '{' + str(value).upper() + '}'


def component(path):
    return guid(uuid5(UUID(FIXTURE_FAMILY), path.lower()))


def model(names, product_code):
    tables = {name: [] for name in msi.SCHEMA}
    def add(table, *items):
        tables[table].append(tuple(str(value) for value in items))

    for sequence in msi.SEQUENCES:
        add(sequence, 'LaunchConditions', '', 1)
    add('LaunchCondition', '1 = 0', msi.BLOCK)
    for row in PLAN:
        add('KinnoPlan', *row)
    for gate in GATES:
        add('KinnoGate', gate, 'BLOCKED')
    for key, value in {
        'ProductName': 'Kinno - NONINSTALLABLE FIXTURE', 'Manufacturer': 'Kinno contributors',
        'ProductCode': product_code, 'UpgradeCode': FIXTURE_FAMILY, 'ProductVersion': '0.0.0',
        'ProductLanguage': '1033', 'ALLUSERS': '1', 'REBOOT': 'ReallySuppress',
        'MSIRESTARTMANAGERCONTROL': 'DisableShutdown', 'MSIDISABLERMRESTART': '1',
        # No default property can silently recreate a shortcut the user removed.
        'SecureCustomProperties': ('KINNO_OLDER;KINNO_PRIOR;KINNO_NEWER;'
                                   'JP_INSTALL_STARTMENU_SHORTCUT;JP_INSTALL_DESKTOP_SHORTCUT')
    }.items():
        add('Property', key, value)
    # OnlyDetect applies to every row, including the exact legacy version.
    add('Upgrade', FAMILY, '', PRIOR, '', 2, '', 'KINNO_OLDER')
    add('Upgrade', FAMILY, PRIOR, PRIOR, '', 2 | 256 | 512, '', 'KINNO_PRIOR')
    add('Upgrade', FAMILY, PRIOR, '', '', 2, '', 'KINNO_NEWER')
    # The inert future projection permits replacement only at the verified version.
    # The predecessor ProductCode, scope and recovery digest must match separately.
    for family, low, high, _, attributes, _, action in tables['Upgrade']:
        mask = int(attributes) & ~2 if action == 'KINNO_PRIOR' else int(attributes)
        add('KinnoUpgrade', family, low, high, mask, action)
    for row in [('TARGETDIR', '', 'SourceDir'), ('ProgramFiles64Folder', 'TARGETDIR', '.'),
                ('INSTALLDIR', 'ProgramFiles64Folder', 'Kinno'), ('Licenses', 'INSTALLDIR', 'licenses'),
                ('Texts', 'Licenses', 'texts'), ('ProgramMenuFolder', 'TARGETDIR', '.'),
                ('AppMenu', 'ProgramMenuFolder', 'Kinno'), ('DesktopFolder', 'TARGETDIR', '.')]:
        add('Directory', *row)
    add('Feature', 'Core', '', 'Kinno', 'Desktop application', 1, 1, 'INSTALLDIR', 8)
    for index, path in enumerate(sorted(set(names) - EXCLUDED), 1):
        file = PurePosixPath(path)
        owner = {'.': 'INSTALLDIR', 'licenses': 'Licenses', 'licenses/texts': 'Texts'}[str(file.parent)]
        target = 'Kinno.exe' if path == 'kinno.exe' else file.name
        key = 'KinnoExe' if path == 'kinno.exe' else 'F' + sha256(path.encode()).hexdigest()[:24]
        comp = 'C' + key
        if not re.fullmatch(r'[A-Za-z0-9_-]{1,8}\.[A-Za-z0-9]{1,3}', target):
            target = f'K{index:07d}.' + file.suffix[1:4].upper() + '|' + target
        add('File', key, comp, target, names[path]['bytes'], '', '', 16384, index)
        add('Component', comp, component(path), owner, 256, '', key)
        add('FeatureComponents', 'Core', comp)
        add('KinnoFiles', key, path, names[path]['sha256'])
    for key, folder, enable in [('Desktop', 'DesktopFolder', 'DESKTOP'), ('Menu', 'AppMenu', 'STARTMENU')]:
        comp = 'Shortcut' + key
        add('Component', comp, component(comp), folder, 256, 'JP_INSTALL_' + enable + '_SHORTCUT', '')
        add('FeatureComponents', 'Core', comp)
        add('Shortcut', key, folder, 'Kinno', comp, '[#KinnoExe]', '', 'Kinno', '', '', '', 1,
            'INSTALLDIR', '', '', '', '')
    return tables


def validate(rows, names, package_code):
    msi.check_block(rows)
    require(not any(key.startswith('JP_INSTALL_') for key, _ in rows['Property']),
            'No implicit shortcut opt-in is allowed')
    product = dict(rows['Property']).get('ProductCode')
    ids = [package_code, product, FIXTURE_FAMILY, FAMILY, *(p[0] for p in HISTORY.values())]
    require(all(item and guid(UUID(item)) == item for item in ids) and len(set(ids)) == len(ids),
            'Missing, reused or noncanonical identity')
    require(rows == model(names, product), 'Installer projection drift')
    for number, decision in [('1.1.53', ('KINNO_OLDER', True)), (PRIOR, ('KINNO_PRIOR', False)),
                             ('1.1.55', ('KINNO_NEWER', True)), ('255.255.65535', ('KINNO_NEWER', True))]:
        require(related(rows['KinnoUpgrade'], number) == decision, 'Upgrade range drift')
    by_file = {file[0]: file for file in rows['File']}
    components = {comp[0]: comp for comp in rows['Component']}
    require(len(set(comp[1] for comp in components.values())) == len(components) ==
            len(rows['Component']) == len(by_file) + 2, 'Ambiguous component identity')
    require(set(c for feature, c in rows['FeatureComponents'] if feature == 'Core') == set(components),
            'Feature ownership incomplete')
    require(len(by_file) == len(names) - len(EXCLUDED), 'Missing or duplicate file')
    owned = set()
    for key, relative, checksum in rows['KinnoFiles']:
        file = by_file[key]
        comp = components[file[1]]
        dest = (comp[2], file[2].split('|')[-1].lower())
        require(dest not in owned and dest[1] == PurePosixPath(relative).name.lower(),
                'Ambiguous destination')
        owned.add(dest)
        require(comp[-1] == key and names[relative] == {'bytes': int(file[3]), 'sha256': checksum},
                'Component or digest mismatch')
    projected = {a: int(seq) for a, _, seq in rows['KinnoPlan']}
    require(projected['InstallValidate'] < projected['InstallInitialize'] < projected['RemoveExistingProducts']
            < projected['ProcessComponents'] < projected['InstallFiles'] < projected['InstallFinalize'],
            'Removal outside the projected transaction')


def run(package, ref, out, synthetic_version):
    test_version(synthetic_version)
    output = directory(out, new=True)
    report_path = directory(ref) / 'report.json'
    report = json.loads(report_path.read_bytes())
    names, manifest = inspect(package, report)
    package_code, product_code = guid(uuid4()), guid(uuid4())
    tables = model(names, product_code)
    validate(tables, names, package_code)
    output.mkdir()
    platform = (RUNS / manifest['checkpoint'] / 'src/platform.rs').read_text(encoding='utf-8')
    plan = dict(test_only=True, test_version=synthetic_version, release_version=None,
                source_package=package, zip_sha256=manifest['package_sha256'], preflight_sha256=sha(report_path),
                source_checkpoint=manifest['checkpoint'],
                authoring_sha256={f: sha(HERE / f) for f in ('build.py', 'installer.py', 'msi_fixture.py')},
                preview_data_beside_executable='with_file_name("Kinno Preview Data")' in platform,
                local_only_dependencies_flag=bool(manifest.get('local_only_dependencies')),
                rules=RULES, excluded_preview_files=sorted(EXCLUDED), gates={key: False for key in GATES},
                production_ready=False, owned_files=len(tables['File']), package_code=package_code,
                product_code=product_code, fixture_family=FIXTURE_FAMILY, future_sequence=PLAN)
    write(output / 'plan.json', encoded(plan))
    verified = msi.author(output, tables, package_code)
    require(sha(report_path) == plan['preflight_sha256'] and
            sha(directory(package) / 'Kinno-Windows-x64-preview.zip') == plan['zip_sha256'],
            'Input changed during authoring')
    write(output / 'result.json', encoded(verified))
    print('Noninstallable database verified', len(tables['File']), 'projected files,',
          len(tables), 'tables,', len(GATES), 'blocked gates')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for key in ('package', 'reference', 'out', 'test-version'):
        parser.add_argument('--' + key, required=True)
    args = parser.parse_args()
    run(args.package, args.reference, args.out, args.test_version)
