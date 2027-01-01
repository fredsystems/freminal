---
name: freminal-release
description: Use ONLY when working in the freminal repository AND bumping `main` to a new beta, preparing or cutting a stable release, tagging a release, a release workflow failing because the tag has no changelog version file, checking that a release published correctly, or doing the post-release beta bump. Codifies the ordered procedure for both kinds of release event with the changelog steps wired in -- `cargo xtask bump-version`, `cargo xtask changelog release`, the `release/vX.Y.Z` branch, the maintainer-only tag, and confirming Deploy published the right body and assets.
---

# Freminal: cutting a beta or a stable release

This skill is the procedure; it does not restate rules that live
elsewhere. Writing a changelog entry is `freminal-changelog`. Flipping
task and version status in `MASTER_PLAN.md` is
`freminal-plan-status-lifecycle`. Deleting a plan document once its
release is tagged is `freminal-retire-plan`. The pre-PR Windows
cross-check is `freminal-windows-crosscheck`. Commit and PR mechanics
are the shared `commit-discipline` skill. Whether a change is fuzzed is
`freminal-fuzz-coverage`; this skill only checks the answer at release
time ("Fuzzing gate" below). Tagging and pushing a tag are
irreversible, outward-facing operations under the shared
`autonomy-boundaries` skill, so they need the maintainer's go-ahead in
that session even when everything else is ready.

## Versions on `main`

- `main` carries `X.Y.Z-beta.N` between releases. Betas are bumped only
  on the maintainer's request -- typically when an integration branch
  merges into `main` -- never on a fixed cadence and never tagged. They
  reach users only through nightlies.
- **Nightlies** are built by `nightly.yml` whenever `main` has moved
  since the last nightly tag. The workflow is `workflow_dispatch` only;
  the daily trigger is a scheduler in the maintainer's `nixos` repo and
  cannot be changed from this repo. A nightly's release body is the
  changelog's `Unreleased` section (`cargo xtask changelog notes
  unreleased`), with a fallback line when there are no fragments.

## Fuzzing gate

Run for every beta bump and every stable release, against the previous
release tag (`git describe --tags --abbrev=0 --match 'v*' main`, or the
tag the maintainer names). Nothing here is skipped because "fuzzing runs
nightly anyway": the nightly fuzzes the targets that exist, not the
code that no target reaches.

1. `cargo xtask fuzz-audit <previous-tag>`. It lists the changed source
   files under the parser, handler, buffer and protocol paths, the fuzz
   targets that import each crate, and every policy gate each target
   leaves closed. It is advisory: a listed file is a question, not a
   failure.
2. For each new or changed trust-boundary or stateful path in that list,
   confirm that a target reaches it (not merely links the crate: the
   path is not behind a gate the target closes, and the target answers
   whatever the path waits for), or that the task's plan subtask or PR
   records why no fuzzing is needed (`freminal-fuzz-coverage`, "Record
   the decision"). A path with neither is a stop: tell the maintainer.
3. `nix develop .#fuzz --command cargo xtask fuzz-replay` passes.
4. The nightly fuzz run (`fuzz-nightly.yml`) has completed on a commit
   that contains every fuzz target of the release commit
   (`cargo xtask fuzz-list` there), and the tracking issue "Fuzzing:
   findings from nightly run" has no open finding. A finding is fixed
   first, with its reproducer (`freminal-trust-boundary`).
5. The seeds of every target added since the previous tag are in the
   persistent corpus: the nightly's `fuzz-corpus push` after that run
   did this, or run `cargo xtask fuzz-corpus pull` and `push` yourself.

Record the outcome (the audit's file count, the targets reviewed, the
nightly run used) in the PR description.

## 1. Beta bump

1. Branch from `main` (or from the integration branch the maintainer
   asked for, if the bump rides along with one).
2. `cargo xtask bump-version X.Y.Z-beta.N`.
3. `cargo check` -- **mandatory**. The command rewrites `Cargo.toml`,
   every version string in `flake.nix` and the RPM `Version` override in
   `freminal/Cargo.toml`, and refreshes `fuzz/Cargo.lock`; it only
   reminds you that the workspace `Cargo.lock` needs a refresh and does
   not do it for you.
4. Verify the diff touches exactly these five files: `Cargo.toml`,
   `flake.nix`, `freminal/Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`.
   Anything else changing is a sign the bump landed on the wrong branch
   state.
5. Run the "Fuzzing gate" above against the previous release tag.
6. Commit: `chore: bump version to X.Y.Z-beta.N`.
7. Open the PR.

