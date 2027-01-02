---
name: freminal-version-cadence
description: Use ONLY when working in the freminal repository AND deciding which release a piece of work belongs to -- scoping or activating a version, placing a defect found mid-task, judging whether something is in scope for the version you are in, deciding where a feature that has grown goes, choosing a branch to base work on or merge into, or writing plan prose about what a version is for. Codifies the minor/patch contract (a minor fixes only what it broke; a patch takes the rest, except a fix that needs an unsettled design), the 2-3 day budget and what it actually buys, the integration-branch model that keeps `main` at the last release, the security interrupt, and the ban on pre-1.0 framing.
---

# Freminal: what goes in which release

This skill decides **where work lands**. It does not cut releases
(`freminal-release`), flip task status (`freminal-plan-status-lifecycle`),
decompose a version into subtasks (`freminal-version-activation`), or govern
plan numbering (`plan-sequencing-discipline`). It sits upstream of all four:
they all assume the question "which version is this?" is already answered.

Every rule here was ruled by the maintainer on 2027-01-01, after v0.14.0 grew
from 13 planned tasks to 45 and stopped being closable. The rules exist to stop
that recurring. **Do not reinterpret them to fit a piece of work you want to
land now** -- that is the exact pressure that produced the problem.

## The contract, in one line

**A minor version fixes only the defects it created. Every other defect waits
for a patch version, which follows it and runs before the next minor -- or for a
version of its own, if its fix needs a design that is not settled.**

## Which release does this work belong to?

Ask in this order and stop at the first match.

1. **Is it a security or data-loss fault?** It interrupts. It does not wait for
   the patch slot. See "The security interrupt" below -- the branch matters.
2. **Is it a defect in work this version itself changed?** It is in scope for
   the version you are in. This is the only kind of defect a minor fixes.
3. **Is it a defect in anything else** -- including something exposed by this
   version's work but not caused by it? Record it with a severity, give it a
   home, and do not fix it here. The home depends on the fix:
   - **Patch material** in the usual case.
   - **A version**, if the fix needs a design that is not settled or adds a new
     user-facing surface. Task 317 is the example: a Medium defect with a
     version and no patch slot.
4. **Is it new behaviour?** It belongs to a future version. Propose where; do
   not absorb it. If it is the maintainer changing what a planned feature is,
   see "When a feature turns out to be more".

**One clause narrows step 3.** An old fault is *in scope* when the version's own
new behaviour is **incorrect without the fix** -- not merely uglier or less
convenient, but wrong in the case the new behaviour exists for. Task 298 is the
worked example: its new rule highlights a row that has just appeared, and that
is not a correct behaviour if the highlighted row can be off screen, so fixing
the pre-existing scroll was part of shipping the rule rather than an extra.
Removing such a fix to respect the boundary ships a feature that is wrong on
purpose, which is the worse trade.

Note how narrow this is. The test is *depends on*, not *is adjacent to*: an old
fault your work walks past is still patch material however tempting it looks,
and that is the majority case.

The distinction in 2 versus 3 is *caused by*, not *found by*. Work that reveals
an old fault has done its job by revealing it. Task 297 is the worked example: a
preset's theme not reaching the window's surround was found by a preset feature,
and the same band appears with no preset at all whenever a program sets its
background with OSC 11. Found here, caused years earlier -- patch material by
this rule, and kept in v0.14.0 only as a maintainer exception, recorded as one.

## When a feature turns out to be more

A change of mind about a feature is not a defect, so **it never goes into a
patch** (maintainer, 2027-01-02); see "Patch versions" for what does. The
maintainer gives feedback at each new minor, and the orchestrator decides:

- **Absorb** it if it stays inside the version's premise and adds no new kind of
  risk.
- **Shift** if it adds a new outside surface, a new consent or privacy question,
  or design that is not settled. Every later minor, with its patch slot, moves
  back one version, and the expanded scope takes the free place.

The choice is delegated by the maintainer; this test is the orchestrator's own.
**Write down the reasons each time.** Version numbers move, **task numbers never
do**. A lane does not make this call: it reports. The reasoning and the worked
example are in `DESIGN_DECISIONS.md`, "When a Feature Turns Out to Be More".

**A stub is a straw man to react to at activation.** Do not treat one as settled
without the maintainer's word then.

## The budget

**A version is work that is realistically 2-3 days from activation to
completion.** The unit is predictable; the calendar is not promised. The
maintainer's framing: *"I'm less worried about 'on Feb 2 we ship 0.19.0' and
more on 'I started this minor/patch and I know it's going to take 2-3 days'."*
For a minor it is guidance, not a gate: there is room on purpose.

What 2-3 days has actually bought, from the Completion Tracking table:

- **Three planned tasks**, plus a fourth only if it is Small, and at most one
  Large.
