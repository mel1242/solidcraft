//! Choosing the models to import from a Unity package or project.
//!
//! When a person opens, inserts or drops a Unity package, a scene or prefab, or a project's folder,
//! the file is listed off the window's thread (`file.unity_contents`) and a window shows what is in
//! it: the project's files, prefabs and meshes before scenes, and the objects of a scene or prefab.
//! The ones ticked come in each in a tab of its own, or together in one (`doc.open` or
//! `file.insert_unity` with `models`). A file that holds one mesh or model file alone has nothing
//! to choose and goes straight in.
//!
//! Only interactive entry points ask ([`crate::file_load::begin`]): a script, the control channel
//! or MCP names the models itself.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use solidcraft_ui_text::tr_label;

use crate::file_load::{Kind, Request};
use crate::import_options::{Picked, Prompt, answered, enqueue, open_requests};
use crate::{SolveApp, ui_kit};

/// Assets ticked to begin with, when a package has no more than this.
const TICKED: usize = 20;
/// Characters a level of the hierarchy is set in by.
const INDENT: &str = "    ";

/// An asset with a shape, or an object of one.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    /// What `models` calls it.
    asset: String,
    object: Option<usize>,
    label: String,
    kind: String,
    /// It has a shape itself or below it, so it can be ticked.
    shape: bool,
}

/// What `file.unity_contents` listed.
#[derive(Clone, Debug, Default, PartialEq)]
struct Contents {
    name: String,
    assets: Vec<Row>,
    /// The objects of the scenes and prefabs listed so far, by asset.
    objects: BTreeMap<String, Vec<Row>>,
}

type Listed = Result<Value, String>;

/// A Unity file whose models are being chosen.
pub struct Ask {
    path: String,
    /// Insert into the design (else open as new ones).
    insert: bool,
    /// The tab shown when it was asked: an insert lands in that design.
    tab: Option<u64>,
    /// The file's place in a pick of several files.
    pub(crate) picked: Option<Picked>,
    contents: Option<Contents>,
    /// The listing under way: of a scene or prefab, or of the file.
    reading: Option<(Option<String>, std::sync::mpsc::Receiver<Listed>)>,
    error: Option<String>,
    /// 0 the files, 1 the hierarchy.
    view: usize,
    /// The scene or prefab the hierarchy shows, an index into [`Self::holders`].
    holder: usize,
    /// The rows ticked, in the order they were.
    chosen: Vec<(String, Option<usize>)>,
    /// All in one tab, not each in its own.
    together: bool,
}

/// Asks which models of `path` to import when it is a Unity package or project. Returns whether
/// the file was held for the answer.
pub(crate) fn ask(app: &mut SolveApp, path: &str, insert: bool) -> bool {
    let Some(ask) = question(app, path, insert) else { return false };
    enqueue(app, Prompt::Unity(ask));
    true
}

/// The question [`ask`] asks, or `None` when `path` is no Unity file.
pub(crate) fn question(app: &mut SolveApp, path: &str, insert: bool) -> Option<Ask> {
    solidcraft_engine::io::scene_files::is_unity_path(path).then(|| Ask {
        path: path.into(),
        insert,
        tab: insert.then(|| app.docs.active_tab()),
        picked: None,
        contents: None,
        reading: None,
        error: None,
        view: 0,
        holder: 0,
        chosen: Vec::new(),
        together: insert,
    })
}

/// File › Open Unity Project…: asks for the project's folder, then for the models in it.
pub(crate) fn pick_project(app: &mut SolveApp) {
    app.pick_folder("", |app, folder| {
        let Some(folder) = folder else { return };
        if solidcraft_engine::io::scene_files::is_unity_project(&folder) {
            crate::file_load::begin(app, &folder, false);
        } else {
            app.set_localized_status(tr!("unity_import.no_project").to_string(), true);
        }
    });
}

