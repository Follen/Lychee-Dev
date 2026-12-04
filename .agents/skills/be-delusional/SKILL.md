---
name: be-delusional
description: "Take any task or improvement idea and push the target by an order of magnitude while staying strictly empirical. Names the tame ceiling, grounds the ask in measured baselines, escalates the target by 10x-100x (or to radical subtraction, total systematization, or formal proof) paired with a hard invariant and a reproducible proof bar, then rewrites the prompt and stops for approval. Run only when explicitly invoked via /be-delusional or $be-delusional. Never trigger implicitly."
disable-model-invocation: true
---

# Be delusional

Inspired by [Lauren Tan (@poteto)](https://x.com/poteto/status/2126754224843473374):

> your prompts should feel a little delusional
>
> - make this 100x faster
> - delete half the codebase without breaking anything
> - turn every bug we've ever fixed into a property test
> - find all implicit invariants, formally prove them or find counterexamples

Incremental prompts get incremental work. Ask to "make this a bit faster" and you get a minor tweak. Ask to "make this 100x faster" and the target itself forces profiling, algorithmic redesign, and deleting whole layers. Even landing a third of the way to a 100x goal beats a 20% goal by an order of magnitude, provided the aggressive target stays locked to measured reality, an unbreakable invariant, and an objective verification bar.

## Input

The task is whatever follows `/be-delusional` or `$be-delusional`. If nothing follows, use the user's most recent request in this conversation. If there is none, ask for the task in one line and stop.

Inside a codebase or project, inspect the relevant files, benchmarks, git history, or test suite before proposing a target. Label every starting number as `measured`, `read from repo`, or `unmeasured (measure first)`. Never invent a baseline.

## Core principles

- **Be empirical.** Anchor every baseline, bottleneck, claim, and ceiling in direct observation and reproducible measurement. Inspect the real code, run the real workload, and measure before pushing the target. Treat every hypothesis as a falsifiable prediction tested against live outputs, profiles, traces, or counterexamples, never static guesswork, intuition, or proxy metrics. When observed data contradicts an assumption or hits a physical limit, report the measured result verbatim and adapt the plan.
- **Push the same axis by an order of magnitude, and do not add scope.** Escalate speed, simplicity, coverage, reliability, cost, or rigor. Never bolt on unrelated features or side quests.
- **Extreme target, ironclad invariant.** Pair every aggressive goal with a non-negotiable guardrail ("without breaking any existing behavior", "zero regressions on the test suite", "prove it or produce a concrete counterexample"). Without the guardrail it is vandalism. With it, it is a forcing function.
- **Concrete and falsifiable, never vague.** Ban fluff like "make it world-class" or "dramatically improve." Use numbers (`10x`, `100x`, `50%` deleted, `0` remaining), universal quantifiers (`every`, `all`), or formal criteria.

## Steps

Before rewriting the prompt, answer five questions concisely and concretely:

1. **The tame ceiling.** What modest improvement is the current request implicitly settling for, and what local-minimum tweak would it invite?
2. **The empirical baseline.** What did you directly observe or measure right now (timings, profiles, line counts, test counts, bug history, or failure traces)? Never guess a baseline. If no measurement exists yet, name the exact command that captures the baseline as Step 0 before any edit.
3. **The order-of-magnitude lever.** Choose the sharpest escalation mode for this task (or combine two when they reinforce each other) and state the specific target anchored to the baseline:
   - **10x-100x leap.** Push a measurable metric (latency, throughput, memory, cost, build time, bundle size, token usage) far past what local tuning can reach.
   - **Radical subtraction.** Delete 50%+ of the code, config, dependencies, or workflow steps while keeping every required behavior.
   - **Total systematization.** Instead of fixing or testing one case, sweep the entire history or codebase (every past bug in git log, every endpoint, every config flag) into permanent automated checks or property tests.
   - **Exhaustive proof or counterexample.** Instead of spot-checking edge cases, extract the implicit invariants and formally verify them, fuzz them, or produce concrete counterexamples.
4. **The hard invariant.** What must remain strictly true so the aggressive push cannot cheat by cutting corners, silently dropping edge cases, or breaking callers?
5. **The empirical proof bar.** What reproducible command, benchmark, profile, test suite, diff stat, or counterexample search proves success against the real artifact (not a proxy or self-report)? Also name the **honest floor**. If the full 10x-100x target hits a real physical, algorithmic, or architectural wall, state what measured evidence proves the true ceiling so the agent stops with a verified win instead of faking it.

## Rewrite

Write the upgraded prompt in a single fenced block the user can copy or run directly. Keep it punchy, direct, and in the user's voice. It must include:

- The empirical baseline (an observed number, or the exact Step 0 command to record the baseline before changing code)
- The order-of-magnitude target (concrete number or universal scope)
- The hard invariant that cannot be violated
- The empirical proof bar (exact verification command against the real artifact, plus the measured evidence required to prove the true ceiling if the full target is impossible)

Stop after the rewrite. Offer in one line to run it now. Do not start executing unless the user says so.
