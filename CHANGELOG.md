# Changelog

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
