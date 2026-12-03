use owo_colors::{OwoColorize, Stream};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

use compatpy::{
    CandidateDependencyOutcome, CompatibilityStatus, DependencyAnalysis, DependencyResolution,
    PackageMetadata, ProjectOptions, PythonVersionRange, VERSION,
    analyze_project_python_versions_in_range, discover_project, fetch_pypi_metadata,
    select_package_release,
};
use pep508_rs::{MarkerEnvironment, MarkerEnvironmentBuilder};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TargetEnvironment {
    implementation_name: String,
    implementation_version: String,
    os_name: String,
    platform_machine: String,
    platform_python_implementation: String,
    platform_release: String,
    platform_system: String,
    platform_version: String,
    python_full_version: String,
    python_version: String,
    sys_platform: String,
}

impl TargetEnvironment {
    fn marker_environment(&self) -> Result<MarkerEnvironment, String> {
        MarkerEnvironment::try_from(MarkerEnvironmentBuilder {
            implementation_name: &self.implementation_name,
            implementation_version: &self.implementation_version,
            os_name: &self.os_name,
            platform_machine: &self.platform_machine,
            platform_python_implementation: &self.platform_python_implementation,
            platform_release: &self.platform_release,
            platform_system: &self.platform_system,
            platform_version: &self.platform_version,
            python_full_version: &self.python_full_version,
            python_version: &self.python_version,
            sys_platform: &self.sys_platform,
        })
        .map_err(|error| format!("Invalid target environment: {error}"))
    }
}

struct CliOptions {
    project_path: PathBuf,
    target_environment_path: Option<PathBuf>,
    python_range: PythonVersionRange,
    optional_groups: Vec<String>,
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.len() == 1 {
        match args[0].as_str() {
            "--version" | "-v" => {
                println!("compatpy {VERSION}");
                return;
            }
            "--help" | "-h" => {
                print_usage(&mut io::stdout().lock()).expect("failed to write usage");
                return;
            }
            _ => {}
        }
    }

    let status = run(
        &args,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        fetch_pypi_metadata,
    );

    if status != 0 {
        process::exit(status);
    }
}

