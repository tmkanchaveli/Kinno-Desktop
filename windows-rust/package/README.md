# Private Windows x64 packaging

This builder consumes a **frozen optimized checkpoint** under `verification/kinno-2.0/windows/runs`. It never builds against a changing source tree or copies a whole runtime directory. It creates a new private folder with an unpacked preview, deterministic ZIP and separate inventory. No installer, registry write, callback registration or update-channel mutation occurs.

Run from the workspace root in a fresh PowerShell process. Use an existing reviewed checkpoint, a disposable seeded Cargo cache with no credentials and new run names for every attempt. Python 3.11 or newer and Cargo are build tools only. The Win32 verification scripts use the project's existing pywin32 environment.

```powershell
$ev = 'verification/kinno-2.0/windows'
$app = 'apps/desktop/windows-rust'
$dev = "$ev/runs/release-dev"
$env:CARGO_HOME = (Resolve-Path "$dev/cargo-home").Path
$env:CARGO_TARGET_DIR = (Resolve-Path "$dev/target").Path
$env:TEMP = $env:TMP = (Resolve-Path "$dev/tmp").Path
$tag = [guid]::NewGuid().ToString('N')
$run = "release-$tag"
python -B "$app/package/test_build.py"
if ($LASTEXITCODE) { throw 'Package gates failed' }
python -B "$app/package/build.py" --checkpoint "$ev/runs/release-type-input-01" --out "$ev/runs/$run"
if ($LASTEXITCODE) { throw 'Package failed' }
python -B "$ev/tools/release/provenance.py" $run "release-license-$tag"
if ($LASTEXITCODE) { throw 'Notice and provenance checks failed' }
python -B "$ev/tools/release/runtime.py" $run "release-runtime-$tag"
if ($LASTEXITCODE) { throw 'Runtime scenarios failed' }
python -B "$ev/tools/release/portable.py" $run "release-smoke-$tag" --repair
if ($LASTEXITCODE) { throw 'ZIP launch checks failed' }
python -B "$ev/tools/release/restore.py" $run "release-restore-$tag"
if ($LASTEXITCODE) { throw 'Restore rehearsal failed' }
```

The example uses a previously tested checkpoint. For a newer build choose the new checkpoint explicitly and rerun all gates. The checkpoint tool lives in the Windows verification folder. Before packaging check `inputs.csv` against the approved source and executable. The builder validates every recorded size and SHA-256 digest and rejects an existing output, unrecognized PE imports, unpinned DLLs or missing normal Cargo dependency archives.

The two binary checkpoint inputs are `bin/kinno.exe` and `bin/libmpv-2.dll`. A dynamic MSVC build adds the pinned x64 `vcruntime140.dll` from the workspace Visual Studio Build Tools redistributable directory. The desktop GPL, matching mpv copyright, evaluation notes and available crate notices are added explicitly. Fonts and brand images are compiled into the executable. The output excludes PDBs, source code, caches, personal data, logs, all prior preview state, Java, Compose, JNI, WebView2 and the previous player UI.

