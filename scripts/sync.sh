#!/bin/sh
# Brings oxleaf/commerce and the cms checkout with its workbench (../oxleaf) up to date before a
# task starts. Two maintainers commit to these repositories, so work starts from the latest state.
#
# It only changes a working tree when that is safe:
# - commerce: fast-forwards `main` when it is checked out and clean; on another branch it only
#   fetches and reports how far that branch is behind origin/main (rebase it yourself).
# - ../oxleaf: runs `git pull --rebase` and `git wb pull --no-rebase` (docs/README.md, "Sync both
#   repositories") only when both working trees are clean; otherwise it only fetches.
#
# It never pushes, never stashes and never fails the caller: it prints what it did and what needs
# attention. Used by the SessionStart hook in .claude/settings.json, by the commerce workflows and
# by hand (`sh scripts/sync.sh`), also from Codex sessions.

commerce=$(cd "$(dirname "$0")/.." && pwd)
cms="$commerce/../oxleaf"
attention=""

note() { attention="$attention
- $1"; }

# --- oxleaf/commerce -------------------------------------------------------------------------
cd "$commerce" || exit 0
if git fetch --quiet --prune origin 2>/dev/null; then
  branch=$(git branch --show-current)
  dirty=$(git status --porcelain)
  behind=$(git rev-list --count HEAD..origin/main 2>/dev/null || echo "?")
  if [ "$branch" = "main" ] && [ -z "$dirty" ]; then
    if git pull --quiet --ff-only origin main 2>/dev/null; then
      echo "commerce: main is up to date with origin/main ($(git rev-parse --short HEAD))."
    else
      note "commerce: main could not fast-forward to origin/main; check \`git status\`."
    fi
  else
    echo "commerce: on branch '${branch:-detached}', $behind commit(s) behind origin/main${dirty:+, with local changes}; not changed."
    [ "$behind" != "0" ] && note "commerce: branch '${branch:-detached}' is $behind commit(s) behind origin/main; rebase or merge before you continue."
  fi
else
  note "commerce: \`git fetch\` failed (offline or no access); working from the local state."
fi

# --- ../oxleaf (oxleaf/cms + workbench) -------------------------------------------------------
if [ ! -d "$cms/.git" ]; then
  note "../oxleaf not found: clone oxleaf/cms with the workbench next to this repository (docs/README.md)."
elif ! (cd "$cms" && git config --get alias.wb >/dev/null); then
  note "../oxleaf has no \`git wb\` alias: run \`sh docs/workbench/setup.sh\` there."
else
  cd "$cms" || exit 0
  cms_dirty=$(git status --porcelain)
  wb_dirty=$(git wb status --porcelain)
  if [ -z "$cms_dirty" ] && [ -z "$wb_dirty" ]; then
    if git pull --quiet --rebase 2>/dev/null && git wb pull --quiet --no-rebase 2>/dev/null; then
      echo "oxleaf: cms $(git rev-parse --short HEAD) and workbench $(git wb rev-parse --short HEAD) are up to date."
    else
      note "oxleaf: the pull failed; run \`git pull --rebase && git wb pull --no-rebase\` in ../oxleaf and resolve it."
    fi
  else
    git fetch --quiet 2>/dev/null
    git wb fetch --quiet 2>/dev/null
    cms_behind=$(git rev-list --count HEAD..@{upstream} 2>/dev/null || echo "?")
    wb_behind=$(git wb rev-list --count HEAD..@{upstream} 2>/dev/null || echo "?")
    echo "oxleaf: local changes${cms_dirty:+ in cms}${wb_dirty:+ in the workbench}; fetched only (cms $cms_behind, workbench $wb_behind commit(s) behind)."
    if [ "$cms_behind" != "0" ] || [ "$wb_behind" != "0" ]; then
      note "oxleaf: commit or clear the local changes, then run \`git pull --rebase && git wb pull --no-rebase\` in ../oxleaf."
    fi
  fi
fi

if [ -n "$attention" ]; then
  echo "Needs attention before the task starts:$attention"
fi
exit 0
