---
name: freminal-fuzz-coverage
description: Use ONLY when working in the freminal repository AND making a change to code a fuzzer could or should reach -- an escape-sequence parser or handler, a protocol state machine (kitty graphics, clipboard OSC 5522, file transfer OSC 5113, text sizing OSC 66, notifications), anything acting on bytes a program in the terminal or a remote host can send, a filesystem or clipboard effect, a size, count or work cap, a paced or stateful reply stream, a buffer invariant (cells, blocks, wrapping, reflow, scrollback) -- or when adding or changing a fuzz target, seed, dictionary or the nightly plan, or when writing the Done note or PR description for such a change. Makes the change answer "does this need fuzzing, and does existing fuzzing actually reach it?": reachability through policy and capability gates, an oracle beyond panics, stateful versus parser-only targets, seeds, dictionaries and nightly minutes, work bounds as counters, the sandbox rule for filesystem targets, and recording the decision.
---

# Freminal: does fuzzing actually reach this change?

A fuzz target existing is not evidence that a change is fuzzed. In v0.13.3 all three new
protocols were "covered" by `terminal_state` and none was exercised: the clipboard read policy
was `Off` in the harness, file transfer was `Refused`, and text sizing ran at about 200 exec/s
with nothing checking block geometry. A bounded-work fix in file transfer shipped incomplete
(one pump could still hash about 64 GiB) because its only test called the pump once. This skill
is the question to ask before calling such a change done.

The procedure for running fuzzers, the sandbox, the corpus and triage is in `fuzz/README.md`.
The rules for fixing a finding are in `freminal-trust-boundary` ("Fixing a finding"). This
skill decides **whether** and **how** a change is fuzzed.

## 1. Does the change need fuzzing?

It does when it parses, stores or acts on bytes freminal does not control (terminal output, a
remote host, a recording, a config or layout file), when it keeps state across packets or
across time, or when it maintains an invariant over data a sequence can reshape (the buffer).
A change that only touches the GUI's own state, styling or a code path no input can steer does
not. Decide this explicitly; "it is covered by `terminal_state`" is a claim to check, not an
answer.

## 2. Reachability, not presence

For each changed path, find the target that should reach it and check that it can:

- **Gates.** Read the target's `HOST_CAPABILITIES` (and any other policy it sets). A path
  behind `Refused`, `Off`, `Denied`, `Unavailable`, `TextOnly` or a `CONSERVATIVE` constant is
  unreachable in that target, however long it runs. `cargo xtask fuzz-audit <base>` lists, for
  the files a diff touches, the targets that link their crate and every capability each target
  leaves closed. Linking the crate is not reaching the path: the report is where the question
  starts, not the answer.
- **The fake GUI.** A path that waits for a consent answer, a GUI read or a write completion
  never finishes in a target that drops window commands (`terminal_state` does). It needs a
  harness that answers them, in fuzzer-chosen order, including late, refused and failed.
- **Time and pumps.** A paced stream writes nothing until something pumps it; a target that
  never calls the pump never sees the packets.
- **Speed.** A path that needs a long, specific sequence (a multi-row block, then an edit, then
  a reflow) is effectively unreachable at a few hundred exec/s.
- **Proof.** When in doubt, run the target's coverage report over its seeds and corpus
  (`fuzz/README.md`, "Coverage") and look at the changed lines.

If no target reaches the path, the change adds or extends one, or records why not.

## 3. An oracle beyond "does not panic"

Most v0.13.x bugs that mattered did not panic. Name the invariant a target should assert and
assert it after every step, not only at the end:

- **Protocol state machines:** every request gets exactly one terminal status (or a documented
  exception taken from the spec or a ruling); queues and caps hold; every written packet is well
  framed (`check_reply_bytes`); no payload, name or password reaches a log or a `Debug` string.
- **Buffer invariants:** structure is consistent (no orphaned or partial blocks, cursor in
  bounds, epochs and extracted spans agree with the cells) and the debug consistency check
  passes.
