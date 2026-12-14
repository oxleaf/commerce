---
name: git-conventions
description: Branch, commit, pull request and changelog conventions. Use when creating a branch, committing, opening or updating a pull request, replying to review comments, or editing CHANGELOG.md.
---

# Git Conventions

Stricter repository conventions always win over these defaults.

## Branches

- Default to `feature/<short-kebab-description>` (or `fix/`, `chore/`).
- Never prefix branch names with `claude/`, `codex/` or any other agent name. If a session or worktree starts on such a branch, rename it to a descriptive name before any other work.

## Commits

- Use Conventional Commits: `<type>(<scope>): <short imperative description>`.
- Keep the subject under 50 characters, with lowercase `type` and `scope`.
- Types: `feat`, `fix`, `refactor`, `style`, `test`, `docs`, `build`, `ci`, `chore`.
- Use a specific scope matching the affected component, package, module or concern (`drawer`, `button`, `deps`); never vague scopes such as `misc`, `stuff` or `updates`.
- Examples: `feat(drawer): add panel background color token`, `fix(button): preserve disabled state during loading`, `build(deps): update vite and vitest`.
- Never add co-author trailers for AI tools (such as Claude or Codex) or "Generated with" lines; only the person's own Git identity is the author.

## Pull Requests

- Use the GitHub CLI `gh` for pull requests, reviews, issues, releases and other GitHub operations. Never use a GitHub connector or MCP server for them.
- The title follows the commit format and describes the overall change.
- Use the repository's pull request template when one exists, and preserve its structure.
- Pass the PR body through a file or stdin, never as an inline shell argument, so backticks and shell syntax are not interpolated.
- Set reviewers, labels, auto-merge and draft/ready state only when the person you work for asks.

## PR Feedback

- Fix each review comment in its own commit.
- After pushing, resolve the comment's thread with a short reply that references the fixing commit.

## Git Safety

- Before committing or pushing to a branch, check whether it already has a closed or merged PR. If so, do not push to it; create a new branch instead.
- Keep commits unsquashed, locally and when merging on GitHub.
- Never run stage, commit or push commands in parallel; run them strictly in sequence.

## CHANGELOG.md

- Keep entries concise and user-facing. Group related changes into one short bullet; omit implementation details and field-by-field summaries.
- Follow the existing convention: use `Unreleased` when present, otherwise the targeted release, newest first.
