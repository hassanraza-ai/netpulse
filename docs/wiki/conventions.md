# Conventions

For every agent (and human) working on NetPulse. 2026-11-29.

## File ownership (during agent waves)

Each active agent owns an exclusive set of paths; never touch another agent's files.
If you need a change there, note it in your report instead. Current wave assignments
are recorded in decisions.md.

## Code rules

1. **No workarounds.** No TODO-hacks that bypass architecture; if blocked, report it.
2. **No `.unwrap()`/`.expect()` in daemon runtime paths** (tests may unwrap). Errors:
   `anyhow::Result` in main, `io::Result`/typed errors in collectors and modules.
3. **Logging**: `tracing` only; `warn` for recoverable, `error` for fatal, `debug` for
   per-client/per-sample noise.
4. **Protocol changes** go in `netpulse-common/src/protocol.rs`; bump
   `PROTOCOL_VERSION` on breaking changes; add serde roundtrip tests for every new
   type/variant.
5. **Tests**: pure logic (rate math, rollups, pruner, alert thresholds, procfs parsing,
   formatting) gets unit tests. Privileged paths (eBPF attach, SOCK_DESTROY) get
   compile checks + documented manual verification steps instead.
6. **Style**: match surrounding code; run `cargo fmt` and `cargo clippy --workspace`
   before finishing; frontend: `npm run check` + `npm run build` in `gui/`.
7. **Commits**: small, conventional (`feat(daemon): …`, `fix(gui): …`), only when the
   user asks or the brief says so.
8. **Wiki**: after finishing, add one dated line to `docs/wiki/progress.md` describing
   what landed; update architecture.md/environment.md if facts changed.

## Report format

End your run with: what landed (files), test/verify output, blockers, and anything the
next agent needs. Be honest about failures — a wrong "done" costs more than a delay.
