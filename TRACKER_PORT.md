# Additional tracker integrations

The AniList, WeTrakr and PublicMetaDB implementations and their resources are adapted from [NuvioMobile-Enhanced](https://github.com/luqmanfadlli/NuvioMobile-Enhanced/tree/30da4fe36902b014416bede9d0c7e986d28cfb06), commit `30da4fe36902b014416bede9d0c7e986d28cfb06`. The upstream repository and this project use GPL-3.0; the original project license remains in `LICENSE`. Preserve that attribution and the applicable license when distributing this derivative.

The port retains Desktop's existing tracking registry, source selection and ratings UI. The imported providers supply library, watched history, progress, scrobbling and ratings through the existing capability ports. `DesktopCompatibleRatingProvider` adapts the donor's scoped rating API to Desktop's existing `TrackingRatingProvider`; it does not replace the existing Simkl/MDBList rating implementation.

## Configuration

Configure these build values in local properties or the build environment:

- `ANILIST_CLIENT_ID`: your registered AniList application's public client ID.
- `ANILIST_REDIRECT_URI`: defaults to `nuviofork://auth/anilist`; it must match the registered application's redirect URI and the installed desktop URI handler.
- `WETRAKR_CLIENT_ID`: your registered WeTrakr application's public client ID.

The client IDs default to empty, so unconfigured providers explain that configuration is missing. The donor application's IDs are not embedded in this fork. PublicMetaDB accepts the user's API key in its connection dialog.

AniList uses its documented implicit-token callback flow, with a cryptographically generated per-attempt OAuth state value. A callback must match the pending profile and state and be within the pending window; stale, replayed and cross-profile callbacks cannot complete a new login. The callback fragment must be preserved by the desktop URI handler. Live provider authorization still requires validation with the registered fork client.

## Storage and verification scope

New desktop provider credentials and snapshots use `DesktopStorage` with profile-scoped keys, consistent with the existing desktop MDBList integration. The Windows fork now encrypts these files with account-bound DPAPI and migrates legacy plaintext at the storage boundary. macOS/Linux retain the inherited local properties format; their credential-vault integration has not been added or verified. Android/iOS source actuals retain the donor's protected credential storage.

The added `*AuthIsolationForkTest` suites use memory persistence and synthetic tokens. They cover profile changes, stale responses, reconnects, credential rotation, expiry, failed durable writes, account cleanup and AniList nonce validation. They do not contact tracker APIs or establish actual account synchronization, playback scrobbling or device behavior.

## Desktop callback handoff

A per-user file lock now admits one desktop process for this app data directory. A later launch forwards its URL arguments over authenticated IPv4 loopback and exits before loading account storage. The ephemeral endpoint token is protected by owner-only Windows ACLs or POSIX permissions; callback fragments never go to disk or logs. Pending URLs wait until cached profiles load, then reach the existing auth registry on the desktop event queue. The bridge uses JDK APIs without an additional dependency and fails closed if it cannot coordinate with an existing owner.

AniList's persisted pending nonce and profile/account guards remain authoritative after forwarding. Tests cover the auth store and the IPC transport separately; real browser authorization still requires the fork's own AniList client ID and OS URI registration and has not been performed.
