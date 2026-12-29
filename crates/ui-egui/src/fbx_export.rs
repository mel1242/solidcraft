//! Exporting FBX: which program the file is for, and whether it is a custom FBX, one that program
//! reads all of (`fbx_preset` and `fbx_custom` of `file.export`).
//!
//! Where the host's Save dialog has a place for the two ([`crate::Services::pick_save_with`],
//! Windows), they are asked there, beside the name. Elsewhere a small dialog asks them first. Both
//! start as they were last chosen. A script, the control channel or MCP calls `file.export` with
//! its own parameters and never meets either.

use serde_json::{Value, json};
use solidcraft_engine::io::formats::FBX_PRESETS;
use solidcraft_ui_text::tr_label;

use crate::SolveApp;
use crate::dialogs::tool_body::ToolBody;
use crate::dialogs::{Dialog, Kind};
use crate::file_picker::SaveChoices;
use crate::tool_form::{Content, Field};

/// The form: what is asked of an FBX file, and the export it is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct FbxExport {
    /// The program, an index into [`FBX_PRESETS`].
    pub preset: usize,
    pub custom: bool,
    /// The file name offered.
    name: String,
    /// The export's other parameters.
    params: Value,
    /// Where the file goes, when that was asked before its type was known.
    path: Option<String>,
    /// A failure is said on the status line too ([`crate::file_load::export`]).
    status_error: bool,
}

/// Asks where to save `name`, as one of `extensions`, and exports there with `params`
/// (`file.export`'s, but the path); of an FBX file also what [`FbxExport`] holds.
pub(crate) fn export(app: &mut SolveApp, name: &str, extensions: &[&str], params: Value, status_error: bool) {
    let preset = FBX_PRESETS.iter().position(|(id, _)| *id == app.preferences.fbx_export_preset).unwrap_or(0);
    let mut form = FbxExport { preset, custom: app.preferences.fbx_export_custom, name: name.into(), params, path: None, status_error };
    if app.services.pick_save_with.is_some() {
        let choices = SaveChoices {
            list: tr_label("fbx_export.preset").to_string(),
            options: FBX_PRESETS.iter().map(|(_, label)| (*label).to_string()).collect(),
            chosen: form.preset,
            tick: tr_label("fbx_export.custom").to_string(),
            ticked: form.custom,
        };
        app.pick_save_with(name, extensions, &choices, move |app, saved| {
            if let Some(saved) = saved {
                (form.preset, form.custom) = (saved.chosen, saved.ticked);
                write(app, form, &saved.path);
            }
        });
    } else if extensions == ["fbx"] {
        ask(app, form);
    } else {
        app.pick_save(name, extensions, move |app, path| match path {
            Some(path) if is_fbx(&path) => ask(app, FbxExport { path: Some(path), ..form }),
            Some(path) => write(app, form, &path),
            None => {}
        });
    }
}

fn is_fbx(path: &str) -> bool {
    solidcraft_engine::io::formats::for_path(path).is_some_and(|format| format.id == "fbx")
}

/// Opens the dialog. An editor still open ends first, as Cancel ends it.
fn ask(app: &mut SolveApp, form: FbxExport) {
    if app.dialog.is_some() {
        crate::dialogs::cancel(app);
    }
    app.dialog = Some(Dialog::new(Kind::FbxExport(form), Vec::new()));
}

pub fn rows(host: &mut impl ToolBody, form: &mut FbxExport) {
    let programs: Vec<&str> = FBX_PRESETS.iter().map(|(_, label)| *label).collect();
    host.show([
        Field::choice("fbx_preset", tr_label("fbx_export.preset"), &mut form.preset, &programs).target("dialog:fbx:preset"),
        Field::toggle("fbx_custom", tr_label("fbx_export.custom"), &mut form.custom).target("dialog:fbx:custom"),
        Field::content("fbx_custom_help", Content::Note(tr_label("fbx_export.custom_help"))),
    ]);
}

/// OK in the dialog: asks where to save, unless that is known, and exports.
pub fn run(app: &mut SolveApp, form: &FbxExport) -> Result<(), String> {
    let form = form.clone();
    if let Some(path) = form.path.clone() {
        write(app, form, &path);
        return Ok(());
    }
    let name = form.name.clone();
    app.pick_save(&name, &["fbx"], move |app, path| {
        if let Some(path) = path {
            write(app, form, &path);
        }
    });
    Ok(())
}

fn write(app: &mut SolveApp, form: FbxExport, path: &str) {
    let mut params = form.params;
    params["path"] = json!(path);
    if let Some((preset, _)) = FBX_PRESETS.get(form.preset).filter(|_| is_fbx(path)) {
        params["fbx_preset"] = json!(preset);
        params["fbx_custom"] = json!(form.custom);
        (app.preferences.fbx_export_preset, app.preferences.fbx_export_custom) = ((*preset).to_string(), form.custom);
    }
    crate::toolbar::with_export_writer(app, path, &mut params);
    crate::file_load::export(app, path, params, form.status_error);
}

#[cfg(test)]
#[path = "fbx_export_tests.rs"]
mod tests;
