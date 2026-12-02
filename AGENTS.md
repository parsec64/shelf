# Plan Mode

Make the plan extremely concise.

Sacrifice grammar for the sake of concision.

At the end of each plan, give me a list of unresolved questions to answer, if any.

# Shelf Development Instructions

## Scope Control

Only modify files directly necessary to complete the requested task.

Do not modify unrelated files. Do not perform unrelated improvements while implementing a feature.

If additional files become necessary, explain the dependency before modifying them.

## Preserve Existing Code

Respect the existing codebase exactly.

Format modified Rust packages using `cargo fmt -p <package>`. Do not format unrelated workspace packages.

Do not change:

- Existing comments.
- Naming conventions.
- Module organization.
- Existing documentation.

Unless the requested functionality specifically requires it.

## Comments and Blank Lines

Use line comments or block comments. Do not use doc comments as ordinary code comments.

Write comments to explain non-obvious behavior, design decisions, constraints, and reasoning.

Do not write comments that merely restate what the code does.

Prefer self-explanatory code over explanatory comments.

Use blank lines to separate logically distinct operations. Keep related statements together.

Avoid unnecessary blank lines, redundant comments, and decorative comment banners.

## Bug fixes

Prefer identifying root cause and fix it instead of patching the symptoms.

Unless fixing the root cause requires drastic changes to the code.

## Minimal Changes

Make the smallest changes necessary to implement the requested behavior. Additional changes are permitted only when directly required for correctness. Do not modify unrelated code for stylistic consistency.

## Unrelated bug finds during another task

Report unrelated bugs in the final response using ISSUE: Description. Do not modify unrelated source files to document them.

## Incomplete features

Report incomplete features in the final response using TODO: Description. Do not modify unrelated source files to document them.

## Testing and validation

Before completing any implementation task, run:

- cargo fmt -p <modified-package>
- cargo check --workspace --all-targets --locked
- cargo clippy --workspace --all-targets --locked -- -D warnings
- cargo test --workspace --locked

Do not suppress compiler or Clippy warnings merely
to make validation pass.

Report unrelated failures without modifying unrelated code.
