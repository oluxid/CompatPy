use crate::compatibility::parse_requires_python;
use crate::package_name::normalize_package_name;
use owo_colors::{OwoColorize, Stream};
use pep440_rs::Version;
use pep508_rs::{MarkerEnvironment, Requirement, VerbatimUrl};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub name: String,
    pub extras: Vec<String>,
    pub specifier: Option<String>,
    pub url: Option<String>,
    pub marker: Option<String>,
    pub source: PathBuf,
}

/// Options for discovering a project's dependencies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectOptions {
    /// PEP 621 optional-dependency groups to include.
    pub optional_groups: Vec<String>,
}

/// Project metadata and dependencies discovered from supported files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveredProject {
    /// The project's validated PEP 440 `requires-python` specifier, if declared.
    pub requires_python: Option<String>,
    /// Requirements from supported files and selected optional groups.
    pub dependencies: Vec<Dependency>,
}

pub fn dependency_applies_to_environment(
    dependency: &Dependency,
    environment: &MarkerEnvironment,
) -> Result<bool, String> {
    let Some(marker) = dependency.marker.as_deref() else {
        return Ok(true);
    };

    let requirement = format!("{}; {}", dependency.name, marker);
    let working_dir = dependency.source.parent().unwrap_or_else(|| Path::new("."));

    let parsed = Requirement::<VerbatimUrl>::parse(&requirement, working_dir)
        .map_err(|error| format!("Invalid environment marker: {error}"))?;

    Ok(parsed.evaluate_markers(environment, &[]))
}
#[allow(dead_code)]
pub fn dependency_applies_to_environment_with_extras(
    dependency: &Dependency,
    environment: &MarkerEnvironment,
    extras: &[pep508_rs::ExtraName],
) -> Result<bool, String> {
    let Some(marker) = dependency.marker.as_deref() else {
        return Ok(true);
    };

    let requirement = format!("{}; {}", dependency.name, marker);
    let working_dir = dependency.source.parent().unwrap_or_else(|| Path::new("."));

    let parsed = Requirement::<VerbatimUrl>::parse(&requirement, working_dir)
        .map_err(|error| format!("Invalid environment marker: {error}"))?;

    Ok(parsed.evaluate_markers(environment, extras))
}

#[allow(dead_code)]
pub fn dependency_applies_to_python_version_with_extras(
    dependency: &Dependency,
    environment: &MarkerEnvironment,
    python_version: &str,
    extras: &[pep508_rs::ExtraName],
) -> Result<bool, String> {
    let current_python_version = environment.python_version().to_string();

    let full_version = if python_version == current_python_version {
        environment.python_full_version().to_string()
    } else {
        format!("{python_version}.0")
    };

    let candidate_version = python_version
        .parse::<Version>()
        .map_err(|error| format!("Invalid candidate Python version: {error}"))?;

    let candidate_full_version = full_version
        .parse::<Version>()
        .map_err(|error| format!("Invalid candidate full Python version: {error}"))?;

    let candidate_environment = environment
        .clone()
        .with_python_version(candidate_version)
        .with_python_full_version(candidate_full_version);

    dependency_applies_to_environment_with_extras(dependency, &candidate_environment, extras)
}

pub fn dependency_applies_to_python_version(
    dependency: &Dependency,
    environment: &MarkerEnvironment,
    python_version: &str,
) -> Result<bool, String> {
    let current_python_version = environment.python_version().to_string();

    let full_version = if python_version == current_python_version {
        environment.python_full_version().to_string()
    } else {
        format!("{python_version}.0")
    };

    let candidate_version = python_version
        .parse::<Version>()
        .map_err(|error| format!("Invalid candidate Python version: {error}"))?;

    let candidate_full_version = full_version
        .parse::<Version>()
        .map_err(|error| format!("Invalid candidate full Python version: {error}"))?;

    let candidate_environment = environment
        .clone()
        .with_python_version(candidate_version)
        .with_python_full_version(candidate_full_version);

    dependency_applies_to_environment(dependency, &candidate_environment)
}

