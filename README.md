# Oxleaf Commerce

The pluggable e-commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms), built on Laravel
Rust, the way Craft Commerce extends Craft. This repository is private and holds the code.

## Where things live

| What | Where |
| --- | --- |
| The commerce code | this repository |
| The commerce design: brainstorm, specs, research | `oxleaf/workbench`, under `docs/commerce/` |
| What commerce needs from core | `oxleaf/workbench`, `docs/commerce/core-needs.md` |
| The CMS core | `oxleaf/cms`, with the workbench laid over its checkout |

## Getting started

Set up the cms checkout with the workbench first; the workbench's `docs/README.md` describes it.
Then clone this repository next to it, so both share a parent directory:

```text
projects/
  oxleaf/            oxleaf/cms with the workbench laid over it
  oxleaf-commerce/   this repository
```

```sh
git clone git@github.com:oxleaf/commerce.git oxleaf-commerce
```

## Maintainer

joostwaaijer owns this repository. Core changes that commerce needs go on a branch with a pull
request on `oxleaf/cms`; the core owner merges them between build runs.