The Inter checkpoint pins the unmodified Regular, SemiBold and Bold TTF members and LICENSE.txt from [Inter v4.1](https://github.com/rsms/inter/releases/tag/v4.1). The ZIP contains the complete SIL OFL 1.1 text and a member inventory in licenses/fonts.json. The verifier checks local archive 09-type-inter-a against its recorded checksum, release asset metadata and the embedded font bytes. Earlier checkpoints retain their original notice and separate permission limits.

The archive step accepts only the explicit binaries and notice inventory. Unexpected files, links and adjacent preview data abort packaging. Keep the verified archive and manifest together. Always extract to a new location, then start from that fresh copy. Never extract over an existing preview or merge two data directories.

The [offline notice index](licenses/index.json) maps workspace texts to immutable repository revisions. For a dependency update, compare the new archive hash and Git revision, check the upstream repository for license and attribution changes and record the exact files and hashes here. Preserve original line endings for these texts. The packager stops if a required upstream text is absent or changed. Package completeness and distribution approval remain separate decisions.

For a checkpoint with rquickjs, the builder requires the exact 0.15.0 archives and reviewed Windows features. The core and system crates take their wrapper notice from the lock-verified sibling root archive at the same revision. The engine license is separate. In licenses/crates.json the rquickjs-sys entry maps the static QuickJS-NG sources, binding, Unicode data and embedded C notices to their original archive members. Each source_notices digest identifies the original copyright comment including its delimiters, followed by one LF. The WASI notice is archive-only. Review feature, library, target or build-script changes before updating these pins. Verify the package with provenance.py before using it to author another blocked installer fixture.

The runtime expects a writable preview folder with every packaged DLL beside the executable. Use a fresh extraction under the same Windows user. Never put it in a legacy configuration or installation directory. Preserve all files under **Kinno Preview Data** while the app is closed, including downloaded media. A same-user backup can be copied to another fresh preview directory for recovery. The DPAPI envelope does not make state transferable between Windows users. Never upload the used extraction. To return to the installed application, close the preview and use the original shortcut. Progress recorded only in the preview stays there. No reverse migration has been authorized or demonstrated.

See [the release report](../../../../verification/kinno-2.0/windows/RELEASE.md) for the exact tested builds, outstanding notices, restore evidence and replacement gates.

## Offline source and notice review

For an Inter package with a sibling `<checkpoint>-inputs/source-hashes.csv`, run [source_inventory.py](source_inventory.py) after the ZIP build. It consumes an existing package folder by name. Use a separate Cargo registry cache containing only its index and cached archives. The driver checks the pinned package binaries, both input manifests, copied resources, target and host dependencies and hand-authored [source notices](SOURCE-NOTICES.md). The output stays outside the preview ZIP.

```powershell
$ev = 'verification/kinno-2.0/windows'
$app = 'apps/desktop/windows-rust'
$id = [guid]::NewGuid().ToString('N')
$review = "release-license-$id"
$scratch = New-Item -ItemType Directory -Path "$ev/runs/release-license-dev-$id" -ErrorAction Stop
$env:CARGO_HOME = "$($scratch.FullName)/cargo-home"
$env:CARGO_TARGET_DIR = "$($scratch.FullName)/target"
$env:TEMP = $env:TMP = "$($scratch.FullName)/tmp"
$env:CARGO_NET_OFFLINE = 'true'
New-Item -ItemType Directory -Path "$env:CARGO_HOME/registry",$env:TEMP,$env:CARGO_TARGET_DIR | Out-Null
foreach ($kind in 'index','cache') {
    Copy-Item -LiteralPath "$app/target/cargo-home/registry/$kind" -Destination "$env:CARGO_HOME/registry/$kind" -Recurse -ErrorAction Stop
}
$package = 'release-comments-primary-a'
python -X utf8 -B "$app/package/source_inventory.py" $package $review
if ($LASTEXITCODE) { throw 'Source inventory failed' }
python -X utf8 -B "$app/package/test_source_inventory.py" $package $review
if ($LASTEXITCODE) { throw 'Source inventory tests failed' }
```

Read `review.json` only after the command succeeds. A changed rendering pipeline, generator or additional asset requires review and new reference evidence. The raster check reuses the exact earlier Inter master records and generated image bytes. It does not regenerate SVGs. The resulting inventory is a delivery checklist. A complete distributable source set, independent rebuild, rights review and replacement rehearsals remain separate gates.

## Offline Windows Installer authoring

[installer.py](installer.py) projects the verified x64 ZIP into Windows Installer tables. [msi_fixture.py](msi_fixture.py) writes a separate, deliberately blocked database through Windows Installer database APIs. It then reopens it read-only, compares the summary, schema, keys and every row, and rejects unexpected streams and tables. The output is static test evidence. Do not launch it or pass it to an installer. There is no production packaging mode.

Use a fresh output name for each test. The following uses the verified release-11 package and its matching historical comparison. The number 1.1.55 exercises ordering only. The database always identifies itself as a separate fixture at version 0.0.0. No replacement version has been chosen.

```powershell
$pkg = 'apps/desktop/windows-rust/package'
$tag = [guid]::NewGuid().ToString('N').Substring(0,12)
$fixture = "release-installer-$tag"
python -X utf8 -B "$pkg/installer.py" --package release-11 --reference release-preflight-04 --out $fixture --test-version 1.1.55
if ($LASTEXITCODE) { throw 'Blocked fixture authoring failed' }
python -X utf8 -B "$pkg/test_installer.py" --fixture $fixture --reference release-preflight-04 --out "release-installer-tests-$tag"
if ($LASTEXITCODE) { throw 'Installer contract checks failed' }
```

The inputs are the approved ZIP, unpacked files, checkpoint hash index, both original recovery MSI hashes and the report from [preflight.py](../../../../verification/kinno-2.0/windows/tools/release/preflight.py). Recheck the reference report and the exact file inventory when these change. Optional local dependency flags cannot clear the provenance gate. An added font, DLL or notice file requires an explicit inventory review.

The output contains a JSON plan, text tables, a blocked database and a readback report. Each generation uses fresh synthetic ProductCode and package identifiers. Only the inert KinnoPlan and KinnoUpgrade tables describe a possible future transaction. The operational upgrade table can detect related versions only. All execution sequences contain only the unconditional launch blocker. There are no payloads, embedded cabinets, custom actions, registry tables or file associations.

Preserve the two shortcut choices and any verified existing callback ownership. Block unknown processes, active data owners, unexpected paths or files and incomplete backups. The current portable runtime stores data beside its executable. An installed build needs independently verified, per-user writable storage outside the installation and legacy data trees. The [WIN-10 evidence and remaining host tests](../../../../verification/kinno-2.0/windows/RELEASE.md#win-10-offline-installer-authoring) describe the boundaries of this rehearsal.