pub fn discover_dependencies(project_path: &Path) -> Result<Vec<Dependency>, String> {
    Ok(discover_project(project_path, &ProjectOptions::default())?.dependencies)
}

/// Discovers a project's dependencies and PEP 621 metadata.
///
/// Optional dependency groups are excluded unless named in `options`. All group
/// declarations are validated, including groups that are not selected. Group
/// names follow PEP 685 normalization.
pub fn discover_project(
    project_path: &Path,
    options: &ProjectOptions,
) -> Result<DiscoveredProject, String> {
    test_debug!(
        "discover_project: project path '{}'",
        project_path.display()
    );
    let mut project = DiscoveredProject::default();

    let files = dependency_files(project_path)?;
    test_debug!(
        "discover_project: found {} candidate file(s): {files:?}",
        files.len()
    );

    for path in files {
        test_debug!("discover_project: reading '{}'", path.display());
        let contents = fs::read_to_string(&path)
            .map_err(|error| format!("failed to read '{}': {error}", path.display()))?;
        test_debug!(
            "discover_project: contents of '{}':\n{}",
            path.display(),
            contents
        );

        if path.file_name().and_then(|name| name.to_str()) == Some("pyproject.toml") {
            if path == project_path.join("pyproject.toml") {
                let discovered = discover_from_pyproject(&contents, &path, options)?;
                project.requires_python = discovered.requires_python;
                project.dependencies.extend(discovered.dependencies);
            } else {
                let discovered =
                    discover_from_pyproject(&contents, &path, &ProjectOptions::default())?;
                project.dependencies.extend(discovered.dependencies);
            }
        } else {
            test_debug!(
                "discover_project: parsing '{}' as requirements",
                path.display()
            );
            discover_from_requirements(&contents, &path, &mut project.dependencies)?;
        }
    }

    if !options.optional_groups.is_empty() && !project_path.join("pyproject.toml").is_file() {
        return Err(format!(
            "{}: requested optional dependency group(s), but no PEP 621 project metadata was found",
            project_path.join("pyproject.toml").display()
        ));
    }

    let mut seen = BTreeSet::new();
    project
        .dependencies
        .retain(|dependency| seen.insert(dependency.clone()));
    project.dependencies.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| right.specifier.cmp(&left.specifier))
            .then_with(|| left.marker.cmp(&right.marker))
            .then_with(|| left.source.cmp(&right.source))
    });
    test_debug!("discover_project: final project metadata: {project:#?}");
    Ok(project)
}

fn dependency_files(project_path: &Path) -> Result<Vec<PathBuf>, String> {
    test_debug!("dependency_files: scanning '{}'", project_path.display());
    let mut files = Vec::new();

    let requirements = project_path.join("requirements.txt");
    if requirements.is_file() {
        test_debug!("dependency_files: found '{}'", requirements.display());
        files.push(requirements);
    } else {
        test_debug!("dependency_files: '{}' is absent", requirements.display());
    }

    let requirements_dir = project_path.join("requirements");
    if requirements_dir.is_dir() {
        test_debug!(
            "dependency_files: scanning directory '{}'",
            requirements_dir.display()
        );
        let entries = fs::read_dir(&requirements_dir)
            .map_err(|error| format!("failed to read '{}': {error}", requirements_dir.display()))?;

        for entry in entries {
            let entry = entry.map_err(|error| {
                format!(
                    "failed to inspect '{}': {error}",
                    requirements_dir.display()
                )
            })?;

            let path = entry.path();

            if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("txt") {
                test_debug!(
                    "dependency_files: found requirements file '{}'",
                    path.display()
                );
                files.push(path);
            } else {
                test_debug!("dependency_files: ignoring entry '{}'", path.display());
            }
        }
    } else {
        test_debug!(
            "dependency_files: '{}' is absent",
            requirements_dir.display()
        );
    }

    let pyproject = project_path.join("pyproject.toml");
    if pyproject.is_file() {
        test_debug!("dependency_files: found '{}'", pyproject.display());
        files.push(pyproject);
    } else {
        test_debug!("dependency_files: '{}' is absent", pyproject.display());
    }

    files.sort();
    test_debug!("dependency_files: sorted candidate files: {files:?}");
    Ok(files)
}

