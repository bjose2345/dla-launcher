use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use dla_domain::{
    installation::{
        InferenceConfidence, InstallationPlatform, LaunchActionKind, MediaType, RelativePath,
    },
    package::{
        ArchiveRetentionPolicy, CatalogPackageContext, CatalogPackageRelease, InstallPlan,
        PackageClassification, PackageContentKind, PackageInspection, PackageLaunchCandidate,
        PackageManifest, PackageSafety, PackageSourceSet, PackageSourceSetKind, SourceArtifact,
        is_helper_program,
    },
};

use crate::{
    detect_game_engine,
    media::{classify_media_type, images_outweigh_pdfs},
};

const PORTABLE_PLATFORMS: [InstallationPlatform; 5] = [
    InstallationPlatform::Windows,
    InstallationPlatform::Linux,
    InstallationPlatform::Macos,
    InstallationPlatform::Android,
    InstallationPlatform::Ios,
];

pub fn classify_package(
    source: SourceArtifact,
    manifest: PackageManifest,
    catalog: Option<&CatalogPackageContext>,
    inspected_at: String,
) -> PackageInspection {
    let classification = if manifest.safety == PackageSafety::Safe {
        classify_safe_manifest(source.sha256.as_deref(), &manifest, catalog)
    } else {
        PackageClassification {
            content_kind: PackageContentKind::Unknown,
            engine: None,
            platform: InstallationPlatform::Unknown,
            confidence: InferenceConfidence::Low,
            reason_codes: vec!["unsafe_archive_manifest".to_owned()],
            content_root: None,
            launch_candidates: Vec::new(),
        }
    };
    let install_plan = InstallPlan {
        requires_extraction: true,
        content_root: classification.content_root.clone(),
        preferred_action: classification.launch_candidates.first().cloned(),
        archive_retention: ArchiveRetentionPolicy::Keep,
    };

    PackageInspection {
        source: source.clone(),
        source_set: Some(PackageSourceSet {
            kind: PackageSourceSetKind::SingleArchive,
            volumes: vec![source],
        }),
        catalog_release: catalog.map(|context| CatalogPackageRelease {
            rom_position: context.rom_position,
            rom_count: context.rom_count,
            name: context.rom.name.clone(),
            version: context.rom.version.clone(),
            update_date: context.rom.update_date.clone(),
        }),
        format: manifest.format,
        safety: manifest.safety,
        entry_count: manifest.entries.len() as u64,
        file_count: manifest.file_count,
        directory_count: manifest.directory_count,
        total_compressed_bytes: manifest.total_compressed_bytes,
        total_uncompressed_bytes: manifest.total_uncompressed_bytes,
        common_root: manifest.common_root,
        issues: manifest.issues,
        classification,
        install_plan,
        inspected_at,
    }
}

