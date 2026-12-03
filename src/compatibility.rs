use crate::dependencies::{Dependency, dependency_applies_to_python_version};
use crate::pypi::PackageMetadata;
use crate::pypi::PackageRelease;
use pep440_rs::Operator;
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

/// Compatibility result for one candidate when applying project metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCandidateAnalysis {
    pub python_version: String,
    pub status: CompatibilityStatus,
    /// Project-level Python restriction, separate from dependency outcomes.
    pub project_exclusion_reason: Option<String>,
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
    NoEligibleRelease,
    Unknown { reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub struct CandidatePackageReleaseSelection<'a> {
    pub resolution: CandidatePackageReleaseResolution<'a>,
    pub warnings: Vec<String>,
}

/// An inclusive range of Python 3 minor-version candidates.
///
/// Each `X.Y` candidate is evaluated as `X.Y.0` for `Requires-Python`. When evaluating
/// `python_full_version` markers, an exact target-environment version is preserved for its
/// matching minor candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PythonVersionRange {
    minimum_minor: u16,
    maximum_minor: u16,
}

impl PythonVersionRange {
    /// Creates a range from optional `MAJOR.MINOR` bounds.
    ///
    /// Bounds are inclusive. Omitted bounds default to Python 3.7 and 3.15, respectively.
    /// Only Python 3 minor versions are supported.
    pub fn from_bounds(minimum: Option<&str>, maximum: Option<&str>) -> Result<Self, String> {
        let defaults = Self::default();
        let minimum_minor = minimum
            .map(parse_python_minor)
            .transpose()?
            .unwrap_or(defaults.minimum_minor);
        let maximum_minor = maximum
            .map(parse_python_minor)
            .transpose()?
            .unwrap_or(defaults.maximum_minor);

        if minimum_minor > maximum_minor {
            return Err(format!(
                "Minimum Python version 3.{minimum_minor} must not exceed maximum 3.{maximum_minor}"
            ));
        }

        Ok(Self {
            minimum_minor,
            maximum_minor,
        })
    }

    fn candidates(&self) -> impl Iterator<Item = (String, String)> + '_ {
        (self.minimum_minor..=self.maximum_minor).map(|minor| {
            let minor_version = format!("3.{minor}");
            let representative_version = format!("{minor_version}.0");
            (minor_version, representative_version)
        })
    }
}

impl Default for PythonVersionRange {
    fn default() -> Self {
        Self {
            minimum_minor: 7,
            maximum_minor: 15,
        }
    }
}

impl std::fmt::Display for PythonVersionRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "3.{} through 3.{}",
            self.minimum_minor, self.maximum_minor
        )
    }
}

fn parse_python_minor(version: &str) -> Result<u16, String> {
    let Some((major, minor)) = version.split_once('.') else {
        return Err(format!(
            "Invalid Python minor version '{version}'; expected MAJOR.MINOR"
        ));
    };

    if major.is_empty()
        || !major.bytes().all(|byte| byte.is_ascii_digit())
        || minor.is_empty()
        || minor.contains('.')
        || !minor.bytes().all(|byte| byte.is_ascii_digit())
        || (minor.len() > 1 && minor.starts_with('0'))
    {
        return Err(format!(
            "Invalid Python minor version '{version}'; expected MAJOR.MINOR"
        ));
    }

    if major != "3" {
        return Err(format!(
            "Unsupported Python version '{version}'; only Python 3.x minor versions are supported"
        ));
    }

    minor.parse::<u16>().map_err(|error| {
        format!("Invalid Python minor version '{version}'; minor number is out of range: {error}")
    })
}

