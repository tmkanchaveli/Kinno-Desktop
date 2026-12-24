"""Static audit of an existing private ZIP. No host or installer operation.

The archive and manifest hashes must be supplied independently of the package.
No database is opened. Staging is restricted to fresh installer evidence paths.
"""
from hashlib import sha256
import json
from pathlib import PurePosixPath
import re
import stat
from uuid import UUID, uuid5
from zipfile import ZipFile, ZIP_DEFLATED

import installer as plan
from build import PREVIEW, RUNS, imports, require, sha, write

ZIP = "Kinno-Windows-x64-preview.zip"


def fixture_codes(exe_digest):
    """Distinct deterministic test-only IDs for each frozen executable."""
    namespace = UUID(plan.FIXTURE_FAMILY)
    return tuple(plan.guid(uuid5(namespace, label + exe_digest)) for label in
                 ("offline-product:", "offline-package:"))


def unique(data):
    def object_pairs(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "Duplicate inventory entry")
        return result
    return json.loads(data, object_pairs_hook=object_pairs)


def physical(path, directory=False):
    info = path.lstat()
    require(not (info.st_file_attributes & (stat.FILE_ATTRIBUTE_REPARSE_POINT |
                                           stat.FILE_ATTRIBUTE_OFFLINE | 0x40000 | 0x400000)),
            "Redirected or unavailable input")
    require(stat.S_ISDIR(info.st_mode) if directory else
            stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "Unexpected file type or extra owner")
    return info


def scoped(root):
    require(root.parent == RUNS and re.fullmatch("release-installer-[a-zA-Z0-9_-]+", root.name),
            "Use a private installer evidence folder")
    physical(root, True)
    require(root.resolve() == root, "Redirected output")


def input_files(folder, manifest_hash, zip_hash):
    physical(folder, True)
    require(folder.parent == RUNS and folder == folder.resolve(), "Expected a frozen evidence folder")
    manifest, archive = folder / "manifest.json", folder / ZIP
    require(physical(manifest).st_size <= 2_097_152 and physical(archive).st_size <= 300_000_000,
            "Oversized input")
    raw = manifest.read_bytes()
    require(sha256(raw).hexdigest() == manifest_hash and sha(archive) == zip_hash,
            "The frozen inputs do not match their pins")
    data = unique(raw)
    require(zip_hash == data["package_sha256"] and archive.stat().st_size == data["zip_bytes"]
            and not data["missing_notice_text"] and data["application_font"] == "Inter v4.1",
            "Archive identity or notice mismatch")
    return data, archive


def archive_set(z, data):
    names = plan.members(data)
    entries = z.infolist()
    require(len(entries) == len(names) <= 2048 and len({i.filename.casefold() for i in entries}) == len(names)
            and {i.filename for i in entries} == set(data["files"]), "Wrong or duplicate ZIP entries")
    total = 0
    for item in entries:
        require(item.filename == item.orig_filename and item.compress_type == ZIP_DEFLATED
                and not item.flag_bits & 1 and not item.is_dir() and not item.external_attr & 0x410
                and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG),
                "Unsafe or unsupported member")
        require(item.file_size == data["files"][item.filename]["bytes"], "Wrong uncompressed size")
        total += item.file_size
    require(total == data["extracted_bytes"] <= 300_000_000, "Uncompressed inventory mismatch")
    return names


def verify_tree(root, expected, *, damage=False):
    """Re-enumerate physical files. Never follow unknown or redirected folders."""
    found = set()
    changed = set()
    directories = {str(PurePosixPath(name).parent) for name in expected} - {"."}

    def visit(directory):
        physical(directory, True)
        for file in directory.iterdir():
            name = file.relative_to(root).as_posix()
            if name in directories:
                visit(file)
                continue
            require(name in expected and name not in found, "Unknown path, stop before mutation")
            size = physical(file).st_size
            found.add(name)
            if size != expected[name]["bytes"] or sha(file) != expected[name]["sha256"]:
                changed.add(name)
    visit(root)
    issues = changed | (set(expected) - found)
    require(damage or not issues, "Owned files are missing or changed")
    return sorted(issues)


def layout(names):
    product, package = fixture_codes(names["kinno.exe"]["sha256"])
    rows = plan.model(names, product)
    plan.validate(rows, names, package)
    owned = {}
    identities = {}
    components = {key: (code, directory) for key, code, directory, *_ in rows["Component"]}
    targets = {key: (component, file.split("|")[-1]) for key, component, file, *_ in rows["File"]}
    for key, path, digest in rows["KinnoFiles"]:
        component, filename = targets[key]
        code, directory = components[component]
        prefix = {"INSTALLDIR": "", "Licenses": "licenses/", "Texts": "licenses/texts/"}[directory]
        destination = prefix + filename
        require(destination.casefold() == path.casefold() and destination not in owned
                and digest == names[path]["sha256"], "Unverified file owner")
        owned[destination] = names[path]
        identities[destination] = code
    require("START HERE.txt" not in owned and "licenses/pending.json" in owned
            and len(owned) == len(names) - 1, "Wrong evaluation-only exclusions")
    return rows, owned, identities


def stage(folder, manifest_hash, zip_hash, out, name):
    scoped(out)
    require(name in ("prior", "candidate"), "Only private audit roles are supported")
    target = out / name
    target.mkdir()
    data, archive = input_files(folder, manifest_hash, zip_hash)
    with ZipFile(archive) as z:
        names = archive_set(z, data)
        for relative, record in names.items():
            raw = z.read(PREVIEW + "/" + relative)
            require(len(raw) == record["bytes"] and sha256(raw).hexdigest() == record["sha256"],
                    "An archived file changed")
            write(target / relative, raw)
    verify_tree(target, names)
    for filename in plan.BINARIES:
        require(imports(target / filename) == data["pe"][filename], "Dependency drift")
    crates = unique((target / "licenses/crates.json").read_bytes())
    require(len(crates) == data["crate_count"], "Crate inventory drift")
    texts = {f"licenses/texts/{digest}.txt" for row in crates for k in
             ("texts", "upstream_texts", "source_notices") for digest in row.get(k, {}).values()}
    require(texts == {f for f in names if f.startswith("licenses/texts/")}, "Notice coverage mismatch")
    links = re.findall(r"\]\((licenses/[^)]+)\)", (target / "NOTICE.md").read_text("utf-8"))
    rows, owned, identities = layout(names)
    require(links and all(link in owned for link in links), "Broken notice link")
    image = (target / "kinno.exe").read_bytes()
    routes = {key: address.encode("ascii") in image for key, address in plan.RETURNS.items()}
    product_code, package_code = fixture_codes(names["kinno.exe"]["sha256"])
    summary = dict(manifest_sha256=manifest_hash, zip_sha256=zip_hash, checkpoint=data["checkpoint"],
                   fixture_product=product_code, fixture_package=package_code,
                   executable_sha256=names["kinno.exe"]["sha256"], archive_files=len(names),
                   projection_files=len(owned), notice_links=links, runtime_crates=len(crates),
                   dependency_texts=len(texts), callback_literals=routes, executable_loaded=False,
                   adjacent_preview_data_literal=b"Kinno Preview Data" in image,
                   independent_physical_recheck=True, installer_database_opened=False)
    require(plan.msi.dll is None, "Unexpected installer call")
    return summary, rows, owned, identities
