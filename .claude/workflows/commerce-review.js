export const meta = {
  name: 'commerce-review',
  description: 'Oxleaf Commerce review: independent Codex, Claude and Laravel Rust compatibility reviews of a branch or PR, then a skeptical triage; changes no file',
  whenToUse: 'Review commerce work before it is merged. Optional args: "base" (commit or branch to diff against, default "origin/main"), "pr" (a PR number of oxleaf/commerce; checks out nothing, reviews its head with gh), "slice" ("C-NN", to review against that slice of docs/commerce/slices.md), "spec" (extra spec sections to name, as text). Run from an oxleaf-commerce session; ../oxleaf must hold the cms checkout with the workbench.',
  phases: [
    { title: 'Review', detail: 'Codex, Claude code-review and Laravel Rust compatibility, independently' },
    { title: 'Triage', detail: 'a skeptic confirms, merges or rejects every finding' },
  ],
}

const A = args || {}
const BASE = String(A.base || 'origin/main')
const PR = A.pr ? String(A.pr) : ''
const SLICE = String(A.slice || '').trim().toUpperCase()
const SPEC_NOTE = A.spec ? String(A.spec) : ''

const SCOPE = PR
  ? `The change under review is pull request #${PR} of oxleaf/commerce. Read it with \`gh pr diff ${PR} -R oxleaf/commerce\` and \`gh pr view ${PR} -R oxleaf/commerce\`; read surrounding code from the local checkout only where it equals the PR's base.`
  : `The change under review is the current checkout of oxleaf-commerce (the working directory) compared with ${BASE}: committed changes (\`git diff ${BASE}...HEAD\`) plus uncommitted and untracked files (\`git status --porcelain\`, \`git diff\`).`

const CONTEXT = `
Oxleaf Commerce is the e-commerce extension of Oxleaf CMS, built on Laravel Rust. The working directory is the oxleaf-commerce repository; read its AGENTS.md first (two crates: oxleaf-commerce-pricing is pure and framework-free; oxleaf-commerce is the Laravel Rust package; money is oxleaf-money in its own repository oxleaf/money).
The design lives in ../oxleaf/docs/commerce/: spec/catalog.md (and later specs), slices.md, brainstorm.md (decisions), core-needs.md. The core it compiles against is oxleaf as Cargo.toml names it, the published version in ~/.cargo/registry; ../oxleaf (oxleaf/cms) is core's main, with its specs in ../oxleaf/docs/spec/ and its code in ../oxleaf/crates/oxleaf. The Laravel Rust skills are in ../oxleaf/.agents/skills/ (start with writing-laravel-rust-apps); the framework docs for the pinned version are printed by \`node .agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs\` in the working directory.
${SCOPE}
${SLICE ? `Review it against slice ${SLICE} of ../oxleaf/docs/commerce/slices.md: its goal, scope, specs and ACs.` : 'Review it against the commerce specs and decisions it touches.'}
${SPEC_NOTE ? `Also check: ${SPEC_NOTE}` : ''}
Change no file, commit nothing, post nothing to GitHub.`

const FINDINGS = {
  type: 'object',
  properties: {
    findings: { type: 'array', items: { type: 'object', properties: {
      source: { type: 'string' }, severity: { type: 'string', enum: ['blocker', 'major', 'minor', 'nit'] },
      file: { type: 'string' }, line: { type: 'integer' }, title: { type: 'string' },
      detail: { type: 'string' }, suggested_fix: { type: 'string' } },
      required: ['source', 'severity', 'file', 'title', 'detail'] } },
    notes: { type: 'string' },
  },
  required: ['findings', 'notes'],
}

const CODEX_TASK = `Review this Oxleaf Commerce change${SLICE ? ` (slice ${SLICE})` : ''} against the specs in ../oxleaf/docs/commerce/. Check correctness, exact money arithmetic and rounding, error handling without panics, the boundaries of the crates in AGENTS.md, Laravel Rust fit (the version in Cargo.lock) (framework features over own code, jiff 1 Timestamp, uuid 1), that state changes go only through Oxleaf actions, API design and whether every AC has a test with exact values. Apply the joost-code-style-review skill as an extra lens. Report concrete findings with file, line, severity (P1/P2/P3) and a suggested fix.`