pub(crate) fn classify_safe_manifest(
    source_sha256: Option<&str>,
    manifest: &PackageManifest,
    catalog: Option<&CatalogPackageContext>,
) -> PackageClassification {
    let paths = manifest
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter_map(|entry| entry.relative_path.as_ref())
        .map(|path| (path.as_str().to_lowercase(), path))
        .collect::<BTreeMap<_, _>>();
    let exact_catalog_archive = catalog.is_some_and(|context| {
        source_sha256.is_some_and(|sha256| {
            !context.rom.sha256.is_empty() && context.rom.sha256.eq_ignore_ascii_case(sha256)
        })
    });
    let catalog_paths = catalog
        .and_then(|context| context.contents.as_ref())
        .map(|contents| {
            contents
                .entries
                .iter()
                .filter(|entry| !entry.is_directory)
                .map(|entry| entry.path.replace('\\', "/").to_lowercase())
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();

    let ranking = rank_package_programs(
        paths.values().copied(),
        exact_catalog_archive.then_some(&catalog_paths),
    );
    let launch_candidates = ranking
        .programs
        .into_iter()
        .take(5)
        .map(|program| {
            let expected_sha256 = catalog_sha256(catalog, &program.relative_path);
            PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: program.relative_path,
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: program.confidence,
                reason_codes: program.reason_codes,
                expected_sha256,
            }
        })
        .collect::<Vec<_>>();
    let content_root = launch_candidates
        .first()
        .and_then(|candidate| parent_path(candidate.relative_path.as_str()))
        .and_then(|path| RelativePath::parse(path).ok());
    let engine = detect_game_engine(paths.values().map(|path| path.as_str()))
        .map(|detection| detection.engine.label().to_owned());
    let catalog_application = catalog.is_some_and(|context| {
        context
            .file_format_names
            .iter()
            .any(|value| value.to_lowercase().contains("application"))
    });
    let catalog_game = catalog.is_some_and(|context| {
        context.category_names.iter().any(|value| {
            let value = value.to_lowercase();
            value.contains("role-playing") || value.contains("rpg") || value.contains("game")
        })
    });

    if !launch_candidates.is_empty() {
        let content_kind = if engine.is_some() || catalog_game {
            PackageContentKind::WindowsGame
        } else {
            PackageContentKind::WindowsApplication
        };
        let mut reasons = vec!["executable_launch_candidate".to_owned()];
        if catalog_application {
            reasons.push("catalog_application_format".to_owned());
        }
        if catalog_game {
            reasons.push("catalog_game_category".to_owned());
        }
        if engine.is_some() {
            reasons.push("game_engine_layout".to_owned());
        }
        return PackageClassification {
            content_kind,
            engine,
            platform: InstallationPlatform::Windows,
            confidence: launch_candidates[0].confidence,
            reason_codes: reasons,
            content_root,
            launch_candidates,
        };
    }

    let media_files = manifest
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter_map(|entry| {
            entry
                .relative_path
                .clone()
                .map(|path| (path, entry.uncompressed_size))
        })
        .collect::<Vec<_>>();
    if let Some(classification) = classify_package_media_files(&media_files) {
        return classification;
    }

    // A content root is a folder, never a file.
    let content_root = manifest
        .common_root
        .clone()
        .filter(|root| !paths.contains_key(&root.as_str().to_lowercase()));
    PackageClassification {
        content_kind: PackageContentKind::Unknown,
        engine: None,
        platform: InstallationPlatform::Unknown,
        confidence: InferenceConfidence::Low,
        reason_codes: vec!["no_safe_launch_candidate".to_owned()],
        content_root,
        launch_candidates,
    }
}

/// Picks the media action for installed files, given each file's path and
/// size in bytes.
pub fn classify_package_media_files(
    files: &[(RelativePath, u64)],
) -> Option<PackageClassification> {
    let mut audio = Vec::new();
    let mut images = Vec::new();
    let mut videos = Vec::new();
    let mut documents = Vec::new();
    let mut image_bytes = 0_u64;
    let mut document_bytes = 0_u64;
    for (path, size) in files {
        match classify_media_type(path) {
            MediaType::Audio => audio.push(path.clone()),
            MediaType::Image => {
                images.push(path.clone());
                image_bytes = image_bytes.saturating_add(*size);
            }
            MediaType::Video => videos.push(path.clone()),
            MediaType::Pdf => {
                documents.push(path.clone());
                document_bytes = document_bytes.saturating_add(*size);
            }
            _ => {}
        }
    }
    for family in [&mut audio, &mut images, &mut videos, &mut documents] {
        family.sort();
    }
    if audio.is_empty() && images.is_empty() && videos.is_empty() && documents.is_empty() {
        return None;
    }

    let mut primary_families = [
        (MediaType::Audio, audio.len()),
        (MediaType::Video, videos.len()),
        (MediaType::Pdf, documents.len()),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .collect::<Vec<_>>();
    primary_families.sort_by_key(|family| Reverse(family.1));
    if primary_families
        .get(1)
        .is_some_and(|second| second.1 == primary_families[0].1)
    {
        return Some(mixed_media_classification());
    }

    match primary_families.first().map(|family| family.0) {
        Some(MediaType::Audio) => Some(media_collection_classification(
            PackageContentKind::AudioCollection,
            LaunchActionKind::PlayAudio,
            preferred_audio_entry(&audio),
            InferenceConfidence::High,
            "dominant_audio_set",
        )),
        Some(MediaType::Video) => Some(media_collection_classification(
            PackageContentKind::VideoCollection,
            LaunchActionKind::PlayVideo,
            videos.first().cloned(),
            if videos.len() == 1 {
                InferenceConfidence::High
            } else {
                InferenceConfidence::Medium
            },
            if videos.len() == 1 {
                "single_video"
            } else {
                "video_file"
            },
        )),
        Some(MediaType::Pdf) if images_outweigh_pdfs(images.len(), image_bytes, document_bytes) => {
            Some(image_collection_classification(
                &images,
                "images_outweigh_pdf",
            ))
        }
        Some(MediaType::Pdf) => Some(media_collection_classification(
            PackageContentKind::MixedMedia,
            LaunchActionKind::OpenDocument,
            documents.first().cloned(),
            if documents.len() == 1 {
                InferenceConfidence::High
            } else {
                InferenceConfidence::Medium
            },
            if documents.len() == 1 {
                "single_pdf"
            } else {
                "pdf_document"
            },
        )),
        Some(_) => None,
        None if !images.is_empty() => Some(image_collection_classification(
            &images,
            "dominant_image_set",
        )),
        None => None,
    }
}

fn media_collection_classification(
    content_kind: PackageContentKind,
    action: LaunchActionKind,
    preferred_path: Option<RelativePath>,
    confidence: InferenceConfidence,
    reason: &str,
) -> PackageClassification {
    let reason_codes = vec![reason.to_owned()];
    let launch_candidates = preferred_path
        .as_ref()
        .map(|relative_path| PackageLaunchCandidate {
            action,
            relative_path: relative_path.clone(),
            supported_platforms: PORTABLE_PLATFORMS.to_vec(),
            confidence,
            reason_codes: reason_codes.clone(),
            expected_sha256: None,
        })
        .into_iter()
        .collect();
    PackageClassification {
        content_kind,
        engine: None,
        platform: InstallationPlatform::Unknown,
        confidence,
        reason_codes,
        content_root: preferred_path.as_ref().and_then(relative_parent),
        launch_candidates,
    }
}

/// An image set opens at its first image and covers every folder holding
/// images, so chapters and variant folders all stay in the session.
fn image_collection_classification(images: &[RelativePath], reason: &str) -> PackageClassification {
    let mut classification = media_collection_classification(
        PackageContentKind::ImageCollection,
        LaunchActionKind::ReadImages,
        images.first().cloned(),
        if images.len() > 1 {
            InferenceConfidence::High
        } else {
            InferenceConfidence::Medium
        },
        reason,
    );
    classification.content_root = common_parent(images);
    classification
}

fn common_parent(paths: &[RelativePath]) -> Option<RelativePath> {
    let mut common: Option<Vec<&str>> = None;
    for path in paths {
        let mut folders = path.as_str().split('/').collect::<Vec<_>>();
        folders.pop();
        common = Some(match common {
            None => folders,
            Some(current) => current
                .into_iter()
                .zip(folders)
                .take_while(|(left, right)| left == right)
                .map(|(folder, _)| folder)
                .collect(),
        });
    }
    common
        .filter(|folders| !folders.is_empty())
        .and_then(|folders| RelativePath::parse(folders.join("/")).ok())
}

fn mixed_media_classification() -> PackageClassification {
    PackageClassification {
        content_kind: PackageContentKind::MixedMedia,
        engine: None,
        platform: InstallationPlatform::Unknown,
        confidence: InferenceConfidence::Low,
        reason_codes: vec!["no_safe_launch_candidate".to_owned()],
        content_root: None,
        launch_candidates: Vec::new(),
    }
}

fn preferred_audio_entry(paths: &[RelativePath]) -> Option<RelativePath> {
    let mut groups = BTreeMap::<String, Vec<&RelativePath>>::new();
    for path in paths {
        groups
            .entry(parent_path(path.as_str()).unwrap_or_default())
            .or_default()
            .push(path);
    }
    groups
        .into_iter()
        .min_by_key(|(parent, entries)| {
            let format_rank = entries
                .iter()
                .map(|path| audio_format_rank(path))
                .min()
                .unwrap_or(0);
            (Reverse(entries.len()), format_rank, parent.clone())
        })
        .and_then(|(_, entries)| entries.first().map(|path| (*path).clone()))
}

fn audio_format_rank(path: &RelativePath) -> u8 {
    match Path::new(path.as_str())
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mp3") => 0,
        Some("m4a" | "aac") => 1,
        Some("ogg" | "opus") => 2,
        Some("flac") => 3,
        Some("wav" | "wave") => 4,
        _ => 5,
    }
}

pub(crate) fn relative_parent(path: &RelativePath) -> Option<RelativePath> {
    parent_path(path.as_str()).and_then(|parent| {
        (!parent.is_empty())
            .then(|| RelativePath::parse(parent).ok())
            .flatten()
    })
}

fn catalog_sha256(catalog: Option<&CatalogPackageContext>, path: &RelativePath) -> Option<String> {
    catalog
        .and_then(|context| context.contents.as_ref())
        .and_then(|contents| {
            contents.entries.iter().find(|entry| {
                !entry.is_directory
                    && entry
                        .path
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(path.as_str())
            })
        })
        .map(|entry| entry.sha256.trim().to_ascii_lowercase())
        .filter(|sha256| !sha256.is_empty())
}

pub(crate) fn parent_path(path: &str) -> Option<String> {
    path.rsplit_once('/').map(|(parent, _)| parent.to_owned())
}

fn child_key(parent: Option<&str>, child: &str) -> String {
    parent
        .filter(|value| !value.is_empty())
        .map_or_else(|| child.to_owned(), |value| format!("{value}/{child}"))
        .to_lowercase()
}

/// The program an installer's own settings name: `name`, with `\` or `/`
/// between folders, below `folder`. It is taken only when exactly one of
/// `files` has that path, compared without regard to case, and it is a
/// Windows program with no helper's name.
pub(crate) fn named_program<'a>(
    name: &str,
    folder: Option<&str>,
    files: impl IntoIterator<Item = &'a RelativePath>,
    reason: &str,
) -> Option<PackageLaunchCandidate> {
    let named = name.trim().replace('\\', "/");
    if named.is_empty() {
        return None;
    }
    let wanted = match folder {
        Some(folder) => format!("{folder}/{named}"),
        None => named,
    }
    .to_lowercase();
    let mut matches = files
        .into_iter()
        .filter(|path| path.as_str().to_lowercase() == wanted);
    let path = matches.next()?;
    if matches.next().is_some() || !wanted.ends_with(".exe") || is_helper_program(&wanted) {
        return None;
    }
    Some(PackageLaunchCandidate {
        action: LaunchActionKind::LaunchExecutable,
        relative_path: path.clone(),
        supported_platforms: vec![InstallationPlatform::Windows],
        confidence: InferenceConfidence::High,
        reason_codes: vec![reason.to_owned()],
        expected_sha256: None,
    })
}

