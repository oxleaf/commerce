<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/oxleaf/cms/main/docs/brand/oxleaf-logo-dark.svg">
    <img src="https://raw.githubusercontent.com/oxleaf/cms/main/docs/brand/oxleaf-logo.svg" alt="Oxleaf" width="260">
  </picture>
</p>

<h3 align="center">Commerce for Oxleaf.</h3>

<p align="center">
  <a href="https://oxleaf.dev">Website</a> ·
  <a href="https://github.com/oxleaf/cms">Oxleaf CMS</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="https://github.com/oxleaf/commerce/issues/new/choose">Report an issue</a>
</p>

<p align="center">
  <a href="https://github.com/oxleaf/commerce/actions/workflows/ci.yml"><img src="https://github.com/oxleaf/commerce/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://crates.io/crates/oxleaf-commerce"><img src="https://img.shields.io/crates/v/oxleaf-commerce?label=crates.io&color=A9481E" alt="crates.io version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-4A2416" alt="MIT license"></a>
</p>

## About Oxleaf Commerce

The pluggable e-commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms), built on Laravel
Rust. Add a catalogue, prices, a guest cart and checkout to your site. Commerce calculates tax
and shipping, handles Mollie payments and refunds, and sends order emails with a private
status page. Manage the shop through Oxleaf's CLI and MCP. In the admin,
edit variants, options, stock and prices in the
[product editor](crates/commerce/README.md#product-administration),
[manage orders by market](crates/commerce/README.md#order-administration) and
[request refunds and review payments](crates/commerce/README.md#refunds-and-financial-reviews).
See the [changelog](CHANGELOG.md) for upgrade instructions and current limits.

## Installing

Commerce 0.1.0-alpha.9 works with [Oxleaf CMS 0.1.0-beta.4](https://github.com/oxleaf/cms/releases/tag/v0.1.0-beta.4)
and Laravel Rust 0.7.0. See the [installation guide](crates/commerce/README.md) for setup, markets and roles.

## Where things live

| What | Where |
| --- | --- |
| The commerce code | this repository |
| Money, currencies and rounding | [`oxleaf/money`](https://github.com/oxleaf/money) |
| The CMS core, its [vision](https://github.com/oxleaf/cms/blob/main/VISION.md) and [roadmap](https://github.com/oxleaf/cms/blob/main/ROADMAP.md) | [`oxleaf/cms`](https://github.com/oxleaf/cms) |

## Contributing

Bug fixes and performance improvements are welcome; a feature needs an accepted issue first. Read
[CONTRIBUTING.md](CONTRIBUTING.md) for the setup and the checks a pull request needs.

## Licence

MIT, see [LICENSE](LICENSE).

## Maintainers

The Oxleaf maintainers (`oxleaf/maintainers`) look after this repository. What commerce needs from
the core is proposed as an issue or a pull request on `oxleaf/cms`.
