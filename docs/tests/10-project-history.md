# Manual run sheet — project history snapshots, restore, undo/redo

Short human-in-the-loop check of `carma history` and the snapshot timeline.
No hardware, audio device or PipeWire session is needed: `CARMA_DEVICES=fake`
scaffolds a deterministic project and `CARMA_CAPTURE=fake` runs the daemon
stop check. Automated tests cover byte-level details; this sheet is a quick
end-to-end sanity pass. Read timestamps from `carma history list` and
substitute them for `<t0>`, `<t1>`, `<t2>`.

## Prerequisites

- Built binary from the repo root: `cargo build --release` (put
  `target/release` on `PATH` or use `carma` from there).

## Step 0 — fresh project and empty history

```sh
CHECK=$(mktemp -d)
CARMA_DEVICES=fake carma create "$CHECK" "History Check"
cd "$CHECK/history_check"
grep -A2 '"history"' project.json              # limit: 100
carma history list                              # []
cp project.json before_undo.json
carma history undo                              # nonzero, nothing to undo
cmp project.json before_undo.json               # project untouched
```

## Step 1 — snapshots, debounce, restore, undo, redo

```sh
carma config set name First                    # archives pre-First bytes as <t0>
carma config set name Second                   # inside 5 s: debounced, no new snapshot
carma history list                              # ["<t0>"]
sleep 6
carma config set name Third                    # archives Second as <t1>
carma history list                              # ["<t0>","<t1>"], ascending

carma history restore <t0>                     # flushes Third to a new snapshot <t2>
                                                # prints: restored <t0>
cmp project.json "history/project_<t0>.json"    # byte-identical
carma history list                              # ["<t0>","<t1>","<t2>"]

carma history undo                              # prints: restored <t2> (Third)
cmp project.json "history/project_<t2>.json"
carma history redo                              # prints: restored <t0>
cmp project.json "history/project_<t0>.json"
```

## Step 2 — new write clears redo and deletes its branch file

```sh
carma history undo                              # restored <t2>; <t0> is now redo target
carma config set name Fourth                   # new write clears redo
test ! -e "history/project_<t0>.json"           # redo-branch snapshot deleted
carma history redo                              # nonzero: nothing to redo
carma history undo                              # restores <t2> (Third bytes)
```

## Step 3 — bad input leaves the project untouched

```sh
cp project.json before_errors.json
carma history restore 1999-01-01T00-00-00       # nonzero, names the timestamp
carma history restore not-a-timestamp           # nonzero, malformed timestamp
cmp project.json before_errors.json             # unchanged
```

## Step 4 — active daemon session stopped before swap

Use a fresh project so the take start does not disturb the names above.

```sh
D=$(mktemp -d)
CARMA_DEVICES=fake carma create "$D" "History Daemon"
cd "$D/history_daemon"
carma config set name First                    # <t0> = pre-First bytes
TS0=$(carma history list | sed -E 's/^\["([^"]+)".*/\1/')
CARMA_CAPTURE=fake carma daemon >/dev/null 2>&1 &
DAEMON=$!
sleep 0.5
carma send record                               # starts a fake recording take
carma status                                    # state: recording
carma history restore "$TS0"                    # prints restored <t0>, stops the take first
carma status                                    # state: idle
cmp project.json "history/project_${TS0}.json"  # restored bytes
```

Abort check — make the daemon unresponsive before the swap:

```sh
carma send record
cp project.json before_abort.json
kill -STOP "$DAEMON"
carma history undo                              # nonzero after ~2 s timeout
cmp project.json before_abort.json              # untouched by the history command
kill -CONT "$DAEMON"
carma send stop
kill -INT "$DAEMON"
wait "$DAEMON" 2>/dev/null || true
```

## Checklist

- [ ] PASS / [ ] FAIL / [ ] DEFERRED — empty history lists `[]`, empty undo/redo fail cleanly.
- [ ] PASS / [ ] FAIL / [ ] DEFERRED — debounced save archives once; later save adds a snapshot listed ascending.
- [ ] PASS / [ ] FAIL / [ ] DEFERRED — restore, undo and redo print `restored <ts>` and write snapshot bytes verbatim.
- [ ] PASS / [ ] FAIL / [ ] DEFERRED — a new write after undo deletes the redo-branch snapshot and `redo` fails.
- [ ] PASS / [ ] FAIL / [ ] DEFERRED — unknown/malformed timestamps fail without changing `project.json`.
- [ ] PASS / [ ] FAIL / [ ] DEFERRED — active daemon take is stopped before the swap; unresponsive daemon aborts untouched.