pub fn select_package_release<'a>(
    metadata: &'a PackageMetadata,
    specifier: Option<&str>,
) -> Result<PackageReleaseSelection<'a>, String> {
    let validated_specifier = specifier
        .map(|specifier| parse_package_specifier(specifier).map(|parsed| (specifier, parsed)))
        .transpose()?;

    let exact_pin = validated_specifier
        .as_ref()
        .is_some_and(|(_, specifiers)| is_exact_version_pin(specifiers));
    let mut matching_releases = Vec::new();
    let mut warnings = Vec::new();

    for release in &metadata.releases {
        match release.version.parse::<pep440_rs::Version>() {
            Ok(version) => {
                if validated_specifier.as_ref().is_some_and(|(_, specifiers)| {
                    !package_version_satisfies_validated(&release.version, specifiers)
                }) {
                    continue;
                }

                if release.yanked && !exact_pin {
                    continue;
                }

                matching_releases.push((release, version));
            }
            Err(error) => warnings.push(format!(
                "invalid PyPI release version '{}'; skipping it: {error}",
                release.version
            )),
        }
    }

    let stable = matching_releases
        .iter()
        .filter(|(_, version)| !version.any_prerelease())
        .max_by(|left, right| left.1.cmp(&right.1));
    let release = stable
        .or_else(|| {
            matching_releases
                .iter()
                .max_by(|left, right| compare_versions(&left.0.version, &right.0.version))
        })
        .map(|(release, _)| *release);

    if let Some(release) = release.filter(|release| release.yanked) {
        warnings.push(yanked_release_warning(release));
    }

    Ok(PackageReleaseSelection { release, warnings })
}

fn is_exact_version_pin(specifiers: &pep440_rs::VersionSpecifiers) -> bool {
    specifiers.len() == 1
        && matches!(
            *specifiers[0].operator(),
            Operator::Equal | Operator::ExactEqual
        )
}

fn yanked_release_warning(release: &PackageRelease) -> String {
    let reason = release
        .yanked_reason
        .as_deref()
        .map(|reason| format!(": {reason}"))
        .unwrap_or_default();
    format!(
        "selected yanked release {} because it is explicitly pinned{reason}",
        release.version
    )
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
    let exact_pin = validated_specifier
        .as_ref()
        .is_some_and(|(_, specifiers)| is_exact_version_pin(specifiers));

    let mut warnings = Vec::new();
    let mut stable = Vec::new();
    let mut prerelease = Vec::new();
    let mut uncertain = Vec::new();
    let mut has_matching_release = false;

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

        has_matching_release = true;
        if release.yanked && !exact_pin {
            continue;
        }

        let eligible = match &release.requires_python {
            Some(requirement) => match parse_requires_python(requirement) {
                Ok(specifiers) => version_satisfies_specifiers(&python_version, &specifiers),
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

    if let Some((release, _)) = selected {
        if release.yanked {
            warnings.push(yanked_release_warning(release));
        }
    }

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
            None if has_matching_release => CandidatePackageReleaseResolution::NoEligibleRelease,
            None => CandidatePackageReleaseResolution::NoMatchingRelease,
        },
    };

    Ok(CandidatePackageReleaseSelection {
        resolution,
        warnings,
    })
}

/// Returns default-range Python versions satisfying every release's `Requires-Python` metadata.
///
/// Specifiers use PEP 440 semantics. Returns an error when metadata cannot be parsed; malformed
/// metadata is not treated as incompatibility. Use [`compatible_python_versions_in_range`] to
/// evaluate a configured range.
pub fn compatible_python_versions(releases: &[PackageRelease]) -> Result<Vec<String>, String> {
    compatible_python_versions_in_range(releases, &PythonVersionRange::default())
}

