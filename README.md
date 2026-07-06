# stalkq

A from-scratch reimplementation of [beanstalkd](https://github.com/beanstalkd/beanstalkd) (by Keith Rarick) in Rust, built for learning.

Binary and wire-protocol compatibility with the original beanstalkd is a **primary goal**, so existing clients (e.g. `beanstalk-client`, `pystalk`, `beanstalkc`) work unmodified.

## Status

Early development. See [`SPEC.md`](./SPEC.md) for the full specification and [`PLAN.md`](./PLAN.md) for the milestone roadmap (M1–M8, ~50 slices).

## Goals

1. **Protocol compatibility** — full fidelity to the original text-line + YAML/body protocol.
2. **Behavioral compatibility** — same job lifecycle, tubes, priorities, delays, TTR, timeouts, and edge cases.
3. **Persistence** — optional binlog-style WAL with replay on startup (matching the original `-b` flag).
4. **Performance** — single-threaded event-loop (epoll/kqueue) networking with async I/O.
5. **Idiomatic Rust** — safe code, clear ownership, no `unsafe` unless justified for I/O.
6. **Testability** — library/daemon split so the server core can be unit-tested without sockets.

## Build & test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
```

## References

- Original: <https://github.com/beanstalkd/beanstalkd>
- Protocol: <https://github.com/beanstalkd/beanstalkd/blob/master/doc/protocol.txt>
