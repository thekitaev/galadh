# Architecture

How galadh works inside. Source layout:

```
proto/galadh.proto     API definition (simplified copy of etcd's)
build.rs               generates src/proto/ from the .proto (tonic-prost-build)
src/proto/             generated — never hand-edit
src/server.rs          gldh binary: arg parsing, snapshot setup, tonic Server
src/client.rs          gldh-cli binary: clap subcommands -> KV client
src/stash/mod.rs       Stash: gRPC service impl, leases, watch fan-out, persistence
src/stash/txn.rs       core op implementations (range/put/delete/txn) + Txn engine
src/stash/utils.rs     snapshot (de)serialization, prefix-end helper
src/trie/mod.rs        TrieMap: the prefix tree the whole store lives in
```

## The store: TrieMap

Everything is one `TrieMap` — a hand-rolled prefix tree keyed by `String`
with depth-first sorted traversal. Scans take `[from, to)` bounds and prune
subtrees that cannot match, but still build the full result vector before
`limit` is applied. A node holds at most one key (`kv: Option<(String, ...)>`)
plus child edges, so prefix-heavy key spaces share structure.

Because the trie owns plain `String` pairs, there is no revision metadata
anywhere — see [etcd-compat.md](etcd-compat.md).

## Stash

`Stash` implements the generated `Kv`, `Watch` and `Lease` services and is
shared by all three (one clone per service, `Arc`-backed):

```rust
struct Stash {
    tree:     Arc<Mutex<TrieMap>>,              // the keys
    leases:   Arc<Mutex<HashMap<i64, LeaseInfo>>>,
    tx:       broadcast::Sender<Event>,         // watch fan-out, capacity 256
    snapshot: Option<PathBuf>,
}
```

Lock order is always `tree` → `leases`; handlers hold both for the whole
duration of a mutation, which is what makes writes (including txns) atomic
with respect to each other and to lease expiry. Reads take only `tree`.

### Core ops and the CommitLog

The real work lives in `txn.rs` as pure functions over `&mut TrieMap`:
`range_core`, `put_core`, `delete_core` and the `Txn` engine. Mutating ops
record side effects (lease attach/detach, watch events, "data changed")
into a `CommitLog` instead of touching leases/broadcast/snapshot directly.
`Stash::apply_commit_log` replays it after the tree mutation succeeded:

1. attach/detach keys on leases,
2. persist the snapshot if `log.mutated`,
3. broadcast watch events.

### Transactions: clone-and-swap

A txn runs against a **shadow clone** of the whole trie. `apply_txn`
interprets `compare`/`success`/`failure` recursively (nesting capped at 32
levels / 1024 total ops, enforced via an ops budget). Only if everything
succeeds is the shadow swapped into the shared `tree` and its commit log
applied — so a txn either fully applies or leaves nothing behind, at the
cost of an O(all keys) clone per txn. This matches the snapshot-per-write
persistence profile; both are agreed trade-offs, not accidents.

Compare evaluation: numeric targets (`VERSION`/`CREATE`/`MOD`) compare
against synthesized values (0 = absent, 1 = present); `VALUE` compares are
byte-wise; `LEASE` resolves key→lease by reverse lookup. A compare with
`range_end` holds only if every matched key satisfies it.

## Leases

`LeaseInfo { ttl, expires_at, keys: HashSet<String> }` — the key→lease
association lives only in `leases`; the trie value does not carry it, which
is why `KeyValue.lease` always reads back 0 and why attachments do not
survive restarts.

A background task spawned per `Stash` ticks every second, finds leases past
`expires_at` and revokes them (same path as an explicit `LeaseRevoke`:
delete every attached key, one delete event each). `LeaseKeepAlive` just
pushes `expires_at` forward by the TTL.

## Watch

Every `Watch` rpc subscribes to the shared 256-capacity `broadcast`
channel and spawns a per-stream task with a local `watch_id → WatcherSpec`
map. Events flow: core op → `CommitLog` → `broadcast` → each stream task
filters by `WatcherSpec::matches` (etcd range semantics) and
`filter_allows` (`NOPUT`/`NODELETE`), attaches `prev_kv` if the watcher
asked, and sends one `WatchResponse` per event per matching watcher.

The capacity bound is the trade-off behind "a slow client misses events":
a lagged subscriber gets `RecvError::Lagged(n)`, logs it, and keeps going —
there is no replay buffer.

## Persistence

With `--data-dir`, `Stash::with_snapshot` loads `DIR/galadh.snapshot` on
start (rebuilding the trie) and rewrites the whole file after every
mutation via `save_snapshot`: serialize all pairs, write to a `.tmp` file,
`rename` over the target — atomic on POSIX, crash-safe (worst case: the
previous snapshot survives). Snapshot format is in `utils.rs`; leases are
deliberately not in it.

## Server and client

`server.rs` is minimal: clap args (`--addr`, `--data-dir`), build the
`Stash`, register the three services on one tonic `Server`. `client.rs`
maps five clap subcommands (`get`, `put`, `delete`, `put-if-absent`, `cas`)
onto the `Kv` client — the last two are txn templates (`version == 0`
compare, `value == expected` compare) built with a `prefix_end` helper
implementing etcd's successor-with-0xff-carry prefix range.