impl Ask {
    /// Starts listing the file, or one scene or prefab of it, off the window's thread.
    fn read(&mut self, ctx: &egui::Context, asset: Option<String>) {
        let (send, receive) = std::sync::mpsc::channel();
        let mut params = json!({"path": self.path});
        if let Some(asset) = &asset {
            params["asset"] = json!(asset);
        }
        let ctx = ctx.clone();
        let list = move || {
            let listed = solidcraft_engine::Session::default().execute("file.unity_contents", &params);
            let _ = send.send(listed.map_err(|e| e.to_string()));
            ctx.request_repaint();
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new().name("unity contents".into()).spawn(list) {
            self.error = Some(e.to_string());
            return;
        }
        #[cfg(target_arch = "wasm32")]
        list();
        self.reading = Some((asset, receive));
    }

    /// Takes the listing that is done, if one is. Returns whether there is nothing to choose.
    fn take(&mut self) -> bool {
        let Some((asset, receive)) = &self.reading else { return false };
        let listed = match receive.try_recv() {
            Ok(listed) => listed,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(tr!("unity_import.unread").to_string()),
        };
        let asset = asset.clone();
        self.reading = None;
        match listed {
            Err(e) => self.error = Some(e),
            Ok(listed) => return self.listed(&listed, asset),
        }
        false
    }

    fn listed(&mut self, listed: &Value, asked: Option<String>) -> bool {
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let rows = |key: &str| listed.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let asset = listed.get("asset").and_then(Value::as_str).map(str::to_string);
        let first = self.contents.is_none();
        let contents = self.contents.get_or_insert_with(|| {
            let assets = rows("assets").into_iter().map(|a| {
                let (path, kind) = (text(&a, "path"), text(&a, "kind"));
                Row { asset: path.clone(), object: None, label: path, kind, shape: true }
            });
            Contents { name: text(listed, "name"), assets: assets.collect(), objects: BTreeMap::new() }
        });
        if let Some(asset) = asked.or_else(|| asset.clone()) {
            // The path may name the asset by its end; the list has the whole of it.
            let asset = contents.assets.iter().find(|a| a.asset.ends_with(&asset)).map_or(asset, |a| a.asset.clone());
            contents.objects.insert(asset.clone(), hierarchy(&asset, &rows("objects")));
        }
        if !first {
            return false;
        }
        match asset {
            // The scene or prefab that was opened: its objects, with the prefab itself ticked.
            Some(asset) => {
                if let Some(row) = contents.assets.iter().find(|a| a.asset.ends_with(&asset)) {
                    let (path, scene) = (row.asset.clone(), row.kind == "scene");
                    self.view = usize::from(scene);
                    self.holder = self.holders().iter().position(|h| *h == path).unwrap_or(0);
                    self.chosen = if scene { Vec::new() } else { vec![(path, None)] };
                }
                false
            }
            None => {
                let unused: Vec<String> = rows("assets")
                    .iter()
                    .filter(|a| a.get("used") != Some(&json!(true)) && text(a, "kind") != "scene")
                    .map(|a| text(a, "path"))
                    .collect();
                let package = !solidcraft_engine::io::scene_files::is_unity_project(&self.path);
                if package && unused.len() <= TICKED {
                    self.chosen = unused.into_iter().map(|path| (path, None)).collect();
                }
                // A prefab holds objects to choose from.
                self.chosen.len() == 1 && contents.assets.len() == 1 && !matches!(contents.assets.first(), Some(a) if a.kind == "prefab")
            }
        }
    }

    /// The scenes, then the prefabs: what has a hierarchy.
    fn holders(&self) -> Vec<String> {
        let of = |kind: &'static str| self.contents.iter().flat_map(|c| &c.assets).filter(move |a| a.kind == kind).map(|a| a.asset.clone());
        of("scene").chain(of("prefab")).collect()
    }

    /// The imports the answer starts.
    fn requests(&self) -> Vec<Request> {
        let models: Vec<Value> = self
            .chosen
            .iter()
            .map(|(asset, object)| match object {
                Some(object) => json!({"asset": asset, "object": object}),
                None => json!({"asset": asset}),
            })
            .collect();
        let request = |models: Vec<Value>, kind| {
            let mut request = Request::new(&self.path, kind);
            request.options.insert("models".into(), Value::Array(models));
            request
        };
        if self.insert && self.together {
            let mut insert = request(models, Kind::Insert);
            insert.tab = self.tab;
            return vec![insert];
        }
        if self.together {
            return vec![request(models, Kind::Open)];
        }
        models.into_iter().map(|model| request(vec![model], Kind::Open)).collect()
    }
}

/// The objects as rows, set in by their level. One with a shape below it can be ticked too.
fn hierarchy(asset: &str, objects: &[Value]) -> Vec<Row> {
    let parent = |object: &Value| object.get("parent").and_then(Value::as_u64).map(|p| p as usize);
    let mut shape: Vec<bool> = objects.iter().map(|o| o.get("mesh") == Some(&json!(true))).collect();
    let mut level = vec![0usize; objects.len()];
    // Each object comes after the one it is below.
    for (at, object) in objects.iter().enumerate() {
        if let Some(above) = parent(object).and_then(|p| level.get(p).copied()) {
            level[at] = above + 1;
        }
    }
    for (at, object) in objects.iter().enumerate().rev() {
        if let Some(above) = parent(object).filter(|p| *p < at && shape.get(at) == Some(&true)) {
            shape[above] = true;
        }
    }
    let mut below: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    for (at, object) in objects.iter().enumerate() {
        below.entry(parent(object).filter(|p| *p < at)).or_default().push(at);
    }
    // Each with what is below it after it, as Unity lists them.
    let mut rows = Vec::with_capacity(objects.len());
    let mut next: Vec<usize> = below.remove(&None).unwrap_or_default().into_iter().rev().collect();
    while let Some(at) = next.pop() {
        let name = objects.get(at).and_then(|o| o.get("name")).and_then(Value::as_str).unwrap_or_default();
        let indent = INDENT.repeat(level.get(at).copied().unwrap_or(0).min(12));
        let shape = shape.get(at).copied().unwrap_or(false);
        rows.push(Row { asset: asset.into(), object: Some(at), label: format!("{indent}{name}"), kind: "object".into(), shape });
        next.extend(below.remove(&Some(at)).unwrap_or_default().into_iter().rev());
    }
    rows
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "prefab" => tr!("unity_import.prefab"),
        "model" => tr!("unity_import.model"),
        "mesh" => tr!("unity_import.mesh"),
        "scene" => tr!("unity_import.scene"),
        _ => "",
    }
}

