# Contributing to Oxleaf Commerce

Thank you for your interest in Oxleaf Commerce.

**Bug fixes and performance improvements are welcome. A pull request for a new feature without
prior agreement is closed.**

Commerce follows Oxleaf's [vision](https://github.com/oxleaf/cms/blob/main/VISION.md) and
[roadmap](https://github.com/oxleaf/cms/blob/main/ROADMAP.md), and keeps its scope small on purpose:
every feature is code someone maintains for years.

## Security problems

Never report a security problem in a public issue or pull request.
[Open a private report](https://github.com/oxleaf/commerce/security/advisories/new) instead.

## Report a bug or a performance problem

[Open an issue](https://github.com/oxleaf/commerce/issues/new).

- Search the open and closed issues first.
- Report one problem per issue.
- Give the fewest steps that show it. A small public repository or a failing test helps most.
- For performance, give numbers: before and after, how you measured, and on what machine.

Issues are not for feature requests or support questions.

## Before you open a pull request

- **A small, clear fix:** open the pull request. An issue first is not needed.
- **A larger change, or a change in behaviour:** open an issue first, and wait until a maintainer
  accepts it.
- **A feature:** only for an issue a maintainer has accepted. Other feature pull requests are
  closed.
- Keep one change per pull request. A refactor goes in a pull request of its own.

## Branches and releases

- `main` is the only long-lived branch. Fork the repository, work on a short-lived branch
  (`fix/…`, `feature/…` or `chore/…`), and open your pull request against `main`.
- A pull request lands with a merge commit once CI is green and a maintainer has approved it. Only
  the maintainers merge.
- Releases are [SemVer](https://semver.org) tags on `main`: `v0.1.0-alpha.1`, then `-beta.1`, then
  `v0.1.0`.

## Set up

The repository pins its tools: Rust in `rust-toolchain.toml` ([rustup](https://rustup.rs)
installs the right version for you), the dependencies in `Cargo.lock`, the agent skills in
`skills-lock.json`. Commerce builds against `oxleaf` as published on crates.io.

To check a change against the core's unreleased `main` as well, clone
[`oxleaf/cms`](https://github.com/oxleaf/cms) next to this repository as `oxleaf`:

```text
parent/
  oxleaf/            oxleaf/cms
  oxleaf-commerce/   this repository
```

## Checks

These are the checks a pull request needs. Run them before you push:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The tests run on SQLite. To run them on PostgreSQL 14 or newer as well, set `OXLEAF_TEST_DB=postgres`
and `OXLEAF_TEST_PG_URL` to a server where the user may create databases, for example
`postgres://oxleaf@127.0.0.1:5432/postgres`.

With `oxleaf/cms` next to this repository, `sh scripts/check-core-main.sh` runs clippy and the tests
against the core's `main`, as the CI job `core-main` does.

A bug fix adds a test that fails without it.