pub(crate) fn strip_inline_comment(line: &str) -> &str {
    for (index, character) in line.char_indices() {
        if character == '#'
            && index > 0
            && line[..index]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
        {
            return line[..index].trim_end();
        }
    }

    line
}

fn normalize_editable_requirement(requirement: &str) -> Option<String> {
    let (_, fragment) = requirement.split_once('#')?;

    let egg = fragment
        .split('&')
        .find_map(|part| part.strip_prefix("egg="))?;

    let (package, extras) = match egg.split_once('[') {
        Some((package, extras)) => {
            let extras = extras.strip_suffix(']')?;
            (package, Some(extras))
        }
        None => (egg, None),
    };

    let package = package.trim();

    if package.is_empty()
        || !package
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        return None;
    }

    let extras = match extras {
        Some(extras) if !extras.trim().is_empty() => format!("[{}]", extras.trim()),
        Some(_) => return None,
        None => String::new(),
    };

    Some(format!("{package}{extras} @ {requirement}"))
}

fn parse_editable_requirement(line: &str) -> Option<&str> {
    line.strip_prefix("--editable ")
        .or_else(|| line.strip_prefix("-e "))
        .map(str::trim)
        .filter(|requirement| !requirement.is_empty())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RequirementLineKind<'a> {
    Editable(&'a str),
    LocalPath { path: &'a str, editable: bool },
    PipOption(&'a str),
    Package(&'a str),
}

fn is_local_path(requirement: &str) -> bool {
    let bytes = requirement.as_bytes();

    requirement.starts_with('.')
        || requirement.starts_with('/')
        || requirement.starts_with('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'/' || bytes[2] == b'\\'))
}

fn normalize_path(path: PathBuf) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component),
        }
    }

    normalized
}

pub(crate) fn resolve_local_path(requirement: &str, source: &Path) -> PathBuf {
    let path = Path::new(requirement);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        source.parent().unwrap_or_else(|| Path::new(".")).join(path)
    };

    normalize_path(path)
}

pub(crate) fn classify_requirement_line(line: &str) -> RequirementLineKind<'_> {
    if let Some(editable) = parse_editable_requirement(line) {
        if is_local_path(editable) {
            RequirementLineKind::LocalPath {
                path: editable,
                editable: true,
            }
        } else {
            RequirementLineKind::Editable(editable)
        }
    } else if is_local_path(line) {
        RequirementLineKind::LocalPath {
            path: line,
            editable: false,
        }
    } else if line.starts_with('-') {
        RequirementLineKind::PipOption(line)
    } else {
        RequirementLineKind::Package(line)
    }
}