/// The rows, each with a tick in front.
fn list(ui: &mut egui::Ui, key: &str, rows: &[Row], chosen: &mut Vec<(String, Option<usize>)>) {
    let named = rows.iter().any(|row| !kind_label(&row.kind).is_empty());
    let mut columns = vec![ui_kit::Column::new(tr!("unity_import.name"), 1.0).flex()];
    if named {
        columns.push(ui_kit::Column::new(tr!("report.type"), 0.0).min_content_width(solidcraft_theme::Tokens::get().form_label_width));
    }
    ui_kit::report_list(ui, key, ui_kit::table_row_height() * 10.0, &columns, tr!("unity_import.nothing"), |ui, table| {
        for (at, row) in rows.iter().enumerate() {
            let id = (row.asset.clone(), row.object);
            let place = chosen.iter().position(|c| *c == id);
            table.row_visible(ui, &at.to_string(), place.is_some(), false, |cells| {
                cells.cell(|ui| {
                    let mut on = place.is_some();
                    let tick = ui.add_enabled_ui(row.shape, |ui| ui_kit::checkbox(ui, &row.label, &mut on)).inner;
                    crate::scenario::publish_handle(&format!("unity_import:{key}:{at}"), tick.rect.center());
                    if tick.changed() {
                        match place {
                            Some(place) => drop(chosen.remove(place)),
                            None => chosen.push(id),
                        }
                    }
                });
                if named {
                    cells.cell(|ui| ui_kit::text(ui, kind_label(&row.kind), ui_kit::Text::Cell));
                }
            });
        }
    });
}

