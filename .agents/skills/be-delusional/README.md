# Be delusional

Project-level skill adapted from [DannyMac180/skills (`be-delusional`)](https://github.com/DannyMac180/skills/tree/main/be-delusional), extended with `be empirical` as a first-class core principle.

Give it any task or improvement idea and it pushes the target by an order of magnitude while anchoring every baseline, hypothesis, and ceiling in direct observation and reproducible measurement.

## What it does

Before rewriting your prompt, it lays out five things:

1. **The tame ceiling.** What modest, local-minimum improvement your current prompt is implicitly settling for.
2. **The empirical baseline.** What has been directly observed or measured right now, or the exact Step 0 command to capture the baseline before editing.
3. **The order-of-magnitude lever.** How to push the same axis by 10x-100x (quantitative leap, radical subtraction, total systematization, or exhaustive proof or counterexample).
4. **The hard invariant.** The non-negotiable guardrail that stops the aggressive target from cutting corners or breaking behavior.
5. **The empirical proof bar.** The reproducible benchmark, test suite, diff metric, or ceiling proof that verifies success against the real artifact.

Then it rewrites your prompt to ask for exactly that, and stops so you can review it before running.

## Usage in Codex and Antigravity

This skill lives at `.agents/skills/be-delusional/SKILL.md` and requires explicit invocation in both Codex and Antigravity. Implicit invocation is disabled via `disable-model-invocation: true` in `SKILL.md` and `policy.allow_implicit_invocation: false` in `agents/openai.yaml`.

- In Codex, invoke `$be-delusional <task>`.
- In Antigravity, invoke `/be-delusional <task>` or `$be-delusional <task>`.

## Examples

```text
$be-delusional Speed up our CI test suite. It takes about 12 minutes right now.
```

```text
/be-delusional Clean up the legacy billing module so it is easier to maintain.
```

```text
/be-delusional Add regression tests for the race condition we just fixed in the queue worker.
```
