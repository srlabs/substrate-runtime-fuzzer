# Kitchensink fuzzer crashes (polkadot-stable2611)

## 1. honggfuzz SIGABRT `STACK.e34d1fa8e` — stale, does not reproduce on the current build

- **File:** `output/kitchensink-fuzzer/crashes/1795705516272/SIGABRT.PC.7ffff7c9a11c.STACK.e34d1fa8e.CODE.-6.ADDR.0.INSTR.mov____%eax,%r8d.fuzz` (128 bytes)
- **Found:** 2026-11-26 15:52:06 by honggfuzz, in the previous fuzzing run (`crashes/1795704656607/`, byte-identical file).
- **Status:** not a crash of the running fuzzer. The file's timestamp (15:52) predates the last
  `src/main.rs` edit (15:59) and the rebuild of the fuzzer binaries (16:03–16:05). It shows up in
  the current run's crash directory only because it was left behind in
  `output/kitchensink-fuzzer/honggfuzz/kitchensink-fuzzer/` and got copied over again at startup.
- **Re-copied again at 17:32** into `crashes/1795710764276/` when the fuzzers were restarted
  (byte-identical; still exits 0 on the runner rebuilt at 17:29). It will keep reappearing on
  every restart until the stale `.fuzz` file is removed from
  `output/kitchensink-fuzzer/honggfuzz/kitchensink-fuzzer/`.
- **Reproduction:** `../target/runner/debug/kitchensink-fuzzer <file>` on the current build exits 0
  with no panic.
- **Likely cause (not confirmed):** the pallet-recovery `try_state` invariant 5c false positive
  (`FriendGroupsConsideration = ()` in kitchensink), which the `set_friend_groups` entry added to
  `call_filter` between the two runs now filters out. I did not rebuild the old harness to
  confirm this, and the honggfuzz report has no symbolized stack.
