export const meta = {
  name: 'commerce-slice-build',
  description: 'Oxleaf Commerce build: build one slice C-NN of docs/commerce/slices.md test-first, gate it, verify every AC independently, review it with commerce-review, and commit it on a feature branch of oxleaf-commerce',
  whenToUse: 'Build one commerce slice. Needs args: {"slice": "C-NN"}. Optional: "pr": true to push the branch and open a pull request on oxleaf/commerce after the commit (default: commit locally only), "review_script" (path of commerce-review.js when the saved workflow is not registered). Run from an oxleaf-commerce session started with `claude --add-dir ../oxleaf`. Never builds or commits core: a core gap becomes a proposed entry for docs/commerce/core-needs.md.',
  phases: [
    { title: 'Precondition', detail: 'sync both repositories, clean tree, dependencies built, disk, feature branch' },
    { title: 'Plan', detail: 'read the slice and its specs; ACs, work packages, assumptions' },
    { title: 'Check first', detail: 'probe every framework and core assumption before building on it' },
    { title: 'Build', detail: 'one builder per work package, test-first' },
    { title: 'Gates', detail: 'fmt, clippy, tests, locked lockfile; fix between attempts' },
    { title: 'Verify', detail: 'independent check of every AC against its test and the code' },
    { title: 'Review', detail: 'commerce-review: Codex, Claude, Laravel Rust compatibility, triage' },
    { title: 'Fix', detail: 'apply confirmed review findings and rerun the gates' },
    { title: 'Commit', detail: 'one commit with the Slice trailer on the feature branch; push and PR only when asked' },
  ],
}

const A = args || {}
const SLICE = String(A.slice || '').trim().toUpperCase()
if (!/^C-\d{2}$/.test(SLICE)) return { status: 'stopped', reason: `args.slice must be "C-NN", got "${A.slice || ''}"` }
const OPEN_PR = A.pr === true
// Slices built before the "Slice: C-NN" trailer convention, recognised by their commit on main.
const BUILT_BEFORE_TRAILERS = { 'C-01': '4cf2cad', 'C-02': 'ab8be54' }

const CONTEXT = `
You work on Oxleaf Commerce, the e-commerce extension of Oxleaf CMS on Laravel Rust. Nobody is watching: never ask a question; when something needs the commerce owner, report it.
- Working directory: the oxleaf-commerce repository. Read its AGENTS.md first: two crates (oxleaf-commerce-pricing pure and framework-free; oxleaf-commerce the Laravel Rust package laid out as the package skeleton; money is oxleaf-money in its own repository oxleaf/money, a git dependency), the versions, the package rules, the checks, and the package skills in .agents/skills/.
- Design: ../oxleaf/docs/commerce/ (slices.md, spec/*.md, brainstorm.md for decisions, core-needs.md). Core: commerce compiles against oxleaf as Cargo.toml names it, the published version whose source is in ~/.cargo/registry (the version in Cargo.lock); ../oxleaf (oxleaf/cms) is core's main, with its specs in ../oxleaf/docs/spec/ and its code in ../oxleaf/crates/oxleaf. An API that is on core's main but not in the published version is a core gap until core releases it. Laravel Rust skills: ../oxleaf/.agents/skills/ (writing-laravel-rust-apps first, then the one for the area: database-and-models, testing-laravel-rust-apps, validation-and-input, auth-and-authorization, queues-and-workflows). Framework docs for the pinned version: \`node .agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs\` in the working directory. Verify every framework or core API against those docs or the source, never from memory.
- Laravel Rust first: use the framework feature where one exists; own code only for commerce semantics.
- Never change anything in ../oxleaf: not the code, not the specs, not docs/commerce. A gap in core becomes a proposed core-need in your report. A gap or contradiction in the commerce spec becomes a spec question in your report; resolve it the way the spec most plausibly means and say so, or stop when you cannot.
- Disk: the machine has little free space. Remove probe crates and temp files you create; keep build output under target/.
- Write code and docs in English, doc comments in the style of the existing commerce crates. Do not commit, push or open anything unless a step says so.
- Checks: cargo fmt --all, cargo clippy --workspace --all-targets --locked -- -D warnings, cargo test --workspace --locked, and sh scripts/check-core-main.sh (the same against core's main).`