fn run<F>(
    args: &[String],
    stdout: &mut impl Write,
    stderr: &mut impl Write,
    mut fetch_metadata: F,
) -> i32
where
    F: FnMut(&str) -> Result<PackageMetadata, String>,
{
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            let _ = writeln!(stderr, "Error: {error}");
            let _ = print_usage(stderr);
            return 1;
        }
    };

    let project_path = &options.project_path;
    if !project_path.is_dir() {
        let _ = writeln!(
            stderr,
            "Error: '{}' is not a valid directory.",
            project_path.display()
        );
        return 1;
    }

    let _ = writeln!(stdout, "Scanning\n{}", project_path.display());

    let project = match discover_project(
        project_path,
        &ProjectOptions {
            optional_groups: options.optional_groups.clone(),
        },
    ) {
        Ok(project) => project,
        Err(error) => {
            let _ = writeln!(stderr, "Error: {error}");
            return 1;
        }
    };
    let dependencies = project.dependencies;
    let requires_python = project.requires_python;

    if dependencies.is_empty() && requires_python.is_none() {
        let _ = writeln!(stdout, "No dependencies found.");
        return 0;
    }
    if dependencies.is_empty() {
        let _ = writeln!(stdout, "No dependencies found.");
    }

    let has_markers = dependencies
        .iter()
        .any(|dependency| dependency.marker.is_some());
    let target_environment = match options.target_environment_path {
        Some(path) => {
            let contents = match fs::read(&path) {
                Ok(contents) => contents,
                Err(error) => {
                    let _ = writeln!(
                        stderr,
                        "Error: failed to read target environment '{}': {error}",
                        path.display()
                    );
                    return 1;
                }
            };

            let target: TargetEnvironment = match serde_json::from_slice(&contents) {
                Ok(target) => target,
                Err(error) => {
                    let _ = writeln!(
                        stderr,
                        "Error: invalid target environment file '{}': {error}",
                        path.display()
                    );
                    return 1;
                }
            };

            let marker_environment = match target.marker_environment() {
                Ok(environment) => environment,
                Err(error) => {
                    let _ = writeln!(stderr, "Error: {error}");
                    return 1;
                }
            };

            Some((target, marker_environment))
        }
        None if has_markers => {
            let _ = writeln!(
                stderr,
                "Error: dependency markers require --target-environment <json-file> with all PEP 508 environment fields."
            );
            return 1;
        }
        None => None,
    };

    if let Some((target, _)) = &target_environment {
        match serde_json::to_string(target) {
            Ok(json) => {
                let _ = writeln!(stdout, "Target environment: {json}");
            }
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "Error: failed to display target environment: {error}"
                );
                return 1;
            }
        }
    } else {
        let _ = writeln!(
            stdout,
            "Target environment: not required (no dependency markers)"
        );
    }

    let _ = writeln!(
        stdout,
        "Python candidate range: {} (inclusive). Each X.Y candidate is evaluated as X.Y.0 for Requires-Python; other patch releases are not verified.",
        options.python_range
    );
    let _ = writeln!(
        stdout,
        "Project Requires-Python: {}",
        requires_python.as_deref().unwrap_or("not declared")
    );
    let selected_groups = if options.optional_groups.is_empty() {
        "none".to_owned()
    } else {
        options.optional_groups.join(", ")
    };
    let _ = writeln!(
        stdout,
        "Selected optional-dependency groups: {selected_groups}"
    );

    let _ = writeln!(stdout, "\nDependencies:");
    let mut dependency_analyses = Vec::with_capacity(dependencies.len());

    for dependency in &dependencies {
        let _ = writeln!(
            stdout,
            "  {} | required: {} | ({})",
            dependency.name,
            dependency.specifier.as_deref().unwrap_or("any"),
            dependency.source.display()
        );

        match fetch_metadata(&dependency.name) {
            Ok(metadata) => {
                match select_package_release(&metadata, dependency.specifier.as_deref()) {
                    Ok(selection) => {
                        for warning in &selection.warnings {
                            let message = format!("{}: {warning}", dependency.name);
                            let _ = writeln!(
                                stderr,
                                "{}: {message}",
                                "Warning".if_supports_color(Stream::Stderr, |text| {
                                    text.yellow().bold().to_string()
                                })
                            );
                        }

                        match selection.release {
                            Some(release) => {
                                let _ = writeln!(
                                    stdout,
                                    "    PyPI: highest version-constraint match {} | requires Python: {}",
                                    release.version,
                                    release.requires_python.as_deref().unwrap_or("any")
                                );
                                dependency_analyses.push(DependencyAnalysis {
                                    dependency: dependency.clone(),
                                    resolution: DependencyResolution::Metadata(metadata.clone()),
                                });
                            }
                            None => {
                                let _ = writeln!(
                                    stdout,
                                    "    PyPI: no matching release is eligible for the version constraint"
                                );
                                dependency_analyses.push(DependencyAnalysis {
                                    dependency: dependency.clone(),
                                    resolution: DependencyResolution::Metadata(metadata.clone()),
                                });
                            }
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(stderr, "Error: {error}");
                        return 1;
                    }
                }
            }
            Err(error) => {
                let _ = writeln!(stdout, "    PyPI: unavailable ({error})");
                dependency_analyses.push(DependencyAnalysis {
                    dependency: dependency.clone(),
                    resolution: DependencyResolution::Unknown { reason: error },
                });
            }
        }
    }

    let analyses = analyze_project_python_versions_in_range(
        &dependency_analyses,
        target_environment
            .as_ref()
            .map(|(_, environment)| environment),
        &options.python_range,
        requires_python.as_deref(),
    );

    match analyses {
        Ok(candidates) => {
            let compatible_versions = candidates
                .iter()
                .filter(|candidate| candidate.status == CompatibilityStatus::Compatible)
                .map(|candidate| candidate.python_version.as_str())
                .collect::<Vec<_>>();

            let _ = writeln!(stdout, "\ncompatible Python versions:");
            if compatible_versions.is_empty() {
                let _ = writeln!(stdout, "  None");
            } else {
                for version in compatible_versions {
                    let _ = writeln!(stdout, "  {version}");
                }
            }

            let _ = writeln!(stdout, "\nCandidate analysis:");
            for candidate in candidates {
                let status = match candidate.status {
                    CompatibilityStatus::Compatible => "compatible",
                    CompatibilityStatus::Incompatible => "incompatible",
                    CompatibilityStatus::Unknown => "unknown",
                };
                let _ = writeln!(stdout, "  Python {}: {status}", candidate.python_version);

                if let Some(reason) = candidate.project_exclusion_reason {
                    let _ = writeln!(stdout, "    Project: {reason}");
                }

                for result in candidate.dependencies {
                    let detail = match result.outcome {
                        CandidateDependencyOutcome::NotApplicable => {
                            "not applicable (marker is false)".to_owned()
                        }
                        CandidateDependencyOutcome::Resolved { release } => {
                            let mut detail = format!(
                                "resolved release {} (Requires-Python: {})",
                                release.version,
                                release.requires_python.as_deref().unwrap_or("any")
                            );
                            if release.yanked {
                                detail.push_str(" [yanked; explicitly pinned");
                                if let Some(reason) = release.yanked_reason.as_deref() {
                                    detail.push_str(&format!(": {reason}"));
                                }
                                detail.push(']');
                            }
                            detail
                        }
                        CandidateDependencyOutcome::Incompatible { reason }
                        | CandidateDependencyOutcome::Unknown { reason } => reason,
                    };
                    let _ = writeln!(
                        stdout,
                        "    {} | {} | ({})",
                        result.dependency.name,
                        detail,
                        result.dependency.source.display()
                    );
                }
            }
            0
        }
        Err(error) => {
            let _ = writeln!(stderr, "Error: compatibility analysis failed: {error}");
            1
        }
    }
}

