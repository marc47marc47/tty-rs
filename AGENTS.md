# Project conventions

- Every first-party source file must remain at 1000 lines or fewer. Split files by responsibility; include this check in build/review verification. Do not reformat vendored SDKs to enforce the limit.
- Keep executable payloads in `bin/`, configuration in `etc/`, databases (if introduced) in `data/[DB_NAME]/`, deployment tests in `test/`, temporary work in `tmp/`, and daily logs in `logs/tty-rs_YYYYMMDD.log`.
- The root native WebView launcher is the deliberate exception to the `bin/` rule. Build on the target OS using `build.sh`, package with `pack-release.sh`, and activate with `source setenv.app`.
- MCP diagnostics must remain read-only. Preserve live observations instead of returning fabricated connection status.
- Preserve platform-specific serial capabilities; reject unavailable settings explicitly.
- Do not commit generated binaries, settings, received data, temporary work, logs, credentials, or build caches.