A beta bump does not touch `changelog/` or `changelog.d/`: nothing is
released yet, so there is nothing to fold.

## 2. Stable release

Cut a `release/vX.Y.Z` branch from `main` once every task for the
version has merged and its status is `Complete` in every place
`freminal-plan-status-lifecycle` tracks it (the Task Summary and
Completion Tracking tables in `MASTER_PLAN.md`, and for an
integration-branch version, its own plan documents).

1. **Fold the changelog:**
   `cargo xtask changelog release X.Y.Z --date <YYYY-MM-DD> [--roadmap v…]`,
   where the date is the release's expected publication date in UTC.
   Repeat `--roadmap` for each plan version the release delivers, only
   when it differs from `X.Y.Z` itself. This writes
   `changelog/vX.Y.Z.toml` from every current fragment, deletes the
   fragments, and re-renders `CHANGELOG.md` -- with `highlights` left
   empty on purpose. The fold also makes `X.Y.Z` a released version for
   the configuration reference, so add its entry to `ROWS_PER_RELEASE` in
   `xtask/src/site_data/config.rs`: the number of `OPTION_REFERENCES`
   rows whose `since` is `X.Y.Z`. The pinning test
   (`the_number_of_options_introduced_in_each_release_is_pinned`) fails
   until it is added, and its message says so.
2. **Write the highlights:** two to four sentences in
   `changelog/vX.Y.Z.toml`, for a reader deciding whether to upgrade.
   `cargo xtask changelog check` fails until this is done; that failure
   is the reminder, not a bug. Then run `cargo xtask changelog render`:
   `CHANGELOG.md` was rendered with the empty highlights and is stale
   until you do.

   **Account for every published security advisory.** The version file is
   the only list of what a release fixes. An advisory this version fixes
   is named in the `advisories` of its entry. One it does not fix goes in
   the version file, before the first `[[entry]]`, with a true reason:

   ```toml
   unfixed_advisories = [
     { id = "GHSA-xxxx-xxxx-xxxx", reason = "Why this version does not fix it." },
   ]
   ```

   `cargo xtask advisories check` (run in step 5, after the bump; it only
   reads, through `gh`) fails until every published advisory is in one of
   the two places, and CI runs it on the release PR. Check each claim
   against the code: the command catches a contradiction, not a fixed
   advisory listed as unfixed in good faith.

   An advisory listed as unfixed must have an affected range that includes
   this version, or it tells this version's users that they are safe. If
   the check says its range stops earlier, either the maintainer extends the
   range on GitHub, or the fix is in this release after all and the id
   belongs in its entry. Ask the maintainer about the range; never edit an
   advisory yourself.

   **An advisory that is still a draft is named by its id like any other.**
   `no_advisory` is only for an entry that has none: a flaw in a dependency
   with its own RUSTSEC advisory, or a fix that did not warrant one. Do not
   "fix" a draft id back into a `no_advisory` reason. Naming it is safe:
   - GitHub gives an advisory its id when the draft is created, and
     publishing it keeps that id. The link in the changelog starts working
     when the advisory is published, with no second edit to forget.
   - Until then nobody outside can open it. The id shows only that an
     advisory exists, which a `security` entry already suggests. A reason
     would either say nothing or hint at what is being withheld.
   - freminal normally publishes an advisory before its fix ships
     (`.github/SECURITY.md`), so a draft is meant to last hours.

   The check refuses an id that is not published, so a draft must be
   published before the release PR can pass. Ask the maintainer to do it.

   **If a draft is withdrawn instead of published**, the id named in the
   changelog never resolves. Nothing notices while it is in a fragment:
   `changelog check` looks only at the form of an id. `advisories check`
   catches it at release time, as "not a published advisory". Then remove
   the id, and give the entry a `no_advisory` if it is still a `security`
   one.
3. **Dependency refresh**, if the version needs one (for example so
   `cargo deny check` passes against newly-published advisories).
4. **Bump the version:** `cargo xtask bump-version X.Y.Z`, then
   `cargo check` to refresh `Cargo.lock` (see "Beta bump" step 3 for
   why this is manual).
5. **Full verification**, from inside the branch's dev shell:
   `cargo xtask test`, `cargo clippy --all-targets --all-features -- -D
   warnings`, `cargo machete`, `cargo xtask changelog check`,
   `cargo xtask advisories check`, and `cargo deny check`. The advisories
   check must say how many advisories it checked. "Nothing checked" means
   the workspace version is not the release's: step 4 was missed.
   Never run `cargo xtask advisories apply` by hand; Deploy does. Before
   opening the PR, also run `cargo xtask check-windows` per
   `freminal-windows-crosscheck`, and the "Fuzzing gate" above against the
   previous release tag.
