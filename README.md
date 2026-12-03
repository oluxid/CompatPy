# CompatPy

**Find which Python versions satisfy your project's declared dependencies.**

CompatPy is a command-line tool written in Rust. It discovers dependencies in a Python project, retrieves package release metadata from [PyPI](https://pypi.org/), and checks the declared requirements against a range of Python versions.

It reports each candidate Python version as **compatible**, **incompatible**, or **unknown**, with per-dependency details explaining the result.

> CompatPy is a metadata-based compatibility checker, not a package installer or a complete dependency resolver. See [How compatibility is evaluated](#how-compatibility-is-evaluated) and [Current scope and limitations](#current-scope-and-limitations).

## Features

- Discover dependencies from supported requirements files and pyproject.toml.
- Normalize Python package names.
- Parse version constraints and PEP 508 environment markers.
- Apply PEP 621 `project.requires-python` restrictions.
- Include PEP 621 optional-dependency groups only when selected.
- Retrieve release metadata from PyPI.
- Select a matching package release using PEP 440 version ordering.
- Check the selected release's Requires-Python metadata.
- Report compatible, incompatible, and unknown outcomes separately.
- Show the source file for each discovered dependency.

## Installation

### Prebuilt binaries

Prebuilt binaries are published on the [GitHub Releases](https://github.com/oluxid/CompatPy/releases) page.

| Platform | Architectures |
| --- | --- |
| Linux | x86_64, ARM64 |
| Windows | x86_64, ARM64 |
| macOS | x86_64, ARM64 |

A Windows MSI installer is also built for x86_64. Download the asset for your platform from the Releases page. Extract the archive if necessary, then run the compatpy executable.

Example on Windows PowerShell:

````powershell
Expand-Archive .\compatpy-x86_64-pc-windows-msvc.zip -DestinationPath .\compatpy
.\compatpy\compatpy.exe "C:\path\to\your\project"
````

### Install with Cargo

With Rust and Cargo installed, install the published crate:

````sh
cargo install compatpy
````

Or install directly from the Git repository:

````sh
cargo install --git https://github.com/oluxid/CompatPy.git
````

### Build from source

````sh
git clone https://github.com/oluxid/CompatPy.git
cd CompatPy
cargo build --release
````

The optimized executable is written to target/release/ (target/release/compatpy.exe on Windows).

## Usage

Pass the root directory of the Python project you want to inspect:

````sh
compatpy /path/to/project
compatpy /path/to/project --min-python 3.9 --max-python 3.13
compatpy /path/to/project --optional-group test --optional-group docs
````

On Windows PowerShell:

````powershell
compatpy "C:\path\to\project"
````

CompatPy scans supported project files, looks up each discovered package on PyPI, and prints a compatibility report.

`--min-python` and `--max-python` accept inclusive Python 3 `MAJOR.MINOR` bounds. The defaults
are 3.7 and 3.15; if one bound is omitted, its default is used. For example, `--min-python 3.9`
checks 3.9 through 3.15. Patch versions and Python major versions other than 3 are not accepted.

For PEP 621 projects, `project.requires-python` further restricts the candidate versions. A
candidate outside that constraint is reported as incompatible with a project-specific reason.
If the field is absent, it does not restrict the configured candidate range.

Optional dependencies in `[project.optional-dependencies]` are excluded by default. Select one
or more groups with repeatable `--optional-group NAME` flags. Group names follow PEP 685 syntax
and normalization; names that normalize to the same value are rejected. Unknown selected groups
and malformed discovery-relevant metadata are reported with the `pyproject.toml` path. Every
declared group is validated, including unselected groups, but only selected groups contribute
dependencies to the analysis.

Discovery is not full PEP 621 conformance validation. It validates the metadata used for
compatibility analysis, but does not require `project.name` or validate unrelated project
metadata. Strict PEP 621 validation, if needed, should be performed separately.

Project optional-dependency groups are distinct from extras in an individual requirement such as
`requests[security]`: the group option selects a project installation set, while `[security]`
remains an extra requested from that package.

### Environment markers

If any selected dependency contains a PEP 508 environment marker, CompatPy requires an explicit target environment:

````sh
compatpy /path/to/project --target-environment target.json
````

CompatPy does not silently assume that the machine running the check is the intended target. The JSON file must provide all eleven standardized PEP 508 environment fields:

````json
{
  "implementation_name": "cpython",
  "implementation_version": "3.12.0",
  "os_name": "posix",
  "platform_machine": "x86_64",
  "platform_python_implementation": "CPython",
  "platform_release": "6.8.0",
  "platform_system": "Linux",
  "platform_version": "generic",
  "python_full_version": "3.12.0",
  "python_version": "3.12",
  "sys_platform": "linux"
}
```

When running a downloaded portable binary directly on Windows:

```powershell
.\release\compatpy.exe "C:\path\to\your\project"
```

CompatPy will discover the project's dependencies, inspect their package metadata, and recommend Python versions that satisfy the declared requirements.

The report classifies each supported Python version as compatible, incompatible, or unknown
and includes each dependency's result and source file. A failed PyPI lookup is reported as
unknown and never counts as proof of compatibility; available metadata with no release
matching a declared version constraint is reported as incompatible.

### Help and version

````sh
compatpy --help
compatpy --version
````

## Supported project files

CompatPy currently discovers dependencies from these locations:

| Location | What is read |
| --- | --- |
| requirements.txt | Requirements in the project root |
| requirements/*.txt | Immediate .txt files in the requirements directory |
| pyproject.toml | PEP 621 `project.dependencies` and `project.requires-python`; optional-dependency groups selected with `--optional-group` |
| Editable local project | The base `project.dependencies` array in the local project's pyproject.toml, when found through an editable local-path requirement |

Editable local projects do not need `project.name` for dependency discovery. Their
`requires-python` and optional-dependency groups are not applied to the root project analysis.
If a local project's TOML or base dependency metadata is malformed, CompatPy warns and skips
that local project's dependencies while continuing to discover root requirements and other
editable local projects.

For example, this pyproject.toml declaration is supported:

````toml
[project]
dependencies = [
    "requests>=2.31",
    "urllib3>=1.26,<3",
    "typing-extensions; python_version < '3.11'"
]

[project.optional-dependencies]
test = ["pytest>=8", "coverage[toml]>=7; python_version >= '3.9'"]
````

The library API exposes `discover_project` and `ProjectOptions` for selecting project groups:

````rust
use compatpy::{ProjectOptions, discover_project};
use std::path::Path;

let project = discover_project(
    Path::new("./my-project"),
    &ProjectOptions {
        optional_groups: vec!["test".to_owned()],
    },
)?;
println!("Requires-Python: {:?}", project.requires_python);
````

For compatibility analysis, pass the discovered dependencies and `requires_python` to
`analyze_project_python_versions` or `analyze_project_python_versions_in_range`; project-level
exclusions remain separate from per-dependency outcomes.

Requirements are normalized and retain their source-file path in the report. Duplicate
requirements are removed when their parsed dependency records are identical. PEP 508 markers on
selected optional dependencies retain the same target-environment behavior as base dependencies.

## How compatibility is evaluated

By default, CompatPy evaluates Python 3 minor candidates from 3.7 through 3.15. Use
`--min-python` and `--max-python` to choose another inclusive Python 3 minor-version range.
Candidates are generated in numeric order. The range is numeric; CompatPy does not check whether
each candidate Python release has already been released.

Each minor candidate `X.Y` is evaluated as the representative patch version `X.Y.0` for
`Requires-Python`. For example, candidate 3.9 satisfies `>=3.9` and `<=3.9.0`, but not
`>=3.9.2`, `!=3.9.0`, or `<3.9.0`; it satisfies `!=3.9.2`. A compatible result for 3.9 only
establishes that representative 3.9.0 satisfies the analyzed metadata. It does not verify every
Python 3.9 patch release.

When an explicit target environment is supplied, marker evaluation uses its exact
`python_full_version` for the candidate matching that environment's `python_version`. Other
minor candidates use their `.0` representative for `python_full_version`.

For each discovered dependency, CompatPy:

1. Queries the package's JSON metadata on PyPI.
2. Parses available release versions using PEP 440.
3. For each Python candidate, filters releases by the declared version constraint and that release's Requires-Python metadata.
4. Ignores releases whose files are all yanked, except when the dependency is explicitly pinned with `==` or `===`. A pinned yanked release is reported with a warning and its yank reason when available.
5. Selects the highest eligible stable release; if none is eligible, it falls back to the highest eligible prerelease.
6. Evaluates the dependency's environment marker for each candidate, when a target environment was supplied.

A release version is considered yanked only when all of its distribution files are yanked. A yanked release is not used to satisfy a range or an unpinned requirement.

A candidate's overall status is determined from its applicable dependencies:

| Status | Meaning |
| --- | --- |
| **Compatible** | Every applicable dependency has an eligible selected release whose Requires-Python metadata allows the candidate. |
| **Incompatible** | The candidate is excluded by project `requires-python`, or at least one applicable dependency has no release matching its declared version constraint or no matching release is eligible for the candidate. Project exclusions have a separate reason in the report. |
| **Unknown** | No known incompatibility was found, but at least one applicable dependency could not be checked because its PyPI metadata was unavailable or malformed Requires-Python metadata could affect release selection. |

A dependency whose marker evaluates to false is reported as **not applicable** for that candidate and does not affect its status.

Candidates excluded by project `requires-python` are reported as incompatible with a separate
project reason; dependency-level candidate checks are not performed for those candidates.

An unknown result is deliberately not counted as compatible. A known incompatibility takes precedence over an unknown result when determining the candidate's overall status.

## Understanding the report

The output has three main parts:

- **Dependency lookup:** the declared requirement, its source file, and the selected PyPI release or lookup result.
- **Compatible Python versions:** candidates whose overall status is compatible.
- **Candidate analysis:** the status of every candidate, any project-level exclusion reason, and the outcome for each dependency.

A failed PyPI request produces an unknown outcome. If PyPI responds successfully but no matching release is eligible for a candidate because of the version constraint, Requires-Python, or yanked-release policy, the dependency is incompatible. These situations are reported separately.

The dependency lookup line is an overview of the highest version-constraint match. Candidate analysis reports the release actually selected for each Python version, including its Requires-Python value.

## Current scope and limitations

CompatPy is intentionally narrower than a full package manager or environment solver.

- **No transitive dependency resolution:** it checks dependencies discovered in the project's supported declarations. It does not recursively resolve their dependencies.
- **Direct dependencies only:** CompatPy selects the newest eligible release separately for each Python candidate, but does not recursively resolve transitive dependencies or backtrack across dependency conflicts.
- **PyPI is the metadata source:** lookups require an internet connection and depend on the metadata published by PyPI.
- **Direct URLs and VCS requirements are not fetched as package sources:** their package names can be parsed, but release metadata is still looked up on PyPI. CompatPy does not inspect a Git repository, URL archive, or local wheel to determine its actual metadata.
- **Limited requirements-file directives:** pip options and non-editable local paths are not resolved as dependencies. Requirements-file include and constraint directives are not expanded.
- **Limited pyproject.toml coverage:** CompatPy reads PEP 621 dependencies, `requires-python`, and explicitly selected optional-dependency groups. PEP 735 dependency groups, Poetry-specific tables, and other tool-specific sections are not currently analyzed.
- **Representative patch policy:** minor candidates use `X.Y.0` for `Requires-Python`; the analysis does not verify every patch release in a minor series.
- **Python 3 candidates only:** range flags accept Python 3 `MAJOR.MINOR` values. Dynamic discovery of released Python versions and patch-specific candidate mode are not implemented.

The report is an informative metadata check, not a guarantee that installation or execution will succeed. Build backends, operating-system libraries, package build availability, transitive dependencies, and runtime behavior are outside its current analysis.

## Development

Requirements:

- Rust 1.85 or newer
- Cargo
- Internet access when running CompatPy against a project, so package metadata can be retrieved from PyPI

Useful commands:

````sh
# Run the test suite
cargo test

# Format the code
cargo fmt

# Check formatting without changing files
cargo fmt --all -- --check

# Run Clippy
cargo clippy --all-targets --all-features -- -D warnings

# Build an optimized binary
cargo build --release
````

The release workflow validates the version, runs formatting, Clippy and tests, verifies the crate package, builds the supported release targets, and publishes the crate and GitHub Release.

## Contributing

Bug reports, tests, and focused improvements are welcome.

- Check the current implementation and existing issues before starting work.
- Open an issue to discuss larger changes before implementing them.
- Include tests for behavior changes where appropriate.
- Keep documentation aligned with the behavior implemented in the code.
- Use [Conventional Commits](CONVENTIONAL_COMMITS.md) for commit messages and
  release automation.

## License

CompatPy is licensed under the [MIT License](LICENSE).
