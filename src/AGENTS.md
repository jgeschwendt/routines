# src

The runner: one binary crate, std plus hotswap, unsafe only in `src/sys.rs`.

## Invariants

- Due-ness is derived—next-fire-after(last started run, schedule) ≤ now, evaluated in UTC—never matched against the current minute (`status.rs` `next_fire_of`).
- `last-run.json` is written on every exit path a run that holds the lock takes, a signal's included, and a 75 lock refusal never clobbers the owner's state (`run.rs` `finish`).
- A failed block gets at most one claude repair and one deterministic retry; the retry is the verdict, never the agent's exit code. `on_error: fail`, a claude that is missing or logged out, and the deadline each skip the retry (`run.rs` `catch`).
- `run --due` prints nothing when nothing is due: it fires every 60 seconds from launchd, so silence is the contract (`due.rs` `due`).
- `run --due` dispatches every due routine at once and waits for all: parallel dispatch unblocks routines within one sweep, but the tick lives until its slowest routine exits and launchd fires no new tick meanwhile, so one long run still holds every later sweep. A signal to the tick reaches every routine as TERM.
- `run --due` never dispatches during a macOS dark wake: the tick probes once before it dispatches, logs `defer dark-wake` with what stayed due and stops, and derived due-ness carries the routines to the next real wake (`due.rs` `dark_wake`).
- Health is derived from the runner's own parsers and state. A doc it calls `lint` is one `run` refuses (no sh or bash block, a bad `on_error`) or mis-reads (a bad `timeout` runs at 600 s, a schedule that never fires); an ack never outlives the exit it acknowledged (`health.rs` `routine`, `record.rs` `record`).
- A pause is the `paused` marker's presence, whatever it holds: the tick never dispatches a paused routine, health never calls it due, stale or failed (lint and wedged are judged first and stay red), and `run <name>` still runs it (`health.rs` `pause`).
- The watchdog is a thread: a runner killed -9 takes it along and its block runs on to its own end; the dead pid's lock is reaped by the next run.
- The runner writes the run log itself, stdout and stderr in the order printed.