/// The Windows programs of a package, the one Play starts first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProgramRanking {
    pub programs: Vec<RankedPackageProgram>,
    /// Whether nothing but path order put the first program before the
    /// second. Each program in that tie carries `tied_with_other_programs`.
    pub top_tied: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RankedPackageProgram {
    pub relative_path: RelativePath,
    /// The layout points: 25 for a program, 100 more for `Game.exe`, 70 for
    /// `data/System.json` beside it, 30 for `package.json` beside it and 35
    /// when the catalog lists it inside this exact archive. It is one step
    /// of the ranking, not the whole of it.
    pub score: i32,
    pub confidence: InferenceConfidence,
    pub reason_codes: Vec<String>,
}

/// Ranks the Windows programs among a package's files as the program Play
/// starts (ADR 0016). `files` are the package's file paths as the archive
/// holds them, or as they lie below the install folder; folders are read
/// from the paths. `catalog_paths` are the lowercase, `/`-separated paths
/// the catalog lists inside this exact archive, or `None` when the archive
/// is not the catalog's. Helper, setup, uninstaller and updater programs
/// and macOS resource forks are left out. The ranking is the same for the
/// same files in any order.
pub fn rank_package_programs<'a>(
    files: impl IntoIterator<Item = &'a RelativePath>,
    catalog_paths: Option<&BTreeSet<String>>,
) -> ProgramRanking {
    let paths = files
        .into_iter()
        .map(|path| (path.as_str().to_lowercase(), path))
        .collect::<BTreeMap<_, _>>();
    let programs = paths
        .keys()
        .filter(|key| key.ends_with(".exe") && !is_helper_program(key) && !is_resource_fork(key))
        .map(String::as_str)
        .collect::<Vec<_>>();
    let folders = folders_of(paths.keys().map(String::as_str));
    let top_folder = single_top_folder(paths.keys().map(String::as_str)).map(normalized);
    let engine_folders = detect_game_engine(paths.values().map(|path| path.as_str()))
        .map(|detection| engine_folders(detection.root.as_ref()))
        .unwrap_or_default();

    let mut ranked = Vec::new();
    for key in &programs {
        let path = paths[*key];
        let parent = parent_path(path.as_str());
        let file_name = key.rsplit('/').next().unwrap_or(key);
        let mut score = 25;
        let mut reasons = vec!["windows_executable"];
        if file_name == "game.exe" {
            score += 100;
            reasons.push("conventional_game_executable");
        }
        if paths.contains_key(&child_key(parent.as_deref(), "data/system.json")) {
            score += 70;
            reasons.push("rpg_maker_system_manifest");
        }
        if paths.contains_key(&child_key(parent.as_deref(), "package.json")) {
            score += 30;
            reasons.push("nwjs_package_manifest");
        }
        if catalog_paths.is_some_and(|listed| listed.contains(*key)) {
            score += 35;
            reasons.push("catalog_internal_manifest_match");
        }
        let helper_like = is_helper_like(key);
        if helper_like {
            reasons.push("helper_like_name");
        }
        let starter = seller_starter(key, &paths, &programs);
        reasons.extend(starter);
        let engine_starter = engine_starter(key, &folders);
        reasons.extend(engine_starter);
        let in_engine_root = engine_folders.contains(&parent_path(key).unwrap_or_default());
        if in_engine_root {
            reasons.push("game_engine_root");
        }
        let named = top_folder
            .as_deref()
            .is_some_and(|top| named_like(&normalized(stem(key)), top));
        if named {
            reasons.push("named_like_top_folder");
        }
        let confidence = if helper_like {
            InferenceConfidence::Low
        } else if starter.is_some() {
            InferenceConfidence::High
        } else if engine_starter.is_some() || in_engine_root || named {
            confidence_for_score(score).max(InferenceConfidence::Medium)
        } else {
            confidence_for_score(score)
        };
        ranked.push(RankedProgram {
            rank: ProgramRank {
                signals: ProgramSignals {
                    not_helper_like: !helper_like,
                    not_seller_starter: starter.is_none(),
                    score,
                    engine_starter: engine_starter.is_some(),
                    in_engine_root,
                    named_like_top_folder: named,
                },
                shallowness: Reverse(key.matches('/').count()),
            },
            path,
            reasons,
            confidence,
        });
    }
    ranked.sort_by(|left, right| {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| left.path.cmp(right.path))
    });
    for later_starter in ranked
        .iter_mut()
        .skip(1)
        .filter(|program| !program.rank.signals.not_seller_starter)
    {
        later_starter.confidence = InferenceConfidence::Low;
    }
    let top_tied = mark_close_calls(&mut ranked);
    ProgramRanking {
        programs: ranked
            .into_iter()
            .map(|program| RankedPackageProgram {
                relative_path: program.path.clone(),
                score: program.rank.signals.score,
                confidence: program.confidence,
                reason_codes: program.reasons.into_iter().map(str::to_owned).collect(),
            })
            .collect(),
        top_tied,
    }
}

