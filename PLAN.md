# beanstalkd-rs — Implementation Plan

Each plan is sized for **≈30 minutes of focused work**, ends with a runnable/verifiable artifact (compile + test), and explicitly lists:

- **Goal** — what gets implemented.
- **Rust learnings** — concepts exercised in that step.
- **Crates to use** — to reduce boilerplate and stay idiomatic.
- **Exit criteria** — when the plan is "done".
- **Files touched / created**.

The plan follows the milestones from SPEC §12 but breaks each into ~30-min slices. Sprint order is strictly bottom-up: no slice depends on later slices.

A global rule: any data structure that must be shared mutably across owner scopes uses a **`generational_arena`** index (see P3) rather than `Rc<RefCell<>>` or raw pointers.

## Recommended crate stack (used across many plans)

| Crate            | Why                                                        |
|------------------|------------------------------------------------------------|
| `thiserror`      | Error enums without boilerplate                            |
| `anyhow`         |仅在 binary entry / main.rs                                  |
| `bytes`          | `BytesMut` for zero-copy read/write buffers                |
| `mio`            | epoll/kqueue reactor (SPEC §4.1)                           |
| `generational_arena` | intrusive-list replacement for Job/Conn              |
| `clap`           | CLI parser (v4)                                            |
| `serde + serde_yaml` | only an optional helper for golden comparisons, NOT production YAML (we hand-roll the beanstalk YAML, see P12) |
| `pretty_assertions` | byte-diff golden tests                                    |
| `proptest`       | property tests for the ready heap                          |
| `tempfile`       | binlog tests                                                |
| `tracing`        | logging (replaces `println!`)                             |
| `nix`            | signal handling + `SO_REUSEADDR` + flock (optional)        |

---

# Sprint M1 — Library core (P1–P9)

### P1 — Cargo scaffolding & error types (≈30 min)
**Goal:** Set up the crate, edition, basic deps (`thiserror`), and a single `err.rs` with `Result<T>` and a `ProtoError` enum (`BadFormat`, `UnknownCommand`, `JobTooBig`, `Draining`, `NotFound`, `NotIgnored`, `_DEADLINE_SOON_INTERNAL`, `OutOfMemory`, `Internal`).
**Rust learnings:** `#[derive(thiserror::Error)]`, `enum` variants with source, `Result` type alias idiom, `?`-with-custom-error.
**Crates:** `thiserror`.
**Exit:** `cargo build` clean; `err::Result<i32>` usable; one tiny unit test asserting `BadFormat.to_string()` matches `BAD_FORMAT`.
**Files:** `Cargo.toml`, `src/lib.rs`, `src/err.rs`.

### P2 — Time & constants modules (≈30 min)
**Goal:** Add `time.rs` (now-seconds helper, deadline arithmetic, `Duration` ext) and `conf.rs` with constants from SPEC §10 (`JOB_DATA_SIZE_LIMIT`, `MIN_TTR`, `MAX_TUBE_NAME_LEN`, `DEFAULT_TUBE_NAME`).
**Rust learnings:** `std::time::{Instant, Duration}`, `const` items, associated `impl` blocks, unit-struct newtypes.
**Crates:** none (std only). Optionally `humantime` only for tests.
**Exit:** unit test asserting `time::deadline_in(5)` returns an `Instant` ≥ now+5s.
**Files:** `src/time.rs`, `src/conf.rs`.

### P3 — Job struct + arena + id allocator (≈30 min)
**Goal:** Define `Job` per SPEC §5.1. Store jobs in a `generational_arena::Arena<Job>`, indexed by `JobId(usize, u64)`. Add a `JobAlloc` with `next_id: u64` and `arena: Arena<Job>`; methods: `insert`, `get`, `get_mut`, `remove`. Persist the `next_id` counter.
**Rust learnings:** `generational_arena::Arena` semantics (generational indices, ABA-safe reuse), newtype wrappers, `pub(crate)` visibility, `impl` blocks with `&mut self` & borrow splits.
**Crates:** `generational_arena`.
**Exit:** tests: insert 3 jobs, get by id, remove one, re-insert reuses slot; `next_id` increments regardless of slot.
**Files:** `src/job.rs`, `src/job_alloc.rs` (or fold into `job.rs`).

### P4 — Tube name validation + Tube struct (≈30 min)
**Goal:** Implement `name_is_valid` (regex-free; byte-iterate charset). Define `Tube { name: String, ready: Heap<JobId>, buried: Ms<JobId>, waiting: Ms<ConnId>, pause_deadline: Option<Instant>, stats: TubeStats }`. Stub `Heap`/`Ms` as empty newtypes for now; we'll fill them in P5/P6.
**Rustust learnings:** byte iteration vs char iteration; `String` ownership boundaries; `Rc<str>` vs `String`; why `Tube` will need to live in an arena too (so we can hold `TubeId`). Reserve that for P7.
**Crates:** none.
**Exit:** `tests::valid_name_accepts_default`, `tests::rejects_overlong`, `tests::rejects_colon` (which some chars disallowed).
**Files:** `src/tube.rs`.

