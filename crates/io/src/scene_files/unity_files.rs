//! A Unity package or project wherever its files are: in the package, in the project's folder or in
//! a `.zip` of it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use solidcraft_scene_files::unity::{Entry, GameObject, Model, Project, package_files};

use super::{Scene, SceneFormat};
use crate::{IoError, Result, limits, safe_zip, vfs};

/// Most files looked through in a project's folder.
const MAX_FILES: usize = 400_000;
/// A project's folder, by the folders in it.
const FOLDERS: [&str; 2] = ["Assets", "ProjectSettings"];

/// Whether `path` is the folder of a Unity project.
pub fn is_unity_project(path: &str) -> bool {
    FOLDERS.iter().all(|f| vfs::check(path).is_ok() && Path::new(path).join(f).is_dir())
}

/// Whether [`UnityFiles::open`] takes `path`, by its name or as a project's folder.
pub fn is_unity_path(path: &str) -> bool {
    matches!(SceneFormat::of(path), Some(SceneFormat::UnityPackage | SceneFormat::UnityAsset)) || is_unity_project(path)
}

/// The files of a Unity package or project.
pub struct UnityFiles {
    /// What it is called: the package, or the project's folder.
    pub name: String,
    /// The scene or prefab its path named.
    pub asset: Option<String>,
    /// The files' paths from the project's folder, with `/`.
    list: Vec<String>,
    held: Held,
}

enum Held {
    Folder(PathBuf),
    Read(HashMap<String, Vec<u8>>),
}

impl UnityFiles {
    /// The package, project (its folder or a `.zip`), or scene or prefab in a project at `path`.
    ///
    /// # Errors
    /// Why there is no such package or project there, in words for its user.
    pub fn open(path: &str) -> Result<Self> {
        if is_unity_project(path) {
            return Self::in_folder(Path::new(path));
        }
        let read = || limits::read(path, limits::Kind::Step).map_err(|e| IoError::Invalid(vfs::named(path, &e)));
        match SceneFormat::of(path) {
            Some(SceneFormat::UnityAsset) => Self::around(path),
            Some(format @ (SceneFormat::UnityPackage | SceneFormat::UnityProject)) => Self::packed(&read()?, format, path),
            _ => Err(IoError::Format(format!("{path} (it is no Unity package or project)"))),
        }
    }

    /// The package or the `.zip` of a project in `bytes`, by its `format`.
    pub(super) fn packed(bytes: &[u8], format: SceneFormat, path: &str) -> Result<Self> {
        let files = if format == SceneFormat::UnityPackage { package_files(bytes)? } else { unzipped(bytes)? };
        let mut list: Vec<String> = files.keys().cloned().collect();
        list.sort_unstable();
        Ok(Self { name: crate::mesh_stem(path), asset: None, list, held: Held::Read(files) })
    }

    /// The project the scene or prefab at `path` is in.
    pub(super) fn around(path: &str) -> Result<Self> {
        let full = Path::new(path);
        let root = full.ancestors().skip(1).find(|f| f.join("Assets").is_dir());
        let Some(root) = root else {
            return Err(IoError::Invalid(
                "a Unity scene or prefab only names the models it shows: open it where it is in its Unity project (the folder with Assets in it), or export it from Unity as a package".into(),
            ));
        };
        let inside = full.strip_prefix(root).map_err(|e| IoError::Invalid(e.to_string()))?;
        let asset = Some(inside.to_string_lossy().replace('\\', "/"));
        Ok(Self { asset, ..Self::in_folder(root)? })
    }

    fn in_folder(root: &Path) -> Result<Self> {
        let named = root.to_string_lossy();
        vfs::check(&named).map_err(|e| IoError::Invalid(vfs::named(&named, &e)))?;
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Self { name, asset: None, list: folder_files(root)?, held: Held::Folder(root.to_path_buf()) })
    }

    /// The assets with a shape, prefabs first, then models and meshes, then scenes.
    ///
    /// # Errors
    /// It holds no Unity assets.
    pub fn assets(&self) -> Result<Vec<Entry>> {
        self.with(|project| Ok(project.assets()))
    }

    /// The objects of a scene or prefab, each after the one it is below.
    ///
    /// # Errors
    /// There is no such asset, or it can't be read.
    pub fn objects(&self, asset: &str) -> Result<Vec<GameObject>> {
        self.with(|project| Ok(project.hierarchy(asset)?))
    }

    /// The asset `asset` names, or the one its path did; without either its prefabs, models and
    /// meshes that no other uses, else its scenes.
    ///
    /// # Errors
    /// Why there is nothing to read.
    pub fn read(&self, asset: Option<&str>) -> Result<Scene> {
        let mut scene = self.with(|project| Ok(project.read(asset.or(self.asset.as_deref()))?))?;
        if scene.name.trim().is_empty() {
            scene.name = self.name.clone();
        }
        Ok(scene)
    }

    /// Each of `models` as a scene of its own.
    ///
    /// # Errors
    /// Why one of them can't be read.
    pub fn read_models(&self, models: &[Model]) -> Result<Vec<Scene>> {
        self.with(|project| models.iter().map(|model| Ok(project.read_model(model)?)).collect())
    }

    fn with<T>(&self, act: impl FnOnce(&mut Project<'_>) -> Result<T>) -> Result<T> {
        let mut load = |name: &str| match &self.held {
            Held::Folder(root) => limits::read(&root.join(name).to_string_lossy(), limits::Kind::Step).map_err(|e| e.to_string()),
            Held::Read(files) => files.get(name).cloned().ok_or_else(|| format!("{name} is not there")),
        };
        act(&mut Project::open(&self.list, &mut load)?)
    }
}

/// The files of a project's own folders, by path from it with `/`: not the ones Unity makes from
/// them (`Library`, `Temp`), which are many.
fn folder_files(root: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut folders: Vec<PathBuf> = ["Assets", "Packages", "ProjectSettings"].iter().map(|f| root.join(f)).filter(|f| f.is_dir()).collect();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            // A link may lead anywhere, itself included.
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file()
                && let Ok(inside) = entry.path().strip_prefix(root)
            {
                files.push(inside.to_string_lossy().replace('\\', "/"));
            }
            if files.len() + folders.len() > MAX_FILES {
                return Err(IoError::Invalid(format!("the Unity project has more than {MAX_FILES} files")));
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn unzipped(bytes: &[u8]) -> Result<HashMap<String, Vec<u8>>> {
    let most = limits::Kind::Step.limit();
    let limits = safe_zip::Limits { max_entries: MAX_FILES, max_entry_bytes: most, max_total_bytes: most.saturating_mul(4) };
    let zip = safe_zip::read(bytes, limits).map_err(|e| IoError::Invalid(e.to_string()))?;
    // The project may be in a folder of the archive, whose own name may end as this one's.
    let above = |path: &str| {
        let mut folders = path.match_indices("Assets/").filter_map(|(at, _)| path.get(..at));
        folders.find(|above| above.is_empty() || above.ends_with('/')).map(str::to_string)
    };
    let Some(above) = zip.iter().find_map(|f| above(&f.path)) else {
        return Err(IoError::Invalid("this .zip holds no Unity project: it has no Assets folder".into()));
    };
    Ok(zip.into_iter().filter_map(|f| Some((f.path.strip_prefix(&above)?.to_string(), f.bytes))).collect())
}
