"""Offline MSI authoring checks. Inputs stay immutable. Only report JSON is written."""
import argparse
from copy import deepcopy
import json

import installer as plan
import msi_fixture as msi
from build import HERE, PREVIEW, encoded, require, sha, write


def verify(fixture, reference, out):
    original = plan.directory(fixture)
    result_folder = plan.directory(out, new=True)
    original_files = {p: sha(p) for p in original.rglob('*') if p.is_file()}
    schedule = json.loads((original / 'plan.json').read_bytes())
    result = json.loads((original / 'result.json').read_bytes())
    report_path = plan.directory(reference) / 'report.json'
    report = json.loads(report_path.read_bytes())
    require(sha(report_path) == schedule['preflight_sha256'], 'Preflight changed')
    require(schedule['authoring_sha256'] == {f: sha(HERE / f)
                                            for f in ('build.py', 'installer.py', 'msi_fixture.py')},
            'Authoring tools changed')
    package = schedule['source_package']
    names, manifest = plan.inspect(package, report)
    plan.test_version(schedule['test_version'])
    require(schedule['production_ready'] is False and schedule['release_version'] is None
            and schedule['gates'] == {key: False for key in plan.GATES} and schedule['test_only'] is True
            and schedule['rules'] == plan.RULES and schedule['source_checkpoint'] == manifest['checkpoint']
            and schedule['zip_sha256'] == manifest['package_sha256'], 'Unsafe fixture plan')
    package_code = schedule['package_code']
    rows = plan.model(names, schedule['product_code'])
    plan.validate(rows, names, package_code)
    msi_path = original / 'NONINSTALLABLE-Kinno-fixture.msi'
    require(msi.compare(msi_path, rows, package_code) == result, 'Database metadata mismatch')
    require(result['columns_verified'] == sum(len(schema[0].split()) for schema in msi.SCHEMA.values()),
            'Incorrect number of fields checked')
    expected = {'result.json', 'plan.json', msi_path.name}
    for key, records in rows.items():
        table = 'tables/' + key + '.idt'
        expected.add(table)
        require((original / table).read_bytes() == msi.idt(key, records), 'Changed input table')
    require({p.relative_to(original).as_posix() for p in original_files} == expected, 'Stray staged file')
    require(not any(p.suffix.lower() in ('.cab', '.exe', '.jar', '.dll', '.class', '.ps1')
                    for p in original_files), 'Staging contains a live payload')
    negatives = []
    def refuse(label, operation, *args):
        try:
            operation(*args)
        except ValueError:
            negatives.append(label)
            return
        raise AssertionError('Unexpected acceptance: ' + label)

    positives = ['native-table-readback', 'exact-staging', 'approved-source',
                 'synthetic-version-ordering', 'single-file-owner', 'detection-ranges']
    for value in ['1.1.55', '1.2.0', '2.0.0', '255.255.65535']:
        plan.test_version(value)
    for value in ['0.1.54-kinno.31', '0.0.0', '1.1.9', '1.1.53', '1.1.54', '1.1.54.1', '1.01.55',
                  '01.1.55', '256.0.0', '2.256.0', '1.1.65536', '-1.2.3', '2.0', '', None]:
        refuse('version-' + repr(value), plan.test_version, value)
    for value, action in [('0.0.0', 'KINNO_OLDER'), ('1.1.9', 'KINNO_OLDER'), ('1.1.53', 'KINNO_OLDER'),
                          ('1.1.54', 'KINNO_PRIOR'), ('1.1.55', 'KINNO_NEWER'),
                          ('2.0.0', 'KINNO_NEWER'), ('255.255.65535', 'KINNO_NEWER')]:
        require(plan.related(rows['KinnoUpgrade'], value) == (action, action != 'KINNO_PRIOR'),
                'Version mapped to incorrect upgrade action')
        detect = [(r[0], r[1], r[2], r[4], r[6]) for r in rows['Upgrade']]
        require(plan.related(detect, value) == (action, True), 'Live upgrade action')
    refuse('range-overlap', plan.related, rows['KinnoUpgrade'] + [rows['KinnoUpgrade'][0]], '1.1.9')
    refuse('range-gap', plan.related, rows['KinnoUpgrade'][1:], '1.1.9')
    refuse('path-traversal', plan.directory, '../release-installer')
    refuse('prior-product-as-package', plan.validate, rows, names, plan.HISTORY[plan.PRIOR][0])
    refuse('reused-package-code', plan.validate, rows, names, schedule['product_code'])
    refuse('family-as-product', plan.validate, plan.model(names, plan.FAMILY), names, package_code)
    def new_folder():
        return plan.directory(fixture, new=True)
    refuse('in-place-authoring', new_folder)

    def changed(table, index, field, value):
        altered = deepcopy(rows)
        cells = list(altered[table][index])
        require(cells[field] != value, 'Mutation must change an input')
        cells[field] = value
        altered[table][index] = tuple(cells)
        return altered

    for table in msi.SEQUENCES:
        refuse('action-' + table, plan.validate, changed(table, 0, 0, 'InstallFiles'), names, package_code)
    for table, index, field, wrong in [
        ('LaunchCondition', 0, 0, '1 = 1'), ('KinnoGate', 0, 1, 'PASS'),
        ('Upgrade', 1, 4, '768'), ('Upgrade', 1, 5, 'ALL'), ('KinnoUpgrade', 0, 3, '0'),
        ('Directory', 1, 0, 'LocalAppDataFolder'), ('Directory', 2, 2, 'Other'),
        ('FeatureComponents', 0, 1, 'missing'), ('File', 0, 2, 'java.exe'), ('File', 0, 3, '0'),
        ('Component', 1, 1, rows['Component'][0][1]), ('Component', 0, 3, '0'),
        ('Shortcut', 0, 1, 'StartupFolder'), ('Shortcut', 1, 4, '[#Other]'),
        ('Shortcut', 1, 5, '--data public'), ('KinnoFiles', 1, 2, '0' * 64),
        ('KinnoPlan', 7, 2, '798'), ('KinnoPlan', 7, 1, ''), ('KinnoPlan', 8, 0, 'ForceCloseApps')
    ]:
        refuse(f'{table}-{index}-{field}', plan.validate, changed(table, index, field, wrong), names, package_code)
    for key, value in [('ALLUSERS', '2'), ('ProductVersion', '1.1.55'), ('UpgradeCode', plan.FAMILY),
                       ('MSIRESTARTMANAGERCONTROL', 'Disable'), ('MSIDISABLERMRESTART', '0')]:
        idx = next(i for i, pair in enumerate(rows['Property']) if pair[0] == key)
        refuse('property-' + key, plan.validate, changed('Property', idx, 1, value), names, package_code)
    for forbidden in ['CustomAction', 'Registry', 'RemoveFile', 'WixRemoveFolderEx', 'Media', 'Binary',
                      'ServiceInstall', 'Class', 'ProgId', 'Extension', 'Verb']:
        refuse('unexpected-' + forbidden, plan.validate, {**rows, forbidden: []}, names, package_code)
    # Independently compare a deliberately wrong expected digest to the unchanged native database.
    refuse('readback-digest-mismatch', msi.compare, msi_path,
           changed('KinnoFiles', 0, 2, '0' * 64), package_code)
    refuse('readback-summary-mismatch', msi.compare, msi_path, rows, schedule['product_code'])
    for entry in ['Kinno.exe', 'app/JRE/bin/java.exe', 'jvm.dll', 'libmpv.dll', 'bridge.jar', 'webview2.dll',
                  '../Kinno.exe', 'logs/session.txt', 'Kinno Preview Data/kinno.state', 'licenses/texts/a.txt']:
        altered = deepcopy(manifest)
        altered['files'][PREVIEW + '/' + entry] = names['kinno.exe']
        refuse('unexpected-file-' + entry, plan.members, altered)
    required = set(plan.REQUIRED)
    if manifest.get('application_font') == 'Inter v4.1':
        required.update(plan.INTER_FILES)
        altered = deepcopy(manifest)
        altered['files'][PREVIEW + '/licenses/Inter-OFL-1.1.txt']['sha256'] = '0' * 64
        refuse('wrong-font-license', plan.members, altered)
        refuse('old-font-contract', plan.members, {**manifest, 'application_font': 'JetBrains Sans'})
        refuse('unreviewed-font', plan.members, {**manifest, 'application_font': 'other'})
    for leaf in sorted(required):
        altered = deepcopy(manifest)
        del altered['files'][PREVIEW + '/' + leaf]
        refuse('missing-' + leaf, plan.members, altered)
    for key in ['UpgradeCode', 'ProductCode', 'ALLUSERS', 'ProductVersion', 'ProductName']:
        altered = deepcopy(report)
        altered['previous_installers'][1]['product'][key] = 'unknown'
        refuse('historical-' + key, plan.reference, altered, manifest, package)
    for key in ['updater_disabled_in_control', 'original_callback_observed', 'installer_or_registry_changes']:
        refuse('historical-' + key, plan.reference, {**report, key: not report[key]}, manifest, package)

    host = dict(machine_x64=True, scope_verified=True, writers_stopped=True, process_inventory_complete=True,
                owner_lock_free=True, shortcut_owners={'STARTMENU': 'absent', 'DESKTOP': 'absent'},
                rollback_enabled=True, verified_backup=True, foreign_files=False, data_in_install_tree=False,
                protected_store_readable=True, source_outside_install_tree=True, disk_space_verified=True,
                pending_reboot=False, active_processes=[], related_products=[], file_associations='absent',
                protocols={'nuviofork': {'owner': 'absent'}, 'nuvio': {'owner': 'absent'}, 'stremio': 'absent'})
    require(plan.host_check(host) == 'clean', 'Clean inventory failure')
    known = dict(product_code=plan.HISTORY[plan.PRIOR][0], version=plan.PRIOR, upgrade_code=plan.FAMILY,
                 all_users=True, original_msi_sha256=plan.HISTORY[plan.PRIOR][1])
    prior = {**host, 'related_products': [known], 'shortcut_owners': {'STARTMENU': 'verified-Kinno',
                                                                    'DESKTOP': 'absent'}}
    require(plan.host_check(prior) == 'upgrade', 'Known inventory failure')
    require(plan.shortcut_properties(prior['shortcut_owners']) == {'JP_INSTALL_STARTMENU_SHORTCUT': '1'},
            'Desktop shortcut opt-out drift')
    require(plan.shortcut_properties(host['shortcut_owners']) == {}, 'Absent shortcut was enabled')
    positives.append('preserve-shortcut-opt-out')
    refuse('unowned-shortcut', plan.host_check,
           {**prior, 'shortcut_owners': {'STARTMENU': 'verified-Kinno', 'DESKTOP': 'other'}})
    refuse('orphan-shortcut', plan.host_check, {**host, 'shortcut_owners': prior['shortcut_owners']})
    handler = {'owner': 'unchanged-verified-Kinno', 'target': '"[INSTALLDIR]Kinno.exe" "%1"'}
    same = {**prior, 'protocols': {'nuviofork': handler, 'nuvio': handler, 'stremio': 'verified-independent'}}
    require(plan.host_check(same) == 'upgrade', 'Unchanged handler failure')
    positives.extend(['clean-inventory', 'exact-predecessor', 'preserve-unchanged-handler'])
    for key in host:
        missing = dict(host)
        del missing[key]
        refuse('unknown-' + key, plan.host_check, missing)
        if isinstance(host[key], bool):
            refuse('unsafe-' + key, plan.host_check, {**host, key: not host[key]})
    for key in known:
        refuse('prior-' + key, plan.host_check, {**prior, 'related_products': [{**known, key: 'wrong'}]})
    refuse('duplicates', plan.host_check, {**prior, 'related_products': [known, known]})
    for process in ['Kinno.exe', 'legacy-java-writer', 'new-preview-writer', 'unknown-lock-owner']:
        refuse('active-' + process, plan.host_check, {**prior, 'active_processes': [process]})
    for owner in ['unknown', 'other-client', 'user-override', 'duplicate']:
        refuse('owner-' + owner, plan.host_check,
               {**prior, 'protocols': {**same['protocols'], 'nuvio': {'owner': owner}}})
    refuse('orphan-handler', plan.host_check, {**host, 'protocols': same['protocols']})
    refuse('unquoted-handler', plan.host_check, {**same, 'protocols': {
        **same['protocols'], 'nuviofork': {**handler, 'target': '[INSTALLDIR]Kinno.exe %1'}}})

    require(original_files == {p: sha(p) for p in original.rglob('*') if p.is_file()}, 'Fixture changed')
    require(len(negatives) == len(set(negatives)), 'Duplicate test label')
    result_folder.mkdir()
    write(result_folder / 'result.json', encoded(dict(source=fixture, positive=positives, rejected=negatives,
          suite_sha256=sha(HERE / 'test_installer.py'),
          metadata_only=True, unchanged_fixture=True, installation_or_registry_actions=False)))
    print('Installer static tests passed', len(positives), 'positive groups and', len(negatives), 'rejections')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for key in ('fixture', 'reference', 'out'):
        parser.add_argument('--' + key, required=True)
    args = parser.parse_args()
    verify(args.fixture, args.reference, args.out)
