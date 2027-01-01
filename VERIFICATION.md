# Windows verification

## Source checkout

The Windows x64 MSVC checkout built in release mode with Rust 1.95, the locked Cargo dependencies and no generated sign-in configuration. The 1.3.2 source build passed 451 library tests and 84 application tests. Four opt-in tests were excluded. The development machine had a populated Cargo cache.

```powershell
Set-Location windows-rust
cargo test --locked --lib --bin kinno
cargo build --locked --release --bin kinno
```

## Windows 1.3.2

The Windows x64 executable in Setup has SHA-256 `af8a449b01dea38ade7ca251eb590ddf27898742db5ae4315bd755df175bb9e8`.

- A local test tracker received start, pause and stop events from the packaged executable. The test checked retry, cancellation, profile isolation, restart and revoked permissions. Kinno kept uncertain reports for review without replaying them.
- Regression tests cover automatic reporting behind held events, manual edits, completion during credits, incomplete positions and clock rounding. For titles at least 121 seconds long, Kinno accepts end samples up to 10 ms past the runtime. Larger overruns retain the existing checks.
- The same sync changes were verified before the version bump on a local 1.3.1 build. A live Trakt refresh confirmed watched episodes and Continue Watching showed one next episode per series. The 1.3.2 delivery test used a simulated account.
- Setup passed 39 Windows Installer condition checks. Both external dependencies downloaded with their expected SHA-256 digests. The 1.3.1 updater recognized a simulated 1.3.2 release, rejected a corrupt download and accepted the matching inert file.
- In Windows Sandbox the MSI from the published 1.3.1 installer upgraded to the MSI from 1.3.2. All 165 files, both shortcuts and a single product registration were verified. Two test viewers kept their settings, saved titles and playback progress through upgrade and uninstall. The unsigned Setup launcher was inspected separately.

## Windows 1.3.1

The Windows x64 executable in Setup has SHA-256 `063beb0b86583b75d3a8d07739e3995ed2b0e4ad4a24015d4aba921d16851668`. It matches the optimized build used for the following playback checks.

- With autoplay off, real video from a local test server played episodes 1 → 2 → 1 → 2 → 3 → 2. Mouse and keyboard controls worked. A 60-second bookmark resumed at 60.042 seconds. The other test viewer's progress stayed separate.
- Player checks covered the first and last episode, keyboard focus, accessible names, narrow and wide layouts, full screen, picture-in-picture and auto-hide. Opening the captions and party menus preserved navigation. No live watch party was involved.
- When the provider returned a partial episode list, the player enabled Next after new metadata arrived. It requested episode 11 once and kept episode 10 unfinished. End-of-episode keyboard selection and a series finale without a successor also passed.
- Setup passed 30 Windows Installer condition checks. The extracted application matched all 165 files in the release inventory. Both external download URLs returned the expected bytes and SHA-256 digests.
- In an isolated Windows session, the MSI upgraded 1.3.0 to 1.3.1, then passed uninstall and recovery to 1.3.0. Checks covered 165 files, both shortcuts and a single product registration. Two test profiles retained their settings, saved titles and viewing progress. This exercise ran the MSI inside Setup. The unsigned Setup launcher was inspected separately.
- The 1.3.0 update checker recognized a simulated 1.3.1 release, rejected a corrupted download and verified the matching test file. The test file was inert.

These checks focus on episode navigation and packaging. The full settings and live account results below belong to 1.3.0.

## Windows 1.3.0

The installed Windows x64 executable has SHA-256 `bacd6f60f1037bca5c967ad94d8b2a386c998708e79c48f625e27a87f90916f5`. The standalone test package and Setup image contain the same executable. The full development suite passed 725 tests with 11 opt-in cases skipped. The separate 1.3.0 source checkout passed 448 library tests and 84 application tests, with four opt-in tests skipped.

### Installation and settings

- On the main PC, Setup upgraded 1.2.0 to the first 1.3.0 build. After two Trakt corrections, the final installer replaced the earlier build of the same version. The dependencies were already staged. All 165 installed files matched, both shortcuts targeted the new executable and the desktop shortcut reopened Kinno. Protected viewer data matched byte for byte before launch.
- In a separate Windows environment, the final MSI upgraded 1.2.0 and passed uninstall and manual recovery with two test profiles. The guest tested Windows Installer directly. Application control there blocked the unsigned outer installer in an earlier test. Managed computers can restrict unsigned software.
- All 112 settings passed across 52 isolated workflows, plus seven account workflows and four additional switch checks. The Live TV test timed out on the playlist form in the parallel run. Its three settings passed on an isolated repeat using the same executable.

### Playback and Trakt

