# Clave: the path to a kernel

Dec 24, 2026 · @Freddie

## 1. The goal

- One long-lived Lisp state, shared by humans and minds
- A library of useful functions that grows inside it for years
- So the thing holding it must be tiny, stable and boring
- Everything likely to change lives outside it

## 2. Split out a kernel

- Today: one server does Lisp, storage, inference and hands
  - Storage already knows what a mind is
  - An inference change could break saved state
- Kernel keeps only:
  - The Lisp interpreter
  - The state
  - Locks
  - The network interface
- Start it on a VM and leave it running

## 3. Keep one way in

- Everyone is an ordinary iroh client: humans, minds, engines, hands
- Keep what works today
  - One-off evaluations
  - Live read-only subscriptions

## 4. Make externals remote

- An external is a function served by a process anywhere on the network
  - Registered with that process’s iroh public key
  - Arguments go out as S-expressions, results come back the same way
  - The kernel can even message itself
- Two kinds, distinguished by type rather than a flag
  - **External query:** promises to change nothing; safe in subscriptions and `peek`
  - **External mutation:** may have side effects; never runs in either
- Rationale: subscriptions re-run code, so an accidental side effect is a footgun
- The kernel trusts the promise; it can’t check it

### Invocation protocol

Every connected client may invoke a registered hand. Iroh authenticates the connection. A provider connects to the kernel and registers itself with one ordinary mutation. Constructing a handle has no binding effect; `let` installs it.

```lisp
(begin (let hand/a7k3m2qx (clave/external-mutation "HAND_PUBLIC_KEY" '("hand"))) 'ok)
(hand/a7k3m2qx 'version)                 ; 1
(hand/a7k3m2qx 'public-key)              ; hex key string
(let job (hand/a7k3m2qx 'bash '(5 "echo hello")))
(peek job)
```

A client mutation or query receives one reply, `(ok value)` on success or `(error payload)` on failure. A subscription receives the initial value and each changed value as a bare S-expression on its own line. A literal `(error payload)` sample leaves the stream open. On failure, the kernel sends `(error payload)` followed by FIN. A client may defer an error-shaped sample until the next form confirms it was data or FIN identifies it as a fault.

Each external invocation opens its own bidirectional iroh stream. The control ALPN is `clave-kernel/3`. The initial byte selects the operation. Client requests use 0 for mutation, 1 for subscription and 8 for query. External invocations have two modes, 128 for mutation and 136 for query. Subsequent control messages are UTF-8 S-expressions, one printed form per line. The reverse call opens with the path and arguments, for example `(("hand") (version))`. The hand may reply immediately with `(final 1)`.

For ongoing work the provider sends an initial observation and may push more at any time. The kernel may send the symbol `ping` to suggest a fresh sample. It neither starts work nor requires a response. Each `(volatile value)` replaces the kernel's latest sample. One `(final value)` settles every alias to the same plain value. An explicit `(error "reason")` or a disconnect before final fails the call. The kernel never replays a mutation. Blob-byte transport is deferred.

## 5. Keep identity in the kernel

- Only plain data crosses the wire
  - Numbers, strings, symbols, lists, maps, blobs
  - Anything else is an error at the boundary
- The kernel owns the pending value for each call
  - Remote streams samples into it
  - Aliases and `peek` keep working
- Need to return a function? Return its source
  - The caller chooses to evaluate it
  - It runs with the caller’s powers, admin included, so never automatically

## 6. Let code ask what a value is

- Namespaced special forms that inspect without running anything
- **`clave/is-pure`:** has no side effects
  - Calling anything impure makes the caller impure, all the way up
- **`clave/is-unwindable`:** any effects can be rolled back
  - `let`: impure, but unwindable
  - Running Bash: neither
  - One part that can’t be unwound makes the whole thing not unwindable
- **`clave/is-volatile`:** still changing
  - Anything containing a volatile value is volatile
- **`clave/is-external`:** served by another process
  - Does not spread: a list holding an external is still just a list
- **`clave/is-plain`:** plain data all the way down, so it can cross the wire
- **`clave/locked-by`:** the lock holder’s public key, or `false` if unlocked
- Answers hold for now, not forever
  - Rebinding a function can change the answer for its callers
  - If the kernel can’t tell, it assumes the worst: impure, not unwindable

## 7. Turn hands into externals

- Each startup chooses a fresh eight-character suffix under `hand/`.
- The `bash` selector accepts a timeout in seconds and one command string, which `bash -c` interprets.
- Intermediate output is a cumulative map such as `{output "hello" exit-code ()}`. The terminal map uses the same keys and supplies the numeric exit code.
- No special hand support in the kernel

## 8. Move inference out

- Each inference engine is its own process, and just another client
- The engine watches the keys of `minds`. An empty record under a new random ID starts a mind.
- Tokens in progress: served by the engine as an external
- Finished results: written into kernel state
- Engines can change freely without touching the kernel

## 9. Add locks

- Ordinary bindings start unlocked, the shared library included
  - The point is freedom of movement for agents
  - Very few things ever get locked
- Whoever locks an ordinary value can change or unlock it
  - Owner is an iroh key
  - No groups, no delegation, no passwords
- Members of the global `clave/admin-keys` registry can override ordinary locks
  - The first authenticated writer initializes the registry with a list of distinct hex public keys and automatically locks it
  - Only current members can replace that list. An empty list freezes the registry

## 10. Give each mind its own key

- One key and one connection per mind, run by its engine
- The random registry ID stays with the mind. Names, tasks and ceilings use that ID.
- The record stores the endpoint’s hex public key. That key owns the transcript and authenticates calls.
- A mind’s code runs as that mind
  - “Only edit your own history” falls out of the lock rule
  - Work left running keeps the key that started it
- Lost key? Copy the history to a new mind with a new key

## 11. Cap models with a store of ceilings

- The kernel no longer knows what a model is, so the engine enforces limits
- An administrator locks each mind’s ceiling
- Engine uses the lower of the mind’s config and its ceiling
  - Checked at each provider request, not by reading the mind’s code
- Accepted change: a mind that steps down can climb back to its ceiling

## 12. Let the library live in state

- Kernel ships primitives and special forms only
- The library is data, maintained by humans and minds
- Kernel releases never rewrite it
  - The built-in migration code goes away

## 13. Freeze the saved format

- Write it down as a spec, then never change it
- Everything else can be replaced as long as this holds

## 14. Simplify storage

- Keep immutable data in memory
  - Free rollback, cheap snapshots for `peek` and queries
- Drop the database journal
  - It mainly serves per-token commits, which leave with inference
- Save state as plain S-expression text
  - Readable, searchable, diffable
- Write in the background, off the critical path
  - Accepted cost: a crash can lose the last few seconds
- Keep hourly copies
  - They guard against bad writes, not upgrades
- No time travel inside Lisp: overkill

## 15. Add blobs for big data

- A new kernel type for large chunks of data, such as images
  - A hand has an image; a mind needs to send it to inference
- Opaque and immutable, identified by a hash of the content
- State and messages carry only the hash
  - The state file stays small, readable text
  - The bytes live in a separate store beside it
- The kernel handles moving blobs between peers
  - Fetched on first read, then cached for good
  - Nobody has to build their own distribution on top
- The store is append-only
  - Old snapshots never lose their blobs
  - Accepted cost: it only grows

## 16. The endpoint

- A small kernel that rarely, if ever, needs an update
- Replaceable engines and hands around it
- A library that outlives all of them

## Left for later

- What happens when a process serving an external disconnects mid-call
- Signed model promotions, if ceilings prove insufficient
  - Signed by the human key, tied to one mind, single use to prevent replay
