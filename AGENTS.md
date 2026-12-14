# Oxleaf Commerce

Oxleaf Commerce is the pluggable e-commerce extension for Oxleaf CMS, built on Laravel Rust. This
repository holds the code. It sits next to the Oxleaf checkout at `../oxleaf`, which holds the CMS
core and, through the private workbench, the design of both.

- **Design questions:** read `../oxleaf/docs/commerce/brainstorm.md` first. When a session decides,
  shifts or opens something, update it and add a dated entry to its session log.
- **Core:** the CMS core is `../oxleaf` (`oxleaf/cms`), owned by another maintainer. Read
  `../oxleaf/AGENTS.md` and the core specs in `../oxleaf/docs/spec/` before relying on core
  behaviour. Never commit core changes on `main` of `oxleaf/cms`: put them on a branch and open a
  pull request. Record what commerce needs from core in `../oxleaf/docs/commerce/core-needs.md`.
- **Workbench:** commerce design files are committed in the workbench with `git wb` from
  `../oxleaf` (see `../oxleaf/docs/README.md`). Stay inside `docs/commerce/` there.
- **Laravel Rust first:** use the framework feature where one exists. The framework guide and
  skills are in `../oxleaf/.agents/skills/`; follow the same rule as core (`../oxleaf/AGENTS.md`).
- **Research:** one Markdown file per topic in `../oxleaf/docs/commerce/research/`, citing primary
  sources.
- **Client privacy:** describe agency client projects by their shape (for example "32-site
  multisite") instead of by name.
- **Language:** write docs and code in English.

## Start every task up to date

Two maintainers commit to these repositories. Before you start a task, run `sh scripts/sync.sh`:
it fast-forwards commerce's `main` when it is checked out and clean, and runs
`git pull --rebase && git wb pull --no-rebase` in `../oxleaf` when both its trees are clean;
otherwise it only fetches and says what needs attention. Resolve what it reports before you begin.
Claude Code sessions run it automatically through the SessionStart hook in
`.claude/settings.json`; Codex and other agents run it themselves.

## Sessions and workflows

- Start Claude Code in this repository with `claude --add-dir ../oxleaf`, which gives access to
  the workbench and core files. The Laravel Rust skills come from `laravel/rust` at the tag of
  the `laravel-rust` version (`skills-lock.json`), the same tag core uses; on a framework bump,
  run `npx skills add laravel/rust#vX.Y.Z -p -s '*' --no-telemetry` here and in core. The
  standard set of every Oxleaf repository is in the README of `oxleaf/skills`.
- `rust-best-practices` (Apollo GraphQL, `.agents/skills/`, pinned in `skills-lock.json`; update
  with `npx skills update`) applies to all Rust code here. Where it differs from the framework
  docs, the specs or an AC convention (one test per AC with the spec's exact values), those win,
  as in core.
- `docs-path.mjs` of `writing-laravel-rust-apps` prints the docs of the laravel-rust version in this
  repository's `Cargo.lock`: `node .agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs`.
- Workflows load only from `.claude/workflows/` of the directory a session starts in, so
  `../oxleaf`'s `oxleaf-*` workflows are not available here, and must never be run for commerce:
  they build core and commit on `main` of `oxleaf/cms`.
- `commerce-slice-build` builds one slice `C-NN` of `docs/commerce/slices.md` and commits it on a
  feature branch with the trailer `Slice: C-NN` (args `{"slice": "C-NN"}`, `"pr": true` to push
  and open a PR). `commerce-review` reviews a branch or PR with Codex, Claude and a Laravel Rust
  compatibility check, and changes nothing.

## Workspace

| Crate | Path | Rule |
|---|---|---|
| `oxleaf-commerce-pricing` | `crates/commerce-pricing` | Pure calculations: price resolution, rate selection, later tax and discounts. No IO: no `oxleaf`, `laravel`, `tokio`, HTTP client or clock |
| `oxleaf-commerce` | `crates/commerce` | The Laravel Rust package that plugs commerce into Oxleaf |

Money, currencies and rounding are `oxleaf-money` in its own repository
([`oxleaf/money`](https://github.com/oxleaf/money), its own version line), a git dependency at its
tag. A change there is made and tagged in that repository first.

**Versions (R-01):** `oxleaf` is the published crate (`oxleaf = "0.1.0-alpha.3"`), and
`Cargo.lock`, committed, holds what a site installs. Dependency requirements are carets of the
locked version written in full (`1.43.0`), as core's `harness.md` 2 rule 2; the workspace's own
crates are `=x.y.z` with a `path`. `sh scripts/check-core-main.sh` and CI's `core-main` job build
against core's `main` in `../oxleaf`: a break there is followed, never hidden.

## The package crate

`crates/commerce` follows the Laravel Rust package skeleton
(`ryangjchandler/laravel-rust-package-skeleton`) and the framework's `packages.md`, without its
routes, views and assets: commerce is headless, and its admin screens are declarative resources that
core renders.

- **Layout:** `src/lib.rs` holds only `mod` declarations and public exports (Rust skips a file no
  `mod` line names, so `discover` never sees it); `src/provider.rs` only registers the package's
  parts; `src/config.rs` holds `#[derive(Section)]` structs; `database/migrations/` with `build.rs`;
  further modules as an application names them (`src/console/`, `src/services/`, `src/models/`,
  `src/listeners/`).
- **Features:** keep `laravel-rust` at `default-features = false` in `[dependencies]` and enable only
  what commerce's own code uses; Cargo forces every feature here onto every site that installs
  commerce. Features only tests need go in `[dev-dependencies]`.
- **Shared names:** prefix everything commerce puts in a site's shared namespaces with `commerce`:
  environment variables (`COMMERCE_`), tables (`commerce_`), commands (`commerce:`), and every key
  registered with Oxleaf (`commerce.`, `commerce_`; core `actions.md` 3.5).
- **Overridable defaults:** a site's own configuration runs after every provider and overrides
  commerce's. Design defaults to be overridden.
- **State through actions:** commerce writes its tables only inside the `execute` of its own actions;
  commands, listeners, jobs and webhooks dispatch an action (core `actions.md` 3.5 rule 5).
- **Packaging:** every file a compiled site needs at build time (migrations read by `migrations!`)
  is listed in `include` in `Cargo.toml`.
- **Tests:** `crates/commerce/tests/package.rs` covers installing the package, on a test
  application built with `for_testing` and in-memory SQLite. The operation and AC tests live in
  `crates/commerce/src/tests/`, because the operations are crate-private, on
  `oxleaf::testing::TestApp` (SQLite, or Postgres through `OXLEAF_TEST_DB`).
- **Skills:** `.agents/skills/` holds `adding-migrations`, `adding-commands` and
  `adding-configuration` for this crate, beside the pinned ones; `.claude/skills/` links each skill.
  Follow `git-conventions` (from `oxleaf/skills`) for branches, commits and pull requests.

## Checks

Before you finish a change, run these and fix what they report (CI runs the same):

```shell
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
sh scripts/check-core-main.sh
```
