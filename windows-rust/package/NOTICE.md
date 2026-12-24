# Private Kinno Windows evaluation build

Kinno is derived from Nuvio. The application license is in [Kinno GPL 3.0](licenses/Kinno-GPL-3.0.txt). The inherited tracker implementation and resources credit [NuvioMobile-Enhanced](https://github.com/luqmanfadlli/NuvioMobile-Enhanced/tree/30da4fe36902b014416bede9d0c7e986d28cfb06) as recorded in the desktop repository's TRACKER_PORT.md. This notice does not imply that every legacy integration is present or supported in the preview.

The retained libmpv build reports v0.40.0-465-gf6c116491. The [matching upstream copyright file](licenses/mpv-Copyright.txt), [GPL text](licenses/mpv-LICENSE.GPL.txt), [LGPL text](licenses/mpv-LICENSE.LGPL.txt) and [revision and hash inventory](licenses/mpv.json) are included. These files describe the upstream project. The precise build configuration, source bundle, library licenses and codec provenance require separate review.

When required by the executable, the private build includes Microsoft Visual C++ runtime vcruntime140.dll from the x64 Visual Studio Build Tools redistributable directory, copyright Microsoft Corporation. Verify applicable distribution terms before release.

Inter Regular, SemiBold and Bold are embedded unmodified from [Inter v4.1](https://github.com/rsms/inter/releases/tag/v4.1). Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter). These fonts remain under the [SIL Open Font License 1.1](licenses/Inter-OFL-1.1.txt). The [font inventory](licenses/fonts.json) identifies each original file and its source archive.

Service marks, logos and media assets belong to their respective owners. Retain the associated project provenance and verify permissions.

The epaint_default_fonts entry in the inventory lists Hack Regular, emoji-icon-font, Noto Emoji Regular and Ubuntu Light. Each font has a separate notice from the exact crate archive. The Hack notice also covers the original Bitstream Vera and DejaVu contributions.

For builds listing rquickjs 0.15.0, the Rust wrapper, core and system bindings share the MIT license of Mees Delzenne and the Rquickjs Contributors. The rquickjs-sys archive supplies the separate QuickJS-NG 0.18.0 MIT license covering work by Fabrice Bellard, Charlie Gordon, Ben Noordhuis and Saúl Ibarra Corretgé. Its source_notices entries in the [inventory](licenses/crates.json) include the C atomics attribution to Marcin Kolny and the Unicode License v3 for the compressed tables. The WASI notice is preserved from the archive for reference. The Windows build excludes the WebAssembly runtime.

The [Windows dependency inventory](licenses/crates.json) records license expressions and archive hashes for normal Cargo dependencies. Each text hash resolves to a file under licenses/texts. Where packages omit workspace license files, upstream_texts records their exact upstream URL, revision and text hash. The [outstanding notice audit](licenses/pending.json) lists these supplements and other open checks. Build dependencies and procedural macros are outside this inventory. The preview has no public release approval.