fn discover_from_requirements(
    contents: &str,
    source: &Path,
    dependencies: &mut Vec<Dependency>,
) -> Result<(), String> {
    let mut logical_line = String::new();
    let mut logical_line_number = None;

    for (line_index, physical_line) in contents.lines().enumerate() {
        let line = physical_line.trim();

        // Skip blank lines and comments when not inside a continuation.
        if logical_line.is_empty() && (line.is_empty() || line.starts_with('#')) {
            test_debug!("requirements: skipping line {line:?}");
            continue;
        }

        if logical_line.is_empty() {
            logical_line_number = Some(line_index + 1);
        }

        // A trailing backslash continues the requirement on the next line.
        if let Some(without_backslash) = line.strip_suffix('\\') {
            if !logical_line.is_empty() {
                logical_line.push(' ');
            }

            logical_line.push_str(without_backslash.trim_end());
            continue;
        }

        if !logical_line.is_empty() {
            logical_line.push(' ');
        }

        logical_line.push_str(line);

        let requirement = strip_inline_comment(logical_line.trim()).trim();

        if requirement.is_empty() {
            test_debug!("requirements: skipping empty logical line");
        } else {
            match classify_requirement_line(requirement) {
                RequirementLineKind::Editable(editable) => {
                    test_debug!("requirements: parsing editable requirement {editable:?}");

                    if let Some(normalized) = normalize_editable_requirement(editable) {
                        add_requirement(&normalized, source, logical_line_number, dependencies)?;
                    } else {
                        test_debug!(
                            "requirements: skipping editable requirement without a valid egg fragment"
                        );
                    }
                }
                RequirementLineKind::LocalPath { path, editable } => {
                    if editable {
                        let resolved = resolve_local_path(path, source);
                        test_debug!(
                            "requirements: recognized editable local path requirement {path:?} as '{}'",
                            resolved.display()
                        );
                        discover_editable_local_project_metadata(
                            &resolved,
                            source,
                            logical_line_number,
                            dependencies,
                        );
                    } else {
                        test_debug!("requirements: recognized local path requirement {path:?}");
                    }
                }
                RequirementLineKind::PipOption(_option) => {
                    test_debug!("requirements: skipping unsupported option {_option:?}");
                }
                RequirementLineKind::Package(package) => {
                    test_debug!("requirements: parsing logical line {package:?}");
                    add_requirement(package, source, logical_line_number, dependencies)?;
                }
            }
        }

        logical_line.clear();
        logical_line_number = None;
    }

    // Process any remaining content, even if the file ends with a backslash.
    if !logical_line.trim().is_empty() {
        let requirement = strip_inline_comment(logical_line.trim()).trim();

        if !requirement.is_empty() {
            match classify_requirement_line(requirement) {
                RequirementLineKind::Editable(editable) => {
                    if let Some(normalized) = normalize_editable_requirement(editable) {
                        add_requirement(&normalized, source, logical_line_number, dependencies)?;
                    }
                }
                RequirementLineKind::Package(package) => {
                    add_requirement(package, source, logical_line_number, dependencies)?;
                }
                RequirementLineKind::LocalPath { path, editable } => {
                    if editable {
                        let resolved = resolve_local_path(path, source);
                        test_debug!(
                            "requirements: recognized editable local path requirement {path:?} as '{}'",
                            resolved.display()
                        );
                        discover_editable_local_project_metadata(
                            &resolved,
                            source,
                            logical_line_number,
                            dependencies,
                        );
                    } else {
                        test_debug!("requirements: recognized local path requirement {path:?}");
                    }
                }
                RequirementLineKind::PipOption(_option) => {
                    test_debug!("requirements: skipping unsupported option {_option:?}");
                }
            }
        }
    }

    Ok(())
}

fn discover_from_pyproject(
    contents: &str,
    source: &Path,
    options: &ProjectOptions,
) -> Result<DiscoveredProject, String> {
    let document: toml::Value = toml::from_str(contents)
        .map_err(|error| format!("failed to parse '{}': {error}", source.display()))?;
    test_debug!("pyproject: parsed document: {document:#?}");

    let selected_groups = normalize_selected_groups(&options.optional_groups, source)?;
    let mut discovered = DiscoveredProject::default();
    let Some(project) = document.get("project") else {
        ensure_requested_groups_exist(&selected_groups, &BTreeSet::new(), source)?;
        return Ok(discovered);
    };
    let project = project
        .as_table()
        .ok_or_else(|| format!("{}: [project] metadata must be a table", source.display()))?;

    if let Some(requires_python) = project.get("requires-python") {
        let requirement = requires_python.as_str().ok_or_else(|| {
            format!(
                "{}: [project].requires-python must be a PEP 440 string",
                source.display()
            )
        })?;
        parse_requires_python(requirement).map_err(|error| {
            format!(
                "{}: invalid [project].requires-python value {requirement:?}: {error}",
                source.display()
            )
        })?;
        discovered.requires_python = Some(requirement.to_owned());
    }

    if let Some(dependencies) = project.get("dependencies") {
        parse_pyproject_requirement_array(
            dependencies,
            "[project].dependencies",
            source,
            &mut discovered.dependencies,
        )?;
    }

    let mut available_groups = BTreeSet::new();
    if let Some(optional_dependencies) = project.get("optional-dependencies") {
        let groups = optional_dependencies.as_table().ok_or_else(|| {
            format!(
                "{}: [project].optional-dependencies must be a table of arrays",
                source.display()
            )
        })?;
        let mut original_names = BTreeMap::new();

        for (group_name, requirements) in groups {
            let normalized = normalize_optional_group_name(group_name).ok_or_else(|| {
                format!(
                    "{}: invalid optional-dependency group name {group_name:?}",
                    source.display()
                )
            })?;
            if let Some(previous) = original_names.insert(normalized.clone(), group_name) {
                return Err(format!(
                    "{}: optional-dependency group names {previous:?} and {group_name:?} normalize to the same name",
                    source.display()
                ));
            }
            available_groups.insert(normalized.clone());

            let mut group_dependencies = Vec::new();
            parse_pyproject_requirement_array(
                requirements,
                &format!("[project.optional-dependencies].{group_name}"),
                source,
                &mut group_dependencies,
            )?;
            if selected_groups.contains(&normalized) {
                discovered.dependencies.extend(group_dependencies);
            }
        }
    }

    ensure_requested_groups_exist(&selected_groups, &available_groups, source)?;
    Ok(discovered)
}

