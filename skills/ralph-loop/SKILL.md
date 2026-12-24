---
name: ralph-loop
description: Drive a bounded implementation cycle that repeatedly builds, tests, inspects failures, and fixes the Game Translation Lab until explicit acceptance criteria pass.
---

# Bounded Ralph loop

Use this workflow for sustained Rust work. Each iteration starts by checking repository state and the durable task notes, then performs one useful change and validates it. Persist progress in files and commits only when the user requests commits; do not depend on context surviving between iterations.

## Before the loop

Write explicit acceptance criteria and a short `TASKS.md` or issue checklist. Include commands, observable UI behavior, and what counts as done. Define a maximum iteration count and a stop condition. Do not loop indefinitely or spend paid inference without a user-approved budget.

## Each iteration

1. Read project `AGENTS.md`, task notes, git status, and the latest build/test output.
2. Select one highest-priority incomplete criterion; avoid unrelated cleanup.
3. Make the smallest coherent change. Preserve user changes and never rewrite the baseline without explicit instruction.
4. Run `cargo fmt --all -- --check`, targeted tests, then the relevant workspace/release build.
5. For UI work, launch the native Windows app and inspect the actual screen and interaction in Arabic and English. Text-only tests are not visual acceptance.
6. If a check fails, capture the concrete failure, fix it, and rerun the failed check. Do not mark complete because a command merely started.
7. Update task notes with passed checks, remaining blockers, and the next iteration.

## Stop conditions

Stop only when all stated acceptance criteria pass, the iteration budget is exhausted, or a hard dependency needs the user (such as credentials, unavailable game files, or a required external account). If exhausted, give the precise state and next action. Never claim “perfect” or “done” without the corresponding evidence.

## Release gate

Do not create or publish a release until the user’s release criteria pass, including clean Arabic shaping/bidi, working language switching, tested native behavior, and a successful release build. A failing CodeRabbit or test finding must be resolved or explicitly documented before release.