### P5 — Heap (priority + FIFO ready queue) (≈30 min)
**Goal:** `heap.rs` — `BinaryHeap`-backed min-heap keyed on `(u32 /*pri*/, u64 /*insert_seq*/, JobId)`. Implement `push`, `pop`, `peek`, `len`. Maintain an `insert_seq: u64` counter so equal priorities pop in FIFO order.
**Rust learnings:** `std::cmp::Reverse`, `Ord` impls for tuples, `BinaryHeap` invariant (max-heap → wrap in `Reverse`), custom `#[derive(PartialOrd)]` alternatives. Trade-off vs a custom 4-ary heap.
**Crates:** none.
**Exit:** proptest-ish sanity test: push `(pri=5,seq=1), (pri=5,seq=2), (pri=1,seq=3)` → pop order `[3,1,2]`.
**Files:** `src/heap.rs`.

### P6 — Ms (intrusive linked-list set) via arena indices (≈30 min)
**Goal:** `ms.rs` — `Ms<T> { head: Option<T>, len: usize }` where T is an arena index into a slab whose entries carry `next: Option<T>, prev: Option<T>`. Methods: `insert`, `remove`, `pop`, `len`, iteration via `iter`. Used for `buried` jobs and `waiting` conns.
**Rust learnings:** why intrusive lists are hard in Rust (aliasing), arena index workaround, `unsafe`-free linked list trade-offs, internal vs external iteration.
**Crates:** `generational_arena` (reuse).
**Exit:** test: insert 3, remove middle, iterate yields first/last in order; pop empties.
**Files:** `src/ms.rs`.

### P7 — Tube arena + TubeList registry (≈30 min)
**Goal:** `tube_list.rs` — `TubeList { arena: Arena<Tube>, by_name: HashMap<String, TubeId> }`. API: `ensure(name) -> TubeId`, `get`, `get_mut`, `default() -> TubeId`. Lazy-create the `default` tube on construction.
**Rust learnings:** `HashMap` ownership of `String` keys vs `Rc<str>`, `Entry` API for "find or insert", `Drop` order, why we store `String` (cheap lookups) plus arena (cheap sharing).
**Crates:** `generational_arena`.
**Exit:** test: `ensure("foo")` twice returns same `TubeId`; `default()` exists from `new()`.
**Files:** `src/tube_list.rs`.

### P8 — Job lifecycle state machine (pure) (≈30 min)
**Goal:** Implement `Job::transition` covering Ready⇄Delayed⇄Reserved⇄Buried with assertions. Add a `set_state` helper that updates stats counters on the owning `Tube` (passed in). No sockets, no timers yet.
**Rust learnings:** enums as state machines, exhaustive `match`, separating data (Job) from container (Tube) for borrow-checker happiness.
**Crates:** none.
**Exit:** test matrix: every legal transition succeeds; every illegal transition panics in debug.
**Files:** `src/job.rs` (extend), `src/tube.rs` (extend with `TubeStats`).