phase('Review')
const reviews = await parallel([
  () => agent(`${CONTEXT}

You run an INDEPENDENT review by Codex (OpenAI's CLI), not by yourself. With the Bash tool (timeout 600000), from the working directory:
- For a PR, or a branch whose changes are all committed: \`codex review --base ${PR ? '<the PR base branch>' : BASE} "${CODEX_TASK.replace(/"/g, '\\"')}"\`${PR ? ` after checking that the local HEAD equals the PR head (\`gh pr view ${PR} -R oxleaf/commerce --json headRefOid\`); if it does not, use the codex exec form and give Codex the output of \`gh pr diff ${PR} -R oxleaf/commerce\` on stdin` : ''}.
- When there are uncommitted or untracked changes: \`codex review\` cannot combine them with a prompt, so run \`codex exec -s read-only "<the same task>, for the uncommitted and untracked changes against ${BASE}"\`.
If Codex fails or times out, retry once with the codex exec form. Convert Codex's output faithfully into findings with source "codex" (P1 -> major or blocker as Codex states, P2 -> major, P3 -> minor, style-only -> nit). Do not add or drop findings. Put Codex's verdict and the exact command used in notes.`, { label: 'review: codex', phase: 'Review', schema: FINDINGS }),

  () => agent(`${CONTEXT}

Load and follow the skill "supermatt:code-review" (Standards, Spec and Adversarial axes). If it wants an external peer (Codex), skip that part: Codex reviews separately. Use the Laravel Rust skills for framework questions and verify every API claim against the pinned framework docs or source, not memory. Return findings with source "claude-review"; say in notes which axes ran and what you could not check.`, { label: 'review: claude', phase: 'Review', schema: FINDINGS }),

  () => agent(`${CONTEXT}

You check Laravel Rust and Oxleaf compatibility.
1. Read ../oxleaf/.agents/skills/writing-laravel-rust-apps/SKILL.md and the framework docs it points to for what the change touches (time, serialization, database, packages, console, config).
2. Dependency fit: in target/compat-check (inside the working directory; target/ is ignored) create a throwaway binary crate (edition 2024, the toolchain of rust-toolchain.toml) depending on every crate of this workspace by path, on laravel-rust at the version of Cargo.lock with default-features = false, and on oxleaf as this workspace's Cargo.toml names it. Run \`cargo tree -d --edges normal\` and \`cargo tree -i\` for jiff, uuid, serde, schemars and rust_decimal (they only resolve). Report duplicated major versions caused by commerce crates and whether \`sh scripts/check-core-main.sh\` still builds against core's main.
3. Boundaries: \`cargo tree -p oxleaf-commerce-pricing\` must show no laravel, oxleaf, tokio or clock dependency; oxleaf-commerce must keep laravel-rust at default-features = false.
4. Framework first: for each piece of new code in oxleaf-commerce that does something the framework offers (routing, config, migrations, models, events, queues, scheduling, HTTP client, time, validation, testing), check that the framework feature is used. Where the change uses an Oxleaf core API (extensions, actions, reads, capabilities, audit), check it against ../oxleaf/docs/spec/ and ../oxleaf/crates/oxleaf.
5. Afterwards delete target/compat-check (disk budget).
Return findings with source "laravel-compat" (empty when all is well) and the evidence in notes.`, { label: 'review: laravel-rust compat', phase: 'Review', schema: FINDINGS }),
])

const done = reviews.filter(Boolean)
const all = done.flatMap(r => r.findings || [])
const notes = done.map(r => r.notes || '').join('\n---\n')
if (done.length < 3) log(`Only ${done.length} of 3 reviewers returned; the missing review is reported as a gap`)
log(`Review: ${all.length} findings from ${done.length} reviewers`)

let triage = { confirmed: [], rejected: [] }
if (all.length) {
  phase('Triage')
  triage = (await agent(`${CONTEXT}

Independent reviewers reported these findings:
${JSON.stringify(all, null, 1)}

Be a skeptic. For each finding read the code and the spec and decide whether it is real. Reject it when the evidence is weak, when it contradicts a spec or a decision in brainstorm.md, or when it is a preference without a concrete cost. Merge findings with the same root cause, keeping every source. A finding that needs a decision of the commerce owner (a spec gap, a trade-off) is confirmed with needs_decision true and a recommendation.`, { label: 'triage findings', phase: 'Triage', schema: {
    type: 'object', properties: {
      confirmed: { type: 'array', items: { type: 'object', properties: {
        sources: { type: 'array', items: { type: 'string' } }, severity: { type: 'string' },
        file: { type: 'string' }, title: { type: 'string' }, why_real: { type: 'string' },
        fix: { type: 'string' }, needs_decision: { type: 'boolean' } },
        required: ['sources', 'severity', 'file', 'title', 'why_real', 'fix', 'needs_decision'] } },
      rejected: { type: 'array', items: { type: 'object', properties: {
        sources: { type: 'array', items: { type: 'string' } }, title: { type: 'string' }, reason: { type: 'string' } },
        required: ['sources', 'title', 'reason'] } } },
    required: ['confirmed', 'rejected'] } })) || { confirmed: [], rejected: [] }
}
log(`Triage: ${triage.confirmed.length} confirmed (${triage.confirmed.filter(f => f.needs_decision).length} need a decision), ${triage.rejected.length} rejected`)

return { reviewers: done.length, raw_findings: all, notes, confirmed: triage.confirmed, rejected: triage.rejected }