// ------------------------------------------------------------------------------------------
phase('Precondition')
const pre = await agent(`${CONTEXT}

Your task: decide whether slice ${SLICE} can be built now, and prepare the branch.
1. Run \`sh scripts/sync.sh\` and read its output. Then \`git status --porcelain\` in the working directory, and \`git status --porcelain\` plus \`git wb status --porcelain\` in ../oxleaf. Any line in the commerce tree (other than target/) means the tree is not clean: stop. Local changes in ../oxleaf do not stop the build, but report them, and report when ../oxleaf could not be synced.
2. Read ${SLICE} in ../oxleaf/docs/commerce/slices.md: its name, goal, scope, "Depends on", specs and ACs (expand ranges such as AC-PRICE-01..14 into single IDs). Unknown slice: stop.
3. Dependencies: a commerce slice C-NN is built when origin/main of oxleaf-commerce has a commit with the trailer "Slice: C-NN" (\`git log origin/main --format='%(trailers:key=Slice,valueonly)'\`), or for these slices built before that convention when this commit is in origin/main: ${JSON.stringify(BUILT_BEFORE_TRAILERS)}. A core slice S-NN is built when ../oxleaf HEAD has a commit with the trailer "Slice: S-NN". ${SLICE} itself must not be built yet. An unbuilt dependency stops the build.
4. Disk: \`df -Pk .\`; below 10 GiB free (Available × 1024 < 10737418240) run \`cargo clean\` once and measure again; still below: stop.
5. When ok: be on main at origin/main (\`git switch main\`, it is clean), then create and switch to the branch feature/commerce-${SLICE.toLowerCase()}-<two or three words of the slice name in kebab case>. If that branch exists already, stop and report it.`, { label: 'precondition', phase: 'Precondition', schema: {
  type: 'object', properties: {
    ok: { type: 'boolean' }, reason: { type: 'string' }, sync_output: { type: 'string' },
    slice_name: { type: 'string' }, branch: { type: 'string' }, base_commit: { type: 'string' },
    specs: { type: 'array', items: { type: 'string' } }, acs: { type: 'array', items: { type: 'string' } },
    dependencies: { type: 'array', items: { type: 'object', properties: { slice: { type: 'string' }, built: { type: 'boolean' }, evidence: { type: 'string' } }, required: ['slice', 'built', 'evidence'] } },
    free_bytes: { type: 'integer' }, notes: { type: 'string' } },
  required: ['ok', 'reason', 'sync_output', 'slice_name', 'branch', 'base_commit', 'specs', 'acs', 'dependencies', 'free_bytes', 'notes'] } })
if (!pre) return { status: 'stopped', slice: SLICE, stage: 'precondition', reason: 'the precondition agent failed' }
log(`Precondition: ${pre.ok ? `ok on ${pre.branch}, ${pre.acs.length} ACs` : `stopped: ${pre.reason}`}`)
if (!pre.ok) return { status: 'stopped', slice: SLICE, stage: 'precondition', reason: pre.reason, sync: pre.sync_output, dependencies: pre.dependencies }

const SLICE_CONTEXT = `${CONTEXT}
- Slice: ${SLICE} "${pre.slice_name}", on branch ${pre.branch} from ${pre.base_commit}. Specs: ${pre.specs.join('; ')}. ACs: ${pre.acs.join(', ')}.`

// ------------------------------------------------------------------------------------------
phase('Plan')
const plan = await agent(`${SLICE_CONTEXT}

Your task: plan the slice; write no code.
Read the slice entry, every spec section it names, the decisions in brainstorm.md that touch it, the core spec sections those name, and the code it builds on. Load "supermatt:codebase-design" for module and interface decisions.
Produce: work packages in build order (each with the ACs it makes pass, the files it creates or changes, and the skills its builder must load), every assumption about the framework or the core API the build relies on (each as a claim a probe can confirm or refute, with where to check it), the dependencies to add (crate, version range compatible with ../oxleaf's pins, features), spec questions, and proposed core-needs. Set blocked when the slice cannot be built as specified (a contradiction, a missing core API with no reasonable path); say why.`, { label: 'plan', phase: 'Plan', schema: {
  type: 'object', properties: {
    packages: { type: 'array', items: { type: 'object', properties: {
      key: { type: 'string' }, goal: { type: 'string' }, acs: { type: 'array', items: { type: 'string' } },
      files: { type: 'array', items: { type: 'string' } }, skills: { type: 'array', items: { type: 'string' } } },
      required: ['key', 'goal', 'acs', 'files', 'skills'] } },
    assumptions: { type: 'array', items: { type: 'object', properties: { id: { type: 'string' }, claim: { type: 'string' }, where: { type: 'string' } }, required: ['id', 'claim', 'where'] } },
    dependencies: { type: 'array', items: { type: 'string' } },
    spec_questions: { type: 'array', items: { type: 'string' } },
    core_needs: { type: 'array', items: { type: 'string' } },
    blocked: { type: 'boolean' }, blocked_reason: { type: 'string' } },
  required: ['packages', 'assumptions', 'dependencies', 'spec_questions', 'core_needs', 'blocked', 'blocked_reason'] } })