### P9 — Put / delete / reserve / release in-memory, no network (≈30 min)
**Goal:** Wire up a `Beancore` struct that owns `JobAlloc` + `TubeList`. Methods: `put(tube, pri, delay, ttr, body) -> JobId`, `reserve(ConnId) -> Option<JobId>`, `delete(JobId)`, `release(JobId, pri, delay)`, `bury(JobId, pri)`. Honor `delay > 0` by putting job into a delayed bag (just a `Vec` for now; we'll add the timer heap in M4).
**Rust learnings:** structuring app state without a global, method dispatch ("do one thing") while juggling `&mut` to two owned sub-structures (`core.jobs` + `core.tubes`).
**Crates:** none.
**Exit:** integration-style unit test: put job → reserve → release → reserve again → delete.
**Files:** `src/core.rs` (new).

> **End of M1.** All lifecycle works in-process. Big checkpoint.

---

## Sprint M2 — Protocol parser (P10–P16)

### P10 — Line reader: crlf splitting with `bytes` (≈30 min)
**Goal:** `conn.rs::LineBuf` — a `BytesMut` wrapper that buffers inbound bytes, exposes `try_line() -> Option<&str>` and `try_body(n) -> Option<Bytes>` after a command line declares `<bytes>`. Handle sticking partial reads.
**Rust learnings:** `BytesMut::split_to` vs ` Bytes::copy_to_slice`, `freeze()`, ownership of gifted buffers, `Buf`/`BufMut` traits if you skim that direction.
**Crates:** `bytes`.
**Exit:** test: feed bytes in 3 chunks → still parses one full command + body.
**Files:** `src/buf.rs` (or fold into `conn.rs`).

### P11 — Command enum + parser (`pron::parse_line`) (≈30 min)
**Goal:** `proto.rs` — `enum Cmd { Put{..}, Reserve, ReserveWithTimeout(u64), Delete(u64), Release{..}, Bury{..}, Touch(u64), Use(String), Watch(String), Ignore(String), Peek(u64), PeekBuried, PeekReady, PeekDelayed, Kick(u32), KickJob(u64), StatsJob(u64), StatsTube(String), Stats, ListTubes, ListTubeUsed, ListTubesWatched, PauseTube{..}, Quit }`. Plus `parse(line: &str) -> Result<Cmd, ProtoError>`. Body bytes handled separately by the caller.
**Rust learnings:** `str::split_whitespace`, `.splitn`, `parse::<u64>()` fallibility, named-arg patterns in struct variants, `match` exhaustiveness = future-proofing new commands.
**Crates:** none.
**Exit:** table-driven test with one happy + one malformed input per command.
**Files:** `src/proto.rs`.

### P12 — Hand-rolled YAML emitter (≈30 min)
**Goal:** Implement beanstalk's quirky YAML subset: top-level dict (`- key: value\n`), lists of dicts separated by `\n---\n`, integer/string/bool values. Match `prot.c::fmt_stats_dict` and `fmt_list` exactly. **Do not use `serde_yaml`** — its output differs (quoting, ordering, indentation). It's available only as a "golden comparison" sanity check in tests.
**Rust learnings:** building a `String` with `write!` into `String`/`Vec<u8>`, `Display` vs `Debug`, why byte-identical output is a hard compatibility constraint.
**Crates:** none; **`serde_yaml` only in `[dev-dependencies]`** for comparison sanity tests.
**Exit:** golden tests: emit `{"current-connections": 5, "cmd-put": 10}` and assert exact bytes.
**Files:** `src/yaml.rs`.

### P13 — Reply writers (≈30 min)
**Goal:** `proto.rs::Reply` enum + `to_bytes(&self, &mut BytesMut)`. Replies: `Inserted(u64)`, `Buried`, `JobTooBig`, `Draining`, `Using(&str)`, `Watching(u32)`, `NotIgnored`, `Reserved{id, bytes, body}`, `Deleted`, `Released`, `NotFound`, `BadFormat`, `UnknownCommand`, `OutOfMemory`, `Found{..}`, `Kicked(u32)`, `KickedOne`, `Paused`, `TimedOut`, `DeadlineSoon`, `Touched`, `Ok{yaml_body}`.
**Rust learnings:** enum variants holding `Bytes` vs `Vec<u8>` vs `&[u8]` (lifetime trade-offs), `write!` to `BytesMut` via `_BUF.put_slice(...)`.
**Crates:** `bytes`.
**Exit:** test each variant serializes to expected bytes incl `\r\n`.
**Files:** `src/proto.rs` (extend).

### P14 — Stats dict writer (job/tube/$(server)) (≈30 min)
**Goal:** `stats.rs` — functions that build the right `BTreeMap<&str, Stat>` for `stats-job`, `stats-tube`, `stats` (server). Counts and uptime per SPEC §11 (defer binlog counters to M5).
**Rust learnings:** `BTreeMap` ordering (deterministic YAML), `Disable`-style compositional builders, `Instant::now()` vs `SystemTime::now()` for uptime vs absolute times.
**Crates:** none.
**Exit:** snapshot tests for `stats-job` of a freshly put job.
**Files:** `src/stats.rs`.

### P15 — Glue: state machine `(Cmd, &mut Beancore) -> Reply` (≈30 min)
**Goal:** `dispatch.rs` — pure function that takes a parsed `Cmd`, the `Beancore`, and a `ConnId`, returns the `Reply`. Currently focus on: `put`, `reserve`, `reserve-with-timeout` (no timeout yet; block by returning special variant), `delete`, `release`, `bury`, `touch`, `use`, `watch`, `ignore`, `peek`, `peek-*`, `quit`. Skip stats YAML body emission in this plan (P14 already produced them). No timers / no deadlines.
**Rust learnings:** modeling side-effects in the return value, `match` with sub-patterns, factoring out per-command handlers as free functions for testability.
**Crates:** none.
**Exit:** unit test: put then reserve returns `Reserved{..}`; reserve on empty core returns "blocked" sentinel.
**Files:** `src/dispatch.rs`.

### P16 — Parser/reply golden snapshot suite (≈30 min)
**Goal:** Set up `tests/golden/` with `.txt` files for every reply. Add a `tests/golden.rs` that walks the directory and diffs bytes. Add `pretty_assertions` for readable diffs.
**Rust learnings:** `include_str!` / `include_bytes!`, `WalkDir`-free `std::fs::read_dir`, snapshot-style tests, `pretty_assertions::assert_eq!`.
**Crates:** `pretty_assertions`.
**Exit:** `cargo test --test golden` passes; manually inspect one diff by editing a fixture.
**Files:** `tests/golden/*.txt`, `tests/golden.rs`.

> **End of M2.** Server logic speaks the protocol in-process. Big checkpoint.

---

## Sprint M3 — TCP server skeleton (P17–P22)

### P17 — Reactor scaffold with `mio` (≈30 min)
**Goal:** `server.rs` — bind a `mio::net::TcpListener`, create a `Poll` with `Token(0)`, `Interests::READABLE`. Loop: `poll.poll(...)`, accept one conn per event, register it with a new token. Print accepted FD to stdout (logging comes later). No per-conn read yet.
**Rust learnings:** `mio` — `Poll`, `Token`, `Interests`, `Waker`, `Token` allocating strategy vs reuse, why mio is NOT async/await.
**Crates:** `mio`.
**Exit:** `nc localhost 11300` connects and stays connected (doesn't crash).
**Files:** `src/server.rs`.

### P18 — Per-conn state + read into `BytesMut` (≈30 min)
**Goal:** Define `struct Conn` (SPEC §5.3): `id: ConnId`, `line_buf: BytesMut`, `out_buf: BytesMut`, `watched: HashSet<TubeId>`, `used: TubeId`, `reserved: HashSet<JobId>`, `sock: TcpStream`, `read_state: enum { Line, Body { remaining: usize } }`. On readable event, read into `line_buf`, find `\r\n`, lease one line to the parser; if it's `put` with `<bytes>`, switch to `Body{remaining}`. Write-only echo back the parsed command for now.
**Rust learnings:** enum-with-data to model lexing state, mutable state transition via `mem::replace`, `TcpStream::read` with `0` = EOF, `WouldBlock` semantics.
**Crates:** `mio`, `bytes`.
**Exit:** `printf 'use foo\r\n' | nc localhost 11300` echoes back the parsed `Use("foo")`.
**Files:** `src/conn.rs`.

### P19 — Wire dispatch into Beancore + reply writes (≈30 min)
**Goal:** Pair the mio `Conn` with a `Beancore`. On readable, parse line → `dispatch(cmd, &mut core, conn_id) -> Reply` → enqueue bytes into `out_buf` → set `Interests::WRITABLE`. On writable, drain `out_buf`, when empty switch back to `READABLE` only. Handle `EWOULDBLOCK` on partial write.
**Rust learnings:** event-driven interest flips, partial-write buffering, borrowing across the match arms.
**Crates:** `mio`, `bytes`.
**Exit:** end-to-end happy path: echo-replaced-by-real-put + reserve + delete, all over `nc`.
**Files:** `src/conn.rs`, `src/server.rs`.

### P20 — Conn arena + token allocator (≈30 min)
**Goal:** Route existing `Conn` storage out of a per-fd `Box` into a `generational_arena::Arena<Conn>` keyed by `ConnId`. mio `Token`s map directly to arena indices (use `Token(usize)` — gen loss acceptable here because we re-register with fresh token each connection lifetime).
**Rust learnings:** arena → Token mapping trade-offs, generational indices preventing ABA misuse.
**Crates:** `generational_arena`, `mio`.
**Exit:** stress test (`for i in seq 1 10000; do echo use foo | nc -q1 localhost 11300; done`) doesn't crash; arena usage stays low across churn.
**Files:** `src/server.rs`, `src/conn.rs`.

### P21 — Write-side batching + backpressure (≈30 min)
**Goal:** Coalesce multiple replies into one `writev` if available (`TcpStream::write_vectored`), cap `out_buf` size and disable readable interest when buffer full. Re-enable when drained.
**Rust learnings:** `IoSlice` lifetimes, `write_vectored`, flow-control via mio interests, budgeting.
**Crates:** `mio`, `bytes`.
**Exit:** micro-benchmark: 10k `put` ops from one connection in < 1 s on localhost.
**Files:** `src/conn.rs`.

### P22 — `quit` + `close-on-error` + half-close behavior (≈30 min)
**Goal:** On `quit` cmd, errors during parse, `EOF` from client (n=0 read), unexpected EPIPE on write → deregister from poll, drop conn (drops `TcpStream`), remove from any `waiting` Ms lists in tubes, auto-release its reserved jobs (room for upgrade later in P30).
**Rust learnings:** `Drop` for cleanup ordering, deregistering from `Poll`, the consequence of not properly removing references held by Tubes.
**Crates:** `mio`.
**Exit:** open and close 1k connections rapidly without leak / crash.
**Files:** `src/conn.rs`, `src/server.rs`.

> **End of M3.** Real TCP server with happy-path put/reserve/delete.

---

## Sprint M4 — Full command set & timers (P23–P31)

### P23 — Delayed jobs + timer min-heap (≈30 min)
**Goal:** Add `TimerHeap: BinaryHeap<Reverse<(Instant, TimerEvent)>>` to `Beancore`. Events: `DelayReady(JobId)`, `TtrRelease(JobId, ConnId)`, `ReserveTimeout(ConnId, Instant)`, `PauseResume(TubeId)`. On `put` with `delay > 0`, push `DelayReady`. Pop expired from the heap each tick and run side-effects.
**Rust learnings:** `BinaryHeap` as a priority queue, `Instant` arithmetic, idempotent timer insertion, why we generationalize TimerEvent by JobId (not ConnId) so cancelling is cheap.
**Crates:** none.
**Exit:** test put-with-delay=2 → reserve blocks until ready fires.
**Files:** `src/timer.rs`, `src/core.rs` (extend).

### P24 — Reserve blocking + deadlines (≈30 min)
**Goal:** When `reserve` finds no ready job, park the `Conn` in each watched tube's `waiting` Ms list with a deadline (or permanent for `reserve` without timeout). On `put` to a watched tube, wake the head waiter and hand it the job directly (`take` path). On deadline expiry → pop + emit `TIMED_OUT`.
**Rust learnings:** cross-cutting state updates (Tube owns the waiter entry, Conn owns the deadline), why we store waiting as `Ms<ConnId>` not `Vec<ConnId>`.
**Crates:** none.
**Exit:** test: one producer, two consumers; first `reserve` blocks; `put` wakes exactly one consumer; second consumer gets `TIMED_OUT` if using `reserve-with-timeout`.
**Files:** `src/core.rs`, `src/dispatch.rs`, `src/conn.rs`.

### P25 — TTR expiry + `DEADLINE_SOON` (≈30 min)
**Goal:** On `reserve`, push `TtrRelease` into the timer heap at `now + ttr`. On timer fire → `release(job, original_pri, 0)`. Separately, when a blocked reserve's soonest reserved job has ≤ 1 s TTR left, emit `DEADLINE_SOON` once (track a `last_deadline_soon_at: Option<Instant>` on the Conn to enforce ≤1 Hz).
**Rust learnings:** time-based event suppression / rate limiting, the difference between "client requested reserve" and "we'd report deadline soon".
**Crates:** none.
**Exit:** put(ttr=2) → reserve → block forever (second reserve) → after 1 s gets `DEADLINE_SOON`.
**Files:** `src/timer.rs`, `src/dispatch.rs`, `src/conn.rs`.

### P26 — `kick` / `kick-job` (≈30 min)
**Goal:** Implement `kick <bound>` and `kick-job <id>`: pop `bound` jobs from tube's `buried` Ms, mark ready. `kick-job` operates on a single JobId regardless of tube.
**Rust learnings:** Ms iteration + removal while iterating (collect-then-remove pattern).
**Crates:** none.
**Exit:** test: bury 5, kick 3, exactly 3 become ready in bury order.
**Files:** `src/dispatch.rs`.

### P27 — `pause-tube` + resume timer (≈30 min)
**Goal:** Implement `pause-tube <tube> <delay>`. Track `tube.pause_deadline`. When a tube is paused, `reserve` should skip it; when delay elapses, the `PauseResume` timer clears the deadline and wakes any waiting conns (which then either pick up a ready job or re-park).
**Rust learnings:** state-dependent flow (paused vs not), timer-triggered wake-ups vs event-triggered wake-ups.
**Crates:** none.
**Exit:** test happy path + paused-then-resumed.
**Files:** `src/dispatch.rs`, `src/tube.rs`.

### P28 — `peek-*` family + cursor (≈30 min)
**Goal:** Implement `peek <id>`, `peek-ready`, `peek-delayed`, `peek-buried`. The latter three use a stored cursor on the Conn so a hypothetical `peek`-walk works (mirroring original behavior). Reply format `FOUND <id> <bytes>\r\n<data>\r\n` or `NOT_FOUND`.
**Rust learnings:** cursor state, default ordering for "next peek" selection.
**Crates:** none.
**Exit:** test each variant.
**Files:** `src/dispatch.rs`.

### P29 — `stats`, `stats-job`, `stats-tube` via YAML (≈30 min)
**Goal:** Wire `stats.rs` from P14 into dispatch. Confirm counters increment on every event (cmd-put, etc.). Reply `OK <bytes>\r\n...`. Format must match the original byte-for-byte (run `nc` against real beanstalkd to capture golden files).
**Rust learnings:** counter ownership (Beancore), snapshot-into-yaml pipeline, BTreemap ordering vs insertion order.
**Crates:** none (P12's hand-rolled emitter).
**Exit:** golden test compares against `tests/golden/stats_*.txt`.
**Files:** `src/dispatch.rs`, `src/stats.rs`.

### P30 — Auto-release of reserved jobs on disconnect (≈30 min)
**Goal:** When a Conn is dropped (per P22), release each of its reserved jobs back to its tube with original priority and delay 0 — same as a TTR timeout, *not* a bury. This matches original behavior.
**Rust learnings:** `Drop` orchestration with shared state access (the tricky part: `Conn::drop` only sees itself; we need Beancore access). Solution: dispatch cleanup *before* dropping the arena slot, or give `Conn` a `Box<dyn FnOnce(&mut Beancore)>` cleanup closure. Pick one and justify.
**Crates:** none.
**Exit:** test: reserve 1 job from conn A, drop A → job becomes ready on its tube for conn B to reserve.
**Files:** `src/server.rs`, `src/conn.rs`.

### P31 — Comprehensive integration tests with a real listener (≈30 min)
**Goal:** Add `tests/integration.rs` that boots a Beancore + a mio listener on an ephemeral port using `TcpListener` + ephemeral port assignment, exercises every command via a thin text-line client helper, asserts byte-level replies.
**Rust learnings:** ephemeral port binding, test parallelism, reducing flakiness.
**Crates:** `pretty_assertions` (already).
**Exit:** all commands have ≥1 integration test.
**Files:** `tests/integration.rs`, `tests/helper.rs`.

> **End of M4.** Spec-parity for all commands except persistence.

---

## Sprint M5 — Persistence (P32–P37)

### P32 — Binlog record types & codec (`prototomb.rs`) (≈30 min)
**Goal:** Define `enum TombRecord { Put{..}, Del(JobId), Release{..}, Bury{..}, Reserved{..}, Take{..}, Giveback(JobId), Kick{..}, Pause{..}, Touched(JobId) }`. Plus `encode(&mut Vec<u8>, u64 seq)`
**Rust learnings:** hand-rolled binary encoding without `serde`, fixed-width u32/u64 LE vs original's variable-length, why a `seq` prefix protects against partial-write corruption.
**Crates:** none. (Optional: `byteorder` for convenience vs `to_le_bytes`.)
**Exit:** round-trip encode → decode test for every variant.
**Files:** `src/prototomb.rs`.

### P33 — Append-only rotated file (`wal.rs`) (≈30 min)
**Goal:** `Wal` opens `binlog.0`, `binlog.1`, … rotating at `-s` bytes (default 16 MiB). `append(&[u8]) -> io::Result<()>` writes a frame: `[u32 len][u32 crc32][payload]`. On rotation, close current, open next, fsync old. Track next rotation threshold.
**Rust learnings:** `File::create` vs `OpenOptions::append`, `fsync` cost, file rotation strategies, CRC placement (original wraps each record; we follow).
**Crates:** `crc32fast` (= minimal dep, well-vetted). Avoid `bincode` so the format stays ours and matches the original.
**Exit:** test: append 100 records with random sizes, rotate twice, assert files ≤ `-s`.
**Files:** `src/wal.rs`.

### P34 — Hook WAL writes into dispatch (≈30 min)
**Goal:** Each mutating `dispatch` action appends a `TombRecord` to the WAL if `-b` is set. Reads (peek, stats) don't write. The WAL is optional behind `Option<Wal>` on Beancore.
**Rust learnings:** separating "compute reply" from "side-effect on durable store" cleanly; `Option<Wal>` borrow patterns.
**Crates:** `crc32fast`.
**Exit:** integration test (with `tempfile`) put → release → bury; binlog file contains records in order; with `-b` disabled → no files.
**Files:** `src/dispatch.rs`, `src/core.rs`.

### P35 — Replay on startup (≈30 min)
**Goal:** `Wal::replay(dir) -> ReplayState`. Iterate each binlog.* in order, decode records, skip records failing CRC (truncate at bad record, like original). Reconstruct Tubes, Jobs, next_id. Fail closed if any binlog file is corrupt beyond recovery.
**Rust learnings:** streaming a file vs buffering, graceful degradation, replaying side-effects idempotently (e.g. a `Del` for a non-existent id is a no-op).
**Crates:** `crc32fast`, `tempfile` (dev).
**Exit:** integration test: put 5, delete 1, restart "server" (in-process new Beancore from same dir), reserve remaining 4 in correct order.
**Files:** `src/wal.rs` (extend), `src/core.rs`.

### P36 — Fsync timer (`-f` interval) (≈30 min)
**Goal:** Schedule a fsync timer every `-f` ms (default ~50 ms); when the timer fires, fsync all open binlog files. When `-f` is 0, fsync every append (synchronous mode), matching original.
**Rust learnings:** periodic timers in a mio loop (a single `Token(0)` for the timerfd / portable `mio::Timer` if using `mio` 0.7 features, else a wakeup interval computed from min heap).
**Crates:** `mio`.
**Exit:** benchmark: sync vs 50 ms async write throughput over 10k puts.
**Files:** `src/server.rs`, `src/wal.rs`.

### P37 — Binlog truncation + free space (≈30 min)
**Goal:** Once a binlog file's records are all obsolete (every job it references has been deleted), it can be unlinked. Mirror the original strategy: rotate creates new files; old files are unlinked only after safe checkpoint. At least, implement a "don't grow forever" sweep on startup.
**Rust learnings:** identifying garbage from a live dataset, the cost of a full scan vs incremental tracking.
**Crates:** none.
**Exit:** test: put 1000, delete all, restart, old binlog files are unlinked except the latest.
**Files:** `src/wal.rs`.

> **End of M5.** Durable server.

---

## Sprint M6 — CLI, signals, polish (P38–P42)

### P38 — `clap`-based CLI parser (≈30 min)
**Goal:** Replace stub arg parsing in `main.rs` with `clap` v4 derived `Args` per SPEC §7.1. Support `-l/-p/-b/-z/-s/-f/-v/-V/-h`. Print version exactly like original (`beanstalkd $VERSION`).
**Rust learnings:** `clap` derive, `#[arg(short, long)]`, default values, conflict detection, `clap::Command::version`.
**Crates:** `clap`.
**Exit:** `cargo run -- -h` shows help; `-V` prints version; `-b <tmpdir>` works end-to-end.
**Files:** `src/main.rs`, `src/conf.rs` (extend).

### P39 — Logging with `tracing` (≈30 min)
**Goal:** Replace `println!` with `tracing::info!`/`warn!`. Configure a default `EnvFilter` from `RUST_LOG`, optionally honor `-v` for `debug`. Send goroutine-friendly output to stderr.
**Rust learnings:** `tracing` subscriber, span hierarchy, why `tracing` is structural vs `log`.
**Crates:** `tracing`, `tracing-subscriber`.
**Exit:** `RUST_LOG=beanstalkd=debug cargo run` shows accept/dispatch logs.
**Files:** `src/main.rs`, `src/server.rs`.

### P40 — Signal handling via `signal-hook` or `nix` (≈30 min)
**Goal:** On SIGINT/SIGTERM: stop accepting new conns, drain in-flight WAL writes, then exit. Optionally on SIGHUP: schedule a binlog fsync + rotate.
**Rust learnings:** async-signals-in-sync-loop patterns, the `Waker` token trick (`mio::Waker::new(poll, waker_token)`), registering handlers with `signal_hook`'s `Waker` adapter, ownership across threads for the waker.
**Crates:** `signal-hook` (or `nix`).
**Exit:** start server, send `kill -INT $pid`, validate clean exit code 0 and flushed binlog.
**Files:** `src/server.rs`, `src/main.rs`.

### P41 — Half-close + `SO_REUSEADDR` + `SO_KEEPALIVE` (≈30 min)
**Goal:** Set socket options on the listener and on accepted conns per original `prot.c::make_client_socket`. Verify tests still pass after toggling. Specifically: `SO_REUSEADDR`, `SO_KEEPALIVE`, `TCP_NODELAY` on accepted conns.
**Rust learnings:** `socket2::Socket::set_*` patterns, `From<socket2::Socket> for TcpListener`, portable platform details.
**Crates:** `socket2`.
**Exit:** inspect with `lsof -i TCP:11300` verifying the flags.
**Files:** `src/server.rs`.

### P42 — Version string parity (≈30 min)
**Goal:** Match the original `beanstalkd X.Y.Z` output exactly so client banner checks pass. Embed via `env!("CARGO_PKG_VERSION")` with a `git describe` fallback as a build script.
**Rust learnings:** build scripts (`build.rs`), `cargo:rustc-env=VAR=...` directive, embedding git SHA via `vergen` or manual `Command`.
**Crates:** `vergen` (optional).
**Exit:** `./target/debug/beanstalkd -V` matches `beanstalkd 1.2.0` style banner.
**Files:** `build.rs`, `src/main.rs`.

> **End of M6.** Production-shaped daemon.

---

## Sprint M7 — Compatibility validation (P43–P46)

### P43 — Wire a real client lib (pick one of: ruby `beanstalk-client`, python `pystalk` or `beanstalkc`) into CI (≈30 min)
**Goal:** Set up a `.github/workflows/compat.yml` (or local `tests/compat/`) that boots our server on an ephemeral port and runs an external test suite against it. Capture failures; categorize into byte-diff vs behavioral.
**Rust learnings:** cross-language integration tests, CI shapes.
**Crates:** none (just `cargo` + a script).
**Exit:** CI runs and produces a report of failures.
**Files:** `.github/workflows/compat.yml`, `tests/compat/run.sh`.

### P44 — Fix byte-diff failures from compat run (≈30 min)
**Goal:** Sweep through YAML / reply format differences surfaced in P43. Likely culprits: `false` vs `0` for booleans, missing newline-terminator in `OK …\r\n`, leading `-` indent, `\n---\n` separator location.
**Rust learnings:** byte-level debugging, faithfully reproducing quirks of another implementation.
**Crates:** `pretty_assertions` (already).
**Exit:** client tests pass rate ≥ baseline.
**Files:** `src/yaml.rs`, `src/proto.rs`.

### P45 — Fix behavioral compat failures (≈30 min)
**Goal:** Address functional differences (e.g. reserve waking wrong waiter on tube pause resume, ttr=0 coercion to 1, kick-job on buried job not in current tube, `ignore default` returning NOT_IGNORED).
**Rust learnings:** reading original C source for ground truth, reproducing quirky edge cases.
**Crates:** none.
**Exit:** ≥95% compat test pass rate.
**Files:** `src/dispatch.rs` (most fixes here).

### P46 — Property tests for the ready heap + reserve fairness (≈30 min)
**Goal:** Add `proptest` cases: at any time, popping from a tube's ready heap returns the lowest (pri, insert_seq). With multiple waiting conns and a sequence of `put`s, every waiter is eventually served (no starvation).
**Rust learnings:** `proptest::prop_compose`, `proptest::collection::vec`, shrinking, deterministic seeding.
**Crates:** `proptest`.
**Exit:** property tests pass with randomized inputs.
**Files:** `tests/heap_props.rs`, `tests/fairness_props.rs`.

> **End of M7.** Confidence in compat.

---

## Sprint M8 — Benchmarks & hardening (P47–P50)

### P47 — Micro-bench harness with `criterion` (≈30 min)
**Goal:** Add `benches/put_reserve.rs`: 1 producer / 1 consumer loop put-reserve-delete using `criterion::BenchmarkGroup`. Establish baseline numbers on dev box.
**Rust learnings:** `criterion`'s measurement overhead, statistical comparison, `bench_with_input`.
**Crates:** `criterion`.
**Exit:** `cargo bench` produces a baseline report.
**Files:** `benches/put_reserve.rs`, `Cargo.toml` `[[bench]]` entry.

### P48 — Side-by-side perf vs original beanstalkd (≈30 min)
**Goal:** Run the same bench against C beanstalkd on the same machine. Capture ops/sec in a `BENCH.md`. Identify hotspots (likely: connection scan, arena vs raw alloc, YAML construction).
**Rust learnings:** profiling with `samply` or `flamegraph`, the cost of `String` allocation in hot loops.
**Crates:** `flamegraph` or `samply` (dev only).
**Exit:** `BENCH.md` records results.
**Files:** `BENCH.md`.

### P49 — Hot-path optimization pass (≈30 min)
**Goal:** Tackle top-3 from P48: likely (a) reuse `BytesMut` instead of `Vec` in YAML, (b) `SmallVec` / `ArrayVec` for command argument parsing, (c) avoid re-`clone`'ing tube names via `intern()`-style `Rc<str>`.
**Rust learnings:** arena allocator patterns, `bumpalo` (not used here — note why), `Rc<str>` interning.
**Crates:** `smallvec` (optional).
**Exit:** bench improves ≥20% on hot ops.
**Files:** `src/yaml.rs`, `src/proto.rs`, `src/tube.rs`.

### P50 — Final polish: clippy, fmt, docs, README (≈30 min)
**Goal:** `cargo clippy -- -D warnings`, `cargo fmt`, document public API items with `///`, write `README.md` describing build/run/compat status, and add an `AGENTS.md` capturing the verification commands (`cargo build && cargo test --all && cargo clippy -- -D warnings`).
**Rust learnings:** idiomatic lints, `#![warn(clippy::pedantic)]` trade-offs, rustdoc conventions.
**Crates:** none.
**Exit:** CI green; README committed; project ready to publish.
**Files:** `README.md`, `AGENTS.md`, `src/lib.rs` (`#![...]` attributes).

> **End of M8.** Project complete.

---

## Summary table

| Plan | Area | Files                                   | ~Min |
|------|------|-----------------------------------------|------|
| P1   | M1   | err, lib                                | 30   |
| P2   | M1   | time, conf                              | 30   |
| P3   | M1   | job, job_alloc                          | 30   |
| P4   | M1   | tube                                    | 30   |
| P5   | M1   | heap                                    | 30   |
| P6   | M1   | ms (intrusive list)                    | 30   |
| P7   | M1   | tube_list                               | 30   |
| P8   | M1   | life-cycle state machine               | 30   |
| P9   | M1   | core: put/reserve/release/delete/bye   | 30   |
| P10  | M2   | line/body reader w/ bytes               | 30   |
| P11  | M2   | Cmd enum + parser                        | 30   |
| P12  | M2   | YAML emitter (hand-rolled)               | 30   |
| P13  | M2   | Reply enum + serializer                 | 30   |
| P14  | M2   | stats dict writer                        | 30   |
| P15  | M2   | dispatch: Cmd+Core → Reply               | 30   |
| P16  | M2   | golden snapshot suite                    | 30   |
| P17  | M3   | mio reactor scaffold                     | 30   |
| P18  | M3   | Conn struct + line/body read             | 30   |
| P19  | M3   | dispatch-over-socket happy path          | 30   |
| P20  | M3   | conn arena + token mapper                | 30   |
| P21  | M3   | write-side batching / backpressure       | 30   |
| P22  | M3   | quit, EOF, cleanup                       | 30   |
| P23  | M4   | timer heap + delayed promotion           | 30   |
| P24  | M4   | blocking reserve + waiting conns        | 30   |
| P25  | M4   | TTR expiry + DEADLINE_SOON               | 30   |
| P26  | M4   | kick / kick-job                          | 30   |
| P27  | M4   | pause-tube                               | 30   |
| P28  | M4   | peek-* family + cursor                   | 30   |
| P29  | M4   | stats receivers wired in                 | 30   |
| P30  | M4   | auto-release on disconnect               | 30   |
| P31  | M4   | integration test suite                    | 30   |
| P32  | M5   | binlog record codec                       | 30   |
| P33  | M5   | append-only rotated FILE                  | 30   |
| P34  | M5   | hook WAL writes into dispatch            | 30   |
| P35  | M5   | replay on startup                          | 30   |
| P36  | M5   | fsync interval timer                       | 30   |
| P37  | M5   | binlog vacuum / truncation                | 30   |
| P38  | M6   | clap CLI flags                            | 30   |
| P39  | M6   | tracing logging                            | 30   |
| P40  | M6   | signal handling (SIGTERM/INT)             | 30   |
| P41  | M6   | socket options                             | 30   |
| P42  | M6   | version string parity                      | 30   |
| P43  | M7   | compat CI / external client suite         | 30   |
| P44  | M7   | fix byte-diff failures                    | 30   |
| P45  | M7   | fix behavioral failures                    | 30   |
| P46  | M7   | proptest (fairness / heap)                 | 30   |
| P47  | M8   | criterion bench harness                   | 30   |
| P48  | M8   | perf comparison + profiling               | 30   |
| P49  | M8   | hot-path optimization                      | 30   |
| P50  | M8   | polish: clippy, fmt, docs, README         | 30   |

**Total:** 50 plans × ~30 min ≈ **25 hours** of focused implementation, plus reading/research; realistic calendar estimate is **6–8 weeks** part-time.

---

## How to use this plan

1. **Tick boxes**: turn each plan's `###` heading into a GitHub issue or TODO with this metadata block:
   ```markdown
   - [ ] P3 — Job struct + arena
     - [x] read generational_arena docs (15 min)
     - [ ] write Job struct (10 min)
     - [ ] wire Arena<Job> + tests (20 min)
     - [ ] commit
   ```
2. **One crate per plan**: only add the crates that plan introduces. Don't add `mio`, `clap`, etc. until they're needed — keeps compile times and download footprint minimal early on.
3. **Don't jump sprints**: M2 needs M1, M3 needs M2, etc. Within a sprint, plans are mostly independent; you can reorder (e.g. do P11 before P10), but the exit criteria of each plan are still required by later plans.
4. **After each plan**: run `cargo build && cargo test && cargo clippy -- -D warnings`. If any fails, stay on the current plan; do not advance.

Good luck! 🌱 -> 🦀