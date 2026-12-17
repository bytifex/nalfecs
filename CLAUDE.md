## Change size

- Make the smallest change that fully solves the task. Don't fix, rename, reformat or refactor code
  the task doesn't need; list anything you noticed under "Follow-ups" in your report instead.
- Never mix kinds of change in one step: refactor (no behaviour change), behaviour change, and
  mechanical changes (renames, moves, formatting, dependency bumps) are separate phases.
- A change is too big if it does any of these: touches more than ~5 files, changes more than ~300 lines,
  changes a public API and its callers at once, or mixes kinds of change. Then:
  1. Propose numbered phases first, each with its goal and the files it touches, and wait for approval.
  2. After each phase, stop and report before starting the next one.
- Prefer phase orders that keep the code working: add new → migrate callers → remove old.