fn parse_options(args: &[String]) -> Result<CliOptions, String> {
    let mut project_path = None;
    let mut target_environment_path = None;
    let mut minimum_python = None;
    let mut maximum_python = None;
    let mut optional_groups = Vec::new();
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--target-environment" => {
                if target_environment_path.is_some() {
                    return Err("--target-environment may only be specified once".to_owned());
                }
                index += 1;
                let Some(path) = args.get(index) else {
                    return Err("--target-environment requires a JSON file path".to_owned());
                };
                target_environment_path = Some(PathBuf::from(path));
            }
            "--min-python" => {
                if minimum_python.is_some() {
                    return Err("--min-python may only be specified once".to_owned());
                }
                index += 1;
                let Some(version) = args.get(index) else {
                    return Err("--min-python requires a MAJOR.MINOR version".to_owned());
                };
                minimum_python = Some(version.clone());
            }
            "--max-python" => {
                if maximum_python.is_some() {
                    return Err("--max-python may only be specified once".to_owned());
                }
                index += 1;
                let Some(version) = args.get(index) else {
                    return Err("--max-python requires a MAJOR.MINOR version".to_owned());
                };
                maximum_python = Some(version.clone());
            }
            "--optional-group" => {
                index += 1;
                let Some(group) = args.get(index) else {
                    return Err("--optional-group requires a group name".to_owned());
                };
                if group.starts_with('-') || group.trim().is_empty() {
                    return Err("--optional-group requires a group name".to_owned());
                }
                optional_groups.push(group.clone());
            }
            argument if argument.starts_with('-') => {
                return Err(format!("unexpected argument '{argument}'"));
            }
            _ => {
                if project_path.is_some() {
                    return Err("only one project directory may be specified".to_owned());
                }
                project_path = Some(PathBuf::from(&args[index]));
            }
        }
        index += 1;
    }

    Ok(CliOptions {
        project_path: project_path.ok_or_else(|| "a project directory is required".to_owned())?,
        target_environment_path,
        python_range: PythonVersionRange::from_bounds(
            minimum_python.as_deref(),
            maximum_python.as_deref(),
        )?,
        optional_groups,
    })
}

