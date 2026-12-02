# Conventional Commits

CompatPy uses Conventional Commit messages to determine whether a change needs
a release and which SemVer version to prepare.

## Commit message format

Use this format:

```text
<type>[optional scope][!]: <short description>
```

Examples:

```text
feat(cli): add JSON output
fix(pypi): handle missing release metadata
docs(readme): clarify version support
test(parser): cover invalid version operands
ci(release): pin the ARM64 Linux build runner
```

Use a lowercase type. A scope is optional and describes the affected area.
The type, not the scope, determines whether a commit triggers a release.

## Version bumps

| Commit | Version bump | Example |
| --- | --- | --- |
| `fix:` | PATCH | `1.2.3` -> `1.2.4` |
| `feat:` | MINOR | `1.2.3` -> `1.3.0` |
| Any type with `!` | MAJOR | `1.2.3` -> `2.0.0` |
| Any type with a `BREAKING CHANGE:` footer | MAJOR | `1.2.3` -> `2.0.0` |

Mark a breaking change in the subject:

```text
feat(api)!: change the compatibility result format
```

Or use a footer, separated from the description by a blank line:

```text
fix(api): change the compatibility result format

BREAKING CHANGE: callers must handle the new result type
```

Breaking changes trigger a major version bump regardless of the commit type.
Their breaking details are also included in the generated changelog.

## Changes that do not trigger releases

Documentation, tests, CI, and maintenance-only changes should use their
corresponding types. These types do not trigger a release unless the commit is
marked as breaking:

```text
docs(readme): clarify supported versions
test(pypi): cover yanked releases
ci(release): adjust the release workflow
chore(deps): update development tooling
```

Because the type controls release behavior, `fix(ci): ...` triggers a PATCH
release. Use `ci:`, `docs:`, `test:`, or `chore:` for changes that are only
about those areas.

## Release process

1. Make your changes and use a Conventional Commit message for each commit that
   will appear on `main`.
2. Open and merge your pull request. If using squash merge, make the squash
   commit title Conventional; release automation analyzes the commits on
   `main`.
3. After a release-worthy change reaches `main`, release-plz creates or updates
   a release pull request with the proposed Cargo version and changelog.
4. Review and merge the release pull request. The automation creates the
   version tag and dispatches the existing release workflow, which builds the
   release assets and handles crates.io and GitHub publishing.
