---
name: adding-commands
description: Adds console commands and scheduled tasks to the oxleaf-commerce crate, with tests. Use when asked to add a CLI command or recurring background work to commerce.
---

# Adding commands

Adapted from the Laravel Rust package skeleton (`ryangjchandler/laravel-rust-package-skeleton`) for
`crates/commerce`. Applies from slice C-03 on.

**First check whether it should be an action.** Every commerce action with `META.cli: true` already
gets a generated command, `oxleaf:commerce-<resource>:<verb>` (core `actions.md` 11.2), with
authorization, validation and an audit entry. Write a console command of your own only for work that
is not one action: a command that fetches data and then dispatches an action, or a maintenance task
that changes no state.

Commands live in `crates/commerce/src/console/`, one file per command. `app.discover(..)` in
`src/provider.rs` registers every `#[command]` function the crate compiles.

1. If `src/console/` doesn't exist, create `src/console/mod.rs` and add `mod console;` to
   `src/lib.rs`. Keep the module private; tests run commands by name.
2. Add the command and declare it in `src/console/mod.rs`. Name it `commerce:<action>`, because a
   site's command with the same name replaces the package's. A command that changes state dispatches
   a commerce action as `Principal::extension::<Commerce>()` (core `actions.md` 3.5 rule 5); it
   never writes a table itself.

```rust
/// Fetch exchange rates from the configured provider now.
#[command("commerce:fetch-rates")]
pub async fn fetch(console: &mut Console /* , services the command needs */) {
    // fetch, then dispatch ImportExchangeRates as the extension's principal
}
```

   The doc comment is the help text; parameters are parsed by clap (`#[arg(long)]` for options).
3. Test it in `crates/commerce/tests/package.rs` with `app.command("commerce:…").await`,
   `assert_successful()` and `assert_output_contains(..)`; `console.info` and `console.success` write
   to stderr, so assert those with `assert_error_output_contains`.

## Scheduled tasks

Register recurring work in `register` of `src/provider.rs`; it runs when the site runs its
scheduler:

```rust
app.schedule().command("commerce:fetch-rates").daily_at("16:30");
```

Read the framework's `console.md`, `scheduling.md` and `packages.md` for the pinned version. Then run
`cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