6. **Open the PR** on `release/vX.Y.Z`. It carries the changelog fold,
   the highlights, any dependency refresh, and the version bump. **It
   merges last** -- after every task PR the release depends on is
   already on `main`.
7. **Tag, only on the maintainer's instruction in that session:** once
   the release PR has merged, tag the final merge commit on `main` --
   not the bump commit if a later fix PR landed after it:

   ```sh
   git tag -a vX.Y.Z -m "freminal X.Y.Z" <sha>
   git push origin vX.Y.Z
   ```

   The tag is annotated, and it goes on `main`'s tip for the release,
   whichever commit that turns out to be. Pushing it is irreversible
   and outward-facing (`autonomy-boundaries`): prepare everything up to
   this point and stop if the maintainer has not said to tag in this
   session.

   Before tagging, reconcile the version file with what is actually
   being tagged, in one small PR on `main` if anything changed:
   - **Fragments merged after the release PR.** If a fix PR merged
     after the fold, its fragment is in `changelog.d/` and not in
     `changelog/vX.Y.Z.toml`, so the release notes would leave it out.
     Move each such entry into the version file by hand as an
     `[[entry]]` table (same keys, placed with its kind), and delete the
     fragment. `changelog release` cannot do this: it refuses a version
     file that already exists.
   - **Advisories published after the release PR.** From the merge of the
     release PR until the next beta bump, every pull request fails on a
     published advisory that no version file accounts for. An id in a
     `changelog.d/` fragment does not count. Before the tag, move the
     entry into the version file as above, or list the advisory as
     unfixed. After the tag, merge the next beta bump first.
   - **The date.** If the expected publication date has slipped since
     step 1, correct `date` in the version file.
   Then `cargo xtask changelog render` and `cargo xtask changelog check`.
8. **Confirm the release published correctly:** the tag push triggers
   `deploy.yaml`'s `release` job. Check that:
   - The Deploy run succeeded (all four build jobs plus `release`).
   - The GitHub release is marked the latest release.
   - Its body is exactly `cargo xtask changelog notes X.Y.Z` -- the
     `release` job writes this to `release-notes.md` and passes it as
     `body_path`, with `generate_release_notes` off.
   - Every expected asset is attached: per platform-arch combination a
     binary plus, where the build job produces it, a packaged form --
     `freminal-X.Y.Z-linux-amd64`, `.deb`, `.AppImage`, `.rpm`;
     `freminal-X.Y.Z-linux-arm64` with the same three;
     `freminal-X.Y.Z-windows-amd64.exe`; `freminal-X.Y.Z-macos-arm64`
     and `freminal-X.Y.Z-macos-arm64.app.zip`; plus `freminal.ti` (the
     terminfo source, attached by the release job itself, not built by
     the matrix), `site-data.tar.gz` (the website's data bundle, see
     `freminal-site-data`) and `SHA256SUMS` (the checksum of every other
     asset). Download `SHA256SUMS` and a couple of assets and run
     `sha256sum --check --ignore-missing SHA256SUMS`.
   - **The advisories have their patched version.** The "Patch the
     security advisories" job runs after `release` and sets
     `patched_versions` on every advisory the version file names. The
     release is not complete until it is green. Open one of the advisories
     and read it. If the job failed, see "Failure handling".
   - **The binary cache got the build.** Deploy calls `nix-cache.yml`,
     which pushes the `freminal` and `terminfo` packages for all three
     Nix systems and pins them. Check that the `Nix cache` job
     succeeded, and that it pinned **both** packages rather than
     skipping a pin it thought was already in place. A failed push does
     **not** fail the release, by design -- so nobody learns about it
     unless this step is done. If it failed, re-dispatch `Nix cache` on
     the tag rather than leaving flake users to build from source; the
     published assets are unaffected either way.
   - The website heard about it: the `release` job's "Notify the
     website of the new site-data" step succeeded, with no "website was
     not notified" warning, and `fredsystems/freminal-website` has a
     sync commit for `freminal-data/stable/` whose lock file names this
     tag. A failed dispatch does not fail the release, by design: the
     website's daily sync picks the bundle up within a day. If the sync
     has still not happened after that, tell the maintainer.

   Every nightly does the same for the `nightly` channel: `nightly.yml`
   attaches both files and notifies the website, which syncs
   `freminal-data/nightly/`.
