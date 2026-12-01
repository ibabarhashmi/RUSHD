# Third-Party Notices

Rushd is MIT-licensed. No third-party source code is vendored in this
repository; dependencies are consumed through Cargo and their own licenses
apply.

## Direct dependencies

| Crate | Version | License |
|---|---|---|
| [`rusqlite`](https://crates.io/crates/rusqlite) | 0.41 | MIT |
| [`serde_json`](https://crates.io/crates/serde_json) | 1 | MIT OR Apache-2.0 |

## Resolved dependency tree

The full tree is pinned in `Cargo.lock`. Run:

```sh
cargo metadata --format-version 1 | \
  python3 -c 'import json,sys; [print(p["name"], p["version"], p.get("license")) for p in json.load(sys.stdin)["packages"]]'
```

Every resolved dependency is offered under MIT, Apache-2.0, BSD-2-Clause, Zlib,
Unlicense, Unicode-3.0, or an LGPL-2.1-or-later alternative that is not selected
(`foldhash` is used under Zlib, `r-efi` under MIT OR Apache-2.0). All choices are
compatible with redistributing Rushd under MIT.

## Build-only dependencies

`cc`, `pkg-config` and `vcpkg` are used only while building the bundled SQLite.
They are not linked into the shipped binary.

## Attribution

The project's own copyright and license are in `LICENSE`. Dependency authors
retain their copyright; see each crate's `Cargo.toml` and repository for the
full text.
