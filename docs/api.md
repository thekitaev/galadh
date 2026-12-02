# gRPC API reference

galadh speaks a simplified copy of etcd's gRPC API over three services: `KV`,
`Watch` and `Lease` (see [`proto/galadh.proto`](../proto/galadh.proto)). The
server listens on `127.0.0.1:2379` by default (`--addr` to override).

This page documents the wire semantics **as implemented** — where galadh
deviates from etcd, it says so explicitly. See
[etcd-compat.md](etcd-compat.md) for the full deviation list.

## Conventions

- **Keys and values** are `bytes` on the wire, but galadh stores `String`s:
  non-UTF-8 keys and values are rejected with `invalid_argument`.
- **Empty keys are rejected** with `invalid_argument`.
- **Unknown/unsupported input** returns `invalid_argument`, never `unknown`.
- **Unimplemented features** (e.g. sort requests) currently return plain
  results without error — see individual sections.

## Key ranges

All range-taking rpcs (`Range`, `DeleteRange`, `Watch` create, `Compare`)
share etcd's range semantics on `[key, range_end)`:

| `range_end` | Meaning |
|---|---|
| empty | only the exact `key` |
| `"\0"` | all keys `>= key` |
| `key` + 1 (successor with 0xff carry, e.g. `"aa"` → `"ab"`, `"a\xff"` → `"b"`) | all keys prefixed with `key` |
| anything else | keys in `[key, range_end)`, exclusive upper bound |

If both `key` and `range_end` are `"\0"`, the range is all keys.

## KV service

### Range

`RangeRequest { key, range_end, limit, sort_order, sort_target, keys_only, count_only }`

- `limit = 0` means no limit. When the range has more keys than `limit`,
  `more` is `true`; `count` is always the number of keys **in the range**
  (not capped by `limit`).
- `keys_only` returns pairs with empty values; `count_only` returns an empty
  `kvs` list plus `count`. Setting both is `invalid_argument`.
- `sort_order` / `sort_target` are **not implemented**: results come back in
  key-ascending (trie) order regardless.
- There are no revisions in galadh: `kvs` carry `key`/`value` only, with
  `version`, `create_revision`, `mod_revision` and `lease` always `0`
  (see etcd-compat.md).

### Put

`PutRequest { key, value, lease, prev_kv, ignore_value, ignore_lease }`

- Creates or overwrites the key. If `lease != 0` and the lease does not
  exist, the put fails with `failed_precondition`.
- `prev_kv = true` returns the previous pair in the response (`None` on
  creation).
- `ignore_value` / `ignore_lease` are **not implemented** and are ignored.

### DeleteRange

`DeleteRangeRequest { key, range_end, prev_kv }`

- Deletes every key in `[key, range_end)` (see range table).
- Returns `deleted` — the number of keys deleted — and, if `prev_kv` is set,
  the deleted pairs.

### Txn

`TxnRequest { compare[], success[], failure[] }` → `TxnResponse { succeeded, responses[] }`

- `compare` is a conjunction: all predicates must hold for `success` ops to
  run, otherwise `failure` ops run. Responses are returned in op order.
- Compare targets: `VERSION`, `CREATE`, `MOD`, `VALUE`, `LEASE`; results
  `EQUAL`, `GREATER`, `LESS`, `NOT_EQUAL`.
- If `range_end` is set, the compare applies to every key in the range and
  holds only if **all** matched keys satisfy it.
- On a missing key: `VALUE` compares are always false; numeric targets
  compare against `0` (etcd zero value).
- **Revision targets are synthesized**: keys have no real revisions in
  galadh, so `VERSION`/`CREATE`/`MOD` compare against a synthetic value —
  `0` when the key is absent, `1` when present. The etcd idiom
  "version == 0 → key does not exist" works exactly; `version == N` for
  `N >= 2` is never true.
- Atomicity: the txn runs on a shadow copy of the store and is swapped in
  only on success — no partial application. Constraints:
  - a txn may not put the same key twice, or put a key its own
    `delete_range` covers (`invalid_argument`);
  - nesting is capped at 32 levels / 1024 total ops (`invalid_argument`);
  - a txn that would attach a key to an unknown lease fails with
    `failed_precondition`, aborting the whole txn.

## Watch service

`Watch(stream WatchRequest) returns (stream WatchResponse)`

- `create_request`: register a watcher on `key`/`range_end` (range table
  above). The server replies with `created = true` and a `watch_id` (use the
  caller-provided one if non-zero).
- `cancel_request`: cancel by `watch_id`; the watcher gets `canceled = true`
  (canceling an unknown id still returns the ack). Creating with an id
  already in use on the stream silently replaces the old watcher — etcd
  would error.
- `progress_request` is accepted but produces no response.
- `filters` (`NOPUT`, `NODELETE`) and `prev_kv` are honored.
- Events are delivered from a **bounded broadcast channel (256)**: a client
  slower than 256 events misses them (logged server-side as lag) — etcd
  would compact-and-resync instead. `compact_revision` is never set.
- `fragment` is never set.

## Lease service

- `LeaseGrant { TTL, ID }` → `{ ID, TTL }`. `TTL` must be positive
  (`invalid_argument`). A non-zero `ID` is used as-is; a duplicate id is
  `failed_precondition`. `ID = 0` lets the server pick one.
- `LeaseKeepAlive` (bidirectional stream): refreshes the lease TTL; the
  server responds with the lease id and its TTL.
- `LeaseTimeToLive { ID, keys }` → remaining TTL, granted TTL, and the
  attached keys if `keys = true`.
- `LeaseRevoke { ID }`: deletes the lease and every attached key.
- `LeaseLeases`: lists existing lease ids (no TTL per entry).
- **Attachments are in-memory**: the snapshot does not store key→lease
  mappings, so after a restart keys survive but their leases (and expiry)
  are gone. `KeyValue.lease` in responses is always `0` — the trie does not
  carry the lease id, so puts with a lease create the attachment, but reads
  cannot report it.

## Error handling

| Condition | Status |
|---|---|
| non-UTF-8 key/value/range_end, empty key, `keys_only`+`count_only` | `invalid_argument` |
| TTL ≤ 0, duplicate lease id, txn structural violations | `invalid_argument` / `failed_precondition` |
| unknown lease in put or txn attach | `failed_precondition` |
