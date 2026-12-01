# Tool output contract

## Objective

Make the seven Sangkar tool responses sufficient for decisions without repeating the same fact. Fix misleading contract behavior before shrinking the wire. Keep the default compact without losing the difference between empty, partial, and stale answers.

## Scope

- In: `status`, `summary`, `search`, `trace`, `impact`, `expand`, `index`; CLI JSON and MCP JSON/TOON, read envelope semantics, index outcomes, scoped detail, client migration, fixtures and tests.
- Out: graph schema or migrations, index algorithm, ranker or risk formula changes, new graph tools, global `verbose`, other CLI verbs, installer and live release execution.

## Sources

- [Tool spec](../../docs/my-product/TOOLS-SPEC.md), [product design](../../docs/my-product/DESIGN.md), [index pipeline](../../docs/my-product/INDEXING-PIPELINE.md).
- [Rules](../../.agents/prompts/rules.md), [build and verification](../../.agents/prompts/run-build.md), [test map](../../.agents/prompts/test-map.md).

## Done when

- JSON consumers distinguish empty, partial, stale, ambiguous, bootstrapping and failed results without parsing `summary`. Moved-root behavior agrees on CLI/MCP; a different still-existing recorded root is refused.
- CLI `status --json` before publication and accepted `index --json` runs produce one envelope. MCP `index` can bootstrap a selected repo with an absent graph, without bypassing repo selection or wrong-DB refusal.
- All seven tool defaults meet the replacement field map; canonical facts, omitted diagnostics, cursor semantics, and zero/unknown/not-applicable meanings are documented and tested.
- Compatibility release notes identify canonical readers and the breaking cutover. Contract fixes and cutover can be released separately; no release or tag is authorized by this plan.
- `cargo fmt --manifest-path rust/Cargo.toml --all --check && cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings && cargo test --manifest-path rust/Cargo.toml --workspace` passes on isolated fixtures. Golden changes are intentional and reviewed.
