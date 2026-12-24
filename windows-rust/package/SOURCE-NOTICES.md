# Windows source and build notices

Keep this record with the source inventory for the private Windows evaluation. The package notice, upstream copyrights and license texts remain in the preview ZIP. This supplement covers the copied application inputs, generated resources, procedural macros and additional build dependencies. It grants no publication or replacement approval.

## Reading the inventory

- `source-inventory.json` names the exact input tree, source-file hashes, locked registry archives and target. Every Cargo entry identifies one version, license expression, feature sets and archive SHA-256. URLs are source locators. The audit uses the local checked archives only.
- For target crates use the package's `licenses/crates.json` and `licenses/texts`. For macros and additional build dependencies, each `texts`, `source_notices` or `apache_license_companion` hash resolves to `texts/<hash>.txt` beside the source inventory. Build roles describe Cargo graph membership. Generated output can retain material from build inputs.
- `assets.json` links direct resources to their Rust includes and SVG masters to the eight raster sizes found in the executable. An exact file match establishes which asset was used. Obtain and retain the applicable grant or brand terms for each external mark and media asset before publishing.

## Attribution to retain

The Waterline shader in `windows-rust/src/waterline.frag` credits the capsule, height and two-light design to Nimbus UI by guglielmogiannattasio.it. The preserved desktop references are `KinnoWaterlineMotion.kt` and `KinnoWaterlineIndicator.desktop.kt`. Confirm distribution rights for this adaptation.

The 15 studio network identities are mapped in `windows-rust/src/labels.rs`. Other service marks include Emby, Jellyfin, Trakt, Simkl, MDBList, AniList, PublicMetaDB, WeTrakr and TMDB. Keep source provenance and permission records for these marks, the Kinno identity and the studio, arena and stadium media. Inter retains its own SIL Open Font License 1.1 and the original release member hashes. Viewer-imported subtitle fonts are private profile data and must stay outside release artifacts.

The build uses gl_generator 0.14.0 and khronos_api 3.1.0. The source headers credit Brendan Zabarauskas and the gl-rs developers and the XML notices credit The Khronos Group Inc. The supplementary texts preserve the Rust headers, Khronos notices and ANGLE references from those exact archives. The accompanying Apache 2.0 text comes from the separately recorded standard license copy in the desktop package inputs. The generator clients in glutin_egl_sys 0.7.1 and glutin_wgl_sys 0.6.1 request EGL and WGL. Neither asks for the optional ANGLE extensions. The archived ANGLE extension XML references a separate BSD-style license. Resolve its exact origin and terms before redistributing the source archive.

## Delivery hold

Prepare an independently reproducible source set from the inventory, including the application sources, platform assets, generated-code inputs, dependency archives, build and installation scripts, applicable modifications and toolchain instructions. Audit compiler/runtime attribution and Microsoft redistributable eligibility. Obtain the exact libmpv and linked-library sources, codec and build options, patches, license notices and any required relinking materials. Review the combined source and binary delivery terms and verify a clean build and offline recovery on an independent Windows host. Keep the preview private until those reviews and the remaining product gates are complete.