- The final executable played a controlled HTTP stream for 45.5 seconds at normal speed. All 10 picture samples advanced. Across 92 probes there were no reported frame drops, sampled buffering or save errors. Audio and caption changes worked, and playback resumed within 84 ms of the saved position.
- The first build ran a 165.5-second controlled HTTP test with 34 advancing picture samples and no reported dropped frames or sampled buffering. Local, downloaded and HTTP playback resumed within 84 ms. Peak private memory was about 4.1 MiB higher than 1.2.0 and CPU time increased in the matched interval. These tests cannot rule out brief stalls, establish long-session stability or predict third-party streaming performance.
- Five provider scenarios covered backup choice, retry limits, rate limits and cancellation. Simulated storage failures retained committed progress. Isolated tracker tests covered incomplete history, retry, reset, rewatch, viewer separation and interrupted delivery.
- A sub-1% stop survived a restart at exactly 1,833 ms locally. A later 42% stop reached a test service with no backlog. On a linked account, a full Trakt read and repeated History refreshes confirmed a watched episode and a separate local bookmark. Continue Watching showed the unfinished episode once and excluded the completed one. Two matching completion conflicts cleared without changing saved playback positions.

### Artwork

On the first build, three controlled cold runs per path and version measured the time to load 60 posters. Median time during an interrupted load fell from 1,999 ms to 1,324 ms. With no interruption it fell from 1,815 ms to 1,210 ms. Network, genre, featured and collection checks used isolated data. The final changes were limited to Trakt and its tests. Real provider and network times will vary.

## Windows 1.2.0

The configured x64 release executable has SHA-256 `70d4bf2e67b8343d0de2d8f14ef9e3fa4ef5b8420367393c63e40d4ee046cd2e`. The development build passed 703 tests. Eleven opt-in cases were excluded from that count. The configured build, its packaged test copy and the application extracted from Setup share the executable hash.

The public checkout built in release mode without account configuration. Its library and application suites passed 510 tests, with four opt-in tests excluded. These suites overlap the development tests.

On a Windows PC, the final installer replaced an earlier test build of 1.2.0 after that build was uninstalled. All 165 installed files matched the verified package. Both shortcuts pointed to the installed application. The protected profile files matched the backup byte for byte after installation and on first launch. This check used the locally prepared dependencies. It does not establish that every Windows configuration can download them or upgrade successfully.

### Catalog matching

- On the installed release, each of two previously duplicated series returned one search result after the providers finished responding. Each **More like this** row showed 20 different Trakt suggestions without an ID conflict warning. The visible posters loaded. We checked all 20 labels in each row through Windows accessibility controls.

- Two providers supplied four listings for two series. Search returned one result for each exact title. Home, Networks, Genres, Library and a personal folder showed two titles. History kept the four separate episodes. The original eight progress entries were unchanged after reopening the saved data. Removing one title from the test folder left one visible member and preserved all library entries.
- A second test kept an unrelated series and a movie with the same name and year. A delayed metadata check combined just the verified pair. Repeating the search reused the response. The chart test kept the original positions of the first and third listings.
- A test recommendation page had one conflicting match and three valid matches. All three valid posters appeared. Conflicting IDs still block unsafe imports. Two public recommendation pages were also replayed against the matching code during development. Both returned 20 distinct suggestions.

### Navigation and artwork

- All 112 distinct settings passed across 52 packaged workflows. Seven separate viewer scenarios also passed. The first run passed 106 settings. Four workflows stopped after incomplete simulated mouse releases. Running those workflows separately passed the remaining six settings with the same executable and assertions. The tests used isolated profiles and controlled inputs. They cannot cover every external provider or hardware configuration.
- Checked the portrait chooser at three widths, including 390 px. The tests covered refreshing the directory, choosing a locked viewer, backing out of PIN entry, switching accounts and restoring portraits.
- Checked movie and series rankings across two sources at 1400 and 480 px. The source position remains visible and accessible even when a preceding listing cannot be resolved. Selecting a rank opens the correct title. Browse still reaches titles beyond the first ten.
- At 32 covers, six repeated checks found no loaded cover reverting to a blank tile. All five built-in collections opened from Library. Only Featured remained on Home in the test profile.
- On the final installer, Featured requested five covers before the row entered view. A local server delayed each image by 550 ms. All three measured covers were painted in the first sample after scrolling, at 378 ms. All three stayed visible through 1,260 ms with no further requests. Before the change, those covers remained blank through 577 ms. Preparing the extra cards used about 8.4 MiB more texture memory in this test, within the existing 72 MiB limit.
- During development, switching from Movies to Series while images were loading brought the first series poster into view in 275 ms, down from 1,237 ms before tuning the loader. All 60 appeared in 2,017 ms, down from 3,717 ms. These are median sampled times from three runs per build on one PC using a local server with a 110 ms delay per image. When the previous page was already complete, the median first poster changed from 134 to 181 ms, and all 60 from 2,609 to 1,838 ms. A later change prepared nearby collection covers on Home. Live results depend on providers and caches.
- Checked the transparent toolbar against eight matched areas of scrolling content on Home and Details. The first automated scroll in Details moved too little to align the comparison. The repeat passed at both widths with the original criteria. Compared supplied cast images against rendered portraits and verified the fallback when no photograph exists. The tests also covered crew credits and hiding a section.
- Changing the stream startup timeout from 15 to 5 seconds took effect after restart. A second viewer kept the 15-second default. Reset restored the original delay.
- Four new settings were exercised separately. Premiere visibility, the unattended playback prompt, tray downloads and automatic update checks passed. The tests used isolated profiles and controlled inputs. This does not cover every provider, language or device.
- Checked the open and collapsed menu, keyboard and pointer navigation, focus return, search, catalog selection, library removal, movies, series and settings at 1680 × 960 and 456 × 690. Also checked the short window at 390 × 320. Windows accessibility checks covered the control names and states, a settings editor and playback.
- Checked all 18 appearance and 10 title and episode controls. Language tests sampled French and Arabic with a reset to the device language. Secondary labels can still fall back to English. The spoiler check compared watched and unwatched thumbnails. Only the unwatched images changed.
- Prepared 15 Networks lists and 10 Genres lists with controlled servers. The first captures after two prepared network switches and nine genre switches showed artwork on all 41 measured cards. The 12 image regions that also had a later comparison matched pixel for pixel. A deliberately uncached network took 938 ms to show its titles. Delayed replies left the current selection intact. Nine images for the next catalog row were ready before scrolling. Revealing that row made no additional image requests.
- Verified the Windows icon at nine sizes in the application and Setup. The logo tile had the same charcoal background at 1,248 edge samples.
- Checked 30 forward and back clicks across short and wide rows, both limits, wheel scrolling and keyboard focus. The horizontal scrollbar was removed. Individual watch progress bars remain.
- Tested recommendation artwork with a Trakt address missing its prefix, an existing title without an image and an unacceptable host that required a fallback. All three expected images rendered in both packaged copies. Returning from Details restored focus to the selected recommendation.
- With seven 1440 × 810 episode stills, the decoded textures occupied 5,225,472 bytes after resizing, down from 32,659,200. The denser Home view used more texture memory in a separate preload fixture. Neither measurement represents whole-process memory.

