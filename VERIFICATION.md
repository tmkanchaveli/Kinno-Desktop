# Windows verification

## Source checkout

The Windows x64 MSVC checkout built in release mode with the locked Cargo dependencies and no generated sign-in configuration. The library and application unit tests passed with 399 library tests, 57 application tests and one ignored test. The development machine had a populated Cargo cache.

```powershell
Set-Location windows-rust
cargo test --locked --lib --bin kinno
cargo build --locked --release --bin kinno
```

## Installed build 1.1.59

The installed Windows build used the same application sources with the configured account service. Its executable differs from the default source build. The following observations apply to that configured installation and its matching test package.

- All 112 settings passed across 52 packaged workflows, plus seven viewer workflows on isolated fixtures. One Continue Watching focus check failed during concurrent testing and passed on an isolated retry with the same build.
- The delayed list test prepared all ten genre lists before input. Nine switches made no further list requests and the following shelf stayed in place. A late Comedy response did not replace Crime.
- On a live account, three network and five genre changes were observed using Windows accessibility controls. The first three visible cards were sampled with the selected tab. The new selection and changed row appeared together in 15–31 ms. No sampled frame after the change showed the previous complete row or a blank card. Artwork settled within 123 ms.
- The live checks covered prepared lists on one system. Two captures interrupted by a change of foreground window were excluded. Uncached lists can still take longer to arrive. The app clears unrelated results while waiting.

Private profiles, account configuration, local test runs, installers and third-party runtime binaries are excluded from this repository.