if (!plan) return { status: 'stopped', slice: SLICE, stage: 'plan', reason: 'the plan agent failed', branch: pre.branch }
const planned = new Set(plan.packages.flatMap(p => p.acs))
const unplanned = pre.acs.filter(id => !planned.has(id))
log(`Plan: ${plan.packages.length} packages, ${plan.assumptions.length} assumptions${unplanned.length ? `, ${unplanned.length} ACs without a package: ${unplanned.join(', ')}` : ''}`)
if (plan.blocked) return { status: 'stopped', slice: SLICE, stage: 'plan', reason: plan.blocked_reason, branch: pre.branch, spec_questions: plan.spec_questions, core_needs: plan.core_needs }

// ------------------------------------------------------------------------------------------
let checks = { results: [] }
if (plan.assumptions.length) {
  phase('Check first')
  checks = (await agent(`${SLICE_CONTEXT}

Your task: confirm or refute each assumption before anything is built on it:
${JSON.stringify(plan.assumptions, null, 1)}
Read the framework docs and source in ~/.cargo/registry (the pinned laravel-rust version), and ../oxleaf/crates/oxleaf and its specs. Where reading cannot settle it, write the smallest probe under target/probe-${SLICE.toLowerCase()}/ (a throwaway crate) and run it; delete the probe afterwards. For a refuted assumption give the correct API or behaviour, and whether the slice can still be built (with what change) or is blocked. Load "supermatt:dependency-vetting" for every dependency the plan adds: ${JSON.stringify(plan.dependencies)}.`, { label: 'check first', phase: 'Check first', schema: {
    type: 'object', properties: {
      results: { type: 'array', items: { type: 'object', properties: {
        id: { type: 'string' }, verdict: { type: 'string', enum: ['confirmed', 'refuted', 'unsettled'] },
        evidence: { type: 'string' }, consequence: { type: 'string' } }, required: ['id', 'verdict', 'evidence', 'consequence'] } },
      dependency_vetting: { type: 'string' }, blocked: { type: 'boolean' }, blocked_reason: { type: 'string' },
      core_needs: { type: 'array', items: { type: 'string' } } },
    required: ['results', 'dependency_vetting', 'blocked', 'blocked_reason', 'core_needs'] } })) || { results: [], blocked: false, core_needs: [] }
  const refuted = checks.results.filter(r => r.verdict !== 'confirmed')
  log(`Check first: ${checks.results.length - refuted.length} confirmed, ${refuted.length} refuted or unsettled`)
  if (checks.blocked) return { status: 'stopped', slice: SLICE, stage: 'check first', reason: checks.blocked_reason, branch: pre.branch, checks: checks.results, core_needs: [...plan.core_needs, ...(checks.core_needs || [])] }
}
const CHECK_NOTE = checks.results.length
  ? `\nResults of the check-first probes (build on these, not on the original assumptions):\n${JSON.stringify(checks.results, null, 1)}`
  : ''

// ------------------------------------------------------------------------------------------
phase('Build')
const BUILD_SCHEMA = {
  type: 'object', properties: {
    report: { type: 'string' }, files: { type: 'array', items: { type: 'string' } },
    acs_passing: { type: 'array', items: { type: 'string' } }, acs_failing: { type: 'array', items: { type: 'string' } },
    spec_questions: { type: 'array', items: { type: 'string' } }, blocked: { type: 'boolean' }, blocked_reason: { type: 'string' } },
  required: ['report', 'files', 'acs_passing', 'acs_failing', 'spec_questions', 'blocked', 'blocked_reason'] }