### Progress and playback

- During development, one 18-second offline test recorded a 766 ms delay in a measurement and 17 dropped frames while another playback test was active. The origin was already disconnected. With the same build and a fresh copy of the same download, the isolated repeat recorded no drops and a longest measurement of 62 ms. Both runs restored the bookmark within 84 ms. The cause of the interruption in the concurrent run remains unconfirmed.

- The final package played a local file for 18 seconds, an offline download for 18 seconds and a controlled HTTP stream for 165 seconds at normal speed. There were no dropped frames, buffering samples or failed saves. After reopening, the differences from the saved positions were 83, 84 and 83 ms respectively. From seconds 30 to 165 of HTTP playback, private memory went from 684.1 to 685.1 MiB and the working set from 396.5 to 400.2 MiB. All connections closed. These short runs do not establish long-session stability or real-provider performance.
- On the installed release, two inbound Trakt refreshes reported that viewing progress was up to date. Both advanced the sync time. The first checked account activity and the repeat reused that check. The episode following the latest watched one appeared exactly once in Continue Watching. All titles in the row were distinct. No saved progress or unrelated viewer changed during the refreshes, and existing conflicts remained available for review. This check sent no test play to Trakt.
- A rewatch of episode 3 preserved a 14.042-second resume in episode 8 with the furthest-episode preference enabled. Future premieres opened Details. Checks included restart, reset and a second viewer.
- Trakt fixtures covered interrupted responses, cache reuse, episode identifiers, rewatch resets and mismatched viewers. A mismatched viewer triggered no progress reads or list refreshes.
- Exercised error recovery, chapter detection, unattended playback and the 60-second confirmation timeout. The dialogue test corrected offsets in both directions by 1.25 seconds and declined uncertain matches. A public studio trailer played in this package and returned without adding watch progress. The provider refused playback on a prior attempt during development.
- Checked an isolated two-viewer Watch Party. Both players reached the same position after seeking. Tested restricted controls, chat, reconnect, leaving and ending the room.
- Windows shell checks used isolated downloads and a private tray fixture. Update tests used a controlled server. They covered opt-out, cancellation, rejected downloads and staging a verified file. The staged test file was never executed.

## Installed build 1.1.59

The installed Windows build used the same application sources with the configured account service. Its executable differs from the default source build. The following observations apply to that configured installation and its matching test package.

- All 112 settings passed across 52 packaged workflows, plus seven viewer workflows on isolated fixtures. One Continue Watching focus check failed during concurrent testing and passed on an isolated retry with the same build.
- The delayed list test prepared all ten genre lists before input. Nine switches made no further list requests and the following shelf stayed in place. A late Comedy response did not replace Crime.
- On a live account, three network and five genre changes were observed using Windows accessibility controls. The first three visible cards were sampled with the selected tab. The new selection and changed row appeared together in 15–31 ms. No sampled frame after the change showed the previous complete row or a blank card. Artwork settled within 123 ms.
- The live checks covered prepared lists on one system. Two captures interrupted by a change of foreground window were excluded. Uncached lists can still take longer to arrive. The app clears unrelated results while waiting.

Private profiles, account configuration, local test runs, installers and third-party runtime binaries are excluded from this repository.
