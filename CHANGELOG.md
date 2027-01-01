# Changelog

## [0.3.1] - 2027-01-02

### Added
- `--private-only` flag for `--list-channels` prints only active private broadcast channels as `channel_id<TAB>folder<TAB>title`, where `folder` is `feed` or `archived`.

### Fixed
- `--list-channels` filters to active broadcast channels only, excluding supergroups, chats, users, and left channels, and marks `peer_cache_warmed` after a complete scan.
- `ingest_message` checks active collectible `usernames` in addition to the primary `username`.
- `warm_channel_peer_cache` returns early when `channels` is empty instead of falsely marking the cache warmed.

### Changed
- Updated `tokio` to `1.55.0` and refreshed the `rust` Docker builder base image digest (Dependabot PRs #15, #16, #17).

## [0.3.0] - 2026-12-25

### Added
- One-time bounded cold-start seed (`cold_start_seed_limit`, default `15`): channels whose ring buffer is still empty at first start get their latest posts seeded once, so a fresh feed is not empty; after the seed the daemon stays strictly passive on `stream_updates` (no history polling).
- `skip_media_only` (default `true`): media-only posts without text are skipped from the feed; set it to `false` to keep `[Photo]`/`[Document]` placeholder entries.
- `strip_trailing_promo`: trims trailing promotional lines and channel caption footers from post text before rendering.
- `/readyz` readiness probe next to `/healthz`, plus two scalar metrics: `mtproto_seeded_posts_total` (posts written by the cold-start seed) and `mtproto_ingested_posts_total` (posts ingested from the live update stream).
- Deploy workflow aligned with the `tonearm` standard: strict single-entry `SHA256SUMS` verification, SLSA provenance pinned to the repository, tag ref, and the `release.yml` signer workflow, upload to `$HOME/tg-mtproto-rss.upload` (no `/tmp`), atomic zero-wildcard sudoers staging, baseline-aware `/readyz` health polling, and `systemctl show`-only rollback diagnostics.

### Fixed
- Deploy health-check default corrected from the stale port `18140` to `18106` (`HEALTH_BASE_URL`, default `http://127.0.0.1:18106`).

## [0.2.2] - 2026-12-20

### Security
- Upgraded container build stage to `rust:1.100-trixie` and runtime stage to `gcr.io/distroless/cc-debian13:nonroot` (digest-pinned) to eliminate Debian 12 `libc6` (`CVE-2026-136270`) and `libssl3` (`CVE-2026-84782`) findings caught by the pre-push Trivy gate.
- Added a CI `docker-verify` job that builds the container image, verifies `USER 65532:65532` and `--version`, and runs Trivy on every push and pull request.

## [0.2.1] - 2026-12-20

### Added
- Multi-stage distroless `Dockerfile` (`gcr.io/distroless/cc-debian12:nonroot`, digest-pinned, non-root `65532:65532`, `cargo-auditable`), hardened `compose.yaml`, and Zero-TOCTOU multi-arch (`linux/amd64`, `linux/arm64`) GHCR release workflow.
- Native `--version` and `--healthcheck` CLI flags for container health probes without shell or `curl`.
- Integration guide `docs/integrations/miniflux-freshrss.md`, `SUPPORT.md`, and cross-links to related projects.

## [0.2.0] - 2026-12-18

### Security
- Encrypt `session.json` at rest using Encrypt-then-MAC (`ChaCha20` + `HMAC-SHA256`) with a 64-hex-char `TG_SESSION_KEY`, rejecting plaintext sessions in daemon mode and allowing legacy migration only in `--login`.
- Hold an exclusive advisory lock (`session.json.lock`) to prevent concurrent access (`AUTH_KEY_DUPLICATED`).
- Stop with exit code `78` (`RestartPreventExitStatus=78` in systemd) on fatal auth/config errors (`AUTH_KEY_DUPLICATED`, `AUTH_KEY_UNREGISTERED`, `SESSION_REVOKED`, `USER_DEACTIVATED`, `USER_DEACTIVATED_BAN`, bad `TG_SESSION_KEY` or MAC failure).

### Added
- Explicit `FLOOD_WAIT` / `FLOOD_PREMIUM_WAIT` handling with random jitter, realistic `ConnectionParams`, one-time channel peer-cache warmup (`peer_cache_warmed`), and cancellation-safe periodic `pts` sync every 60 seconds.
- `Update::MessageEdited` handling, public `https://t.me/<username>/<msg_id>` links, UTF-16 offset HTML conversion for Telegram entities (blocking non-`http(s)` schemes), read-time album merging (`grouped_id`) with stable `<guid>`, and media-only placeholders.
- `LICENSE-APACHE` file to match `MIT OR Apache-2.0` dual licensing, plus explicit userbot ToS ban-risk documentation in `README.md` and `README.ru.md`.

### Changed
- Migrated timestamp formatting from `chrono` to `jiff`.

## [0.1.0] - 2026-12-17

### Added
- Passive MTProto Telegram-to-RSS bridge on `grammers` 0.12 with SOCKS5 proxy support and SQLite ring-buffer storage.
- Echo-free 2FA login (`rpassword`), `0600` session file permissions, fail-closed Bearer auth, and hardened non-root systemd unit.
- GitHub Actions CI, security scanning, and SLSA provenance release workflows.