fn print_usage(writer: &mut impl Write) -> io::Result<()> {
    writeln!(
        writer,
        "Usage: compatpy <project-directory> [--target-environment <json-file>] [--min-python <MAJOR.MINOR>] [--max-python <MAJOR.MINOR>] [--optional-group <NAME>]..."
    )?;
    writeln!(writer, "       compatpy --help")?;
    writeln!(writer, "       compatpy --version")?;
    writeln!(
        writer,
        "Python 3 MAJOR.MINOR bounds are inclusive (defaults: 3.7 through 3.15)."
    )?;
    writeln!(
        writer,
        "Python minor candidates are evaluated at X.Y.0 for Requires-Python; this does not verify every patch release."
    )?;
    writeln!(
        writer,
        "Use --optional-group NAME to include a PEP 621 project optional-dependency group; repeat the option to select multiple groups."
    )?;
    writeln!(
        writer,
        "Project optional-dependency groups are separate from extras requested on individual dependencies."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use compatpy::PackageRelease;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_project(requirements: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("compatpy-cli-{unique}"));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("requirements.txt"), requirements).unwrap();
        path
    }

    fn target_environment_file(project: &Path, contents: &str) -> PathBuf {
        let path = project.join("target.json");
        fs::write(&path, contents).unwrap();
        path
    }

    fn full_target_json() -> &'static str {
        r#"{
            "implementation_name": "cpython",
            "implementation_version": "3.12.0",
            "os_name": "posix",
            "platform_machine": "x86_64",
            "platform_python_implementation": "CPython",
            "platform_release": "test-release",
            "platform_system": "Linux",
            "platform_version": "test-version",
            "python_full_version": "3.12.0",
            "python_version": "3.12",
            "sys_platform": "linux"
        }"#
    }

    fn metadata(requires_python: Option<&str>) -> PackageMetadata {
        PackageMetadata {
            name: "example".to_owned(),
            latest_version: "1.0.0".to_owned(),
            requires_python: None,
            releases: vec![PackageRelease {
                version: "1.0.0".to_owned(),
                requires_python: requires_python.map(str::to_owned),
                yanked: false,
                yanked_reason: None,
            }],
        }
    }

    #[test]
    fn marker_analysis_reports_target_and_filters_candidate_releases() {
        let project = temp_project("example; python_version < \"3.10\"\n");
        let target = target_environment_file(&project, full_target_json());
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            Ok(metadata(Some(">=3.9")))
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stderr.is_empty());
        assert!(stdout.contains("Target environment:"));
        assert!(stdout.contains("\"sys_platform\":\"linux\""));
        assert!(stdout.contains("  3.9\n"));
        assert!(!stdout.contains("  3.8\n"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_analysis_preserves_unmarked_dependencies_in_candidate_result() {
        let project = temp_project("example>=1\nconditional; python_version < \"3.10\"\n");
        let target = target_environment_file(&project, full_target_json());
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |name| {
            Ok(PackageMetadata {
                name: name.to_owned(),
                latest_version: "1.0.0".to_owned(),
                requires_python: None,
                releases: vec![PackageRelease {
                    version: "1.0.0".to_owned(),
                    requires_python: if name == "example" {
                        Some(">=3.12".to_owned())
                    } else {
                        Some(">=3.7".to_owned())
                    },
                    yanked: false,
                    yanked_reason: None,
                }],
            })
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stdout.contains("  3.12\n"));
        assert!(!stdout.contains("  3.11\n"));
        assert!(!stdout.contains("  3.9\n"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_false_dependency_without_release_does_not_exclude_candidates() {
        let project = temp_project("example; python_version < \"3.10\"\n");
        let target = target_environment_file(&project, full_target_json());
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            Err("fixture metadata unavailable".to_owned())
        });

        let stdout = String::from_utf8(stdout).unwrap();
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stdout.contains("  3.10\n"));
        assert!(!stdout.contains("  3.9\n"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_true_dependency_without_release_has_no_compatible_candidates() {
        let project = temp_project("example; python_version >= \"3.7\"\n");
        let target = target_environment_file(&project, full_target_json());
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            Err("fixture metadata unavailable".to_owned())
        });

        let stdout = String::from_utf8(stdout).unwrap();
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stdout.contains("compatible Python versions:\n  None"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn invalid_marker_returns_cli_error_without_compatibility_output() {
        let project = temp_project("example; python_version >>> \"3.10\"\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |_| panic!("invalid marker must fail before metadata lookup"),
        );

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 1);
        assert!(stderr.contains("requirements.txt"));
        assert!(stderr.contains("python_version >>>"));
        assert!(!stdout.contains("compatible Python versions:"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn project_requires_python_excludes_candidates_with_project_reason() {
        let project = temp_project("example>=1\n");
        fs::write(
            project.join("pyproject.toml"),
            "[project]\nrequires-python = '>=3.9'\n",
        )
        .unwrap();
        let args = vec![
            project.display().to_string(),
            "--min-python".to_owned(),
            "3.8".to_owned(),
            "--max-python".to_owned(),
            "3.9".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            Ok(metadata(Some(">=3.7")))
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stdout.contains("Python 3.8: incompatible"));
        assert!(stdout.contains("[project].requires-python \">=3.9\" excludes Python 3.8"));
        assert!(stdout.contains("Python 3.9: compatible"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn cli_selects_multiple_optional_groups_and_preserves_markers() {
        let project = temp_project("");
        let pyproject = project.join("pyproject.toml");
        fs::write(
            &pyproject,
            r#"[project]
dependencies = []

[project.optional-dependencies]
qa = ["optional-package; python_version >= '3.10'"]
docs = ["docs-package[render]>=1"]
"#,
        )
        .unwrap();
        let target = target_environment_file(&project, full_target_json());
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
            "--min-python".to_owned(),
            "3.9".to_owned(),
            "--max-python".to_owned(),
            "3.10".to_owned(),
            "--optional-group".to_owned(),
            "qa".to_owned(),
            "--optional-group".to_owned(),
            "docs".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |name| {
            Ok(PackageMetadata {
                name: name.to_owned(),
                latest_version: "1.0.0".to_owned(),
                requires_python: None,
                releases: vec![PackageRelease {
                    version: "1.0.0".to_owned(),
                    requires_python: Some(">=3.7".to_owned()),
                    yanked: false,
                    yanked_reason: None,
                }],
            })
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stdout.contains("optional-package"));
        assert!(stdout.contains("docs-package"));
        assert!(stdout.contains("not applicable (marker is false)"));
        assert!(stdout.contains(&pyproject.display().to_string()));
        assert!(stdout.contains("Python 3.10: compatible"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn unknown_cli_optional_group_fails_before_metadata_lookup() {
        let project = temp_project("");
        let pyproject = project.join("pyproject.toml");
        fs::write(
            &pyproject,
            "[project]\n[project.optional-dependencies]\ndev = []\n",
        )
        .unwrap();
        let args = vec![
            project.display().to_string(),
            "--optional-group".to_owned(),
            "missing".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            panic!("unknown group must fail before package metadata lookup")
        });

        assert_eq!(status, 1);
        let stderr = String::from_utf8(stderr).unwrap();
        assert!(stderr.contains(&pyproject.display().to_string()));
        assert!(stderr.contains("unknown optional-dependency group"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_analysis_requires_complete_explicit_target_environment() {
        let project = temp_project("example; sys_platform == \"linux\"\n");
        let target = target_environment_file(&project, r#"{"sys_platform":"linux"}"#);
        let args = vec![
            project.display().to_string(),
            "--target-environment".to_owned(),
            target.display().to_string(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            panic!("invalid target environment must fail before metadata lookup")
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 1);
        assert!(stderr.contains("invalid target environment file"));
        assert!(!stdout.contains("compatible Python versions:"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_dependencies_require_an_explicit_target_file() {
        let project = temp_project("example; sys_platform == \"linux\"\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |_| panic!("missing target environment must fail before metadata lookup"),
        );

        assert_eq!(status, 1);
        assert!(
            String::from_utf8(stderr)
                .unwrap()
                .contains("dependency markers require --target-environment")
        );
        assert!(
            !String::from_utf8(stdout)
                .unwrap()
                .contains("compatible Python versions:")
        );

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn configured_python_range_is_inclusive_and_discloses_representative_patch_policy() {
        let project = temp_project("example>=1\n");
        let args = vec![
            project.display().to_string(),
            "--min-python".to_owned(),
            "3.9".to_owned(),
            "--max-python".to_owned(),
            "3.10".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            Ok(metadata(Some(">=3.9.2")))
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stdout.contains("Python candidate range: 3.9 through 3.10 (inclusive)."));
        assert!(stdout.contains("Each X.Y candidate is evaluated as X.Y.0"));
        assert!(stdout.contains("Python 3.9: incompatible"));
        assert!(stdout.contains("Python 3.10: compatible"));
        assert!(!stdout.contains("Python 3.8:"));
        assert!(!stdout.contains("Python 3.11:"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn reversed_python_range_fails_before_metadata_lookup() {
        let project = temp_project("example>=1\n");
        let args = vec![
            project.display().to_string(),
            "--min-python".to_owned(),
            "3.15".to_owned(),
            "--max-python".to_owned(),
            "3.7".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(&args, &mut stdout, &mut stderr, |_| {
            panic!("invalid Python ranges must fail before metadata lookup")
        });

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 1);
        assert!(stderr.contains("Minimum Python version 3.15 must not exceed maximum 3.7"));
        assert!(!stdout.contains("Python candidate range:"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn malformed_and_unsupported_python_ranges_fail_before_metadata_lookup() {
        let project = temp_project("example>=1\n");

        for (flag, version, expected_error) in [
            ("--min-python", "3.9.0", "expected MAJOR.MINOR"),
            ("--max-python", "2.7", "only Python 3.x"),
        ] {
            let args = vec![
                project.display().to_string(),
                flag.to_owned(),
                version.to_owned(),
            ];
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();

            let status = run(&args, &mut stdout, &mut stderr, |_| {
                panic!("invalid Python ranges must fail before metadata lookup")
            });

            assert_eq!(status, 1);
            assert!(
                String::from_utf8(stderr).unwrap().contains(expected_error),
                "range {version:?} should report {expected_error:?}"
            );
            assert!(!String::from_utf8(stdout).unwrap().contains("Dependencies:"));
        }

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn marker_free_dependencies_keep_existing_cli_analysis() {
        let project = temp_project("example>=1\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |_| Ok(metadata(Some(">=3.12"))),
        );

        let stdout = String::from_utf8(stdout).unwrap();
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stdout.contains("Target environment: not required"));
        assert!(stdout.contains("Python candidate range: 3.7 through 3.15 (inclusive)."));
        assert!(stdout.contains("  3.12\n"));
        assert!(!stdout.contains("  3.11\n"));
        assert!(stdout.contains("Python 3.12: compatible"));
        assert!(stdout.contains("Python 3.11: incompatible"));
        assert!(stdout.contains("example | resolved release 1.0.0"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn unavailable_metadata_is_reported_as_unknown_with_package_and_source() {
        let project = temp_project("example>=1\nmissing-package>=1\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |name| match name {
                "example" => Ok(metadata(Some(">=3.12"))),
                "missing-package" => Err("PyPI lookup failed".to_owned()),
                _ => panic!("unexpected package lookup: {name}"),
            },
        );

        let stdout = String::from_utf8(stdout).unwrap();
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stdout.contains("\n  None\n"));
        assert!(stdout.contains("Python 3.12: unknown"));
        assert!(stdout.contains("missing-package | PyPI lookup failed"));
        assert!(stdout.contains(&project.join("requirements.txt").display().to_string()));
        assert!(!stdout.contains("compatible Python versions:\n  3.12"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn invalid_release_warning_goes_to_stderr_and_keeps_no_match_output() {
        let project = temp_project("example\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |name| {
                Ok(PackageMetadata {
                    name: name.to_owned(),
                    latest_version: "1.0rc.invalid".to_owned(),
                    requires_python: None,
                    releases: vec![PackageRelease {
                        version: "1.0rc.invalid".to_owned(),
                        requires_python: None,
                        yanked: false,
                        yanked_reason: None,
                    }],
                })
            },
        );

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stdout.contains("PyPI: no matching release"));
        assert!(!stdout.contains("Warning:"));
        assert!(stderr.contains("Warning: example:"));
        assert!(stderr.contains("1.0rc.invalid"));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn exact_pinned_yanked_release_is_reported_with_its_reason() {
        let project = temp_project("example==2.0.0\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |name| {
                Ok(PackageMetadata {
                    name: name.to_owned(),
                    latest_version: "2.0.0".to_owned(),
                    requires_python: None,
                    releases: vec![
                        PackageRelease {
                            version: "1.0.0".to_owned(),
                            requires_python: Some(">=3.7".to_owned()),
                            yanked: false,
                            yanked_reason: None,
                        },
                        PackageRelease {
                            version: "2.0.0".to_owned(),
                            requires_python: Some(">=3.7".to_owned()),
                            yanked: true,
                            yanked_reason: Some("critical regression".to_owned()),
                        },
                    ],
                })
            },
        );

        let stdout = String::from_utf8(stdout).unwrap();
        let stderr = String::from_utf8(stderr).unwrap();
        assert_eq!(status, 0, "{stderr}");
        assert!(stderr.contains("selected yanked release 2.0.0"));
        assert!(stderr.contains("critical regression"));
        assert!(stdout.contains(
            "resolved release 2.0.0 (Requires-Python: >=3.7) [yanked; explicitly pinned: critical regression]"
        ));

        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn no_matching_release_is_reported_as_incompatible() {
        let project = temp_project("example>=2\n");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let status = run(
            &[project.display().to_string()],
            &mut stdout,
            &mut stderr,
            |_| Ok(metadata(None)),
        );

        let stdout = String::from_utf8(stdout).unwrap();
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stdout.contains("PyPI: no matching release"));
        assert!(stdout.contains("Python 3.7: incompatible"));
        assert!(stdout.contains("no release matches the declared version constraint >=2"));
        assert!(stdout.contains("example | no release matches"));
        assert!(stdout.contains(&project.join("requirements.txt").display().to_string()));

        fs::remove_dir_all(project).unwrap();
    }
}
