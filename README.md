<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/oxleaf/cms/main/docs/brand/oxleaf-logo-dark.svg">
    <img src="https://raw.githubusercontent.com/oxleaf/cms/main/docs/brand/oxleaf-logo.svg" alt="Oxleaf" width="260">
  </picture>
</p>

<h3 align="center">Commerce for Oxleaf.</h3>

<p align="center">
  <a href="https://github.com/oxleaf/cms">Oxleaf CMS</a> ·
  <a href="https://github.com/oxleaf/commerce/issues/new">Report an issue</a>
</p>

## About Oxleaf Commerce

The pluggable e-commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms), built on Laravel
Rust, the way Craft Commerce extends Craft. Alpha: block 1, the catalogue and its prices, headless
through Oxleaf's CLI and MCP; see the [CHANGELOG](CHANGELOG.md) for what it holds and its known
limits.

## Installing

`oxleaf-commerce` is installed from its git tag; crates.io follows with the next alpha. How a
site adds it, configures its markets and roles, and what it registers, is in
[crates/commerce/README.md](crates/commerce/README.md).

```toml
[dependencies]
oxleaf = "0.1.0-alpha.3"
oxleaf-commerce = { git = "https://github.com/oxleaf/commerce", tag = "v0.1.0-alpha.1" }
```

## Where things live

| What | Where |
| --- | --- |
| The commerce code | this repository |
| Money, currencies and rounding | [`oxleaf/money`](https://github.com/oxleaf/money) |
| The commerce design: brainstorm, specs, research | `oxleaf/workbench` (private), under `docs/commerce/` |
| What commerce needs from core | `oxleaf/workbench` (private), `docs/commerce/core-needs.md` |
| The CMS core | `oxleaf/cms`, with the workbench laid over its checkout |

## Getting started

Commerce builds against `oxleaf` as published. To work on it with core and the workbench, set up
the cms checkout with the workbench first (the workbench's `docs/README.md` describes it), then
clone this repository next to it, so both share a parent directory:

```text
projects/
  oxleaf/            oxleaf/cms with the workbench laid over it
  oxleaf-commerce/   this repository
```

```sh
git clone git@github.com:oxleaf/commerce.git oxleaf-commerce
```

`sh scripts/check-core-main.sh` runs the checks against core's `main` in `../oxleaf`, as CI's
`core-main` job does.

## Licence

MIT, see [LICENSE](LICENSE).

## Maintainer

joostwaaijer owns this repository. Core changes that commerce needs go on a branch with a pull
request on `oxleaf/cms`; the core owner merges them between build runs.