/// What sets one program of a package before another as the one Play
/// starts, compared field by field in this order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ProgramRank {
    signals: ProgramSignals,
    shallowness: Reverse<usize>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ProgramSignals {
    not_helper_like: bool,
    not_seller_starter: bool,
    score: i32,
    engine_starter: bool,
    in_engine_root: bool,
    named_like_top_folder: bool,
}

struct RankedProgram<'a> {
    rank: ProgramRank,
    path: &'a RelativePath,
    reasons: Vec<&'static str>,
    confidence: InferenceConfidence,
}

/// Lowers the confidence of the programs the ranking could not tell apart
/// from the first: an exact tie, settled by path order, or a pick that only
/// lies nearer the top. Returns whether the first is in an exact tie.
fn mark_close_calls(ranked: &mut [RankedProgram<'_>]) -> bool {
    let Some(first) = ranked.first().map(|program| program.rank) else {
        return false;
    };
    let tied = ranked
        .iter()
        .take_while(|program| program.rank == first)
        .count();
    if tied > 1 {
        for program in &mut ranked[..tied] {
            program.reasons.push("tied_with_other_programs");
            program.confidence = InferenceConfidence::Low;
        }
        return true;
    }
    let close = ranked
        .iter()
        .take_while(|program| program.rank.signals == first.signals)
        .count();
    if close > 1 {
        ranked[0].reasons.push("nearest_the_top");
        for program in &mut ranked[..close] {
            program.confidence = InferenceConfidence::Low;
        }
    }
    false
}

/// A macOS resource fork (`._Game.exe`, or anything under `__MACOSX`),
/// which carries a program's name but is not a program.
fn is_resource_fork(key: &str) -> bool {
    let file_name = key.rsplit('/').next().unwrap_or(key);
    file_name.starts_with("._") || key.starts_with("__macosx/") || key.contains("/__macosx/")
}

/// A name that tools, runtimes and installers shipped beside a game carry.
/// Such a program is only started when the package offers nothing else.
fn is_helper_like(key: &str) -> bool {
    const WORDS: [&str; 21] = [
        "crashhandler",
        "crashreport",
        "createdump",
        "setting",
        "設定",
        "install",
        "instmsi",
        "redist",
        "dotnetfx",
        "oalinst",
        "tool",
        "ツール",
        "dxcheck",
        "getpin",
        "docopen",
        "patch",
        "パッチ",
        "set_up",
        "manual",
        "説明書",
        "regclean",
    ];
    const NAMES: [&str; 12] = [
        "inst",
        "instsub",
        "autorun",
        "elevate",
        "zsync",
        "zsyncmake",
        "python",
        "pythonw",
        "nwjc",
        "nwsnapshot",
        "chromedriver",
        "readme",
    ];
    let stem = folded(stem(key));
    NAMES.contains(&stem.as_str())
        || WORDS.iter().any(|word| stem.contains(word))
        || stem.ends_with("conf")
        || stem.ends_with("cfg")
}

/// The seller's own starter: a `startup.exe` with the seller's
/// `startup_readme.txt` beside it or one folder up, or beside the game
/// program with no installer in that folder. It comes after the game's own
/// programs and before those with a tool's name: the way in when the game's
/// own program does not start.
fn seller_starter(
    key: &str,
    paths: &BTreeMap<String, &RelativePath>,
    programs: &[&str],
) -> Option<&'static str> {
    if key.rsplit('/').next() != Some("startup.exe") {
        return None;
    }
    let folder = parent_path(key).unwrap_or_default();
    let above = (!folder.is_empty()).then(|| parent_path(&folder).unwrap_or_default());
    let readme = paths.keys().any(|other| {
        let Some(name) = other
            .rsplit('/')
            .next()
            .and_then(|name| name.strip_suffix(".txt"))
        else {
            return false;
        };
        let place = parent_path(other).unwrap_or_default();
        let name = normalized(name);
        (place == folder || above.as_ref() == Some(&place))
            && name.contains("startup")
            && name.contains("readme")
    });
    if readme {
        return Some("seller_starter_readme");
    }
    let beside_program = programs.iter().any(|other| {
        *other != key && parent_path(other).unwrap_or_default() == folder && !is_helper_like(other)
    });
    let installer = paths.keys().any(|other| {
        let name = other.rsplit('/').next().unwrap_or(other);
        name.ends_with(".exe")
            && parent_path(other).unwrap_or_default() == folder
            && (name.contains("setup") || name.contains("install"))
    });
    (beside_program && !installer).then_some("seller_starter_beside_game")
}