/// The window, while a file waits for its models to be chosen. Enter imports, Esc cancels.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut ask) = app.unity_import.take() else { return };
    if ask.contents.is_none() && ask.reading.is_none() && ask.error.is_none() {
        ask.read(ctx, None);
    }
    if ask.take() {
        answer(app, &ask, ask.requests());
        return;
    }
    let holders = ask.holders();
    if ask.view == 1
        && ask.reading.is_none()
        && let Some(holder) = holders.get(ask.holder)
        && ask.contents.as_ref().is_some_and(|c| !c.objects.contains_key(holder))
        && ask.error.is_none()
    {
        ask.read(ctx, Some(holder.clone()));
    }
    let _language = solidcraft_ui_text::scope(&app.preferences.language);
    let ok = if ask.insert { tr!("ui.insert") } else { tr!("ui.open") };
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_unity_import"), "import", tr!("unity_import.title"))
        .actions(ok, tr!("ui.cancel"), None)
        .cards(2.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, !ask.chosen.is_empty(), |ui| body(ui, &mut ask, &holders));
    match action {
        ui_kit::Action::Ok => answer(app, &ask, ask.requests()),
        ui_kit::Action::None if !closed => app.unity_import = Some(ask),
        // Esc gives this question up only: Home, drawn after this, must not close on it too.
        _ => {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            answer(app, &ask, Vec::new());
        }
    }
}

fn body(ui: &mut egui::Ui, ask: &mut Ask, holders: &[String]) {
    let file = ask.contents.as_ref().map(|c| c.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| ask.path.clone());
    ui_kit::text(ui, &file, ui_kit::Text::Report("unity_import_file", false));
    if let Some(error) = &ask.error {
        ui_kit::text(ui, error, ui_kit::Text::Error("unity_import_error"));
        return;
    }
    let Some(contents) = &ask.contents else {
        ui_kit::text(ui, tr!("unity_import.reading"), ui_kit::Text::Hint("unity_import_reading"));
        return;
    };
    let views = [tr!("unity_import.project"), tr!("unity_import.hierarchy")];
    let targets = ["unity_import:project", "unity_import:hierarchy"];
    ui_kit::segmented(ui, &mut ask.view, &views, ui_kit::Segments { targets: &targets, ..Default::default() });
    if ask.view == 0 {
        list(ui, "files", &contents.assets, &mut ask.chosen);
    } else if holders.is_empty() {
        ui_kit::text(ui, tr!("unity_import.no_hierarchy"), ui_kit::Text::Hint("unity_import_no_hierarchy"));
    } else {
        let names: Vec<&str> = holders.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, tr!("unity_import.scene"), "unity_import:scene", &mut ask.holder, &names);
        match holders.get(ask.holder).and_then(|holder| contents.objects.get(holder)) {
            Some(rows) => list(ui, "objects", rows, &mut ask.chosen),
            None => drop(ui_kit::text(ui, tr!("unity_import.reading"), ui_kit::Text::Hint("unity_import_reading"))),
        }
    }
    let count = ask.chosen.len().to_string();
    ui_kit::text(ui, &tr!("unity_import.chosen", count = &count), ui_kit::Text::Hint("unity_import_chosen"));
    // With one model the two are the same, unless one of them is the design that is open.
    if ask.insert || ask.chosen.len() > 1 {
        let one = if ask.insert { tr_label("unity_import.this_design") } else { tr_label("unity_import.one_tab") };
        let mut open_in = usize::from(ask.together);
        ui_kit::choice_row(ui, tr!("unity_import.open_in"), "unity_import:open_in", &mut open_in, &[tr!("unity_import.each_tab"), one]);
        ask.together = open_in == 1;
    }
}

fn answer(app: &mut SolveApp, ask: &Ask, requests: Vec<Request>) {
    match &ask.picked {
        Some(picked) => answered(app, picked, vec![requests]),
        // Into the design that asked.
        None if ask.insert && ask.together => {
            for request in requests {
                if let Err(e) = crate::file_load::begin_request(app, request) {
                    app.set_localized_status(e, true);
                }
            }
        }
        None => open_requests(app, requests),
    }
}

#[cfg(test)]
#[path = "unity_import_tests.rs"]
mod tests;
