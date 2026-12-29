//! What there is to choose in a Unity project or package, and reading what was chosen: a prefab, a
//! model or mesh file, or one object of a scene.

use std::collections::{HashMap, HashSet};

use super::read::{Kind, Parts, Project, Thing, extension, kind, stem};
use super::yaml;
use crate::{Error, Result, Scene};

/// A model to read of a project: an asset, or one object of a scene or prefab with what is below
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// The asset's path in the project, or the end of one.
    pub asset: String,
    /// The object's place in the asset's [`Project::hierarchy`]; `None` for all of the asset.
    pub object: Option<usize>,
}

/// What an asset with a shape is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssetKind {
    Prefab,
    /// A file another 3D program wrote, such as FBX.
    Model,
    Mesh,
    Scene,
}

/// An asset that can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub kind: AssetKind,
    /// A prefab of the project shows it already.
    pub used: bool,
}

/// An object of a scene or prefab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameObject {
    pub name: String,
    /// The place of the object it is below; it comes before this one.
    pub parent: Option<usize>,
    pub mesh: bool,
    /// Whether it is on itself.
    pub active: bool,
}

impl Project<'_> {
    /// Reads one model of the project, named after its object or its asset. An object is where the
    /// scene has it, below the objects it is below, which show nothing of their own.
    ///
    /// # Errors
    /// There is no such asset or object, or it has no shape.
    pub fn read_model(&mut self, model: &Model) -> Result<Scene> {
        let guid = self.named(&model.asset)?;
        let parts = self.parts(&guid, 0)?;
        let Some(object) = model.object else { return self.scene((*parts).clone(), stem(&self.path(&guid))) };
        let name = parts.things.get(object).map(|t| t.name.clone());
        let name = name.ok_or_else(|| Error::Invalid(format!("\"{}\" has no object {object}", model.asset)))?;
        let mut above = HashSet::new();
        let mut at = parts.things.get(object).and_then(|t| t.parent);
        while let Some(parent) = at.filter(|p| above.insert(*p)) {
            at = parts.things.get(parent).and_then(|t| t.parent);
        }
        let mut kept = Parts::default();
        let mut places: HashMap<usize, usize> = HashMap::new();
        for (i, thing) in parts.things.iter().enumerate() {
            let below = i == object || thing.parent.is_some_and(|p| !above.contains(&p) && places.contains_key(&p));
            if !below && !above.contains(&i) {
                continue;
            }
            let mut thing = thing.clone();
            thing.parent = thing.parent.and_then(|p| places.get(&p)).copied();
            if i == object {
                // It was asked for, so it shows, whether or not it is on.
                thing.active = true;
            } else if !below {
                (thing.mesh, thing.active) = (None, true);
            }
            places.insert(i, kept.things.len());
            kept.things.push(thing);
        }
        self.scene(kept, name)
    }

    /// The assets with a shape, prefabs first, then models and meshes, then scenes.
    pub fn assets(&mut self) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        let paths: Vec<(String, String)> = self.paths.iter().map(|(guid, path)| (guid.clone(), path.clone())).collect();
        let used = self.used();
        for (guid, path) in paths {
            let kind = match kind(&path) {
                Kind::Scene => AssetKind::Scene,
                Kind::Prefab => AssetKind::Prefab,
                Kind::Model => AssetKind::Model,
                Kind::Other if self.is_mesh(&path) => AssetKind::Mesh,
                Kind::Other => continue,
            };
            out.push(Entry { used: used.contains(&guid), path, kind });
        }
        out.sort_by(|a, b| (a.kind, &a.path).cmp(&(b.kind, &b.path)));
        out
    }

    /// The objects of a scene or prefab, each after the one it is below.
    ///
    /// # Errors
    /// There is no such asset, or it can't be read.
    pub fn hierarchy(&mut self, asset: &str) -> Result<Vec<GameObject>> {
        let guid = self.named(asset)?;
        let parts = self.parts(&guid, 0)?;
        let object = |t: &Thing| GameObject { name: t.name.clone(), parent: t.parent, mesh: t.mesh.is_some(), active: t.active };
        Ok(parts.things.iter().map(object).collect())
    }

    /// Whether the file is a mesh asset: Unity gives many kinds of asset the same extension.
    pub(super) fn is_mesh(&mut self, path: &str) -> bool {
        match extension(path).as_str() {
            "mesh" => true,
            "asset" => (self.load)(path).is_ok_and(|bytes| {
                let start = String::from_utf8_lossy(bytes.get(..bytes.len().min(512)).unwrap_or_default());
                yaml::is_text(&bytes) && start.contains("--- !u!43 &")
            }),
            _ => false,
        }
    }
}
