# Getting started

galadh is a single-instance key-value storage inspired by etcd, speaking a
simplified etcd-compatible gRPC API. Two binaries ship in the crate:

- `gldh` — the server
- `gldh-cli` — a small command-line client

## Install

```bash
cargo install galadh
```

or build from source (requires `protoc`: `apt-get install protobuf-compiler`):

```bash
git clone https://github.com/thekitaev/galadh.git
cd galadh && cargo build --release
```

## Running the server

```bash
# in-memory only (default, binds 127.0.0.1:2379)
$ gldh

# pick an address
$ gldh --addr 0.0.0.0:2379

# persist across restarts (snapshot file in DIR)
$ gldh --data-dir /var/lib/galadh
```

Logging goes to stderr via `env_logger`; set `RUST_LOG` to control it
(e.g. `RUST_LOG=debug gldh`).

### Persistence

With `--data-dir DIR`, the whole store is written to `DIR/galadh.snapshot`
on every mutation and reloaded on start. This is snapshot-per-write — fine
for alpha workloads, not for large datasets or high write rates.

## Using the client

`gldh-cli` connects to `http://127.0.0.1:2379` by default (`--addr` to
override):

```bash
# create / overwrite
$ gldh-cli --addr http://127.0.0.1:2379 put key value
OK, key created:
key
value

# read one key
$ gldh-cli get key
got 1 items
item: 0
key
value

# prefix scan (all keys starting with "ke")
$ gldh-cli get ke --prefix --limit 10

# counts / keys without values
$ gldh-cli get ke --prefix --count-only
$ gldh-cli get ke --prefix --keys-only

# delete one key or a whole prefix
$ gldh-cli delete key
$ gldh-cli delete ke --prefix
```

### Transaction-backed commands

```bash
# create only if absent (a Txn with compare version == 0 under the hood)
$ gldh-cli put-if-absent lock me
FAILED: key already exists

# compare-and-set: replace only if the current value matches
$ gldh-cli cas mode auto manual
OK, value replaced:
auto -> manual
```

Both commands exit non-zero when the guard fails, which makes them usable
in scripts.

### Watching for changes

```bash
# watch a key or a whole prefix, Ctrl-C to stop
$ gldh-cli watch conf --prefix
watch created (id 1)
PUT conf/a=1
PUT conf/a=2
  prev: conf/a=1

# with previous values, without delete events
$ gldh-cli watch conf --prefix --prev-kv --no-delete
```

Flags: `--prefix` (watch the whole prefix), `--prev-kv` (print the value
before the change), `--no-put` / `--no-delete` (server-side event filters).

## What the client does not do yet

`gldh-cli` covers KV and watch. Leases and raw transactions are
available over gRPC (see [api.md](api.md)) but have no CLI surface yet —
see the client TODO in the README.

## Next steps

- [api.md](api.md) — full gRPC API semantics and error codes
- [etcd-compat.md](etcd-compat.md) — what differs from real etcd
- [architecture.md](architecture.md) — how the server works inside
