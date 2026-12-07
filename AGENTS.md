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
