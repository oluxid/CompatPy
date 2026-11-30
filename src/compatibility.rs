use crate::dependencies::{Dependency, dependency_applies_to_python_version};
use crate::pypi::PackageMetadata;
use crate::pypi::PackageRelease;
use pep508_rs::MarkerEnvironment;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyResolution {
    Resolved(PackageRelease),
    Metadata(PackageMetadata),
    NoMatchingRelease,
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyAnalysis {
    pub dependency: Dependency,
    pub resolution: DependencyResolution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateDependencyOutcome {
    NotApplicable,
    Resolved { release: PackageRelease },
    Incompatible { reason: String },
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateDependencyResult {
    pub dependency: Dependency,
    pub outcome: CandidateDependencyOutcome,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatibilityStatus {
    Compatible,
    Incompatible,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateAnalysis {
    pub python_version: String,
    pub status: CompatibilityStatus,
    pub dependencies: Vec<CandidateDependencyResult>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PackageReleaseSelection<'a> {
    pub release: Option<&'a PackageRelease>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CandidatePackageReleaseResolution<'a> {
    Resolved(&'a PackageRelease),
    NoMatchingRelease,
    Unknown { reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub struct CandidatePackageReleaseSelection<'a> {
    pub resolution: CandidatePackageReleaseResolution<'a>,
    pub warnings: Vec<String>,
}

pub fn select_package_release<'a>(
    metadata: &'a PackageMetadata,
    specifier: Option<&str>,
) -> Result<PackageReleaseSelection<'a>, String> {
    let validated_specifier = specifier
        .map(|specifier| parse_package_specifier(specifier).map(|parsed| (specifier, parsed)))
        .transpose()?;

    let mut valid_releases = Vec::new();
    let mut warnings = Vec::new();

    for release in &metadata.releases {
        match release.version.parse::<pep440_rs::Version>() {
            Ok(_) => valid_releases.push(release),
            Err(error) => warnings.push(format!(
                "invalid PyPI release version '{}'; skipping it: {error}",
                release.version
            )),
        }
    }

    let matching = valid_releases.into_iter().filter(|release| {
        validated_specifier
            .as_ref()
            .map(|(_, specifiers)| {
                package_version_satisfies_validated(&release.version, specifiers)
            })
            .unwrap_or(true)
    });

    let stable = matching
        .clone()
        .filter(|release| !is_prerelease(&release.version))
        .max_by(|left, right| compare_versions(&left.version, &right.version));

    let release = stable
        .or_else(|| matching.max_by(|left, right| compare_versions(&left.version, &right.version)));

    Ok(PackageReleaseSelection { release, warnings })
}

pub fn select_package_release_for_python<'a>(
    metadata: &'a PackageMetadata,
    specifier: Option<&str>,
    python_version: &str,
) -> Result<CandidatePackageReleaseSelection<'a>, String> {
    let validated_specifier = specifier
        .map(|specifier| parse_package_specifier(specifier).map(|parsed| (specifier, parsed)))
        .transpose()?;
    let python_version = python_version
        .parse::<pep440_rs::Version>()
        .map_err(|error| format!("Invalid Python version '{python_version}': {error}"))?;

    let mut warnings = Vec::new();
    let mut stable = Vec::new();
    let mut prerelease = Vec::new();
    let mut uncertain = Vec::new();

    for release in &metadata.releases {
        let version = match release.version.parse::<pep440_rs::Version>() {
            Ok(version) => version,
            Err(error) => {
                warnings.push(format!(
                    "invalid PyPI release version '{}'; skipping it: {error}",
                    release.version
                ));
                continue;
            }
        };

        if validated_specifier.as_ref().is_some_and(|(_, specifiers)| {
            !specifiers
                .iter()
                .all(|specifier| specifier.contains(&version))
        }) {
            continue;
        }

        let eligible = match &release.requires_python {
            Some(requirement) => match requirement.parse::<pep440_rs::VersionSpecifiers>() {
                Ok(specifiers) => specifiers
                    .iter()
                    .all(|specifier| specifier.contains(&python_version)),
                Err(error) => {
                    uncertain.push((release, version, error.to_string()));
                    continue;
                }
            },
            None => true,
        };

        if eligible {
            if version.any_prerelease() {
                prerelease.push((release, version));
            } else {
                stable.push((release, version));
            }
        }
    }

    let selected = stable
        .iter()
        .max_by(|(_, left), (_, right)| left.cmp(right))
        .or_else(|| {
            prerelease
                .iter()
                .max_by(|(_, left), (_, right)| left.cmp(right))
        });

    let uncertain_release = uncertain
        .iter()
        .filter(|(_, version, _)| {
            selected
                .map(|(_, selected_version)| {
                    (!version.any_prerelease(), version)
                        > (!selected_version.any_prerelease(), selected_version)
                })
                .unwrap_or(true)
        })
        .max_by(|(_, left, _), (_, right, _)| left.cmp(right));

    let resolution = match uncertain_release {
        Some((release, _, error)) => CandidatePackageReleaseResolution::Unknown {
            reason: format!(
                "release {} has invalid Requires-Python metadata '{}': {error}",
                release.version,
                release.requires_python.as_deref().unwrap_or_default()
            ),
        },
        None => match selected {
            Some((release, _)) => CandidatePackageReleaseResolution::Resolved(release),
            None => CandidatePackageReleaseResolution::NoMatchingRelease,
        },
    };

    Ok(CandidatePackageReleaseSelection {
        resolution,
        warnings,
    })
}

pub fn compatible_python_versions(releases: &[PackageRelease]) -> Vec<String> {
    let mut compatible_versions = vec![
        "3.7".to_owned(),
        "3.8".to_owned(),
        "3.9".to_owned(),
        "3.10".to_owned(),
        "3.11".to_owned(),
        "3.12".to_owned(),
        "3.13".to_owned(),
        "3.14".to_owned(),
        "3.15".to_owned(),
    ];

    for release in releases {
        if let Some(requirement) = &release.requires_python {
            compatible_versions
                .retain(|python_version| python_version_satisfies(python_version, requirement));
        }

        if compatible_versions.is_empty() {
            break;
        }
    }

    compatible_versions
}

pub fn analyze_python_versions(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
) -> Result<Vec<CandidateAnalysis>, String> {
    if environment.is_none()
        && dependencies
            .iter()
            .any(|analysis| analysis.dependency.marker.is_some())
    {
        return Err("Dependency markers require a target environment".to_owned());
    }

    let candidates = [
        "3.7", "3.8", "3.9", "3.10", "3.11", "3.12", "3.13", "3.14", "3.15",
    ];

    candidates
        .into_iter()
        .map(|candidate| analyze_candidate(dependencies, environment, candidate))
        .collect()
}

fn analyze_candidate(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
    candidate: &str,
) -> Result<CandidateAnalysis, String> {
    let mut results = Vec::with_capacity(dependencies.len());

    for analysis in dependencies {
        let applies = match environment {
            Some(environment) => {
                dependency_applies_to_python_version(&analysis.dependency, environment, candidate)?
            }
            None => true,
        };

        let mut warnings = Vec::new();
        let outcome = if !applies {
            CandidateDependencyOutcome::NotApplicable
        } else {
            match &analysis.resolution {
                DependencyResolution::Metadata(metadata) => {
                    let selection = select_package_release_for_python(
                        metadata,
                        analysis.dependency.specifier.as_deref(),
                        candidate,
                    )?;
                    warnings.extend(selection.warnings);
                    match selection.resolution {
                        CandidatePackageReleaseResolution::Resolved(release) => {
                            CandidateDependencyOutcome::Resolved {
                                release: release.clone(),
                            }
                        }
                        CandidatePackageReleaseResolution::NoMatchingRelease => {
                            let matching_release = select_package_release(
                                metadata,
                                analysis.dependency.specifier.as_deref(),
                            )?
                            .release
                            .is_some();
                            let reason = if matching_release {
                                format!(
                                    "no release matching {} supports Python {candidate}",
                                    analysis
                                        .dependency
                                        .specifier
                                        .as_deref()
                                        .unwrap_or("(any version)")
                                )
                            } else {
                                format!(
                                    "no release matches the declared version constraint {}",
                                    analysis
                                        .dependency
                                        .specifier
                                        .as_deref()
                                        .unwrap_or("(any version)")
                                )
                            };
                            CandidateDependencyOutcome::Incompatible { reason }
                        }
                        CandidatePackageReleaseResolution::Unknown { reason } => {
                            CandidateDependencyOutcome::Unknown { reason }
                        }
                    }
                }
                DependencyResolution::Resolved(release)
                    if compatible_python_versions(std::slice::from_ref(release))
                        .iter()
                        .any(|version| version == candidate) =>
                {
                    CandidateDependencyOutcome::Resolved {
                        release: release.clone(),
                    }
                }
                DependencyResolution::Resolved(release) => {
                    CandidateDependencyOutcome::Incompatible {
                        reason: format!(
                            "selected release {} requires Python {}",
                            release.version,
                            release
                                .requires_python
                                .as_deref()
                                .unwrap_or("an unsupported version")
                        ),
                    }
                }
                DependencyResolution::NoMatchingRelease => {
                    CandidateDependencyOutcome::Incompatible {
                        reason: format!(
                            "no release matches the declared version constraint {}",
                            analysis
                                .dependency
                                .specifier
                                .as_deref()
                                .unwrap_or("(any version)")
                        ),
                    }
                }
                DependencyResolution::Unknown { reason } => CandidateDependencyOutcome::Unknown {
                    reason: reason.clone(),
                },
            }
        };

        results.push(CandidateDependencyResult {
            dependency: analysis.dependency.clone(),
            outcome,
            warnings,
        });
    }

    let status = if results.iter().any(|result| {
        matches!(
            &result.outcome,
            CandidateDependencyOutcome::Incompatible { .. }
        )
    }) {
        CompatibilityStatus::Incompatible
    } else if results
        .iter()
        .any(|result| matches!(&result.outcome, CandidateDependencyOutcome::Unknown { .. }))
    {
        CompatibilityStatus::Unknown
    } else {
        CompatibilityStatus::Compatible
    };

    Ok(CandidateAnalysis {
        python_version: candidate.to_owned(),
        status,
        dependencies: results,
    })
}

pub fn compatible_python_versions_for_environment(
    dependencies: &[Dependency],
    releases: &[Option<PackageRelease>],
    environment: &MarkerEnvironment,
) -> Result<Vec<String>, String> {
    if dependencies.len() != releases.len() {
        return Err("Each dependency must have a corresponding selected release".to_owned());
    }

    let candidates = [
        "3.7", "3.8", "3.9", "3.10", "3.11", "3.12", "3.13", "3.14", "3.15",
    ];

    let mut compatible_versions = Vec::new();

    for candidate in candidates {
        let mut applicable_releases = Vec::new();
        let mut missing_release = false;

        for (dependency, release) in dependencies.iter().zip(releases) {
            if !dependency_applies_to_python_version(dependency, environment, candidate)? {
                continue;
            }

            match release {
                Some(release) => applicable_releases.push(release.clone()),
                None => {
                    missing_release = true;
                    break;
                }
            }
        }

        if missing_release {
            continue;
        }

        if compatible_python_versions(&applicable_releases)
            .iter()
            .any(|version| version == candidate)
        {
            compatible_versions.push(candidate.to_owned());
        }
    }

    Ok(compatible_versions)
}

fn python_version_satisfies(version: &str, requirement: &str) -> bool {
    let (Ok(version), Ok(specifiers)) = (
        version.parse::<pep440_rs::Version>(),
        requirement.parse::<pep440_rs::VersionSpecifiers>(),
    ) else {
        return false;
    };

    specifiers
        .iter()
        .all(|specifier| specifier.contains(&version))
}

pub(crate) fn is_prerelease(version: &str) -> bool {
    version
        .parse::<pep440_rs::Version>()
        .is_ok_and(|parsed| parsed.any_prerelease())
}

pub(crate) fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    match (
        left.parse::<pep440_rs::Version>(),
        right.parse::<pep440_rs::Version>(),
    ) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        _ => left.cmp(right),
    }
}

#[cfg(test)]
pub(crate) fn package_version_satisfies(version: &str, requirement: &str) -> Result<bool, String> {
    let specifiers = parse_package_specifier(requirement)?;
    Ok(package_version_satisfies_validated(version, &specifiers))
}

fn parse_package_specifier(requirement: &str) -> Result<pep440_rs::VersionSpecifiers, String> {
    if requirement.trim().is_empty() {
        return Err("Version specifier cannot be empty".to_owned());
    }

    requirement
        .parse::<pep440_rs::VersionSpecifiers>()
        .map_err(|error| format!("Invalid package version specifier '{requirement}': {error}"))
}

fn package_version_satisfies_validated(
    version: &str,
    specifiers: &pep440_rs::VersionSpecifiers,
) -> bool {
    let Ok(parsed_version) = version.parse::<pep440_rs::Version>() else {
        return false;
    };

    specifiers
        .iter()
        .all(|specifier| specifier.contains(&parsed_version))
}

#[cfg(test)]
mod tests {
    use super::{
        CandidateDependencyOutcome, CandidatePackageReleaseResolution, CompatibilityStatus,
        DependencyAnalysis, DependencyResolution, analyze_python_versions,
        select_package_release_for_python,
    };
    use crate::dependencies::Dependency;
    use crate::pypi::{PackageMetadata, PackageRelease};
    use std::path::PathBuf;

    fn dependency(name: &str, marker: Option<&str>) -> Dependency {
        Dependency {
            name: name.to_owned(),
            extras: Vec::new(),
            specifier: Some(">=1".to_owned()),
            url: None,
            marker: marker.map(str::to_owned),
            source: PathBuf::from("requirements.txt"),
        }
    }

    fn analysis(dependency: Dependency, resolution: DependencyResolution) -> DependencyAnalysis {
        DependencyAnalysis {
            dependency,
            resolution,
        }
    }

    fn release(requires_python: Option<&str>) -> PackageRelease {
        PackageRelease {
            version: "1.0.0".to_owned(),
            requires_python: requires_python.map(str::to_owned),
        }
    }

    fn package_metadata(releases: &[(&str, &str)]) -> PackageMetadata {
        PackageMetadata {
            name: "example".to_owned(),
            latest_version: releases.last().unwrap().0.to_owned(),
            requires_python: None,
            releases: releases
                .iter()
                .map(|(version, requires_python)| PackageRelease {
                    version: (*version).to_owned(),
                    requires_python: Some((*requires_python).to_owned()),
                })
                .collect(),
        }
    }

    fn marker_environment() -> pep508_rs::MarkerEnvironment {
        pep508_rs::MarkerEnvironment::try_from(pep508_rs::MarkerEnvironmentBuilder {
            implementation_name: "cpython",
            implementation_version: "3.12.0",
            os_name: "posix",
            platform_machine: "x86_64",
            platform_python_implementation: "CPython",
            platform_release: "test",
            platform_system: "Linux",
            platform_version: "test",
            python_full_version: "3.12.0",
            python_version: "3.12",
            sys_platform: "linux",
        })
        .unwrap()
    }

    #[test]
    fn unavailable_metadata_is_unknown_and_retains_source_provenance() {
        let package = dependency("missing-package", None);
        let analyses = [analysis(
            package.clone(),
            DependencyResolution::Unknown {
                reason: "PyPI request failed".to_owned(),
            },
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();
        let candidate = &candidates[5];

        assert_eq!(candidate.python_version, "3.12");
        assert_eq!(candidate.status, CompatibilityStatus::Unknown);
        assert_eq!(candidate.dependencies.len(), 1);
        assert_eq!(candidate.dependencies[0].dependency, package);
        assert_eq!(
            candidate.dependencies[0].outcome,
            CandidateDependencyOutcome::Unknown {
                reason: "PyPI request failed".to_owned()
            }
        );
    }

    #[test]
    fn no_matching_release_is_incompatible_not_unknown() {
        let analyses = [analysis(
            dependency("example", None),
            DependencyResolution::NoMatchingRelease,
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();

        assert!(candidates.iter().all(|candidate| {
            candidate.status == CompatibilityStatus::Incompatible
                && matches!(
                    &candidate.dependencies[0].outcome,
                    CandidateDependencyOutcome::Incompatible { .. }
                )
        }));
    }

    #[test]
    fn complete_metadata_supports_only_matching_python_candidates() {
        let analyses = [analysis(
            dependency("example", None),
            DependencyResolution::Resolved(release(Some(">=3.12"))),
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();

        assert_eq!(candidates[4].status, CompatibilityStatus::Incompatible);
        assert_eq!(candidates[5].status, CompatibilityStatus::Compatible);
        assert!(matches!(
            &candidates[5].dependencies[0].outcome,
            CandidateDependencyOutcome::Resolved { .. }
        ));
        assert!(candidates[5].dependencies[0].warnings.is_empty());
    }

    #[test]
    fn selects_newest_eligible_release_independently_for_each_python_candidate() {
        let mut package = dependency("example-package", None);
        package.specifier = Some(">=1.0".to_owned());
        let analyses = [analysis(
            package,
            DependencyResolution::Metadata(package_metadata(&[
                ("1.0.0", ">=3.7"),
                ("1.5.0", ">=3.8"),
                ("2.0.0", ">=3.11"),
            ])),
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();
        let selected_versions = candidates
            .iter()
            .map(|candidate| match &candidate.dependencies[0].outcome {
                CandidateDependencyOutcome::Resolved { release } => Some(release.version.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            selected_versions,
            [
                Some("1.0.0"),
                Some("1.5.0"),
                Some("1.5.0"),
                Some("1.5.0"),
                Some("2.0.0"),
                Some("2.0.0"),
                Some("2.0.0"),
                Some("2.0.0"),
                Some("2.0.0"),
            ]
        );
    }

    #[test]
    fn candidate_selection_respects_the_dependency_version_constraint() {
        let metadata = package_metadata(&[("1.0.0", ">=3.7"), ("2.0.0", ">=3.7")]);

        let selection =
            select_package_release_for_python(&metadata, Some(">=1.0,<2.0"), "3.12").unwrap();

        assert!(matches!(
            selection.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "1.0.0"
        ));
    }

    #[test]
    fn candidate_results_retain_invalid_release_version_warnings_and_select_valid_release() {
        let mut metadata = package_metadata(&[("1.0.0", ">=3.7")]);
        metadata.releases.insert(
            0,
            PackageRelease {
                version: "invalid-version".to_owned(),
                requires_python: None,
            },
        );
        let analyses = [analysis(
            dependency("example", None),
            DependencyResolution::Metadata(metadata),
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();
        let result = &candidates[0].dependencies[0];

        assert_eq!(candidates[0].python_version, "3.7");
        assert!(matches!(
            &result.outcome,
            CandidateDependencyOutcome::Resolved { release } if release.version == "1.0.0"
        ));
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].contains("invalid PyPI release version 'invalid-version'"));
    }

    #[test]
    fn malformed_requires_python_is_unknown_when_it_could_be_the_selected_release() {
        let mut metadata = package_metadata(&[("1.0.0", ">=3.7")]);
        metadata.releases[0].requires_python = Some(">=not-a-version".to_owned());

        let selection = select_package_release_for_python(&metadata, Some(">=1.0"), "3.7").unwrap();

        assert!(matches!(
            selection.resolution,
            CandidatePackageReleaseResolution::Unknown { .. }
        ));
    }

    #[test]
    fn candidate_selection_prefers_stable_releases_only_when_they_are_eligible() {
        let metadata = package_metadata(&[("1.0.0", ">=3.12"), ("2.0.0rc1", ">=3.7")]);

        let python_37 = select_package_release_for_python(&metadata, Some(">=1.0"), "3.7").unwrap();
        let python_312 =
            select_package_release_for_python(&metadata, Some(">=1.0"), "3.12").unwrap();

        assert!(matches!(
            python_37.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "2.0.0rc1"
        ));
        assert!(matches!(
            python_312.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "1.0.0"
        ));
    }

    #[test]
    fn marker_false_dependency_is_retained_as_not_applicable() {
        let analyses = [analysis(
            dependency("conditional", Some("python_version < '3.10'")),
            DependencyResolution::Unknown {
                reason: "PyPI request failed".to_owned(),
            },
        )];

        let candidates = analyze_python_versions(&analyses, Some(&marker_environment())).unwrap();

        assert_eq!(
            candidates[5].dependencies[0].outcome,
            CandidateDependencyOutcome::NotApplicable
        );
        assert_eq!(candidates[5].status, CompatibilityStatus::Compatible);
        assert_eq!(candidates[2].status, CompatibilityStatus::Unknown);
    }

    #[test]
    fn incompatible_dependency_takes_precedence_over_unknown() {
        let analyses = [
            analysis(
                dependency("known-incompatible", None),
                DependencyResolution::NoMatchingRelease,
            ),
            analysis(
                dependency("unknown", None),
                DependencyResolution::Unknown {
                    reason: "PyPI request failed".to_owned(),
                },
            ),
        ];

        let candidates = analyze_python_versions(&analyses, None).unwrap();

        for candidate in candidates {
            assert_eq!(
                candidate.status,
                CompatibilityStatus::Incompatible,
                "known incompatibility must take precedence for Python {}",
                candidate.python_version
            );
            assert!(matches!(
                &candidate.dependencies[0].outcome,
                CandidateDependencyOutcome::Incompatible { .. }
            ));
            assert!(matches!(
                &candidate.dependencies[1].outcome,
                CandidateDependencyOutcome::Unknown { .. }
            ));
        }
    }

    #[test]
    fn all_non_applicable_dependencies_leave_candidate_compatible() {
        let analyses = [
            analysis(
                dependency("windows-only", Some("sys_platform == 'win32'")),
                DependencyResolution::Unknown {
                    reason: "metadata unavailable".to_owned(),
                },
            ),
            analysis(
                dependency("windows-system-only", Some("platform_system == 'Windows'")),
                DependencyResolution::NoMatchingRelease,
            ),
        ];

        let environment = marker_environment();
        let candidates = analyze_python_versions(&analyses, Some(&environment)).unwrap();

        for candidate in candidates {
            assert_eq!(
                candidate.status,
                CompatibilityStatus::Compatible,
                "non-applicable dependencies must not affect Python {}",
                candidate.python_version
            );
            assert!(
                candidate.dependencies.iter().all(|result| {
                    matches!(&result.outcome, CandidateDependencyOutcome::NotApplicable)
                }),
                "every dependency should be marked not applicable for Python {}",
                candidate.python_version
            );
        }
    }
}