const built = []
for (const pkg of plan.packages) {
  const r = await agent(`${SLICE_CONTEXT}${CHECK_NOTE}

Your task: build work package "${pkg.key}": ${pkg.goal}
ACs: ${pkg.acs.join(', ')}. Files: ${pkg.files.join(', ')}.
Packages built before this one: ${JSON.stringify(built.map(b => ({ key: b.key, report: b.report })))}.
Load "supermatt:tdd" and work test-first: write the test of each AC (named ac_<prefix>_<nn>_<what>, asserting the spec's exact values), see it fail, then implement. Also load: ${pkg.skills.join(', ') || 'the Laravel Rust skills that fit'}; for code in crates/commerce also the matching package skill in .agents/skills/ (adding-migrations, adding-commands, adding-configuration). Add dependencies through [workspace.dependencies] as caret requirements of the locked version written in full (AGENTS.md, Versions), compatible with core's exact pins. Stay inside this package's scope. End with fmt, clippy and the tests of this package green.`, { label: `build: ${pkg.key}`, phase: 'Build', schema: BUILD_SCHEMA })
  if (!r) return { status: 'stopped', slice: SLICE, stage: 'build', reason: `the builder of ${pkg.key} failed`, branch: pre.branch }
  built.push({ key: pkg.key, ...r })
  log(`Build ${pkg.key}: ${r.acs_passing.length} ACs passing, ${r.acs_failing.length} failing`)
  if (r.blocked) return { status: 'stopped', slice: SLICE, stage: 'build', reason: r.blocked_reason, branch: pre.branch, built }
}

// ------------------------------------------------------------------------------------------
const GATE_SCHEMA = {
  type: 'object', properties: {
    pass: { type: 'boolean' }, fmt: { type: 'boolean' }, clippy: { type: 'boolean' }, tests: { type: 'boolean' },
    locked: { type: 'boolean' }, test_count: { type: 'integer' }, failures: { type: 'array', items: { type: 'string' } },
    fixed: { type: 'array', items: { type: 'string' } } },
  required: ['pass', 'fmt', 'clippy', 'tests', 'locked', 'test_count', 'failures', 'fixed'] }
async function gates(label) {
  let g = null
  for (let attempt = 1; attempt <= 3; attempt++) {
    g = await agent(`${SLICE_CONTEXT}

Your task: run the gates on the whole workspace and${attempt > 1 ? ' fix what failed in the previous attempt, then' : ''} report: \`cargo fmt --all --check\`, \`cargo clippy --workspace --all-targets --locked -- -D warnings\`, \`cargo test --workspace --locked\`, \`sh scripts/check-core-main.sh\`, \`cargo metadata --locked --format-version 1 >/dev/null\`. ${attempt > 1 ? `Previous failures: ${JSON.stringify(g && g.failures)}. Fix the cause in the code (never weaken or delete a test, never lower a check); then rerun all five.` : 'Do not change any file in this first attempt: report only.'}`, { label: `${label} ${attempt}`, phase: 'Gates', schema: GATE_SCHEMA })
    if (g && g.pass) break
  }
  return g
}
phase('Gates')
const gate1 = await gates('gates')
log(`Gates: ${gate1 && gate1.pass ? `pass, ${gate1.test_count} tests` : 'failing after 3 attempts'}`)
if (!gate1 || !gate1.pass) return { status: 'stopped', slice: SLICE, stage: 'gates', reason: 'the gates still fail after 3 attempts', branch: pre.branch, gates: gate1 }

// ------------------------------------------------------------------------------------------
phase('Verify')
const VERIFY_SCHEMA = {
  type: 'object', properties: {
    acs: { type: 'array', items: { type: 'object', properties: {
      id: { type: 'string' }, verdict: { type: 'string', enum: ['met', 'not_met', 'no_test'] },
      test: { type: 'string' }, evidence: { type: 'string' } }, required: ['id', 'verdict', 'test', 'evidence'] } } },
  required: ['acs'] }
const verifyPrompt = extra => `${SLICE_CONTEXT}

Your task: verify independently, without trusting the builders' reports, that every AC of the slice is met: ${pre.acs.join(', ')}.
For each AC: find its test, check that the test asserts exactly what the AC's Given/When/Then says (the spec's exact values, not weaker ones), read the code it exercises, and run that test alone. "met" only when all three hold. Change no file.${extra}`
let verify = await agent(verifyPrompt(''), { label: 'verify ACs', phase: 'Verify', schema: VERIFY_SCHEMA })
let unmet = verify ? verify.acs.filter(a => a.verdict !== 'met') : pre.acs.map(id => ({ id, verdict: 'no_test', test: '', evidence: 'the verifier failed' }))
if (unmet.length) {
  log(`Verify: ${unmet.length} ACs not met, fixing once`)
  await agent(`${SLICE_CONTEXT}

Your task: make these ACs met, test-first, without weakening any test: ${JSON.stringify(unmet, null, 1)}
Then run fmt, clippy and the whole test suite.`, { label: 'fix unmet ACs', phase: 'Verify' })
  verify = await agent(verifyPrompt(`\nA previous verification found these unmet: ${unmet.map(a => a.id).join(', ')}.`), { label: 'verify ACs again', phase: 'Verify', schema: VERIFY_SCHEMA })
  unmet = verify ? verify.acs.filter(a => a.verdict !== 'met') : unmet
}
log(`Verify: ${pre.acs.length - unmet.length} of ${pre.acs.length} ACs met`)
if (unmet.length) return { status: 'stopped', slice: SLICE, stage: 'verify', reason: `ACs not met: ${unmet.map(a => a.id).join(', ')}`, branch: pre.branch, unmet }

