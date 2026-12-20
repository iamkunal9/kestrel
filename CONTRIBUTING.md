# Contributing

Thanks for helping. Kestrel is a small, low-resource macOS menu-bar app; most rules exist to keep it that way.

## Before you start

- Read [AGENTS.md](AGENTS.md). It is the single source for build, test and lint commands, the repository layout, how to add a module, and the engineering rules (theme tokens only, OS code behind platform traits, no polling, no new crate without an ADR). The same rules apply to people and to coding agents.
- For anything larger than a bug fix, open an issue first so the approach can be agreed.

## Decision records

Significant choices are recorded as Architecture Decision Records in [docs/decisions/](docs/decisions/): a new or removed dependency, an architecture change, a data-format change, a security tradeoff, or reversing an earlier decision.

- Read [docs/decisions/README.md](docs/decisions/README.md) and the ADRs related to your change. Check their "Alternatives considered" before proposing an option; it may already have been rejected.
- Add a new ADR (copy `docs/decisions/0000-template.md`) and an index row in the same pull request as the code.
- ADRs are immutable history. To change a decision, write a new ADR that supersedes the old one.
- Reference the ADR in commit messages, for example `feat: add clipboard store (ADR-0012)`.

Code comments such as `review H4` or `review M8` refer to findings in [docs/reviews/](docs/reviews/) (the 2026-12-19 systems review unless stated otherwise).

## Pull requests

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` must pass.
- Keep the idle memory and binary-size budgets in [docs/PLAN.md](docs/PLAN.md); say in the PR if a change affects them.
- If you change dependencies, run `scripts/notices.sh` and commit the updated `THIRD_PARTY_NOTICES`.
- Test permission flows from the app bundle (`scripts/bundle.sh`, then `open "dist/Kestrel Dev.app"`), not from a terminal.

## Security issues

Do not open public issues for vulnerabilities; see [SECURITY.md](SECURITY.md).

## Licence

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
