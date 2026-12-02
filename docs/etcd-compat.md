# galadh vs etcd: compatibility notes

galadh speaks a structurally etcd-compatible gRPC API (same services, same
message shapes — `etcdctl` compatibility was the original goal) but its
engine is much simpler. This page lists every known deviation, so you know
what will and will not behave like real etcd.

## Revisions do not exist

The trie stores no per-key revision metadata. Consequences:

- `KeyValue.version`, `create_revision` and `mod_revision` are **always 0**
  in every response.
- There is no global store revision and no event history: watchers only see
  events that happen after they attach — there is no `start_revision`
  replay and no compaction.
- Txn `Compare` targets `VERSION`/`CREATE`/`MOD` are synthesized: a missing
  key compares as `0`, an existing key as `1`. The etcd idiom
  `version == 0` ("key absent") works exactly; `version == N` for `N >= 2`
  is never true.

## Keys and values are UTF-8 only

The wire type is `bytes` (like etcd), but the engine stores `String`s.
Non-UTF-8 keys and values are rejected with `invalid_argument` — etcd
accepts arbitrary binary.

## Lease attachments are not persisted

`Put` with `lease` creates an in-memory attachment; on expiry the key is
deleted. But the snapshot does not store key→lease mappings, so after a
restart:

- the keys survive,
- their leases and expiry are gone,
- `KeyValue.lease` reads back as `0` (the trie does not carry the lease id).

## Watch has no history and no resync

- Events flow through a **bounded broadcast channel (256)** per stream. A
  client that falls more than 256 events behind misses them (the server
  logs the lag); etcd would serve a compacted history or force a resync.
- `WatchProgressRequest` is a no-op, `compact_revision` is never set, no
  fragmentation (`fragment` always `false`).
- Creating a watcher with a `watch_id` already in use silently replaces the
  old watcher (etcd errors).
- Canceling an unknown `watch_id` returns a normal cancel ack.

## Unimplemented request fields

Accepted on the wire, ignored by the engine:

- `RangeRequest.sort_order` / `sort_target` — results are always in
  key-ascending order; `limit`, `keys_only`, `count_only` work.
- `PutRequest.ignore_value` / `ignore_lease`.
- `Compare.range_end` range compares work, but there is no
  `RangeRequest.min_mod_revision`-style filtering (that part of the proto
  was simplified away).
- `WatchProgressRequest`.

## Missing etcd features entirely

- **Cluster**: single instance only.
- **Auth, permissions, users/roles**.
- **Compaction** and revision-based reads (`RangeRequest.revision` is not
  even in the simplified proto).
- **Defragmentation, snapshots via API, alarms, member/maintenance rpcs**.
- `LeaseLeases` returns bare ids (no TTL per lease).
- gRPC: no TLS, no interceptors, single `--addr` listener.

## What does match etcd

- Range semantics everywhere (`[key, range_end)`, `"\0"`, prefix via
  successor, `limit`/`count`/`more` behavior).
- Txn structure: compare conjunction, success/failure op lists, nested
  txns, atomic application, per-op responses in order.
- Watch create/cancel protocol, filters (`NOPUT`/`NODELETE`), `prev_kv`,
  `watch_id` assignment.
- Lease lifecycle: grant (with server-chosen ids), keepalive refresh,
  revoke deletes attached keys, time-to-live query.