/// Returns candidate Python versions in `range` satisfying every release's `Requires-Python`.
pub fn compatible_python_versions_in_range(
    releases: &[PackageRelease],
    range: &PythonVersionRange,
) -> Result<Vec<String>, String> {
    let mut compatible_versions = range
        .candidates()
        .map(|(candidate, representative)| {
            representative
                .parse::<pep440_rs::Version>()
                .map(|version| (candidate, version))
                .map_err(|error| {
                    format!("Invalid Python candidate version '{representative}': {error}")
                })
        })
        .collect::<Result<Vec<_>, _>>()?;

    for release in releases {
        if let Some(requirement) = &release.requires_python {
            let specifiers = parse_requires_python(requirement).map_err(|error| {
                format!(
                    "release {} has invalid Requires-Python metadata '{}': {error}",
                    release.version, requirement
                )
            })?;
            compatible_versions
                .retain(|(_, version)| version_satisfies_specifiers(version, &specifiers));
        }

        if compatible_versions.is_empty() {
            break;
        }
    }

    Ok(compatible_versions
        .into_iter()
        .map(|(candidate, _)| candidate)
        .collect())
}

pub fn analyze_python_versions(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
) -> Result<Vec<CandidateAnalysis>, String> {
    analyze_python_versions_in_range(dependencies, environment, &PythonVersionRange::default())
}

/// Analyzes dependencies and the project's optional PEP 440 `requires-python` constraint.
///
/// Uses the default Python 3.7 through 3.15 candidate range.
pub fn analyze_project_python_versions(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
    requires_python: Option<&str>,
) -> Result<Vec<ProjectCandidateAnalysis>, String> {
    analyze_project_python_versions_in_range(
        dependencies,
        environment,
        &PythonVersionRange::default(),
        requires_python,
    )
}

/// Analyzes dependencies in `range`, intersecting candidates with project `requires-python`.
///
/// Candidates excluded by the project constraint remain in the result with an incompatible
/// status and a project-specific reason, separate from dependency outcomes.
pub fn analyze_project_python_versions_in_range(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
    range: &PythonVersionRange,
    requires_python: Option<&str>,
) -> Result<Vec<ProjectCandidateAnalysis>, String> {
    let project_specifiers = requires_python
        .map(parse_requires_python)
        .transpose()
        .map_err(|error| {
            format!("invalid project Requires-Python metadata {requires_python:?}: {error}")
        })?;

    if environment.is_none()
        && dependencies
            .iter()
            .any(|analysis| analysis.dependency.marker.is_some())
    {
        return Err("Dependency markers require a target environment".to_owned());
    }

    range
        .candidates()
        .map(|(candidate, representative)| {
            let project_exclusion_reason = match (requires_python, &project_specifiers) {
                (Some(requirement), Some(specifiers)) => {
                    let version =
                        representative
                            .parse::<pep440_rs::Version>()
                            .map_err(|error| {
                                format!(
                                    "Invalid Python candidate version '{representative}': {error}"
                                )
                            })?;
                    (!version_satisfies_specifiers(&version, specifiers)).then(|| {
                        format!(
                            "[project].requires-python {requirement:?} excludes Python {candidate}"
                        )
                    })
                }
                _ => None,
            };

            if project_exclusion_reason.is_some() {
                return Ok(ProjectCandidateAnalysis {
                    python_version: candidate,
                    status: CompatibilityStatus::Incompatible,
                    project_exclusion_reason,
                    dependencies: Vec::new(),
                });
            }

            let analysis =
                analyze_candidate(dependencies, environment, &candidate, &representative)?;
            Ok(ProjectCandidateAnalysis {
                python_version: analysis.python_version,
                status: analysis.status,
                project_exclusion_reason,
                dependencies: analysis.dependencies,
            })
        })
        .collect()
}

/// Analyzes dependencies for each Python minor candidate in `range`.
pub fn analyze_python_versions_in_range(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
    range: &PythonVersionRange,
) -> Result<Vec<CandidateAnalysis>, String> {
    if environment.is_none()
        && dependencies
            .iter()
            .any(|analysis| analysis.dependency.marker.is_some())
    {
        return Err("Dependency markers require a target environment".to_owned());
    }

    range
        .candidates()
        .map(|(candidate, representative)| {
            analyze_candidate(dependencies, environment, &candidate, &representative)
        })
        .collect()
}