/// A program an engine builds to start its game: Unity's, with its
/// `<name>_Data` folder beside it, or Unreal's, with `<name>/Binaries`.
fn engine_starter(key: &str, folders: &BTreeSet<&str>) -> Option<&'static str> {
    let beside = match parent_path(key) {
        Some(parent) => format!("{parent}/{}", stem(key)),
        None => stem(key).to_owned(),
    };
    if folders.contains(format!("{beside}_data").as_str()) {
        Some("unity_data_folder")
    } else if folders.contains(format!("{beside}/binaries").as_str()) {
        Some("unreal_bootstrap")
    } else {
        None
    }
}

/// The folders whose programs start the game the engine was found in: its
/// root, and for an MV game the folder that holds its `www`.
fn engine_folders(root: Option<&RelativePath>) -> BTreeSet<String> {
    let root = root.map_or_else(String::new, |root| root.as_str().to_lowercase());
    let mut folders = BTreeSet::new();
    if root == "www" || root.ends_with("/www") {
        folders.insert(parent_path(&root).unwrap_or_default());
    }
    folders.insert(root);
    folders
}

fn folders_of<'a>(keys: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut folders = BTreeSet::new();
    for key in keys {
        let mut rest = key;
        while let Some((parent, _)) = rest.rsplit_once('/') {
            if !folders.insert(parent) {
                break;
            }
            rest = parent;
        }
    }
    folders
}

/// The one folder every file below the top lies in, if there is one.
fn single_top_folder<'a>(keys: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut tops = keys.filter_map(|key| key.split_once('/').map(|(top, _)| top));
    let first = tops.next()?;
    tops.all(|top| top == first).then_some(first)
}

/// A program named as its folder is, or as the folder's name begins.
fn named_like(stem: &str, folder: &str) -> bool {
    !stem.is_empty() && (stem == folder || (stem.chars().count() >= 4 && folder.starts_with(stem)))
}

fn stem(key: &str) -> &str {
    let file_name = key.rsplit('/').next().unwrap_or(key);
    file_name.strip_suffix(".exe").unwrap_or(file_name)
}

/// Lowercase, with full-width letters, digits and signs read as ASCII.
fn folded(text: &str) -> String {
    text.chars()
        .map(|letter| match letter {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(letter as u32 - 0xfee0).unwrap_or(letter),
            '\u{3000}' => ' ',
            _ => letter,
        })
        .collect::<String>()
        .to_lowercase()
}

/// The letters and digits of a name, folded, so that spaces, brackets and
/// marks do not keep a program from matching its folder.
fn normalized(text: &str) -> String {
    folded(text)
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .collect()
}

fn confidence_for_score(score: i32) -> InferenceConfidence {
    if score >= 120 {
        InferenceConfidence::High
    } else if score >= 60 {
        InferenceConfidence::Medium
    } else {
        InferenceConfidence::Low
    }
}

#[cfg(test)]
mod tests {
    use dla_domain::{
        installation::RelativePath,
        package::{ArchiveFormat, PackageManifestEntry},
        scanner::ScanEntryId,
    };

    use super::*;

    fn entry(index: u64, path: &str, size: u64) -> PackageManifestEntry {
        PackageManifestEntry {
            entry_index: index,
            relative_path: Some(RelativePath::parse(path).expect("fixture path")),
            raw_name: path.to_owned(),
            is_directory: false,
            is_symlink: false,
            encrypted: false,
            compressed_size: size,
            uncompressed_size: size,
            crc32: 0,
        }
    }

