# Sorane fork workflow

- `sorane` is this fork's integration branch and the base for new feature
  and fix branches. `main` tracks upstream; `origin` is `ibisjp/ibis-office`,
  and the `masanork` remote is `sorane-dev/docs`.
- Upstream `ibisjp/ibis-office` limits pull request creation to repository
  collaborators. To propose a change from this fork, open an upstream issue
  or update the relevant existing issue. Link to a specific proof-of-concept
  commit or compare view in `sorane-dev/docs`, and summarize the behavior
  and verification results in the issue.
- Develop each independent change on its own branch, using an isolated
  worktree when the current checkout contains unrelated changes.
- Integrate completed, tested changes into `sorane`. Verify the final
  integrated head, push it, and then delete the completed feature branches
  locally and remotely. Preserve active branches and dirty worktrees.
  Check ancestry or document patch equivalence before deleting a branch.
- Use the repository-local Git identity `masanork` and
  `2642715+masanork@users.noreply.github.com` for both author and committer.
  Check author metadata when cherry-picking older commits.
- Keep local JTD/PDF samples and generated screenshots out of Git and public
  assets. Use the existing synthetic fixtures for distributable regressions.
- The deployed fork is <https://ibis.sorane.dev>. Preserve its Custom Domain
  and the Worker target in `wrangler.jsonc` when deploying.

## Document delivery ownership

- `sorane-dev/send` owns the standalone delivery protocol, client SDKs,
  relays, and formal specifications. Use that repository for changes to those
  components.
- Keep Docs-specific form preparation and validation in this repository. Keep
  the existing Spot form collection working until its migration. See [the soraneSend integration boundary](docs/design/soranesend-integration.md).

See [the fork workflow](docs/fork-workflow.md) for commands and validation.
