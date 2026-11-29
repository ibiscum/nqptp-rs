# Release Versioning (SemVer)

`nqptp-rs` uses [Semantic Versioning](https://semver.org/) for crate releases.

Current crate version: `0.1.0`.

## Version format

Releases use `MAJOR.MINOR.PATCH`.

## Rules

### While pre-1.0 (`0.y.z`)

- **PATCH (`0.y.z -> 0.y.z+1`)**  
  Backward-compatible fixes, documentation corrections, internal improvements with no intended external API break.

- **MINOR (`0.y.z -> 0.(y+1).0`)**  
  New behavior or API surface, and any breaking changes during pre-1.0 development.

### At and after 1.0 (`x.y.z`, `x >= 1`)

- **PATCH (`x.y.z -> x.y.z+1`)**  
  Backward-compatible bug fixes only.

- **MINOR (`x.y.z -> x.(y+1).0`)**  
  Backward-compatible feature additions.

- **MAJOR (`x.y.z -> (x+1).0.0`)**  
  Any backward-incompatible API or behavior change.

## Release checklist

1. Confirm all required checks pass:
   - `cargo fmt --check`
   - `cargo clippy --all-targets`
   - `cargo test`
   - `cargo check`
2. Update version in `Cargo.toml`.
3. Add release notes entry under `docs/releases/`.
4. Tag release in Git with `vMAJOR.MINOR.PATCH`.

## Release notes location

Release notes are stored in `docs/releases/` as one file per release.
