"""Write only an inert MSI table fixture, then reopen and compare all rows without executing MSI."""
from contextlib import contextmanager
import ctypes as c

from build import RUNS, require, sha, write


# Table names, IDT column types and key counts. Match Windows SDK msiquery.h and the
# column widths of the preserved x64 product. The standard execution tables are sealed.
BLOCK = 'This is a noninstallable Kinno database fixture. No setup operations are available.'
SEQUENCES = ('InstallExecuteSequence', 'InstallUISequence', 'AdminExecuteSequence',
             'AdminUISequence', 'AdvtExecuteSequence')
SCHEMA = {
    'Property': ('Property Value', 's72 l0', 1),
    'LaunchCondition': ('Condition Description', 's255 l255', 1),
    'Directory': ('Directory Directory_Parent DefaultDir', 's72 S72 l255', 1),
    'Feature': ('Feature Feature_Parent Title Description Display Level Directory_ Attributes',
                's38 S38 L64 L255 I2 i2 S72 i2', 1),
    'FeatureComponents': ('Feature_ Component_', 's38 s72', 2),
    'Component': ('Component ComponentId Directory_ Attributes Condition KeyPath',
                  's72 S38 s72 i2 S255 S72', 1),
    'File': ('File Component_ FileName FileSize Version Language Attributes Sequence',
             's72 s72 l255 i4 S72 S20 I2 i4', 1),
    'Shortcut': ('Shortcut Directory_ Name Component_ Target Arguments Description Hotkey Icon_ '
                 'IconIndex ShowCmd WkDir DisplayResourceDLL DisplayResourceId DescriptionResourceDLL '
                 'DescriptionResourceId', 's72 s72 l128 s72 s72 S255 L255 I2 S72 I2 I2 S72 S255 I2 S255 I2', 1),
    'Upgrade': ('UpgradeCode VersionMin VersionMax Language Attributes Remove ActionProperty',
                's38 S20 S20 S255 i4 S255 s72', 5),
    'KinnoFiles': ('File_ RelativePath Digest', 's72 s255 s64', 1),
    'KinnoPlan': ('Action Condition Sequence', 's72 S255 i2', 1),
    'KinnoUpgrade': ('UpgradeCode VersionMin VersionMax Attributes ActionProperty',
                     's38 S20 S20 i4 s72', 5),
    'KinnoGate': ('Gate Status', 's72 s32', 1),
    **{t: ('Action Condition Sequence', 's72 S255 I2', 1) for t in SEQUENCES},
}


def check_block(rows):
    require(set(rows) == set(SCHEMA), 'Unexpected or missing MSI tables')
    require(rows['LaunchCondition'] == [('1 = 0', BLOCK)], 'Launch must always be blocked')
    for name in SEQUENCES:
        require(rows[name] == [('LaunchConditions', '', '1')], 'Executable MSI action prohibited')
    require(rows['KinnoGate'] and all(row[1] == 'BLOCKED' for row in rows['KinnoGate']), 'Gate drift')
    require(all(int(row[4]) & 2 and not row[5] for row in rows['Upgrade']), 'Detection only')
    props = dict(rows['Property'])
    require(props.get('ProductVersion') == '0.0.0' and props.get('ProductName') ==
            'Kinno - NONINSTALLABLE FIXTURE', 'Fixture identity only')
    require(props.get('UpgradeCode') not in {item[0] for item in rows['Upgrade']}, 'Live family prohibited')


def idt(name, records):
    columns, types, keys = SCHEMA[name]
    fields, kinds = columns.split(), types.split()
    require(len(fields) == len(kinds), 'Invalid column count')
    lines = [fields, kinds, [name, *fields[:keys]]]
    seen = set()
    for row in records:
        require(len(row) == len(fields), 'Bad row width in ' + name)
        require(row[:keys] not in seen, 'Duplicate key in ' + name)
        seen.add(row[:keys])
        for text, kind in zip(row, kinds):
            require(text.isascii() and text.isprintable(), 'Invalid IDT data in ' + name)
            require(text or kind[0].isupper(), 'Required IDT cell empty in ' + name)
            if kind[0].lower() == 'i' and text:
                limit = 2 ** (8 * int(kind[1:]) - 1)
                require(-limit < int(text) < limit, 'Integer outside MSI range')
            elif int(kind[1:]):
                require(len(text) <= int(kind[1:]), 'Field too long in ' + name)
        lines.append(row)
    return ''.join('\t'.join(row) + '\r\n' for row in lines).encode('ascii')


def expected_columns():
    """MSI _Columns type bits include nullability, key position and field width."""
    columns = set()
    for table, (names, types, keys) in SCHEMA.items():
        for i, (field, kind) in enumerate(zip(names.split(), types.split(), strict=True), 1):
            width = int(kind[1:])
            flag = {'s': 0x0D00, 'l': 0x0F00, 'i': 0x0500 if width == 2 else 0x0100}[kind[0].lower()]
            if kind[0].isupper():
                flag |= 0x1000
            if i <= keys:
                flag |= 0x2000
            columns.add((table, str(i), field, str(flag | width)))
    return columns


# Database operations only. No installation session, registry, shell or external tools.
# Keep plan and filesystem checks independent of the Windows Installer service.
# Only an explicit database operation needs to load this library.
dll = None
U, I, W, V = c.c_uint, c.c_int, c.c_wchar_p, c.c_void_p
P = c.POINTER(U)


def bind(name, *types):
    def call(*args):
        global dll
        if dll is None:
            dll = c.WinDLL('msi.dll', winmode=0x800)  # LOAD_LIBRARY_SEARCH_SYSTEM32
        func = getattr(dll, name)
        func.argtypes = types
        func.restype = U
        return func(*args)
    return call


