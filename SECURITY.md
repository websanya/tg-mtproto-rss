# Security Policy

## Reporting a Vulnerability

Report all vulnerabilities through [GitHub Private Vulnerability Reporting](https://github.com/websanya/tg-mtproto-rss/security/advisories/new). You can also open the repository's **Security** tab and select **Report a vulnerability**.

**Never report a vulnerability in a public issue, pull request, or discussion.**

Please include:

- The affected version or commit
- A description of the issue and its potential impact
- Steps to reproduce, or a minimal proof of concept
- Relevant configuration and logs, with all secrets removed

Do not attach `session.json`, `TG_SESSION_KEY`, `TG_RSS_TOKEN`, `api_hash`, login codes, 2FA passwords, or private channel content.

## Supported Versions

Only the latest release branch is supported with security fixes. Older release branches are not supported. Please check whether the issue reproduces on the latest release before reporting it.

## Security Boundaries

This project runs as a Telegram user client (userbot), so its session grants access to the associated account.

- **Session storage:** `session.json` is encrypted at rest with ChaCha20 and authenticated with HMAC-SHA256 (Encrypt-then-MAC), using a 64 hex character `TG_SESSION_KEY`. File permissions are enforced as `0600`.
- **Feed authentication:** `TG_RSS_TOKEN` is required for `/feed/:slug`. Access fails closed when the token is not configured.
- **Network exposure:** The service binds to loopback (`127.0.0.1:18106`) by default. It is intended for local or private VPN readers, not as a public multi-tenant service.

Session encryption does not protect against an attacker who can obtain `TG_SESSION_KEY` or control the running process or host. Keep the key, the token, and the session file private. If you change the bind address or expose the service through a proxy, you are responsible for TLS and network access controls.

Examples of issues in scope include session decryption or integrity bypass, feed authentication bypass, leakage of secrets, and unsafe HTML generated from Telegram content.

If you suspect that your session has been compromised, terminate it from Telegram's active sessions list, then rotate `TG_SESSION_KEY` and `TG_RSS_TOKEN` and log in again.

## Disclosure

Please keep the details private until a fix is available and disclosure has been coordinated with the maintainer.