fn parse_pyproject_requirement_array(
    value: &toml::Value,
    field: &str,
    source: &Path,
    dependencies: &mut Vec<Dependency>,
) -> Result<(), String> {
    let requirements = value.as_array().ok_or_else(|| {
        format!(
            "{}: {field} must be an array of PEP 508 requirement strings",
            source.display()
        )
    })?;

    for (index, value) in requirements.iter().enumerate() {
        let requirement = value.as_str().ok_or_else(|| {
            format!(
                "{}: {field}[{index}] must be a PEP 508 requirement string",
                source.display()
            )
        })?;
        let dependency = parse_pyproject_requirement(requirement, source, field, index)?;
        if !dependencies.contains(&dependency) {
            dependencies.push(dependency);
        }
    }

    Ok(())
}

fn parse_pyproject_requirement(
    requirement: &str,
    source: &Path,
    field: &str,
    index: usize,
) -> Result<Dependency, String> {
    let location = format!("{}: {field}[{index}]", source.display());
    let working_dir = source.parent().unwrap_or_else(|| Path::new("."));
    Requirement::<VerbatimUrl>::parse(requirement, working_dir).map_err(|error| {
        format!("{location}: invalid PEP 508 requirement {requirement:?}: {error}")
    })?;

    let mut parsed = Vec::new();
    add_requirement(requirement, source, None, &mut parsed).map_err(|error| {
        format!("{location}: invalid PEP 508 requirement {requirement:?}: {error}")
    })?;
    if parsed.len() != 1 {
        return Err(format!(
            "{location}: unsupported PEP 508 requirement {requirement:?}"
        ));
    }
    parsed
        .pop()
        .ok_or_else(|| format!("{location}: missing parsed PEP 508 requirement"))
}

fn normalize_optional_group_name(name: &str) -> Option<String> {
    let mut normalized = String::new();
    let mut previous_was_separator = false;
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            normalized.push(character.to_ascii_lowercase());
            previous_was_separator = false;
        } else if matches!(character, '.' | '_' | '-')
            && !normalized.is_empty()
            && !previous_was_separator
        {
            normalized.push('-');
            previous_was_separator = true;
        } else {
            return None;
        }
    }

    (!previous_was_separator && !normalized.is_empty()).then_some(normalized)
}

fn normalize_selected_groups(
    selected_groups: &[String],
    source: &Path,
) -> Result<BTreeSet<String>, String> {
    selected_groups
        .iter()
        .map(|group| {
            normalize_optional_group_name(group).ok_or_else(|| {
                format!(
                    "{}: invalid selected optional-dependency group name {group:?}",
                    source.display()
                )
            })
        })
        .collect()
}