fn analyze_candidate(
    dependencies: &[DependencyAnalysis],
    environment: Option<&MarkerEnvironment>,
    candidate: &str,
    representative: &str,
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
                        representative,
                    )?;
                    warnings.extend(selection.warnings);
                    match selection.resolution {
                        CandidatePackageReleaseResolution::Resolved(release) => {
                            CandidateDependencyOutcome::Resolved {
                                release: release.clone(),
                            }
                        }
                        CandidatePackageReleaseResolution::NoMatchingRelease => {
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
                        CandidatePackageReleaseResolution::NoEligibleRelease => {
                            CandidateDependencyOutcome::Incompatible {
                                reason: format!(
                                    "no matching release is eligible for Python {candidate} under Requires-Python and yanked-release policies"
                                ),
                            }
                        }
                        CandidatePackageReleaseResolution::Unknown { reason } => {
                            CandidateDependencyOutcome::Unknown { reason }
                        }
                    }
                }
                DependencyResolution::Resolved(release) => {
                    let candidate_version =
                        representative
                            .parse::<pep440_rs::Version>()
                            .map_err(|error| {
                                format!(
                                    "Invalid Python candidate version '{representative}': {error}"
                                )
                            })?;
                    match release.requires_python.as_deref() {
                        Some(requirement) => match parse_requires_python(requirement) {
                            Ok(specifiers)
                                if version_satisfies_specifiers(
                                    &candidate_version,
                                    &specifiers,
                                ) =>
                            {
                                CandidateDependencyOutcome::Resolved {
                                    release: release.clone(),
                                }
                            }
                            Ok(_) => CandidateDependencyOutcome::Incompatible {
                                reason: format!(
                                    "selected release {} requires Python {}",
                                    release.version, requirement
                                ),
                            },
                            Err(error) => CandidateDependencyOutcome::Unknown {
                                reason: format!(
                                    "release {} has invalid Requires-Python metadata '{}': {error}",
                                    release.version, requirement
                                ),
                            },
                        },
                        None => CandidateDependencyOutcome::Resolved {
                            release: release.clone(),
                        },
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
    compatible_python_versions_for_environment_in_range(
        dependencies,
        releases,
        environment,
        &PythonVersionRange::default(),
    )
}

/// Finds compatible candidates for a configured Python minor-version `range`.
pub fn compatible_python_versions_for_environment_in_range(
    dependencies: &[Dependency],
    releases: &[Option<PackageRelease>],
    environment: &MarkerEnvironment,
    range: &PythonVersionRange,
) -> Result<Vec<String>, String> {
    if dependencies.len() != releases.len() {
        return Err("Each dependency must have a corresponding selected release".to_owned());
    }

    let mut compatible_versions = Vec::new();

    for (candidate, representative) in range.candidates() {
        let mut applicable_releases = Vec::new();
        let mut missing_release = false;

        for (dependency, release) in dependencies.iter().zip(releases) {
            if !dependency_applies_to_python_version(dependency, environment, &candidate)? {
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

        if candidate_satisfies_releases(&representative, &applicable_releases)? {
            compatible_versions.push(candidate);
        }
    }

    Ok(compatible_versions)
}

pub(crate) fn parse_requires_python(
    requirement: &str,
) -> Result<pep440_rs::VersionSpecifiers, String> {
    if requirement.trim().is_empty() {
        return Err("specifier set cannot be empty".to_owned());
    }

    requirement
        .parse::<pep440_rs::VersionSpecifiers>()
        .map_err(|error| error.to_string())
}

fn version_satisfies_specifiers(
    version: &pep440_rs::Version,
    specifiers: &pep440_rs::VersionSpecifiers,
) -> bool {
    specifiers
        .iter()
        .all(|specifier| specifier.contains(version))
}

fn candidate_satisfies_releases(
    candidate: &str,
    releases: &[PackageRelease],
) -> Result<bool, String> {
    let candidate = candidate
        .parse::<pep440_rs::Version>()
        .map_err(|error| format!("Invalid Python candidate version '{candidate}': {error}"))?;

    for release in releases {
        let Some(requirement) = release.requires_python.as_deref() else {
            continue;
        };
        let specifiers = parse_requires_python(requirement).map_err(|error| {
            format!(
                "release {} has invalid Requires-Python metadata '{}': {error}",
                release.version, requirement
            )
        })?;

        if !version_satisfies_specifiers(&candidate, &specifiers) {
            return Ok(false);
        }
    }

    Ok(true)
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
        DependencyAnalysis, DependencyResolution, PythonVersionRange,
        analyze_project_python_versions_in_range, analyze_python_versions,
        analyze_python_versions_in_range, compatible_python_versions_for_environment_in_range,
        compatible_python_versions_in_range, select_package_release,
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
            yanked: false,
            yanked_reason: None,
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
                    yanked: false,
                    yanked_reason: None,
                })
                .collect(),
        }
    }

    fn marker_environment() -> pep508_rs::MarkerEnvironment {
        marker_environment_with_full_version("3.12.0")
    }

    fn marker_environment_with_full_version(
        python_full_version: &str,
    ) -> pep508_rs::MarkerEnvironment {
        pep508_rs::MarkerEnvironment::try_from(pep508_rs::MarkerEnvironmentBuilder {
            implementation_name: "cpython",
            implementation_version: python_full_version,
            os_name: "posix",
            platform_machine: "x86_64",
            platform_python_implementation: "CPython",
            platform_release: "test",
            platform_system: "Linux",
            platform_version: "test",
            python_full_version,
            python_version: "3.12",
            sys_platform: "linux",
        })
        .unwrap()
    }

    #[test]
    fn python_version_ranges_default_and_order_candidates_numerically() {
        let defaults = PythonVersionRange::from_bounds(None, None).unwrap();
        assert_eq!(defaults.to_string(), "3.7 through 3.15");
        assert_eq!(
            defaults
                .candidates()
                .map(|(minor, _)| minor)
                .collect::<Vec<_>>(),
            [
                "3.7", "3.8", "3.9", "3.10", "3.11", "3.12", "3.13", "3.14", "3.15"
            ]
        );

        let configured = PythonVersionRange::from_bounds(Some("3.9"), Some("3.13")).unwrap();
        assert_eq!(
            configured
                .candidates()
                .map(|(minor, _)| minor)
                .collect::<Vec<_>>(),
            ["3.9", "3.10", "3.11", "3.12", "3.13"]
        );
        assert_eq!(
            PythonVersionRange::from_bounds(Some("3.9"), None)
                .unwrap()
                .to_string(),
            "3.9 through 3.15"
        );
        assert_eq!(
            PythonVersionRange::from_bounds(None, Some("3.13"))
                .unwrap()
                .to_string(),
            "3.7 through 3.13"
        );

        let extended = PythonVersionRange::from_bounds(Some("3.6"), Some("3.16")).unwrap();
        assert_eq!(
            extended
                .candidates()
                .map(|(minor, _)| minor)
                .collect::<Vec<_>>(),
            [
                "3.6", "3.7", "3.8", "3.9", "3.10", "3.11", "3.12", "3.13", "3.14", "3.15", "3.16"
            ]
        );
    }

    #[test]
    fn python_version_ranges_reject_invalid_unsupported_and_reversed_bounds() {
        for invalid in ["3", "3.9.0", "3.09", "3.x"] {
            assert!(
                PythonVersionRange::from_bounds(Some(invalid), None).is_err(),
                "expected {invalid:?} to be rejected"
            );
        }

        for unsupported in ["2.7", "4.0"] {
            let error = PythonVersionRange::from_bounds(Some(unsupported), None).unwrap_err();
            assert!(
                error.contains("only Python 3.x"),
                "unexpected error for {unsupported:?}: {error}"
            );
        }

        let error = PythonVersionRange::from_bounds(Some("3.15"), Some("3.7")).unwrap_err();
        assert!(error.contains("must not exceed"));
    }

    #[test]
    fn project_requires_python_excludes_candidates_separately_from_dependencies() {
        let range = PythonVersionRange::from_bounds(Some("3.7"), Some("3.10")).unwrap();
        let candidates =
            analyze_project_python_versions_in_range(&[], None, &range, Some(">=3.9,<3.11"))
                .unwrap();

        assert_eq!(candidates.len(), 4);
        assert_eq!(candidates[0].python_version, "3.7");
        assert_eq!(candidates[0].status, CompatibilityStatus::Incompatible);
        assert!(
            candidates[0]
                .project_exclusion_reason
                .as_deref()
                .unwrap()
                .contains("[project].requires-python")
        );
        assert_eq!(candidates[1].python_version, "3.8");
        assert_eq!(candidates[1].status, CompatibilityStatus::Incompatible);
        assert_eq!(candidates[2].python_version, "3.9");
        assert_eq!(candidates[2].status, CompatibilityStatus::Compatible);
        assert_eq!(candidates[2].project_exclusion_reason, None);
        assert_eq!(candidates[3].python_version, "3.10");
        assert_eq!(candidates[3].status, CompatibilityStatus::Compatible);
    }

    #[test]
    fn project_requires_python_supports_exact_and_disjoint_specifiers() {
        let range = PythonVersionRange::from_bounds(Some("3.9"), Some("3.11")).unwrap();
        let exact =
            analyze_project_python_versions_in_range(&[], None, &range, Some("==3.10.0")).unwrap();
        assert_eq!(
            exact
                .iter()
                .map(|candidate| candidate.status)
                .collect::<Vec<_>>(),
            [
                CompatibilityStatus::Incompatible,
                CompatibilityStatus::Compatible,
                CompatibilityStatus::Incompatible,
            ]
        );

        let disjoint = analyze_project_python_versions_in_range(
            &[],
            None,
            &range,
            Some(">=3.9,<3.12,!=3.10.*"),
        )
        .unwrap();
        assert_eq!(
            disjoint
                .iter()
                .map(|candidate| candidate.status)
                .collect::<Vec<_>>(),
            [
                CompatibilityStatus::Compatible,
                CompatibilityStatus::Incompatible,
                CompatibilityStatus::Compatible,
            ]
        );
    }

    #[test]
    fn project_and_dependency_python_exclusions_have_separate_reasons() {
        let range = PythonVersionRange::from_bounds(Some("3.8"), Some("3.10")).unwrap();
        let dependencies = [analysis(
            dependency("example", None),
            DependencyResolution::Resolved(release(Some(">=3.10"))),
        )];
        let candidates =
            analyze_project_python_versions_in_range(&dependencies, None, &range, Some(">=3.9"))
                .unwrap();

        assert_eq!(candidates[0].status, CompatibilityStatus::Incompatible);
        assert!(
            candidates[0]
                .project_exclusion_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("[project].requires-python"))
        );
        assert!(candidates[0].dependencies.is_empty());

        assert_eq!(candidates[1].status, CompatibilityStatus::Incompatible);
        assert_eq!(candidates[1].project_exclusion_reason, None);
        assert!(matches!(
            candidates[1].dependencies[0].outcome,
            CandidateDependencyOutcome::Incompatible { .. }
        ));

        assert_eq!(candidates[2].status, CompatibilityStatus::Compatible);
        assert_eq!(candidates[2].project_exclusion_reason, None);
    }

    #[test]
    fn malformed_project_requires_python_is_an_error() {
        let range = PythonVersionRange::from_bounds(Some("3.9"), Some("3.10")).unwrap();
        let error =
            analyze_project_python_versions_in_range(&[], None, &range, Some(">=3.9, ><3.10"))
                .unwrap_err();

        assert!(error.contains("invalid project Requires-Python metadata"));
        assert!(error.contains(">=3.9, ><3.10"));
    }

    #[test]
    fn compatible_python_versions_uses_configured_representative_range() {
        let range = PythonVersionRange::from_bounds(Some("3.9"), Some("3.10")).unwrap();
        let releases = [release(Some(">=3.9.2"))];

        assert_eq!(
            compatible_python_versions_in_range(&releases, &range).unwrap(),
            ["3.10"]
        );
    }

    #[test]
    fn environment_compatibility_uses_configured_candidate_range() {
        let dependency = dependency("windows-only", Some("sys_platform == 'win32'"));
        let environment = marker_environment();
        let range = PythonVersionRange::from_bounds(Some("3.9"), Some("3.10")).unwrap();

        let compatible = compatible_python_versions_for_environment_in_range(
            &[dependency],
            &[Some(release(Some(">=3.9.2")))],
            &environment,
            &range,
        )
        .unwrap();

        assert_eq!(compatible, ["3.9", "3.10"]);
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
    fn range_analysis_preserves_exact_target_python_full_version() {
        let analyses = [analysis(
            dependency("example", Some("python_full_version >= '3.12.4'")),
            DependencyResolution::Resolved(release(None)),
        )];
        let environment = marker_environment_with_full_version("3.12.5");
        let range = PythonVersionRange::from_bounds(Some("3.12"), Some("3.12")).unwrap();

        let candidates =
            analyze_python_versions_in_range(&analyses, Some(&environment), &range).unwrap();

        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].dependencies[0].outcome,
            CandidateDependencyOutcome::Resolved {
                release: release(None)
            }
        );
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
        assert!(matches!(
            &candidates[2].dependencies[0].outcome,
            CandidateDependencyOutcome::Resolved { release }
                if release.version == "1.5.0"
                    && release.requires_python.as_deref() == Some(">=3.8")
        ));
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
    fn minor_candidate_uses_the_zero_patch_representative_for_requires_python() {
        let range = PythonVersionRange::from_bounds(Some("3.9"), Some("3.9")).unwrap();
        let cases = [
            (">=3.9", CompatibilityStatus::Compatible),
            (">=3.9.2", CompatibilityStatus::Incompatible),
            ("!=3.9.0", CompatibilityStatus::Incompatible),
            ("!=3.9.2", CompatibilityStatus::Compatible),
            ("<3.9.0", CompatibilityStatus::Incompatible),
            ("<=3.9.0", CompatibilityStatus::Compatible),
        ];

        for (requirement, expected_status) in cases {
            let analyses = [analysis(
                dependency("example", None),
                DependencyResolution::Metadata(package_metadata(&[("1.0.0", requirement)])),
            )];
            let candidates = analyze_python_versions_in_range(&analyses, None, &range).unwrap();

            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].python_version, "3.9");
            assert_eq!(
                candidates[0].status, expected_status,
                "unexpected status for Requires-Python {requirement:?}"
            );
        }
    }

    #[test]
    fn requires_python_specifiers_respect_operator_boundaries() {
        let cases = [
            ("~=3.8", "3.8", true),
            ("~=3.8", "4.0", false),
            (">=2.7,!=3.0.*,!=3.1.*", "3.0.9", false),
            (">=2.7,!=3.0.*,!=3.1.*", "3.2", true),
            ("==3.*", "3.99", true),
            ("==3.*", "4.0", false),
            ("!=3.12.*", "3.12.8", false),
            ("!=3.12.*", "3.13", true),
        ];

        for (requirement, python_version, expected_eligible) in cases {
            let metadata = package_metadata(&[("1.0.0", requirement)]);
            let selection =
                select_package_release_for_python(&metadata, None, python_version).unwrap();
            let eligible = matches!(
                selection.resolution,
                CandidatePackageReleaseResolution::Resolved(_)
            );

            assert_eq!(
                eligible, expected_eligible,
                "unexpected result for Requires-Python {requirement:?} and Python {python_version}"
            );
        }
    }

    #[test]
    fn invalid_candidate_python_version_is_an_analysis_error() {
        let metadata = package_metadata(&[("1.0.0", ">=3.7")]);
        let error = select_package_release_for_python(&metadata, None, "not-a-version")
            .expect_err("invalid candidate versions must be reported");

        assert!(error.contains("Invalid Python version"));
    }

    #[test]
    fn yanked_releases_are_skipped_unless_the_dependency_is_exactly_pinned() {
        let mut metadata = package_metadata(&[("1.0.0", ">=3.7"), ("2.0.0", ">=3.7")]);
        metadata.releases[1].yanked = true;
        metadata.releases[1].yanked_reason = Some("critical regression".to_owned());

        let ranged = select_package_release_for_python(&metadata, Some(">=1.0"), "3.12").unwrap();
        assert!(matches!(
            ranged.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "1.0.0"
        ));
        assert!(ranged.warnings.is_empty());

        let global = select_package_release(&metadata, Some(">=1.0")).unwrap();
        assert_eq!(global.release.unwrap().version, "1.0.0");

        let pinned = select_package_release_for_python(&metadata, Some("==2.0.0"), "3.12").unwrap();
        assert!(matches!(
            pinned.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "2.0.0"
        ));
        assert!(pinned.warnings.iter().any(|warning| {
            warning.contains("yanked release 2.0.0") && warning.contains("critical regression")
        }));

        let exact_equal =
            select_package_release_for_python(&metadata, Some("===2.0.0"), "3.12").unwrap();
        assert!(matches!(
            exact_equal.resolution,
            CandidatePackageReleaseResolution::Resolved(release) if release.version == "2.0.0"
        ));

        let mut yanked_only = package_metadata(&[("2.0.0", ">=3.7")]);
        yanked_only.releases[0].yanked = true;
        let no_eligible =
            select_package_release_for_python(&yanked_only, Some(">=1.0"), "3.12").unwrap();
        assert_eq!(
            no_eligible.resolution,
            CandidatePackageReleaseResolution::NoEligibleRelease
        );
    }

    #[test]
    fn no_python_eligible_release_is_incompatible_not_unknown() {
        let metadata = package_metadata(&[("2.0.0", ">=3.12")]);
        let selection = select_package_release_for_python(&metadata, Some(">=1.0"), "3.7").unwrap();
        assert_eq!(
            selection.resolution,
            CandidatePackageReleaseResolution::NoEligibleRelease
        );

        let analyses = [analysis(
            dependency("example", None),
            DependencyResolution::Metadata(metadata),
        )];
        let candidates = analyze_python_versions(&analyses, None).unwrap();
        assert_eq!(candidates[0].status, CompatibilityStatus::Incompatible);
        assert!(matches!(
            &candidates[0].dependencies[0].outcome,
            CandidateDependencyOutcome::Incompatible { reason }
                if reason.contains("no matching release is eligible")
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
                yanked: false,
                yanked_reason: None,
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

        let CandidatePackageReleaseResolution::Unknown { reason } = selection.resolution else {
            panic!("malformed Requires-Python metadata must remain unknown");
        };
        assert!(reason.contains("release 1.0.0"));
        assert!(reason.contains("Requires-Python metadata '>=not-a-version'"));
    }

    #[test]
    fn malformed_requires_python_is_unknown_for_a_preselected_release() {
        let analyses = [analysis(
            dependency("example", None),
            DependencyResolution::Resolved(release(Some("this-is-not-a-valid-specifier"))),
        )];

        let candidates = analyze_python_versions(&analyses, None).unwrap();

        assert!(candidates.iter().all(|candidate| {
            candidate.status == CompatibilityStatus::Unknown
                && matches!(
                    &candidate.dependencies[0].outcome,
                    CandidateDependencyOutcome::Unknown { reason }
                        if reason.contains("invalid Requires-Python metadata")
                )
        }));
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
