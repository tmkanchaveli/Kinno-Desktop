# Kinno Desktop

Kinno is a native Windows media player built in Rust with libmpv. Browse networks and genres, pick an episode and source, and keep playback progress separate for each viewer.

This repository contains the Windows source for the 1.1.59 development snapshot. The [Google TV app](https://github.com/tmkanchaveli/Kinno) has its own repository. There is no installer or playback DLL in this source repository.

## Build on Windows x64

Use Rust 1.95 or newer with the MSVC toolchain, Visual Studio C++ Build Tools and a Windows SDK. From the repository root, run the following in PowerShell.

```powershell
Set-Location windows-rust
cargo test --locked --lib --bin kinno
cargo build --locked --release --bin kinno
```

The executable is `windows-rust\target\release\kinno.exe` with Cargo's default target directory. The 12 files under `composeApp` are shared artwork and logo inputs. Keep them at their current paths. The Rust build uses no Gradle or JVM.

### Playback and sign-in

For playback, place a compatible x64 `libmpv-2.dll` next to `kinno.exe`. Kinno checks the [exact DLL digest](windows-rust/src/mpv/ffi.rs) before loading it. The tested build uses libmpv revision `f6c116491` with SHA-256 `07c68bb211f23a218ded0a36eb12207dc3aeb44e5318ffca6ce9dcc7c3173906`. An arbitrary build from the same revision may have different bytes.

The public build uses custom-server setup. It omits the generated project configuration used by the installed build. [build.rs](windows-rust/build.rs) explains the optional pinned configuration input. Keep credentials, local properties, and viewer files out of Git.

To run a local test from the `windows-rust` directory with a dedicated data folder, use the following command.

```powershell
.\target\release\kinno.exe --data "$PWD\target\local-viewer"
```

## Project notes

- [Windows source](windows-rust/src) and [integration tests](windows-rust/tests)
- [Verification scope and results](VERIFICATION.md)
- [Packaging notes](windows-rust/package/README.md) for maintainers with the separate evaluation workspace. Package scripts expect external checkpoints and license inventories. Regenerating the checked-in translation catalog also requires the original translation resources.

## License and credits

Kinno Desktop derives from [Nuvio Desktop](https://github.com/NuvioMedia/NuvioDesktop) and is distributed under [GPL-3.0-only](LICENSE). See the [tracker credits](TRACKER_PORT.md), [source notices](windows-rust/package/SOURCE-NOTICES.md), [font license](windows-rust/assets/fonts/LICENSE.txt) and [dependency notices](windows-rust/package/licenses). Third-party marks and resources remain subject to their respective owners' terms.