fn ensure_requested_groups_exist(
    selected_groups: &BTreeSet<String>,
    available_groups: &BTreeSet<String>,
    source: &Path,
) -> Result<(), String> {
    for group in selected_groups {
        if !available_groups.contains(group) {
            return Err(format!(
                "{}: unknown optional-dependency group {group:?}",
                source.display()
            ));
        }
    }
    Ok(())
}

fn discover_editable_local_project_metadata(
    project_path: &Path,
    source: &Path,
    line_number: Option<usize>,
    dependencies: &mut Vec<Dependency>,
) {
    let pyproject = project_path.join("pyproject.toml");
    if !pyproject.is_file() {
        let message = local_requirement_diagnostic(
            source,
            line_number,
            project_path,
            "no pyproject.toml found",
        );
        eprintln!(
            "{}: {message}",
            "Warning".if_supports_color(Stream::Stderr, |text| text.yellow().bold().to_string())
        );
        return;
    }

    let contents = match fs::read_to_string(&pyproject) {
        Ok(contents) => contents,
        Err(error) => {
            let message = local_requirement_diagnostic(
                source,
                line_number,
                project_path,
                &format!("failed to read metadata: {error}"),
            );
            eprintln!(
                "{}: {message}",
                "Warning"
                    .if_supports_color(Stream::Stderr, |text| { text.yellow().bold().to_string() })
            );
            return;
        }
    };

    match discover_editable_local_project_dependencies(&contents, &pyproject) {
        Ok(discovered) => dependencies.extend(discovered),
        Err(error) => {
            let message = local_requirement_diagnostic(
                source,
                line_number,
                project_path,
                &format!("invalid metadata: {error}"),
            );
            eprintln!(
                "{}: {message}",
                "Warning"
                    .if_supports_color(Stream::Stderr, |text| text.yellow().bold().to_string())
            );
        }
    }
}

fn discover_editable_local_project_dependencies(
    contents: &str,
    source: &Path,
) -> Result<Vec<Dependency>, String> {
    let document: toml::Value = toml::from_str(contents)
        .map_err(|error| format!("failed to parse '{}': {error}", source.display()))?;
    let Some(project) = document.get("project") else {
        return Ok(Vec::new());
    };
    let project = project
        .as_table()
        .ok_or_else(|| format!("{}: [project] metadata must be a table", source.display()))?;

    let mut dependencies = Vec::new();
    if let Some(requirements) = project.get("dependencies") {
        parse_pyproject_requirement_array(
            requirements,
            "[project].dependencies",
            source,
            &mut dependencies,
        )?;
    }

    Ok(dependencies)
}

pub(crate) fn local_requirement_diagnostic(
    source: &Path,
    line_number: Option<usize>,
    project_path: &Path,
    cause: &str,
) -> String {
    let location = line_number
        .map(|line| format!("{}:{line}", source.display()))
        .unwrap_or_else(|| source.display().to_string());
    format!(
        "{location}: skipping editable local requirement '{}': {cause}",
        project_path.display()
    )
}

fn has_valid_percent_encoding(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
            {
                return false;
            }

            index += 3;
        } else {
            index += 1;
        }
    }

    true
}

fn is_supported_direct_url(url: &str) -> bool {
    [
        "https://",
        "http://",
        "file://",
        "git+https://",
        "git+http://",
        "git+ssh://",
        "git+file://",
        "hg+https://",
        "hg+http://",
        "hg+ssh://",
        "hg+file://",
        "svn+https://",
        "svn+http://",
        "svn+ssh://",
        "svn+file://",
        "bzr+https://",
        "bzr+http://",
        "bzr+ssh://",
        "bzr+file://",
    ]
    .iter()
    .any(|prefix| url.starts_with(prefix))
}