// ------------------------------------------------------------------------------------------
phase('Review')
let review = null
try {
  review = await workflow(A.review_script ? { scriptPath: A.review_script } : 'commerce-review', { base: pre.base_commit, slice: SLICE })
} catch (e) {
  log(`Review: commerce-review could not run (${String(e && e.message || e)}); the slice is not committed without a review`)
  return { status: 'stopped', slice: SLICE, stage: 'review', reason: `commerce-review could not run: ${String(e && e.message || e)}`, branch: pre.branch }
}
const toFix = (review.confirmed || []).filter(f => !f.needs_decision)
const decisions = (review.confirmed || []).filter(f => f.needs_decision)
log(`Review: ${toFix.length} to fix, ${decisions.length} need the owner's decision, ${(review.rejected || []).length} rejected`)

// ------------------------------------------------------------------------------------------
let fix = null
if (toFix.length) {
  phase('Fix')
  fix = await agent(`${SLICE_CONTEXT}

Your task: apply these verified review findings, each with the smallest correct change, adding or adjusting a test where a finding is about behaviour:
${JSON.stringify(toFix, null, 1)}
Leave these alone, they wait for the commerce owner: ${JSON.stringify(decisions.map(d => d.title))}.
Then run fmt, clippy and the whole test suite.`, { label: 'fix review findings', phase: 'Fix', schema: {
    type: 'object', properties: { applied: { type: 'array', items: { type: 'string' } }, not_applied: { type: 'array', items: { type: 'string' } } },
    required: ['applied', 'not_applied'] } })
  const gate2 = await gates('gates after fixes')
  if (!gate2 || !gate2.pass) return { status: 'stopped', slice: SLICE, stage: 'fix', reason: 'the gates fail after the review fixes', branch: pre.branch, fix, gates: gate2 }
}

// ------------------------------------------------------------------------------------------
phase('Commit')
const commit = await agent(`${SLICE_CONTEXT}

Your task: commit the slice on ${pre.branch}${OPEN_PR ? ', push it and open a pull request' : ''}.
1. Check the branch is ${pre.branch} and that \`git status --porcelain\` lists only the slice's files (no probe crates, no target/). Remove leftovers you created; report anything else instead of committing it.
2. Load the git-conventions skill (robuust:git-conventions) and follow it. One commit: Conventional Commits subject under 50 characters describing what the slice adds; a body wrapped at 72 characters for a reader of the history (what it adds, the decisions it took, the ACs); the trailer line "Slice: ${SLICE}". No co-author and no "Generated with" lines.
3. ${OPEN_PR ? `Push with \`git push -u origin ${pre.branch}\` and open a pull request on oxleaf/commerce against main with \`gh pr create --body-file <file>\`: what the slice adds, Laravel Rust compatibility evidence, tests and review outcome, open decisions and proposed core-needs. No "Generated with" line.` : 'Do not push and open no pull request.'}
4. Run \`cargo clean\` (disk budget) and report \`git status --porcelain\` and \`git log --oneline -3\`.`, { label: 'commit', phase: 'Commit', schema: {
  type: 'object', properties: { committed: { type: 'boolean' }, commit: { type: 'string' }, subject: { type: 'string' }, pr_url: { type: 'string' }, git_status: { type: 'string' }, notes: { type: 'string' } },
  required: ['committed', 'commit', 'subject', 'pr_url', 'git_status', 'notes'] } })

return {
  status: commit && commit.committed ? 'built' : 'stopped',
  slice: SLICE, branch: pre.branch, commit,
  acs_met: pre.acs.length - unmet.length, acs_total: pre.acs.length,
  review: { confirmed: review.confirmed, rejected: review.rejected, reviewers: review.reviewers },
  fix,
  open_for_owner: {
    decisions,
    spec_questions: [...plan.spec_questions, ...built.flatMap(b => b.spec_questions)],
    core_needs: [...plan.core_needs, ...(checks.core_needs || [])],
  },
}