    #[test]
    fn selects_the_game_executable_and_ignores_packaged_helpers() {
        let manifest = PackageManifest {
            format: ArchiveFormat::Zip,
            entries: vec![
                entry(0, "Work/Game.exe", 20),
                entry(1, "Work/notification_helper.exe", 10),
                entry(2, "Work/data/System.json", 5),
                entry(3, "Work/package.json", 5),
                entry(4, "Work/audio/bgm.ogg_", 100),
                entry(5, "Work/js/rmmz_core.js", 10),
            ],
            file_count: 6,
            directory_count: 0,
            total_compressed_bytes: 150,
            total_uncompressed_bytes: 150,
            common_root: Some(RelativePath::parse("Work").expect("root")),
            safety: PackageSafety::Safe,
            issues: Vec::new(),
        };
        let source = SourceArtifact {
            scan_entry_id: ScanEntryId("entry-1".to_owned()),
            kind: dla_domain::package::SourceArtifactKind::Archive,
            relative_path: RelativePath::parse("RJ000001.zip").expect("source path"),
            size_bytes: Some(140),
            sha256: None,
        };

        let inspection =
            classify_package(source, manifest, None, "2026-08-08T00:00:00Z".to_owned());

        assert_eq!(
            inspection.classification.content_kind,
            PackageContentKind::WindowsGame
        );
        assert_eq!(
            inspection.classification.engine.as_deref(),
            Some("RPG Maker MZ")
        );
        assert_eq!(
            inspection
                .install_plan
                .preferred_action
                .as_ref()
                .map(|candidate| candidate.relative_path.as_str()),
            Some("Work/Game.exe")
        );
        assert_eq!(
            inspection
                .install_plan
                .content_root
                .as_ref()
                .map(RelativePath::as_str),
            Some("Work")
        );
        assert_eq!(inspection.classification.launch_candidates.len(), 1);
    }

    #[test]
    fn a_lone_file_at_the_top_is_not_its_own_content_root() {
        for (program, started) in [
            ("Setup.exe", false),
            ("VIPER.exe", true),
            ("data.bin", false),
            ("readme.txt", false),
            ("inner.zip", false),
        ] {
            let manifest = PackageManifest {
                format: ArchiveFormat::Zip,
                entries: vec![entry(0, program, 40)],
                file_count: 1,
                directory_count: 0,
                total_compressed_bytes: 40,
                total_uncompressed_bytes: 40,
                common_root: Some(RelativePath::parse(program).expect("root")),
                safety: PackageSafety::Safe,
                issues: Vec::new(),
            };
            let source = SourceArtifact {
                scan_entry_id: ScanEntryId("entry-1".to_owned()),
                kind: dla_domain::package::SourceArtifactKind::Archive,
                relative_path: RelativePath::parse("VJ000001.zip").expect("source path"),
                size_bytes: Some(40),
                sha256: None,
            };

            let inspection =
                classify_package(source, manifest, None, "2026-12-06T00:00:00Z".to_owned());

            assert_eq!(inspection.install_plan.content_root, None, "{program}");
            assert_eq!(
                inspection.install_plan.preferred_action.is_some(),
                started,
                "{program}"
            );
        }
    }

    fn rank(files: &[&str]) -> ProgramRanking {
        let files = files
            .iter()
            .map(|path| RelativePath::parse(*path).expect("fixture path"))
            .collect::<Vec<_>>();
        rank_package_programs(&files, None)
    }

    fn order(ranking: &ProgramRanking) -> Vec<&str> {
        ranking
            .programs
            .iter()
            .map(|program| program.relative_path.as_str())
            .collect()
    }

    fn first(ranking: &ProgramRanking) -> &RankedPackageProgram {
        ranking.programs.first().expect("a program")
    }

    fn has(program: &RankedPackageProgram, reason: &str) -> bool {
        program.reason_codes.iter().any(|code| code == reason)
    }

    #[test]
    fn the_sellers_starter_comes_after_the_game_and_before_the_tools() {
        let ranking = rank(&[
            "Work DL/Setup.exe",
            "Work DL/startup_readme.txt",
            "Work DL/hero/GetPIN.exe",
            "Work DL/hero/SysCfg.exe",
            "Work DL/hero/readme.txt",
            "Work DL/hero/Hero.exe",
            "Work DL/hero/hero.dat",
            "Work DL/hero/startup.exe",
        ]);

        assert_eq!(
            order(&ranking),
            [
                "Work DL/hero/Hero.exe",
                "Work DL/hero/startup.exe",
                "Work DL/hero/GetPIN.exe",
                "Work DL/hero/SysCfg.exe",
            ]
        );
        let game = first(&ranking);
        assert_eq!(game.reason_codes, ["windows_executable"]);
        assert!(!ranking.top_tied);
        let starter = &ranking.programs[1];
        assert!(has(starter, "seller_starter_readme"));
        assert_eq!(starter.confidence, InferenceConfidence::Low);
        for tool in &ranking.programs[2..] {
            assert!(has(tool, "helper_like_name"));
            assert_eq!(tool.confidence, InferenceConfidence::Low);
        }
    }

    #[test]
    fn an_rpg_maker_game_comes_before_the_sellers_starter_beside_it() {
        for system in ["Work/data/System.json", "Work/www/data/System.json"] {
            for (readme, reason) in [
                (Some("Work/startup_readme.txt"), "seller_starter_readme"),
                (None, "seller_starter_beside_game"),
            ] {
                let mut files = vec!["Work/Game.exe", system, "Work/startup.exe"];
                files.extend(readme);

                let ranking = rank(&files);

                assert_eq!(order(&ranking), ["Work/Game.exe", "Work/startup.exe"]);
                let game = first(&ranking);
                assert_eq!(game.confidence, InferenceConfidence::High, "{files:?}");
                assert!(!has(game, "nearest_the_top"), "{files:?}");
                assert!(!ranking.top_tied, "{files:?}");
                let starter = &ranking.programs[1];
                assert!(has(starter, reason), "{files:?}");
                assert_eq!(starter.confidence, InferenceConfidence::Low, "{files:?}");
            }
        }
    }