9. **The next version's beta bump**, in its own small PR right after
   the tag: see "Beta bump" above.
10. **Plan retirement**: once the release that contains a plan's work
    is tagged, follow `freminal-retire-plan` for that plan document.

## Failure handling

- **Deploy's "Patch the security advisories" job failed.** The release is
  published and its assets are fine, but users of an older version are not
  told where the fix is. Read the message, which names the advisory:
  - *The token could not be made, or a write was refused (403).* The
    credential is wrong, not the release. The GitHub App must be exactly
    what `Documents/PLAN_VERSION_140.md` ("what the GitHub App must be")
    says. The maintainer fixes it; then re-run only the failed job.
  - *An advisory has a different patched version, an open-ended range, a
    range that includes this release, or is not published.* That advisory
    was not written; the message lists any that were. The maintainer
    corrects the advisory on GitHub, then re-run the job. Never widen the
    job to change a range: which versions are vulnerable is a person's
    claim.
  - *The release is not known to be published.* Nothing was written. Check
    that the GitHub release exists and is not a draft, then re-run the job.
  - *An advisory is named by two version files.* Nothing was written, and
    the tag's tree cannot be changed. The maintainer sets the patched
    version by hand; a PR on `main` removes the wrong one of the two.
  - *Re-running cannot fix it.* The maintainer sets `patched_versions` by
    hand on each advisory the message lists as not written, and nothing
    else. The next release's check confirms that it was done.
  - *A write is accepted but does not show.* Nothing is known to be
    damaged. Re-run the job; it checks again and writes if it has to.
  - *A field changed that should not have.* **Do not re-run first.** A
    re-run sees the right patched version, skips that advisory and ends
    green over the damage. The log holds the advisory as it was before the
    write: the maintainer restores the field by hand, then re-run the job
    for the advisories it had not reached.
  - *An advisory the version file does not account for.* It was published
    after the release PR. The patched versions were written and the job
    fails to report it. A re-run fails the same way; account for it in the
    next version file.

- **Deploy failed at "Build the site-data bundle".** The tag's tree
  does not generate (published text with an internal reference, invalid
  `docs/vt/` data or `docs/` front matter). CI runs the same command on
  every pull request, so this means a check was skipped or the tree
  changed between them. As with a missing changelog file, a fix on
  `main` cannot repair this tag; stop and tell the maintainer.

- **Deploy failed because the tag has no changelog version file.**
  `cargo xtask changelog notes "${GITHUB_REF_NAME#v}"` fails on
  purpose when `changelog/vX.Y.Z.toml` does not exist -- this means the
  tag was pushed on a commit that does not contain the fold from step 1.
  Deploy builds from the tag's own tree, so adding the file on `main`
  and re-running cannot fix it. Stop and tell the maintainer; the
  options are theirs: move the tag to a commit that has the file (only
  if nothing was published from it), or release `X.Y.(Z+1)` instead.
  Never retag on your own.
- **A tag was pushed by mistake** (wrong commit, wrong version, or
  before the maintainer said to tag). Stop and tell the maintainer
  rather than deleting or moving it yourself -- `deploy.yaml` may
  already be running or have published a release from it, and changing
  remote tags and releases needs the maintainer's go-ahead
  (`autonomy-boundaries`).

## When to stop and ask

- The maintainer has not said, in this session, to create and push the
  release tag. Prepare everything else and stop there.
- The task/version status does not read `Complete` everywhere
  `freminal-plan-status-lifecycle` tracks it. Reconcile that first, or
  ask, rather than cutting the release branch against a plan that
  still looks open.
- `cargo xtask advisories check` names an advisory and you cannot show from
  the code whether this version fixes it. Don't list it as unfixed to get
  past the check.
- `cargo xtask changelog check` fails for a reason other than empty
  `highlights` (a bad date, an internal reference, a validation error).
  That is a real defect in the fold or a fragment; fix the content, not
  the check.
- The fuzzing gate finds a changed trust-boundary or stateful path that
  no target reaches and no plan or PR explains, or the nightly has an
  open finding.
- The expected release date is unknown or disputed. Don't guess; ask
  before running `changelog release`, since the date is also what step
  7 corrects later if it slips.
- Anything in "Failure handling" above happens and the fix is not a
  simple follow-up PR on `main` (for example, the published assets are
  wrong, or the tagged commit is not what was intended).