- **Filesystem effects:** nothing outside the target's root is created or changed (snapshot
  before and after), no setuid or setgid bit, budgets hold, every session ends.
- **Work bounds as counters, never wall clock.** "Each pump does bounded work" is checked by a
  counter of bytes hashed, read, written or items processed per call, compared with the named
  cap across many calls. A timing assertion is flaky (`flaky-tests-are-bugs`) and a single-call
  unit test misses accumulation. If the counter is not observable, ask for it; do not
  substitute a timer.

Oracles live in `fuzz/src/<target>.rs` or a `fuzz/src/<target>/` directory with unit tests
that fail on a hand-made violation, so `fuzz-replay` (which tests the fuzz crate) proves the
oracle can fire.

## 4. Which kind of target

- **Parser-only** (`*_parse`): fast (10^5 exec/s and up), for the wire format alone. It cannot
  find state bugs.
- **Byte-stream end to end** (`terminal_state`): finds interactions between subsystems, but is
  slow (hundreds of exec/s) and sandbox-mandatory.
- **Structured stateful** (`terminal_state_host_media`, `kitty_clipboard_session`): decodes the
  input into operations and builds each sequence itself, so the oracle knows what was asked and
  the fake GUI can answer it. Prefer this for a protocol with sessions, consent or pacing. Allow
  a small raw-bytes operation so parser error paths interleave.
- **Direct data-model** (`compact_row`, buffer operation targets): drives the crate API
  directly, skipping the parser, for orders of magnitude more executions over an invariant.

Measure exec/s on the first run and record it. A target far slower than its kind is a harness
problem worth fixing before it gets nightly minutes.

## 5. Seeds, dictionaries, nightly minutes

- **Seeds:** one small input per operation family and per interesting state (each consent
  outcome, a reset mid-stream, a stalled writer). Seeds are committed under `fuzz/seeds/<t>/`
  and are byte-exact.
- **Dictionaries:** new introducers, keys and mode numbers go into the target's dictionary
  (`fuzz/dict/`, mapped in `xtask/src/fuzz/dictionary.rs`); `ansi.dict` serves both byte-stream
  targets.
- **Nightly minutes:** a new target gets real time in `fuzz/nightly-plan.txt`, with the reason in
  a comment, taken from plateaued targets.
- **Persistent corpus:** after merge, the new seeds reach the private corpus through
  `cargo xtask fuzz-corpus push`.

## 6. Filesystem targets are hermetic or sandboxed

A target that can create, read or delete files works inside a throwaway per-iteration root (and
HOME, if the code reads it) under the process temp directory, and names only paths inside it:
every name it can send stays inside that root, and the only outside name allowed is a
non-existent prefix that is read and never created. Prefer hermetic by construction, so it is
safe under `--sandbox none` in the required CI replay; otherwise it must be listed as sandbox-mandatory in
`fuzz/README.md` like `terminal_state`. Never forward raw stream bytes to a filesystem path
argument in an unsandboxed target.

## 7. Findings

A crash or oracle failure is a real bug. Fix it with its minimised reproducer in
`fuzz/regressions/<t>/` in the same commit, plus a regression test in the owning crate
(`freminal-trust-boundary`). A reproducer without its fix turns `main` red, because
`fuzz-replay` is a required gate. Never weaken an oracle or add an exception to make a finding
go away: an exception needs a spec citation or a maintainer ruling.

## 8. Record the decision

The PR description, and the plan subtask's Done note, say one of:

- which target reaches the change, what it asserts, and the run (time, exec/s, `cov`, `ft`,
  findings); or
- why no fuzzing is needed (no untrusted input reaches it, or no state an input can steer).

## When to stop and ask

- An oracle needs an internal size or a work counter that no public API exposes: that is a
  production API change, and it is the maintainer's call.
- The expected behaviour an oracle would assert is not settled by the spec or a ruling.
- A filesystem target cannot be confined to a temporary root without touching real paths.