- Of v0.14.0's finished tasks, all 19 Mediums took 1-3 days and all 18 Smalls
  took 1-2. Size labels predict less than open questions do: three XL kitty
  tasks took 2 days each because they had written specifications, while the two
  longest Large tasks took 25 and 41 days because they were investigations.
- **If you are scoping eight or ten features into a version, the record does not
  support it.** Only three versions have ever fit inside three days, and none
  since July.

Versions have never overrun by mis-estimating their tasks. **They overran by
growing**: v0.14.0 went from 13 tasks to 45, v0.13.3 from 10 to 16. The budget
protects the plan from additions, which is what it is for.

## Patch versions

- **A patch carries work with no new user-facing surface and no unsettled
  design:** defects, measurements, baselines and internal improvements. It never
  carries a new capability. The test is design risk, not the kind of work: a
  defect whose fix needs an unsettled design waits for a version.
- A patch is bounded by the same 2-3 day budget.
- **Patches repeat until the deferred backlog is drained** -- v0.15.1, v0.15.2,
  v0.15.3 -- and only then does the next minor start. The backlog being drained
  is the one deferred from the minor just shipped. Older `FUTURE_PLANS.md`
  entries fill spare budget in priority order.
- **A patch runs only when a defect of Medium severity or higher is waiting.** One
  that has a version is not waiting for a patch.
  Two Low defects can wait; one High cannot. A count is the wrong test, because
  a release costs the same for one fix as for twenty.
- **A defect found during a patch is fixed in that patch if the budget allows,
  and otherwise in the next one.** The budget decides, not the defect's origin.
  This terminates: the budget ends each patch whatever is left.

A patch version is by construction the grab-bag shape, which is why minors
should be coherent chains -- features that stack on each other.

## The integration branch

**`main` stays at the last release.** A version's task pull requests merge into
an integration branch named for the version, not into `main`.

- Base new task branches on the integration branch, not on `main`.
- **The integration branch lands on `main` as a merge commit.** Never squash it:
  a squash collapses an entire version into one commit and loses every task's
  message. Task pull requests into the integration branch are squashed as usual,
  so the branch already carries one clean commit per task.
- Because task pull requests are squash-merged, **their commits never become
  ancestors of the branch they merged into.** Verify a merge by checking that
  the *content* is present, never by checking the pull request's state. This has
  caused real mistakes.
- The nightly build must be told which branch to build. It is
  `workflow_dispatch` only, dispatched by a scheduler in the `fredsystems/nixos`
  repository, so changing it is a change in **another repository**.

## The security interrupt

A security or data-loss fault does not wait for the patch slot, and does not
join the open minor either.

**Branch it from `main`** -- that is, from the last release -- not from the
integration branch, which holds half an unfinished version. Ship it as an
immediate patch. This is the reason the integration-branch model exists: without
it, `main` carries unreleased work and there is nothing clean to patch from.

## Ranking work within the plan

Heavy, important work goes early. Importance has two axes:

1. **How much other work depends on it.**
2. **How good the feature is.** A thing people would switch terminals for
   outranks a thing that closes a checklist gap.

Where the two disagree, say so and give the trade explicitly. Do not silently
average them into one number.

## No pre-1.0 framing

**No version is "the last before 1.0", a capstone, or a run-up to
stabilisation.** 1.0 is open-ended and undated, and the roadmap runs as far as
the work does. Do not write prose that implies an end point, and do not compress
a sequence to fit inside an existing highest version number -- propose a higher
one.

That applies to this section's own earlier advice, which has been corrected.
It used to say to record "what would have to be stable for 1.0 to be possible",
which is the framing this very section forbids: it gives the list a destination
and so implies the end point the rest of the rule denies.

What *is* worth recording is **what each surface promises, and for how long** --
the config schema, the layout and FREC formats, the site-data contract, the
control-command and hook surfaces, the `TERM` name, packaging. The list is the
same; the framing is not. Every row stands on its own, because "older versions
ignore layout group keys they do not know" is a rule worth writing down whether
or not a 1.0 ever exists, and a compatibility promise that is only a prerequisite
for something else gets deferred with it. `DESIGN_DECISIONS.md` holds the list,
with nothing scheduled against it.

## When a rule here does not fit

Bring it to the maintainer as an exception and **record it as an exception**.
The failure mode is not breaking a rule deliberately; it is a rule quietly
acquiring a new meaning because one piece of work did not fit it. If the same
exception is needed twice, the rule is wrong and should be changed on purpose.

That has happened once already, and it is worth knowing how. Two exceptions were
taken on the same day, and they looked like the same one -- both "an old fault a
new feature exposed". They were not: one feature merely walked past its fault
and the other could not be correct while its fault stood. The second became the
in-scope clause above; the first is still an exception, correctly. **Before
claiming the rule needs changing, check that the two cases really are the same
case** -- a rule can be incomplete rather than wrong, and the repair for those
is not the same.
