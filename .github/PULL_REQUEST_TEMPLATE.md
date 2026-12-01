## What changed

<!-- One paragraph. Name the failure or the gap this closes. -->

## Area

<!-- memory / kernel / effects / worker / tools / brain / server / CLI / doctor / evals / docs / CI -->

## Invariants

- [ ] Acknowledged work cannot be lost on restart.
- [ ] Every external effect is a row committed with the state that decided it.
- [ ] Untrusted text cannot become an instruction, path escape, or shell fragment.
- [ ] No third dependency without a `docs/003-decisions.md` entry.
- [ ] Existing CLI and configuration keys are unchanged, or the change is documented.

## Verification

Paste the commands you ran and their result:

```sh
cargo fmt --check
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo run --release -- eval all
cargo run --release -- doctor --strict
```

## Tests added

<!-- Which test proves the change, and which test proves it cannot regress? -->

## Risk

<!-- Migration, schema, permissions, egress, or model-provider behavior. -->
