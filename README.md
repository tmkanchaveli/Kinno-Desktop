# Kinno Desktop

Kinno is a native Windows media player built in Rust with libmpv. Browse networks and genres, pick an episode and source, and keep playback progress separate for each viewer.

## Install Kinno 1.3.2

[Download Kinno for Windows x64](https://github.com/tmkanchaveli/Kinno-Desktop/releases/download/v1.3.2/Kinno-1.3.2-Windows-x64-Setup.exe) · [Release notes and checksums](https://github.com/tmkanchaveli/Kinno-Desktop/releases/tag/v1.3.2)

Close Kinno and run Setup on Windows 10 or 11. You can install it for the first time or upgrade directly from 1.1.59, 1.2.0, 1.3.0 or 1.3.1. Setup needs an internet connection and administrator permission to install the player, libmpv and any missing Microsoft Visual C++ runtime. The installer is unsigned, so Windows may show an unknown publisher warning.

Open **Kinno** from the Start menu or desktop. The installer includes the default Kinno sign-in service. To refresh a linked Trakt account, select Trakt for your profile’s progress, then go to **Menu → History → Refresh from Trakt**. Sending watch activity back to Trakt is a separate choice.

## What's new in 1.3.2

- New automatic Trakt reports can go through while earlier automatic reports for the same account await review. Existing reports that Kinno cannot identify as automatic still need review.
- When you stop during the credits and both Kinno and Trakt mark the episode watched, Kinno keeps the local timestamp without flagging a conflict in the final 5% of playback.
- A saved position a few milliseconds past the end of a movie or episode no longer blocks profile sync.

## Episode controls in 1.3.1

Use **Previous episode** and **Next episode** on either side of Play/Pause to switch episodes, even with autoplay off. Kinno saves your place before switching. If it needs a source, it opens the picker for the episode you chose.

The buttons also work in compact windows, full screen and picture-in-picture. Unavailable directions dim, and keyboard navigation skips them. In narrow windows, the ten-second jumps are available under **More**. Movies and live channels keep their own controls.

## Highlights from 1.3.0

- Kinno saves progress in the background while you watch. Closing the player or switching viewers still finishes pending saves.
- Trakt can match episodes across verified catalog IDs. If a history refresh stops halfway, the last complete history stays available while you retry. Stops below 1% keep your place locally without holding up later Trakt updates.
- Stream recovery tries a backup when available and limits retries. Switching sources keeps your place.
- Home prepares more artwork together so posters fill in sooner during scrolling.

### If Trakt updates are waiting

Open **Settings → Watch trackers → Trakt → Review changes**. Check the episode and position before sending a saved change. Discarding a waiting report keeps the local viewing progress. After an interrupted send, check Trakt before retrying to avoid a duplicate.

The [Google TV app](https://github.com/tmkanchaveli/Kinno) has its own repository.

## Build on Windows x64

Use Rust 1.95 or newer with the MSVC toolchain, Visual Studio C++ Build Tools and a Windows SDK. Make `rc.exe` or `llvm-rc.exe` available on your PATH to embed the Windows icon. From the repository root, run the following in PowerShell.

```powershell
Set-Location windows-rust
cargo test --locked --lib --bin kinno
cargo build --locked --release --bin kinno
```

With Cargo's default target directory, the executable is `windows-rust\target\release\kinno.exe`. All artwork and logo inputs ship in `windows-rust\assets`. You can build the app without Gradle, a JVM or a separate Compose checkout.

This repository covers Windows and its tests. Separate platform packaging and local diagnostics are excluded.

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
