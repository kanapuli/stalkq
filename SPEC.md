# beanstalkd-rs — Specification

A reimplementation of [beanstalkd](https://github.com/beanstalkd/beanstalkd) (by Keith Rarick) in Rust. This is a learning / from-scratch reimplementation. Binary compatibility with the original beanstalkd wire protocol is a **primary** goal so that existing clients (e.g. `beanstalk-client`, `pystalk`, `beanstalkc`) work unmodified.

---

## 1. Overview

beanstalkd is a simple, fast, in-memory **work queue** service. It stores jobs of three kinds:

- **ready**    — waiting to be reserved and processed
- **reserved** — currently reserved by a client, with a TTR deadline
- **delayed**  — scheduled to become ready at a future time
- **buried**   — kicked out of the ready queue (parking lot for failures)

A producer inserts a job, a consumer reserves it, does work, then either `delete`s, `release`s, or buries it. Tubes are named queues; clients select which tube they produce to and watch a set of tubes to consume from.

This Rust reimplementation preserves the semantic model and wire protocol of the original server, but the internal architecture (concurrency model, data structures, storage) may differ.

## 2. Goals

1. **Protocol compatibility** — full fidelity to the original text-line + YAML/body protocol.
2. **Behavioral compatibility** — same job lifecycle, tubes, priorities, delays, TTR, timeouts, statistical counters, and edge cases (e.g. auto-release on TTR expiry, bury on time-out).
3. **Persistence** — optional binlog-style WAL with replay on startup (matching the original `-b` flag behavior).
4. **Performance** — single-threaded event-loop (epoll/kqueue) based networking with async I/O, comparable latency/throughput to the original.
5. **Idiomatic Rust** — safe code, clear ownership of shared state, no `unsafe` unless justified for I/O.
6. **Testability** — library/daemon split so the server core can be unit-tested without sockets.

## 3. Non-Goals (v1)

- Clustering / federation across multiple nodes (the original lacks this too; only schema-mode "basic").
- Priority persistence across restarts beyond binlog replay.
- TLS transport.
- New/extended commands not in the original protocol.
- The original `schema` / `ping` admin extras beyond the documented set.

## 4. Architecture

### 4.1 Process model
- Single-threaded, event-driven networking loop (epoll on Linux, kqueue on macOS/BSD) backed by `mio` (or raw reactor).
- All shared state (tubes, jobs, connections) lives in one place and is driven by the reactor — no locks required.
- A background timer wheel drives TTR alarms and delayed-job promotion.

### 4.2 Crate layout
```
src/
  main.rs            # CLI entrypoint (parse args, start server)
  server.rs          # reactor + accept loop + connection dispatch
  conn.rs            # per-connection state machine (read commands, write replies)
  proto.rs           # textual command parser + response builders
  job.rs             # Job struct, id allocation, lifecycle
  tube.rs            # Tube struct, ready/buried/reserved sets, waiting conns
  tube_list.rs       # global registry of tubes, default tube creation
  heap.rs            # binary heap keyed on (priority, insert_seq) for ready queues
  ms.rs              # "ms" linked-list set (buried / waiting conns), port of original ms.c
  filejobshop.rs     # job storage abstraction (in-memory + binlog)
  wal.rs             # append-only write-ahead log (binlog) + replay
  prototomb.rs       # binlog record types
  time.rs            # monotonic clock helpers + abstract "ms" time unit
  conf.rs            # parsed CLI configuration
  err.rs             # Result<T, Error> types for protocol-level errors
```

Names mirror the original C source files (`ms.c`, `heap.c`, `filejobshop.c`, `prot.c`, etc.) for cross-reference.

### 4.3 Concurrency
- No per-job locks. The reactor owns all state.
- Binlog writes are synchronous from the reactor thread (blocking I/O with the WAL file) — consistent with original. Trade-off: simplicity over throughput, acceptable since the original also serializes.
- Future: optional worker thread pool for fsync only.

### 4.4 Time
- Server uses real-time seconds for delay/TTR accounting (matching original).
- Internally, deadlines stored as millisecond-resolution absolute monotonic time.

## 5. Data Model

### 5.1 Job
Fields (subset of original `struct Job`):
| Field        | Type      | Notes                                   |
|--------------|-----------|-----------------------------------------|
| `id`         | u64       | monotonically increasing per server     |
| `r.pri`      | u32       | priority, lower = more urgent           |
| `r.delay`    | u32       | seconds before becoming ready           |
| `r.ttr`      | u32       | seconds allowed to process; min 1       |
| `r.body_size`| u64       | octets; max 2^16 - 1 (see §10)          |
| `body`       | Vec<u8>   | opaque bytes                            |
| `tube`       | Arc<Tube>  | owning tube (immutable after creation)  |
| `state`      | enum      | Ready\|Delayed\|Reserved\|Buried         |
| `deadline_at`| Option<Instant> | for reserved/delayed               |
| `reserver`   | Option<ConnId> | set when Reserved                   |
| `next`, `prev` | …      | intrusive list pointers (or use索引)    |

### 5.2 Tube
- Name: non-empty, ≤200 bytes, `[A-Za-z0-9-+/;.$ _]{1,200}` (default `"default"`).
- Holds: ready **heap** (priority, then insertion order), **buried** `ms`, list of **waiting** connections.
- Pause deadline for `pause-tube`.

### 5.3 Connection (`Conn`)
- Watched tubes set (default: `{default}`), current tube for `use` (default: `default`).
- Reserved job set (max `max_reserved`, default unlimited but practically bounded by TTR).
- In-progress `peek` cursor.
- Pending output queue (bytes staged for write).
- State: reading command line, reading body, writing reply.

## 6. Wire Protocol

Text-line protocol on a single TCP connection (default port **11300**). All commands are ASCII, terminated by `\r\n`. Bodies are raw octets, immediately following the command line. Responses are ASCII lines, optionally followed by a body. Lists are returned as **YAML** (the original used a hand-rolled YAML-ish serializer).

### 6.1 Producer commands
| Command                                                              | Reply on success                         |
|----------------------------------------------------------------------|------------------------------------------|
| `put <pri> <delay> <ttr> <bytes>\r\n<data>\r\n`                       | `INSERTED <id>\r\n` \| `BURIED <id>\r\n` \| `JOB_TOO_BIG\r\n` \| `DRAINING\r\n` |
| `use <tube>\r\n`                                                     | `USING <tube>\r\n`                        |
| `peek-buried` / `peek-ready` / `peek-delayed`                        | `FOUND <id> <bytes>\r\n<data>\r\n` \| `NOT_FOUND\r\n` |
| `peek <id>\r\n`                                                      | as above                                  |
| `kick <bound>\r\n`                                                   | marker `KICKED <n>\r\n`                    |
| `kick-job <id>\r\n`                                                 | `KICKED\r\n` \| `NOT_FOUND\r\n`            |
| `stats-job <id>\r\n`                                                 | `OK <bytes>\r\n<yaml>\r\n` \| `NOT_FOUND` |
| `stats-tube <tube>\r\n`                                              | as above                                  |
| `stats\r\n`                                                          | `OK <bytes>\r\n<yaml>\r\n`                 |

### 6.2 Consumer commands
| Command                          | Reply                                                              |
|----------------------------------|--------------------------------------------------------------------|
| `reserve\r\n`                    | `RESERVED <id> <bytes>\r\n<data>\r\n` \| `DEADLINE_SOON\r\n` ≤1Hz tickle \| `TIMED_OUT\r\n` only if a timeout was supplied |
| `reserve-with-timeout <secs>\r\n`| `RESERVED ...\r\n` \| `TIMED_OUT\r\n` \| `DEADLINE_SOON\r\n`         |
| `delete <id>\r\n`                | `DELETED\r\n` \| `NOT_FOUND\r\n`                                   |
| `release <id> <pri> <delay>\r\n` | `RELEASED\r\n` \| `BURIED\r\n` \| `NOT_FOUND\r\n` \| `BAD_FORMAT\r\n` |
| `bury <id> <pri>\r\n`            | `BURIED\r\n` \| `NOT_FOUND\r\n`                                    |
| `touch <id>\r\n`                  | `TOUCHED\r\n` \| `NOT_FOUND\r\n`                                   |
| `watch <tube>\r\n`               | `WATCHING <count>\r\n`                                             |
| `ignore <tube>\r\n`              | `WATCHING <count>\r\n` \| `NOT_IGNORED\r\n`                        |
| `peek`, `peek-buried`, etc.      | shared with producers                                              |

### 6.3 Other commands
| Command                | Reply                                                                  |
|------------------------|------------------------------------------------------------------------|
| `quit\r\n`             | closes connection                                                      |
| `pause-tube <tube> <delay>\r\n` | `PAUSED\r\n` \| `NOT_FOUND\r\n`                              |
| `list-tubes\r\n`       | `OK <bytes>\r\n<yaml>\r\n`                                             |
| `list-tube-used\r\n`   | `USING <tube>\r\n`                                                     |
| `list-tubes-watched\r\n` | `OK <bytes>\r\n<yaml>\r\n`                                           |

### 6.4 Error replies
- `BAD_FORMAT\r\n` — malformed arguments.
- `UNKNOWN_COMMAND\r\n` — unrecognized verb.
- `OUT_OF_MEMORY\r\n` — internal failure to allocate / store.

### 6.5 YAML format
- Matches the original nested-dict / list / scalar serialization (see beanstalkd `prot.c` `fmt_*` family and `pc(...)` writer). Specifically:
  - dicts: `- <key>: <value>` lines, sorted by key, with `\n---\n` separators between list elements when emitting lists of dicts (e.g. `stats` over many jobs).
  - values are integers (decimal), strings, or booleans ("true"/"false").

Exact byte-for-byte compatibility is a test goal; see §11.

## 7. Server Lifecycle

1. Parse CLI flags (`-l ADDR`, `-p PORT`, `-b DIR`, `-z JOB_SIZE_LIMIT`, `-s BINLOG_SIZE`, `-f MS_INTERVAL`, `-v`, `-V`, `-h`).
2. Open listening socket, set `SO_REUSEADDR`.
3. If `-b` given: replay binlog → rebuild in-memory state. Allocate next job id past replayed max.
4. Enter reactor loop.
5. On SIGTERM/SIGINT: stop accepting, drain in-flight binlog writes, exit.

### 7.1 CLI flags (parity with original)
| Flag        | Meaning                                                |
|-------------|--------------------------------------------------------|
| `-b DIR`    | persistent binlog directory                            |
| `-f MS`     | binlog fsync interval (ms); 0 = sync every write       |
| `-l ADDR`   | listen address                                         |
| `-p PORT`   | listen port                                            |
| `-z BYTES`  | max job body size                                      |
| `-s BYTES`  | binlog chunk size                                      |
| `-v`        | verbose                                                |
| `-V`        | show version                                           |
| `-u`        | (original: undocumented; relucent) not modeled in v1    |

## 8. Persistence (Binlog)

- Append-only file per tube (? original uses one shared binlog). Match original: a single rotating binlog under `-b DIR`, rotated every `-s` bytes.
- Records: `put`, `del`, `release`, `bury`, `kick`, `use`, `reserve`/`timeout` cancels, `take` (reservation hand-off), `giveback`, `pause-tube`, `touched` — as per `prototomb.c` enumerations.
- Replay on startup reconstructs Tubes ↔ Jobs and updates `next_id`.

## 9. Timers & Async

- A min-heap of `(deadline, kind)` events drives:
  - **delayed → ready** promotion
  - **TTR expiry → release** (same priority; delay 0)
- The reactor computes the next timer's expiry and uses it as the upper bound for poll-and-wait timeout.
- `DEADLINE_SOON` is emitted to a blocked `reserve`-r when the soonest reserved job of that connection has ≤ 1 s of TTR remaining (sampled ≤ 1 Hz).

## 10. Limits & constants
- `JOB_DATA_SIZE_LIMIT` default **2^16 - 1 = 65535** bytes; overridable via `-z`.
- `MIN_TTR` = 1 s. If client requests ttr=0, server uses 1.
- Tube name ≤ 200 bytes; charset BSD str-nc case sensitive, original uses `name_is_valid`.
- Connection read buffer grows up to (1 + JOB body) bytes.
- Maximum number of open fds is inherited from OS; no inherent client cap.

## 11. Compatibility & Tests

A `tests/` directory contains:
- **Golden** byte-for-byte tests for every reply type derived against a real beanstalkd instance (captured with `nc`).
- A `t/`-style integration harness mirroring the original C test suite (`ct/, walg`) where applicable.
- Property tests for the ready heap (priority + FIFO within priority).
- Round-trip binlog replay tests against original-generated binlogs if available.

Success criterion: an existing beanstalkd client library passes its own test suites when pointed at the Rust server.

## 12. Milestones

1. **M1 — Library core:** `Job`, `Tube`, `Ms` (intrusive list), `Heap`, default tube, all lifecycle transitions in pure code. Unit tests for each.
2. **M2 — Protocol parser:** text command parsing + reply serialization (incl. YAML). Table-driven tests for every command pair.
3. **M3 — TCP server + non-persistent mode:** minimal end-to-end happy path (`put`→`reserve`→`delete`) over real socket.
4. **M4 — Full command set & error paths:** timers, `pause-tube`, `kick`, stats, `peek-*`, bury, release, touch.
5. **M5 — Binlog write + replay:** WAL writes for every state mutation, replay on startup.
6. **M6 — CLI flags, signals, polish:** `-z`, `-b`, `-f`, `-s`, `-l`, `-p`, SIGTERM handling, `-V` version string match.
7. **M7 — Compatibility validation:** run third-party client test suites against the server; bug-fix pass.
8. **M8 — Benchmarks vs original beanstalkd:** using `beanstalkd-bench` or similar; document perf delta.

## 13. Open questions (to resolve during M1-M3)
- Use `mio` directly vs `tokio`? Lean: **`mio` + hand-rolled state machine** to stay close to original architecture and avoid async-runtime overhead.
- Crate name & binary name? Use crate `beanstalkd`, binary name `beanstalkd-rs` or just `beanstalkd`.
- Reproduce original's `bytefmt` / Stevens number-printing quirks exactly? Probably yes for stats lines — exact match required by tests.
- Intrusive linked lists are awkward in Rust. Use **generational-arena indices** + a `Slab<Job>` as the layout for `next`/`prev` instead of raw pointers.

## 14. References
- Original: https://github.com/beanstalkd/beanstalkd
- Protocol: https://github.com/beanstalkd/beanstalkd/blob/master/doc/protocol.txt
- Internal notes: doc directory of the original repo (`protocol.txt`, ` guts`, `notes`).