fn add_requirement(
    requirement: &str,
    source: &Path,
    line_number: Option<usize>,
    dependencies: &mut Vec<Dependency>,
) -> Result<(), String> {
    let original_requirement = requirement;
    test_debug!(
        "add_requirement: input {requirement:?} from '{}'",
        source.display()
    );

    let (requirement, marker) = requirement
        .split_once(';')
        .map_or((requirement, None), |(requirement, marker)| {
            (requirement, Some(marker.trim().to_owned()))
        });

    if let Some(marker) = marker.as_deref() {
        let marker_requirement = format!("compatpy-marker-check; {marker}");
        let working_dir = source.parent().unwrap_or_else(|| Path::new("."));

        let marker_result =
            Requirement::<pep508_rs::VerbatimUrl>::parse(&marker_requirement, working_dir);

        if let Err(error) = marker_result {
            let location = line_number
                .map(|line| format!("{}:{line}", source.display()))
                .unwrap_or_else(|| source.display().to_string());
            return Err(format!(
                "{location}: invalid environment marker in requirement {original_requirement:?}: {error}"
            ));
        }
    }

    let requirement = requirement.trim();

    let (name_and_extras, url) = match requirement.split_once('@') {
        Some((name, url)) => {
            let url = url.trim();

            if !has_valid_percent_encoding(url) {
                return Err(format!("Invalid percent-encoding in direct URL: {url:?}"));
            }

            if !is_supported_direct_url(url) {
                let location = line_number
                    .map(|line| format!("{}:{line}", source.display()))
                    .unwrap_or_else(|| source.display().to_string());

                return Err(format!(
                    "{location}: unsupported direct URL scheme in requirement {original_requirement:?}: {url:?}"
                ));
            }

            (name.trim(), Some(url.to_owned()))
        }

        None => (requirement, None),
    };

    let (name, extras, specifier) = if let Some(start) = name_and_extras.find('[') {
        let Some(end) = name_and_extras.find(']') else {
            test_debug!("add_requirement: ignoring extras without closing bracket");
            return Ok(());
        };

        let name = name_and_extras[..start].trim();
        let extras_text = &name_and_extras[start + 1..end];
        let remainder = name_and_extras[end + 1..].trim();

        if extras_text.trim().is_empty() {
            test_debug!("add_requirement: ignoring empty extras");
            return Ok(());
        }

        let extras: Vec<String> = extras_text
            .split(',')
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .collect();

        if extras.iter().any(|extra| {
            extra.is_empty()
                || !extra
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        }) {
            test_debug!("add_requirement: ignoring invalid extras");
            return Ok(());
        }

        if !remainder.is_empty()
            && ![">=", "<=", "==", "!=", "~=", ">", "<", "=", "!", "~", "^"]
                .iter()
                .any(|operator| remainder.starts_with(operator))
        {
            test_debug!("add_requirement: ignoring invalid text after extras");
            return Ok(());
        }

        let specifier = if url.is_none() {
            (!remainder.is_empty()).then(|| remainder.to_owned())
        } else {
            if !remainder.is_empty() {
                test_debug!("add_requirement: ignoring specifier after direct URL");
                return Ok(());
            }
            None
        };

        (name, extras, specifier)
    } else {
        let name_end = name_and_extras
            .find(['<', '>', '=', '!', '~', '^'])
            .unwrap_or(name_and_extras.len());

        let name = name_and_extras[..name_end].trim();
        let remainder = name_and_extras[name_end..].trim();

        if !remainder.is_empty()
            && ![">=", "<=", "==", "!=", "~=", ">", "<", "=", "!", "~", "^"]
                .iter()
                .any(|operator| remainder.starts_with(operator))
        {
            test_debug!("add_requirement: ignoring invalid specifier");
            return Ok(());
        }

        let specifier = if url.is_none() {
            (!remainder.is_empty()).then(|| remainder.to_owned())
        } else {
            if !remainder.is_empty() {
                test_debug!("add_requirement: ignoring specifier after direct URL");
                return Ok(());
            }
            None
        };

        (name, Vec::new(), specifier)
    };

    if name.is_empty()
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        test_debug!("add_requirement: ignoring invalid package name");
        return Ok(());
    }

    let dependency = Dependency {
        name: normalize_package_name(name),
        extras,
        specifier,
        url,
        marker,
        source: source.to_path_buf(),
    };

    test_debug!("add_requirement: normalized dependency {dependency:#?}");

    if !dependencies.contains(&dependency) {
        dependencies.push(dependency);
    }
    Ok(())
}
