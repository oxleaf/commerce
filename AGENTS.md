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

## Workspace

| Crate | Path | Rule |
|---|---|---|
| `oxleaf-money` | `crates/money` | Money, currencies, rates, rounding. No IO, no framework, no dependency on another crate of this workspace and no workspace inheritance, so it can move to its own repository (`oxleaf/money`) unchanged |
| `oxleaf-commerce-pricing` | `crates/commerce-pricing` | Pure calculations: price resolution, rate selection, later tax and discounts. No IO: no `oxleaf`, `laravel`, `tokio`, HTTP client or clock |
| `oxleaf-commerce` | `crates/commerce` | The Laravel Rust package that plugs commerce into Oxleaf |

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
- **Tests:** integration tests live in `crates/commerce/tests/package.rs`, on a test application
  built with `for_testing` and in-memory SQLite.
- **Skills:** `.agents/skills/` (linked from `.claude/skills/`) holds `adding-migrations`,
  `adding-commands` and `adding-configuration` for this crate.

## Checks

Before you finish a change, run these and fix what they report (CI runs the same):

```shell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
