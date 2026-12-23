# Codex 0.169.0 preflight — 2026-11-25

Status: **partial; not approved for the version allowlist**. Linux, installed
`codex-cli 0.169.0`, Central at `c868ecd`. This was an isolated, no-model
probe with a fresh temporary `CODEX_HOME`; no existing credentials were used.

- `codex app-server generate-json-schema --experimental` succeeded. The
  generated schema still declares `thread/start`, `thread/resume`,
  `thread/read`, `turn/start`, command approval, user input, turn completion,
  and token usage messages. Presence alone does not establish compatibility.
- A stdio `initialize` succeeded and reported user agent version 0.169.0.
  `thread/start` with workspace-write, on-request approval, ephemeral mode,
  and model fallback disabled returned a response with the expected top-level
  thread, model, and sandbox fields. No turn was started.
- A full comparison of message shapes, a real turn through Central, and
  approval/question handling remain unverified. Do not enable 0.169.0 until
  the required capture and live verification are complete.
- `cargo test -p central-application --test recovery_dispatch
  stop_cancels_unknown_outcome_attempts` passed (1 test). This uses a fake
  gateway and does not establish the missing live proof of child termination
  for an actual `UnknownOutcome` attempt.
