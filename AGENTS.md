# Oxleaf Commerce

Oxleaf Commerce is the e-commerce extension of [Oxleaf CMS](https://github.com/oxleaf/cms), built
on Laravel Rust: a crate a site installs next to `oxleaf`. It follows Oxleaf's
[vision](https://github.com/oxleaf/cms/blob/main/VISION.md);
[CONTRIBUTING.md](CONTRIBUTING.md) says what a pull request needs.

- **Scope:** bug fixes and performance work are welcome. A new feature needs an issue a maintainer
  has accepted first; other feature pull requests are closed. Add no feature, option or dependency
  that the task does not need.
- **Laravel Rust first:** commerce is a Laravel Rust package. Before you write code for routing,
  database, migrations, validation, events, scheduling, console, config, time or tests, read the
  framework guide for the pinned version (`node
  .agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs` prints its directory) and load the
  matching skill in `.agents/skills/`. Use the framework feature where one exists; commerce's own
  code is for commerce semantics.
- **Core:** commerce builds on `oxleaf` as published. Read the core's public API and its
  `AGENTS.md` before relying on core behaviour. What commerce needs from the core is proposed as an
  issue or a pull request on `oxleaf/cms`.
- **Language:** write code, comments and docs in English. Comments and docs state the rule they
  follow, not where it was decided.

## Workspace

| Crate | Path | Rule |
|---|---|---|
| `oxleaf-commerce-pricing` | `crates/commerce-pricing` | Pure calculations: price resolution, rate selection, later tax and discounts. No IO: no `oxleaf`, `laravel`, `tokio`, HTTP client or clock |
| `oxleaf-commerce` | `crates/commerce` | The Laravel Rust package that plugs commerce into Oxleaf |

Money, currencies and rounding are `oxleaf-money` in its own repository
([`oxleaf/money`](https://github.com/oxleaf/money), its own version line), a git dependency at its
tag. A change there is made and tagged in that repository first.

**Versions:** `oxleaf` is the published crate (`oxleaf = "0.1.0-alpha.6"`), and `Cargo.lock`,
committed, holds what a site installs. Dependency requirements are carets of the locked version
written in full (`1.43.0`), as in the core; the workspace's own crates are `=x.y.z` with a `path`.
`sh scripts/check-core-main.sh` and CI's `core-main` job build against the core's `main` in a
`oxleaf/cms` checkout next to this one: a break there is followed, never hidden.

## The package crate

`crates/commerce` follows the Laravel Rust package skeleton
(`ryangjchandler/laravel-rust-package-skeleton`) and the framework's `packages.md`. Commerce
provides JSON routes for the shop. The customer order emails and private status page include
replaceable defaults under `src/order_mail/`. Its admin screens are declarative resources
that the core renders.

- **Layout:** `src/lib.rs` holds only `mod` declarations and public exports (Rust skips a file no
  `mod` line names, so `discover` never sees it); `src/provider.rs` only registers the package's
  parts; `src/config.rs` holds `#[derive(Section)]` structs; `database/migrations/` with `build.rs`;
  further modules as an application names them (`src/console/`, `src/routes/`, `src/http/handlers/`,
  `src/models/`, `src/listeners/`).
- **Features:** keep `laravel-rust` at `default-features = false` in `[dependencies]` and enable only
  what commerce's own code uses; Cargo forces every feature here onto every site that installs
  commerce. Features only tests need go in `[dev-dependencies]`.
- **Shared names:** prefix everything commerce puts in a site's shared namespaces with `commerce`:
  environment variables (`COMMERCE_`), tables (`commerce_`), commands (`commerce:`), and every key
  registered with Oxleaf (`commerce.`, `commerce_`).
- **Overridable defaults:** a site's own configuration runs after every provider and overrides
  commerce's. Design defaults to be overridden.
- **State through actions:** commerce writes its tables only inside the `execute` of its own actions;
  commands, listeners, jobs and webhooks dispatch an action, as the core requires of extensions.
- **Packaging:** every file a compiled site needs at build time (migrations read by `migrations!`)
  is listed in `include` in `Cargo.toml`.
- **Tests:** `crates/commerce/tests/package.rs` covers installing the package, on a test
  application built with `for_testing` and in-memory SQLite. The operation and acceptance tests live
  in `crates/commerce/src/tests/`, because the operations are crate-private, on
  `oxleaf::testing::TestApp` (SQLite, or Postgres through `OXLEAF_TEST_DB`). An acceptance test is
  named after its criterion (`ac_<area>_<nn>_<what>`) and asserts its exact values.

## Skills

`.agents/skills/<name>/` is the source and `.claude/skills/<name>` links to it, one link per skill.
The shared ones are pinned in `skills-lock.json`: `npx skills install --no-telemetry` restores them.

- `git-conventions` (from `oxleaf/skills`): branches, commits and pull requests.
- The Laravel Rust skills come from `laravel/rust` at the tag of the `laravel-rust` version, the same
  tag the core uses; on a framework bump, run `npx skills add laravel/rust#vX.Y.Z -p -s '*'
  --no-telemetry`.
- `rust-best-practices` (Apollo GraphQL) applies to all Rust code. Where it differs from the
  framework docs or an acceptance criterion, those win.
- `adding-migrations`, `adding-commands` and `adding-configuration` are this crate's own.

## Checks

Before you finish a change, run these and fix what they report (CI runs the same):

```shell
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
sh scripts/check-core-main.sh
```