    #[test]
    fn the_sellers_starter_comes_first_when_the_rest_are_tools() {
        let ranking = rank(&[
            "Work/GetPIN.exe",
            "Work/SysCfg.exe",
            "Work/startup.exe",
            "Work/startup_readme.txt",
        ]);

        assert_eq!(
            order(&ranking),
            ["Work/startup.exe", "Work/GetPIN.exe", "Work/SysCfg.exe"]
        );
        let starter = first(&ranking);
        assert!(has(starter, "seller_starter_readme"));
        assert_eq!(starter.confidence, InferenceConfidence::High);
        assert!(!ranking.top_tied);
    }

    #[test]
    fn a_startup_program_beside_an_installer_is_not_the_sellers_starter() {
        let ranking = rank(&[
            "Disc/startup.exe",
            "Disc/setup.exe",
            "Disc/Sample/Sample.exe",
            "Disc/Sample/Sample_Data/globalgamemanagers",
        ]);

        assert_eq!(
            order(&ranking),
            ["Disc/Sample/Sample.exe", "Disc/startup.exe"]
        );
        assert!(has(first(&ranking), "unity_data_folder"));
        assert_eq!(first(&ranking).confidence, InferenceConfidence::Medium);
        assert!(
            !ranking.programs[1]
                .reason_codes
                .iter()
                .any(|code| code.starts_with("seller_starter"))
        );
    }

    #[test]
    fn programs_named_as_tools_and_runtimes_come_after_the_game() {
        for helper in [
            "UnityCrashHandler64.exe",
            "エンジン設定.exe",
            "ファイル破損チェックツール.exe",
            "instmsia.exe",
            "ＳｙｓＣｆｇ.exe",
            "vc_redist.x64.exe",
            "DocOpen.exe",
            "SupportTools.exe",
            "krkrconf.exe",
            "nwjc.exe",
        ] {
            let helper_path = format!("Work/{helper}");
            let ranking = rank(&["Work/Play.exe", helper_path.as_str()]);

            assert_eq!(order(&ranking), ["Work/Play.exe", helper_path.as_str()]);
            assert!(!ranking.top_tied, "{helper}");
            assert!(has(&ranking.programs[1], "helper_like_name"), "{helper}");
        }
    }

    #[test]
    fn a_lone_program_with_a_tools_name_is_still_started_with_low_confidence() {
        let ranking = rank(&["Work/Install.exe", "Work/data.pak"]);

        assert_eq!(order(&ranking), ["Work/Install.exe"]);
        assert_eq!(first(&ranking).confidence, InferenceConfidence::Low);

        let ranking = rank(&["Work/Launcher.exe", "Work/bin/engine.exe"]);
        assert_eq!(
            order(&ranking),
            ["Work/Launcher.exe", "Work/bin/engine.exe"]
        );
        assert!(!has(first(&ranking), "helper_like_name"));
        assert!(has(first(&ranking), "nearest_the_top"));
        assert_eq!(first(&ranking).confidence, InferenceConfidence::Low);
        assert_eq!(ranking.programs[1].confidence, InferenceConfidence::Low);
    }

    #[test]
    fn the_engines_folder_and_the_works_folder_name_settle_a_tie() {
        let ranking = rank(&["Viewer.exe", "Work/Sample.exe", "Work/data.xp3"]);
        assert_eq!(order(&ranking), ["Work/Sample.exe", "Viewer.exe"]);
        assert!(has(first(&ranking), "game_engine_root"));
        assert_eq!(first(&ranking).confidence, InferenceConfidence::Medium);

        let ranking = rank(&[
            "Sample Title v1.2/Checker.exe",
            "Sample Title v1.2/sample title.exe",
        ]);
        assert_eq!(
            order(&ranking),
            [
                "Sample Title v1.2/sample title.exe",
                "Sample Title v1.2/Checker.exe"
            ]
        );
        assert!(has(first(&ranking), "named_like_top_folder"));

        let ranking = rank(&[
            "Game/Sample.exe",
            "Game/Sample/Binaries/Win64/Sample-Shipping.exe",
        ]);
        assert_eq!(first(&ranking).relative_path.as_str(), "Game/Sample.exe");
        assert!(has(first(&ranking), "unreal_bootstrap"));
    }

    #[test]
    fn programs_the_ranking_cannot_tell_apart_stay_low_in_path_order() {
        let files = [
            "Work/Sample_x64.exe",
            "Work/Sample_arm64.exe",
            "Work/readme.txt",
        ];
        let ranking = rank(&files);
        let mut reversed = files;
        reversed.reverse();

        assert_eq!(rank(&reversed), ranking);
        assert!(ranking.top_tied);
        assert_eq!(
            order(&ranking),
            ["Work/Sample_arm64.exe", "Work/Sample_x64.exe"]
        );
        for program in &ranking.programs {
            assert_eq!(program.confidence, InferenceConfidence::Low);
            assert!(has(program, "tied_with_other_programs"));
        }
    }

    #[test]
    fn a_macos_resource_fork_is_not_a_program() {
        let ranking = rank(&[
            "Work/._Sample.exe",
            "__MACOSX/Work/._Sample.exe",
            "Work/Sample.exe",
        ]);

        assert_eq!(order(&ranking), ["Work/Sample.exe"]);
    }

    #[test]
    fn a_package_with_install_information_still_starts_its_game_and_not_the_document_opener() {
        let ranking = rank(&[
            "SAMPLE/DocOpen.exe",
            "SAMPLE/SAMPLE.exe",
            "SAMPLE/data/SAMPLE.exe",
            "SAMPLE/Install.ifo",
            "SAMPLE/IHSetup.exe",
        ]);

        assert_eq!(
            order(&ranking),
            [
                "SAMPLE/SAMPLE.exe",
                "SAMPLE/data/SAMPLE.exe",
                "SAMPLE/DocOpen.exe"
            ]
        );
        assert!(has(first(&ranking), "nearest_the_top"));
    }