open_db = bind('MsiOpenDatabaseW', W, V, P)
close = bind('MsiCloseHandle', U)
load_table = bind('MsiDatabaseImportW', U, W, W)
commit = bind('MsiDatabaseCommit', U)
get_summary = bind('MsiGetSummaryInformationW', U, W, U, P)
put_prop = bind('MsiSummaryInfoSetPropertyW', U, U, U, I, V, W)
get_prop = bind('MsiSummaryInfoGetPropertyW', U, U, P, c.POINTER(I), V, W, P)
persist = bind('MsiSummaryInfoPersist', U)
open_view = bind('MsiDatabaseOpenViewW', U, W, P)
execute = bind('MsiViewExecute', U, U)
fetch = bind('MsiViewFetch', U, P)
get_value = bind('MsiRecordGetStringW', U, U, W, P)
close_view = bind('MsiViewClose', U)


def ok(code):
    if code:
        raise RuntimeError('Windows Installer database status ' + str(code))


@contextmanager
def database(path, create=False):
    handle = U()
    if create:
        require(not path.exists() and not path.is_symlink(), 'Refusing to overwrite a database')
    # MSIDBOPEN_CREATE (3) is transacted. MSIDBOPEN_READONLY (null) cannot write.
    ok(open_db(str(path), 3 if create else None, c.byref(handle)))
    try:
        yield handle
    finally:
        ok(close(handle))


def summary(db, package_code, *, create):
    # PID_TEMPLATE x64, PID_REVNUMBER synthetic package, PID_PAGECOUNT MSI 5,
    # PID_WORDCOUNT compressed source intentionally absent, PID_SECURITY read-only.
    values = {2: 'Installation Database', 3: 'Kinno - NONINSTALLABLE FIXTURE',
              4: 'Kinno contributors', 7: 'x64;1033', 9: package_code, 14: 500, 15: 2, 19: 2}
    info = U()
    ok(get_summary(db, None, len(values) if create else 0, c.byref(info)))
    try:
        for key, expected in values.items():
            variant = 30 if isinstance(expected, str) else 3  # VT_LPSTR / VT_I4
            if create:
                ok(put_prop(info, key, variant, expected if variant == 3 else 0,
                            None, expected if variant == 30 else None))
            else:
                kind, number, size, text = U(), I(), U(1024), c.create_unicode_buffer(1024)
                ok(get_prop(info, key, c.byref(kind), c.byref(number), None, text, c.byref(size)))
                actual = text.value if kind.value == 30 else number.value
                require(kind.value == variant and actual == expected, 'Summary property differs')
        if create:
            ok(persist(info))
    finally:
        ok(close(info))


def read(db, name, fields):
    quote = chr(96)
    sql = 'SELECT ' + ','.join(quote + f + quote for f in fields) + ' FROM ' + quote + name + quote
    view = U()
    ok(open_view(db, sql, c.byref(view)))
    rows = []
    try:
        ok(execute(view, 0))
        while True:
            record = U()
            status = fetch(view, c.byref(record))
            if status == 259:  # ERROR_NO_MORE_ITEMS
                return rows
            ok(status)
            try:
                row = []
                for i in range(len(fields)):
                    size, text = U(2048), c.create_unicode_buffer(2048)
                    ok(get_value(record, i + 1, text, c.byref(size)))
                    row.append(text.value)
                rows.append(tuple(row))
            finally:
                ok(close(record))
    finally:
        close_view(view)
        ok(close(view))


def compare(path, expected, package_code):
    check_block(expected)
    digest = sha(path)
    with database(path) as db:
        summary(db, package_code, create=False)
        found = {row[0] for row in read(db, '_Tables', ['Name'])}
        require(found == set(SCHEMA), 'Unexpected MSI table inventory')
        schema_rows = read(db, '_Columns', ['Table', 'Number', 'Name', 'Type'])
        require(set(schema_rows) == expected_columns(), 'MSI field or key drift')
        streams = read(db, '_Streams', ['Name'])
        require(all(item[0] == '\x05SummaryInformation' for item in streams), 'Unexpected embedded stream')
        require(not read(db, '_Storages', ['Name']), 'Unexpected embedded storage')
        actual = {}
        for name, (columns, _, _) in SCHEMA.items():
            actual[name] = read(db, name, columns.split())
            require(sorted(actual[name]) == sorted(expected[name]), 'Readback mismatch in ' + name)
        check_block(actual)
    require(sha(path) == digest, 'Database changed while reading')
    return dict(msi_sha256=digest, tables={name: len(rows) for name, rows in actual.items()},
                columns_verified=len(schema_rows), summary_verified=True, executable_actions=['LaunchConditions'],
                launch_condition='1 = 0', payload_streams=0, installable=False)


def author(output, rows, package_code):
    require(output.resolve() == output and output.parent == RUNS and output.name.startswith('release-'),
            'Use only a new, local Windows release evidence folder')
    check_block(rows)
    directory = output / 'tables'
    directory.mkdir()
    for name, records in rows.items():
        write(directory / (name + '.idt'), idt(name, records))
    path = output / 'NONINSTALLABLE-Kinno-fixture.msi'
    with database(path, create=True) as db:
        for name in ('LaunchCondition', *SEQUENCES, *sorted(set(rows) - {'LaunchCondition', *SEQUENCES})):
            try:
                ok(load_table(db, str(directory), name + '.idt'))
            except RuntimeError as exc:
                raise RuntimeError('Could not import table ' + name) from exc
        summary(db, package_code, create=True)
        ok(commit(db))
    return compare(path, rows, package_code)
