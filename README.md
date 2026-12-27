# Kinno Desktop

Kinno is a native Windows media player built in Rust with libmpv. Browse networks and genres, pick an episode and source, and keep playback progress separate for each viewer.

## Install Kinno 1.2.0

[Download Kinno for Windows x64](https://github.com/tmkanchaveli/Kinno-Desktop/releases/download/v1.2.0/Kinno-1.2.0-Windows-x64-Setup.exe) · [Release notes and checksums](https://github.com/tmkanchaveli/Kinno-Desktop/releases/tag/v1.2.0)

Close Kinno and run Setup on Windows 10 or 11. It supports a fresh installation or an upgrade from 1.1.59. Setup needs an internet connection and administrator permission to install the player, libmpv and any missing Microsoft Visual C++ runtime. The installer is unsigned, so Windows may show an unknown publisher warning.

Open **Kinno** from the Start menu or desktop. The installer includes the default Kinno sign-in service. To refresh a linked Trakt account, select Trakt for your profile’s progress, then go to **Menu → History → Refresh from Trakt**. Sending watch activity back to Trakt is a separate choice.

## What's new in 1.2.0

- Choose a profile from the new portrait grid. Open the menu next to the Kinno logo to reach Explore, History, Downloads, Live TV and Sports.
- Home shows rankings on Top 10 movie and series rows. Networks, Featured and Genres keep their places. Services, Franchises, Decades and the second genre collection are available in Library.
- Page through rows with the arrow buttons or keyboard. Kinno now loads posters for Trakt recommendations that arrive without artwork links in the usual format.
- Filter Explore by catalog or type. Badges identify movies and series on the artwork. Switching lists while images are loading now leaves fewer old requests in the way.
- Search and catalog rows show one card when providers list the same movie or series under different verified IDs. Remakes and unrelated titles with the same name stay separate. A conflicting recommendation no longer takes down the rest of **More like this**.
- Details shows a shorter banner, cast portraits and directing and writing credits when available. The toolbar stays transparent as you scroll through Home and Details.
- Find playback, language and navigation preferences in Quick settings, or press **Ctrl+F** in Settings to search.
- Continue Watching and Trakt handle rewatches, episode matching and upcoming premieres. Kinno can recover from expired stream links, play trailers in the app and match subtitles to dialogue.
- An unattended autoplay prompt helps prevent overnight playback. Optional background downloads keep running in the Windows tray.

The [Google TV app](https://github.com/tmkanchaveli/Kinno) has its own repository.

## Build on Windows x64

Use Rust 1.95 or newer with the MSVC toolchain, Visual Studio C++ Build Tools and a Windows SDK. Make `rc.exe` or `llvm-rc.exe` available on your PATH to embed the Windows icon. From the repository root, run the following in PowerShell.

```powershell
Set-Location windows-rust
cargo test --locked --lib --bin kinno
cargo build --locked --release --bin kinno
```

The executable is `windows-rust\target\release\kinno.exe` with Cargo's default target directory. The 12 files under `composeApp` are shared artwork and logo inputs. Keep them at their current paths. The Rust build uses no Gradle or JVM.

### Playback and sign-in

For playback, place a compatible x64 `libmpv-2.dll` next to `kinno.exe`. Kinno checks the [exact DLL digest](windows-rust/src/mpv/ffi.rs) before loading it. The tested build uses libmpv revision `f6c116491` with SHA-256 `07c68bb211f23a218ded0a36eb12207dc3aeb44e5318ffca6ce9dcc7c3173906`. An arbitrary build from the same revision may have different bytes.

Building this checkout on its own uses custom-server setup. The generated project configuration for the distributed installer is omitted. [build.rs](windows-rust/build.rs) explains the optional pinned configuration input. Keep credentials, local properties, and viewer files out of Git.

To run a local test from the `windows-rust` directory with a dedicated data folder, use the following command.

```powershell
.\target\release\kinno.exe --data "$PWD\target\local-viewer"
```

## Project notes

- [Windows source](windows-rust/src) and [integration tests](windows-rust/tests)
- [Verification scope and results](VERIFICATION.md)
- [Packaging notes](windows-rust/package/README.md) for maintainers with the separate evaluation workspace. Package scripts expect external checkpoints and license inventories. Regenerating the checked-in translation catalog also requires the original translation resources.

## License and credits

For missing episode stills on recent releases, Kinno can look up the show by its public IMDb identifier using [TVmaze](https://www.tvmaze.com/api). TVmaze supplies the supplemental episode data under CC BY-SA.

Kinno Desktop derives from [Nuvio Desktop](https://github.com/NuvioMedia/NuvioDesktop) and is distributed under [GPL-3.0-only](LICENSE). See the [tracker credits](TRACKER_PORT.md), [source notices](windows-rust/package/SOURCE-NOTICES.md), [font license](windows-rust/assets/fonts/LICENSE.txt) and [dependency notices](windows-rust/package/licenses). Third-party marks and resources remain subject to their respective owners' terms.