    #[test]
    fn the_catalog_listing_of_this_exact_archive_adds_its_points() {
        let files = [RelativePath::parse("Work/Sample.exe").expect("path")];
        let listed = BTreeSet::from(["work/sample.exe".to_owned()]);

        let ranking = rank_package_programs(&files, Some(&listed));

        assert_eq!(first(&ranking).score, 60);
        assert_eq!(first(&ranking).confidence, InferenceConfidence::Medium);
        assert!(has(first(&ranking), "catalog_internal_manifest_match"));
        assert_eq!(rank_package_programs(&files, None).programs[0].score, 25);
    }

    #[test]
    fn selects_the_compressed_album_inside_an_audio_package() {
        let manifest = PackageManifest {
            format: ArchiveFormat::Zip,
            entries: vec![
                entry(0, "mp3/sa02_01.mp3", 20),
                entry(1, "mp3/sa02_02.mp3", 20),
                entry(2, "wav/sa02_01.wav", 100),
                entry(3, "wav/sa02_02.wav", 100),
                entry(4, "omake/cover.jpg", 5),
            ],
            file_count: 5,
            directory_count: 0,
            total_compressed_bytes: 245,
            total_uncompressed_bytes: 245,
            common_root: None,
            safety: PackageSafety::Safe,
            issues: Vec::new(),
        };
        let source = SourceArtifact {
            scan_entry_id: ScanEntryId("entry-audio".to_owned()),
            kind: dla_domain::package::SourceArtifactKind::Archive,
            relative_path: RelativePath::parse("RJ01678999.zip").expect("source path"),
            size_bytes: Some(245),
            sha256: None,
        };

        let inspection =
            classify_package(source, manifest, None, "2026-08-13T00:00:00Z".to_owned());

        assert_eq!(
            inspection.classification.content_kind,
            PackageContentKind::AudioCollection
        );
        let preferred = inspection
            .install_plan
            .preferred_action
            .expect("audio action");
        assert_eq!(preferred.action, LaunchActionKind::PlayAudio);
        assert_eq!(preferred.relative_path.as_str(), "mp3/sa02_01.mp3");
        assert_eq!(
            inspection
                .install_plan
                .content_root
                .as_ref()
                .map(RelativePath::as_str),
            Some("mp3")
        );
    }

    #[test]
    fn leaves_equally_weighted_media_families_without_an_automatic_action() {
        let classification = classify_package_media_files(&[
            (RelativePath::parse("audio/track.mp3").expect("audio"), 10),
            (RelativePath::parse("video/scene.mp4").expect("video"), 10),
        ])
        .expect("media classification");

        assert_eq!(classification.content_kind, PackageContentKind::MixedMedia);
        assert!(classification.launch_candidates.is_empty());
    }

    fn file(path: &str, size: u64) -> (RelativePath, u64) {
        (RelativePath::parse(path).expect("fixture path"), size)
    }

    fn cg_set(folder: &str, count: usize, size: u64) -> Vec<(RelativePath, u64)> {
        (1..=count)
            .map(|index| file(&format!("{folder}/cg_{index:03}.png"), size))
            .collect()
    }

    #[test]
    fn opens_the_images_of_a_cg_set_that_ships_a_small_manual() {
        let mut files = cg_set("Work/main", 24, 3_000_000);
        files.extend(cg_set("Work/no-text", 24, 3_000_000));
        files.push(file("Work/manual.pdf", 2_000_000));

        let classification = classify_package_media_files(&files).expect("classification");

        assert_eq!(
            classification.content_kind,
            PackageContentKind::ImageCollection
        );
        let action = &classification.launch_candidates[0];
        assert_eq!(action.action, LaunchActionKind::ReadImages);
        assert_eq!(action.relative_path.as_str(), "Work/main/cg_001.png");
        assert_eq!(action.reason_codes, vec!["images_outweigh_pdf"]);
        assert_eq!(
            classification
                .content_root
                .as_ref()
                .map(RelativePath::as_str),
            Some("Work")
        );
    }

    #[test]
    fn keeps_a_comic_pdf_that_also_ships_its_pages_as_images() {
        let mut files = cg_set("C107", 26, 3_347_372);
        files.push(file("C107/book.pdf", 73_636_176));

        let classification = classify_package_media_files(&files).expect("classification");

        let action = &classification.launch_candidates[0];
        assert_eq!(action.action, LaunchActionKind::OpenDocument);
        assert_eq!(action.relative_path.as_str(), "C107/book.pdf");
    }

    #[test]
    fn keeps_a_comic_pdf_beside_a_few_bonus_pictures() {
        let mut files = cg_set("bonus", 4, 10_000_000);
        files.push(file("book.pdf", 1_000_000));

        let classification = classify_package_media_files(&files).expect("classification");

        assert_eq!(
            classification.launch_candidates[0].action,
            LaunchActionKind::OpenDocument
        );
    }

    #[test]
    fn an_image_set_covers_every_folder_that_holds_images() {
        let mut files = cg_set("Work/main", 3, 1);
        files.extend(cg_set("Work/variants/no-text", 30, 1));
        let classification = classify_package_media_files(&files).expect("classification");
        assert_eq!(
            classification
                .content_root
                .as_ref()
                .map(RelativePath::as_str),
            Some("Work")
        );
        assert_eq!(
            classification.launch_candidates[0].relative_path.as_str(),
            "Work/main/cg_001.png"
        );

        let mut files = cg_set("main", 3, 1);
        files.extend(cg_set("bonus", 3, 1));
        let classification = classify_package_media_files(&files).expect("classification");
        assert_eq!(classification.content_root, None);
    }
}
