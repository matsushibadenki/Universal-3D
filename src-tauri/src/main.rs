#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod affine;
mod denoise;
mod document;
mod editor;
mod gizmo;
mod hdr;
mod ipr;
#[cfg(test)]
mod load_benchmark;
mod load_io;
mod load_task;
mod mesh;
mod modifier;
mod outliner;
mod persistence;
mod preferences;
mod render_bvh;
mod render_history;
mod render_reference;
mod render_scene;
mod renderer;
mod snap_budget;
mod snapping;
mod spatial;
mod surface_snap;
mod usd;
mod viewport;
mod workspace;
use document::{Document, DocumentPatch, Editor};
use editor::Command;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
use std::sync::Mutex;
use tauri::{Emitter, Manager};
struct State {
    quit_approved: AtomicBool,
    quitting: AtomicBool,
    editor: Mutex<Editor>,
    renderer: Mutex<Option<renderer::Renderer>>,
    workspace_write: Mutex<()>,
    viewport_visible: AtomicBool,
    usd_busy: AtomicBool,
    file_busy: AtomicBool,
    cpu_busy: AtomicBool,
    cpu_cancel: AtomicBool,
    recovery: Mutex<persistence::RecoveryService>,
    load_tasks: load_task::Tasks,
}
fn save_workspace(app: &tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<State>();
    let _write = state.workspace_write.lock().map_err(|e| e.to_string())?;
    let floating = state
        .editor
        .lock()
        .map_err(|e| e.to_string())?
        .floating
        .clone();
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("workspace.json");
    let mut layout = workspace::Workspace::load(&path);
    layout.floating = floating;
    for panel in &layout.floating {
        if let Some(window) = app.get_webview_window(&format!("panel-{panel}")) {
            let scale = window.scale_factor().map_err(|e| e.to_string())?;
            let position = window.outer_position().map_err(|e| e.to_string())?;
            let size = window.inner_size().map_err(|e| e.to_string())?;
            layout.geometry.insert(
                panel.clone(),
                workspace::PanelGeometry {
                    x: position.x as f64 / scale,
                    y: position.y as f64 / scale,
                    width: size.width as f64 / scale,
                    height: size.height as f64 / scale,
                },
            );
        }
    }
    layout.save(&path)
}
fn create_panel(app: &tauri::AppHandle, panel: &str) -> Result<(), String> {
    if !["scene", "inspector", "timeline"].contains(&panel) {
        return Err("Unknown panel".into());
    }
    let window = tauri::WebviewWindowBuilder::new(
        app,
        format!("panel-{panel}"),
        tauri::WebviewUrl::App(format!("index.html?panel={panel}").into()),
    )
    .title(format!("Universal 3D · {panel}"))
    .inner_size(380., 560.)
    .build()
    .map_err(|e| e.to_string())?;
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("workspace.json");
    if let Some(saved) = workspace::Workspace::load(&path).geometry.get(panel) {
        let monitors = window.available_monitors().map_err(|e| e.to_string())?;
        let monitor = monitors
            .iter()
            .find(|m| {
                let scale = m.scale_factor();
                let p = m.position();
                let size = m.size();
                saved.x >= p.x as f64 / scale
                    && saved.x < (p.x as f64 + size.width as f64) / scale
                    && saved.y >= p.y as f64 / scale
                    && saved.y < (p.y as f64 + size.height as f64) / scale
            })
            .or_else(|| monitors.first());
        if let Some(monitor) = monitor {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            let g = saved.fit([
                area.position.x as f64 / scale,
                area.position.y as f64 / scale,
                area.size.width as f64 / scale,
                area.size.height as f64 / scale,
            ]);
            window
                .set_size(tauri::LogicalSize::new(g.width, g.height))
                .map_err(|e| e.to_string())?;
            window
                .set_position(tauri::LogicalPosition::new(g.x, g.y))
                .map_err(|e| e.to_string())?;
        }
    }
    app.state::<State>()
        .editor
        .lock()
        .map_err(|e| e.to_string())?
        .floating
        .push(panel.into());
    Ok(())
}
fn request_quit(app: &tauri::AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<State>();
        if state.quitting.swap(true, Ordering::SeqCst) {
            return;
        }
        let result = quit_document(&handle, &state).await;
        state.quitting.store(false, Ordering::SeqCst);
        if let Err(error) = result {
            rfd::AsyncMessageDialog::new()
                .set_title("Universal 3D")
                .set_description(&error)
                .show()
                .await;
        }
    });
}
async fn quit_document(app: &tauri::AppHandle, state: &State) -> Result<(), String> {
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    let dirty = {
        let mut e = state.editor.lock().map_err(|e| e.to_string())?;
        e.finish_transform(true);
        e.dirty
    };
    broadcast(app, state)?;
    if dirty {
        let dialog = rfd::AsyncMessageDialog::new().set_title("Universal 3D")
            .set_description("Unsaved changes / 未保存の変更 / 未保存的更改\nDiscard and quit? / 破棄して終了しますか？ / 放弃并退出？")
            .set_buttons(rfd::MessageButtons::YesNo);
        let dialog = if let Some(window) = app.get_window("main") {
            dialog.set_parent(&window)
        } else {
            dialog
        };
        if dialog.show().await != rfd::MessageDialogResult::Yes {
            return Ok(());
        }
    }
    save_workspace(app)?;
    // Lock order is always recovery -> editor. No checkpoint can reappear after exit cleanup.
    state.recovery.lock().map_err(|e| e.to_string())?.shutdown();
    state.quit_approved.store(true, Ordering::SeqCst);
    app.exit(0);
    Ok(())
}
fn start_recovery_scan(app: tauri::AppHandle, root: std::path::PathBuf) {
    let job = app.state::<State>().recovery.lock().unwrap().begin_scan();
    tauri::async_runtime::spawn(async move {
        let worker_app = app.clone();
        let worker_job = job.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let store = persistence::RecoveryStore::create(&root)?;
            if !worker_app
                .state::<State>()
                .recovery
                .lock()
                .map_err(|e| e.to_string())?
                .install_store(&worker_job, store)
            {
                return Err("LOAD_CANCELLED".into());
            }
            persistence::scan_candidates(&root, &worker_job)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result);
        app.state::<State>()
            .recovery
            .lock()
            .unwrap()
            .finish_scan(&job, result);
    });
}
fn start_recovery_worker(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let state = app.state::<State>();
        let mut recovery = state.recovery.lock().unwrap();
        if state.quitting.load(Ordering::SeqCst) || state.quit_approved.load(Ordering::SeqCst) {
            continue;
        }
        let Some(store) = &mut recovery.store else {
            continue;
        };
        let now = std::time::Instant::now();
        let captured = {
            let editor = state.editor.lock().unwrap();
            store
                .due(&editor, now)
                .then(|| (editor.document.clone(), editor.path.clone(), editor.stamp()))
        };
        if let Some((doc, path, stamp)) = captured {
            recovery.error = store.write(&doc, &path, stamp, now).err();
        }
    });
}
#[tauri::command]
async fn get_recovery_state(app: tauri::AppHandle) -> Result<persistence::RecoveryView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<State>().recovery.lock().unwrap().view()
    })
    .await
    .map_err(|e| e.to_string())
}
#[tauri::command]
async fn delete_recovery(
    app: tauri::AppHandle,
    id: String,
) -> Result<persistence::RecoveryView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        let _operation = persistence::FileOperation::begin(&state.file_busy)?;
        let mut recovery = state.recovery.lock().map_err(|e| e.to_string())?;
        recovery
            .store
            .as_mut()
            .ok_or("Recovery unavailable")?
            .consumed(&id)?;
        Ok(recovery.view())
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn restore_recovery(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    id: String,
) -> Result<(), String> {
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    let stamp = {
        let e = state.editor.lock().unwrap();
        e.ensure_not_dragging()?;
        e.stamp()
    };
    if state.editor.lock().unwrap().dirty && !confirm_replace().await {
        return Ok(());
    }
    let task_guard = state.load_tasks.begin(load_task::Kind::Recovery)?;
    let task = task_guard.task.clone();
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let state = handle.state::<State>();
        let mut recovery = state.recovery.lock().unwrap();
        let store = recovery.store.as_mut().ok_or("Recovery unavailable")?;
        let recovered = store.recover_with_task(&id, &task)?;
        let budget = state
            .editor
            .lock()
            .map_err(|e| e.to_string())?
            .snap_build_budget()?;
        let prepared =
            snapping::PreparedDocument::with_task_budget(recovered.document, &task, budget)?;
        let mut editor = state.editor.lock().unwrap();
        editor.ensure_unchanged(stamp)?;
        prepared.check_publication(&editor)?;
        task.commit()?;
        // Publish a self-contained checkpoint before replacing the document or consuming the source.
        // Restore as an unsaved copy; Save As cannot silently overwrite the original document.
        store.write(prepared.document(), &None, stamp, std::time::Instant::now())?;
        editor.replace_prepared_document(prepared, None, true);
        recovery.error = store.consumed(&id).err();
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    task_guard.task.finishing()?;
    notify(&app, &state, true)?;
    task_guard.task.succeed()
}
async fn confirm_replace() -> bool {
    rfd::AsyncMessageDialog::new().set_title("Universal 3D")
        .set_description("Unsaved changes / 未保存の変更 / 未保存的更改\nDiscard and open? / 破棄して開きますか？ / 放弃并打开？")
        .set_buttons(rfd::MessageButtons::YesNo).show().await == rfd::MessageDialogResult::Yes
}
#[derive(Clone, Serialize)]
struct Metadata {
    revision: u64,
    render_configuration_revision: u64,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
    filename: String,
    floating: Vec<String>,
    viewport: bool,
    render_camera: bool,
    frame: u32,
    camera: [f32; 3],
    tool: gizmo::Tool,
    transform_settings: gizmo::Settings,
    dragging: bool,
}
#[derive(Clone, Serialize)]
struct Snapshot {
    document: Document,
    #[serde(flatten)]
    metadata: Metadata,
}
#[derive(Serialize, Clone)]
struct Change {
    base_revision: u64,
    patches: Vec<DocumentPatch>,
    reset: Option<Document>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outliner: Option<std::sync::Arc<Vec<outliner::Entry>>>,
    selected: Option<u64>,
    #[serde(flatten)]
    metadata: Metadata,
}
fn metadata(e: &Editor, viewport: bool) -> Metadata {
    Metadata {
        revision: e.revision,
        render_configuration_revision: e.render_configuration_revision(),
        can_undo: !e.undo.is_empty(),
        can_redo: !e.redo.is_empty(),
        dirty: e.dirty,
        filename: e
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled.u3d".into()),
        floating: e.floating.clone(),
        viewport,
        render_camera: e.document.render.settings.camera_id.is_some(),
        frame: e.frame,
        camera: [e.yaw, e.pitch, e.distance],
        tool: e.tool,
        transform_settings: e.transform_settings,
        dragging: e.transform_drag.is_some(),
    }
}
fn snapshot(s: &State) -> Snapshot {
    let mut e = s.editor.lock().unwrap();
    // A snapshot can race between a mutation and its broadcast. Fence captured
    // patches so subscribers never apply them twice to this newer document.
    if !e.pending.is_empty() || e.pending_outliner {
        e.revision += 1;
        e.pending.clear();
        e.pending_reset = true;
    }
    Snapshot {
        document: e.document.clone(),
        metadata: metadata(&e, s.renderer.lock().unwrap().is_some()),
    }
}
fn broadcast(app: &tauri::AppHandle, s: &State) -> Result<(), String> {
    notify(app, s, false)
}
fn notify(app: &tauri::AppHandle, s: &State, reset: bool) -> Result<(), String> {
    {
        // Serialize sequence assignment, snapshot reads and emission under the same lock.
        let mut e = s.editor.lock().map_err(|e| e.to_string())?;
        let reset = reset || e.pending_reset;
        let base_revision = e.revision;
        e.revision = e.revision.checked_add(1).ok_or("Revision limit reached")?;
        let change = Change {
            base_revision,
            patches: if reset { vec![] } else { e.pending.clone() },
            reset: reset.then(|| e.document.clone()),
            outliner: (!reset && e.pending_outliner).then(|| e.document.outliner.clone()),
            selected: e.document.selected,
            metadata: metadata(&e, s.renderer.lock().unwrap().is_some()),
        };
        e.pending.clear();
        e.pending_reset = false;
        e.pending_outliner = false;
        app.emit("editor-changed", &change)
            .map_err(|e| e.to_string())?;
    }
    draw(s)?;
    Ok(())
}
fn draw(s: &State) -> Result<(), String> {
    if !s.viewport_visible.load(Ordering::Acquire) {
        return Ok(());
    }
    let e = s.editor.lock().unwrap();
    if let Some(r) = s.renderer.lock().unwrap().as_mut() {
        r.draw(&e)?;
    }
    Ok(())
}
#[tauri::command]
fn trim_snap_cache(
    state: tauri::State<State>,
    purge_idle: Option<bool>,
) -> Result<snapping::SnapDiagnostics, String> {
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    editor.trim_snap_cache(purge_idle.unwrap_or(false));
    Ok(snapping::diagnostics(&editor))
}
#[tauri::command]
fn set_snap_cache_budget(
    state: tauri::State<State>,
    mib: u32,
) -> Result<snapping::SnapDiagnostics, String> {
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    editor.set_snap_cache_budget(mib)?;
    Ok(snapping::diagnostics(&editor))
}
#[tauri::command]
fn get_snap_diagnostics(state: tauri::State<State>) -> Result<snapping::SnapDiagnostics, String> {
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    Ok(snapping::diagnostics(&editor))
}
#[derive(Serialize)]
struct MaterialNodes {
    revision: u64,
    render_configuration_revision: u64,
    material_ids: Vec<u32>,
    assignments: std::collections::BTreeMap<u64, u32>,
    graphs: std::collections::BTreeMap<u32, render_scene::MaterialGraph>,
}

#[tauri::command]
fn get_material_nodes(state: tauri::State<State>) -> Result<MaterialNodes, String> {
    let editor = state.editor.lock().map_err(|error| error.to_string())?;
    let render = &editor.document.render;
    Ok(MaterialNodes {
        revision: editor.revision,
        render_configuration_revision: editor.render_configuration_revision(),
        material_ids: render.materials.keys().copied().collect(),
        assignments: render.assignments.clone(),
        graphs: render.material_graphs.clone(),
    })
}

#[tauri::command]
fn get_render_scene_info(
    state: tauri::State<State>,
) -> Result<render_scene::RenderSceneInfo, String> {
    let editor = state.editor.lock().map_err(|error| error.to_string())?;
    Ok(render_scene::RenderScene::capture(&editor)?.into_info())
}

#[tauri::command]
async fn sample_render_reference(
    app: tauri::AppHandle,
    pixel: [u32; 2],
) -> Result<[f32; 3], String> {
    tauri::async_runtime::spawn_blocking(move || {
        let scene = {
            let state = app.state::<State>();
            let editor = state.editor.lock().map_err(|error| error.to_string())?;
            render_scene::RenderScene::capture(&editor)?
        };
        let color = scene.reference_pixel(pixel)?;
        let state = app.state::<State>();
        let editor = state.editor.lock().map_err(|error| error.to_string())?;
        let current = render_scene::RenderScene::capture(&editor)?;
        drop(editor);
        let changes = current.changes_from(&scene);
        if !changes.is_empty() {
            return Err(format!(
                "RENDER_JOB_STALE {}",
                serde_json::to_string(&changes).map_err(|e| e.to_string())?
            ));
        }
        Ok(color)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn compare_gpu_render_reference(
    window: tauri::WebviewWindow,
    samples: Option<u32>,
    instanced: Option<bool>,
    area_metal: Option<bool>,
    glass: Option<bool>,
    frost: Option<f32>,
    caustics: Option<bool>,
    environment_only: Option<bool>,
    clear_coat: Option<bool>,
    layered: Option<bool>,
    sss: Option<bool>,
    environment_hdr: Option<bool>,
    indirect: Option<bool>,
    adaptive_reference_samples: Option<u32>,
    denoise_reference_samples: Option<u32>,
    light_groups: Option<bool>,
    ipr_reference_samples: Option<u32>,
) -> Result<render_reference::Comparison, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let samples = samples.unwrap_or(
            if adaptive_reference_samples
                .or(ipr_reference_samples)
                .is_some()
            {
                64
            } else {
                8
            },
        );
        let total = if ipr_reference_samples.is_some() {
            samples.saturating_mul(4)
        } else {
            samples
        };
        let environment_only = environment_only.unwrap_or(false);
        if environment_only && environment_hdr == Some(false) {
            return Err("environmentOnly requires HDR lighting".into());
        }
        let caustics = caustics.or(environment_only.then_some(true));
        let frost = frost.or(caustics.map(|_| 0.));
        pollster::block_on(render_reference::compare(
            samples,
            instanced.unwrap_or(false),
            area_metal.unwrap_or(false),
            glass.unwrap_or(false) || frost.is_some(),
            frost,
            caustics,
            environment_only,
            clear_coat.unwrap_or(false),
            layered.unwrap_or(false),
            sss,
            environment_hdr.unwrap_or(glass.unwrap_or(false) || frost.is_some()),
            indirect.unwrap_or(false),
            adaptive_reference_samples,
            denoise_reference_samples,
            light_groups.unwrap_or(false),
            ipr_reference_samples,
            |completed| {
                let _ = window.emit_to(
                    window.label(),
                    "render-reference-progress",
                    (completed, total),
                );
            },
        ))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn choose_hdr_environment() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .add_filter("Radiance HDR", &["hdr", "rgbe"])
        .pick_file()
        .await
        .map(|file| file.path().to_string_lossy().into_owned())
}

#[tauri::command]
fn set_viewport_ipr(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
    enabled: bool,
) -> Result<ipr::Status, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let renderer = renderer.as_mut().ok_or("Viewport not ready")?;
    renderer.set_ipr(enabled)?;
    if state.viewport_visible.load(Ordering::Acquire) {
        renderer.draw(&editor)?;
    }
    Ok(renderer.ipr_status())
}

#[tauri::command]
fn set_viewport_denoise(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
    enabled: bool,
) -> Result<ipr::Status, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let renderer = renderer.as_mut().ok_or("Viewport not ready")?;
    renderer.set_ipr_denoise(enabled)?;
    if state.viewport_visible.load(Ordering::Acquire) {
        renderer.advance_ipr(&editor)?;
    }
    Ok(renderer.ipr_status())
}

#[tauri::command]
fn set_viewport_ipr_region(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
    region: Option<[f32; 4]>,
) -> Result<ipr::Status, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let renderer = renderer.as_mut().ok_or("Viewport not ready")?;
    renderer.set_ipr_region(region)?;
    if state.viewport_visible.load(Ordering::Acquire) {
        renderer.advance_ipr(&editor)?;
    }
    Ok(renderer.ipr_status())
}

#[tauri::command]
fn set_viewport_ipr_display(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
    display: ipr::Display,
) -> Result<ipr::Status, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let renderer = renderer.as_mut().ok_or("Viewport not ready")?;
    renderer.set_ipr_display(display)?;
    if state.viewport_visible.load(Ordering::Acquire) {
        renderer.advance_ipr(&editor)?;
    }
    Ok(renderer.ipr_status())
}

#[tauri::command]
fn update_render_history(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
    action: render_history::Action,
) -> Result<render_history::Status, String> {
    if window.label() != "main" {
        return Err("Render View is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let Some(renderer) = renderer.as_mut() else {
        return if matches!(action, render_history::Action::Get) {
            Ok(Default::default())
        } else {
            Err("Viewport not ready".into())
        };
    };
    renderer.render_history_action(
        &editor,
        action,
        state.viewport_visible.load(Ordering::Acquire),
    )
}

#[tauri::command]
fn poll_viewport_ipr(
    window: tauri::WebviewWindow,
    state: tauri::State<State>,
) -> Result<ipr::Status, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let editor = state.editor.lock().map_err(|e| e.to_string())?;
    let mut renderer = state.renderer.lock().map_err(|e| e.to_string())?;
    let Some(renderer) = renderer.as_mut() else {
        return Ok(ipr::Status::default());
    };
    let status = renderer.ipr_status();
    if status.active && state.viewport_visible.load(Ordering::Acquire) {
        renderer.advance_ipr(&editor)?;
        Ok(renderer.ipr_status())
    } else {
        Ok(status)
    }
}

#[tauri::command]
fn cancel_cpu_render(state: tauri::State<State>) {
    state.cpu_cancel.store(true, Ordering::Release);
}

#[tauri::command]
async fn render_cpu_hdr(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
) -> Result<Option<ipr::Exported>, String> {
    let _job = persistence::FileOperation::begin(&state.cpu_busy)?;
    state.cpu_cancel.store(false, Ordering::Release);
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("Radiance HDR", &["hdr"])
        .set_file_name("cpu-render.hdr")
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("hdr"))
    {
        return Err("Choose .hdr / .hdrを指定してください / 请选择 .hdr".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        let (scene, stamp, camera) = {
            let editor = state.editor.lock().map_err(|e| e.to_string())?;
            editor.ensure_not_dragging()?;
            (
                render_scene::RenderScene::capture(&editor)?,
                editor.stamp(),
                render_scene::RenderScene::ipr_camera(&editor),
            )
        };
        let (info, pixels) = scene.render_cpu(camera.clone(), &state.cpu_cancel)?;
        let _file = persistence::FileOperation::begin(&state.file_busy)?;
        let guard = persistence::atomic_write_checked(
            &path,
            persistence::MAX_FILE,
            |writer| {
                image::codecs::hdr::HdrEncoder::new(writer)
                    .encode(&pixels, info.width as usize, info.height as usize)
                    .map_err(|e| e.to_string())
            },
            |_| {
                let editor = state.editor.lock().map_err(|e| e.to_string())?;
                editor.ensure_unchanged(stamp)?;
                if state.cpu_cancel.load(Ordering::Acquire)
                    || camera != render_scene::RenderScene::ipr_camera(&editor)
                {
                    return Err(ipr::STALE_EXPORT.into());
                }
                Ok(editor)
            },
        )?;
        drop(guard);
        Ok(Some(info))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_viewport_ipr(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, State>,
) -> Result<Option<ipr::Exported>, String> {
    if window.label() != "main" {
        return Err("IPR is only available in the main viewport".into());
    }
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("Radiance HDR", &["hdr"])
        .set_file_name("render.hdr")
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    if !path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("hdr"))
    {
        return Err(
            "Choose a .hdr filename / 拡張子.hdrを指定してください / 请指定 .hdr 扩展名".into(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        let readback = {
            let editor = state.editor.lock().map_err(|e| e.to_string())?;
            let renderer = state.renderer.lock().map_err(|e| e.to_string())?;
            renderer
                .as_ref()
                .ok_or(ipr::STALE_EXPORT)?
                .begin_ipr_export(&editor)?
        };
        let (fence, info, pixels) = readback.resolve()?;
        let publication_guards = persistence::atomic_write_checked(
            &path,
            persistence::MAX_FILE,
            |writer| {
                image::codecs::hdr::HdrEncoder::new(writer)
                    .encode(&pixels, info.width as usize, info.height as usize)
                    .map_err(|error| error.to_string())
            },
            |_| {
                let editor = state.editor.lock().map_err(|error| error.to_string())?;
                let renderer = state.renderer.lock().map_err(|error| error.to_string())?;
                if !renderer
                    .as_ref()
                    .is_some_and(|r| r.ipr_export_is_current(&editor, &fence))
                {
                    return Err(ipr::STALE_EXPORT.into());
                }
                // Hold both guards through the atomic rename so an edit cannot race publication.
                Ok((editor, renderer))
            },
        )?;
        drop(publication_guards);
        Ok(Some(info))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn get_snapshot(state: tauri::State<State>) -> Snapshot {
    snapshot(&state)
}
#[tauri::command]
async fn execute(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    command: Command,
    base_revision: Option<u64>,
    target_id: Option<u64>,
    window: tauri::WebviewWindow,
) -> Result<(), String> {
    if command.is_transform_gesture() && window.label() != "main" {
        return Err("Only the main viewport can transform objects directly".into());
    }
    let command = match command {
        Command::SetRenderConfiguration { mut configuration }
            if configuration.environment.is_some() =>
        {
            {
                let editor = state.editor.lock().map_err(|error| error.to_string())?;
                editor.check_render_edit(base_revision)?;
                configuration.validate(|id| editor.indexed_object(id).is_some())?;
            }
            tauri::async_runtime::spawn_blocking(move || {
                if let Some(environment) = &mut configuration.environment {
                    environment.load()?;
                }
                Ok::<_, String>(Command::SetRenderConfiguration { configuration })
            })
            .await
            .map_err(|error| error.to_string())??
        }
        command => command,
    };
    let validate_edit = |e: &Editor| match &command {
        Command::SetRenderConfiguration { .. } | Command::SetMaterialGraph { .. } => {
            e.check_render_edit(base_revision)
        }
        Command::EditOutliner { .. } => e.check_outliner_edit(base_revision),
        Command::Update { object } => e.check_object_edit(base_revision, Some(object.id)),
        Command::Delete | Command::TransformBegin { .. } => {
            if target_id != e.document.selected {
                // A selection-dependent command may only act on its original selection.
                return e.check_object_edit(None, target_id);
            }
            e.check_object_edit(base_revision, target_id)
        }
        _ => Ok(()),
    };
    let request = {
        let e = state.editor.lock().map_err(|e| e.to_string())?;
        validate_edit(&e)?;
        if command.needs_snap_preparation(&e) {
            let assets = e.missing_snap_meshes();
            (!assets.is_empty()).then_some((
                assets,
                e.stamp(),
                e.render_revision,
                e.tool,
                e.transform_settings,
                e.document.selected,
                e.transform_drag.as_ref().map(|d| d.token.clone()),
            ))
        } else {
            None
        }
    };
    // Keep worker results pinned through command execution: retention must not evict
    // them between installation and creation of the gesture's scene snapshot.
    let mut prepared = None;
    let mut preparation = None;
    let mut expected = None;
    if let Some((assets, stamp, revision, tool, settings, selected, token)) = request {
        let guard = state.load_tasks.begin(load_task::Kind::Snap)?;
        let task = guard.task.clone();
        let budget = state
            .editor
            .lock()
            .map_err(|e| e.to_string())?
            .snap_build_budget()?;
        prepared = Some(
            tauri::async_runtime::spawn_blocking(move || {
                snapping::PreparedVertices::meshes_with_task_budget(assets.iter(), &task, budget)
            })
            .await
            .map_err(|e| e.to_string())??,
        );
        expected = Some((stamp, revision, tool, settings, selected, token));
        preparation = Some(guard);
    }
    {
        let mut e = state.editor.lock().map_err(|e| e.to_string())?;
        if let Some((stamp, revision, tool, settings, selected, token)) = expected {
            if e.stamp() != stamp
                || e.render_revision != revision
                || e.tool != tool
                || e.transform_settings != settings
                || e.document.selected != selected
                || e.transform_drag.as_ref().map(|d| d.token.clone()) != token
            {
                return Err("SNAP_PREPARATION_CONFLICT".into());
            }
            prepared.as_ref().unwrap().check_publication(&e)?;
            preparation.as_ref().unwrap().task.commit()?;
            e.install_snap_gesture_vertices(prepared.as_ref().unwrap().clone());
        }
        if state.quitting.load(Ordering::SeqCst) {
            return Err("Closing document / 終了確認中です / 正在关闭文档".into());
        }
        validate_edit(&e)?;
        e.execute(command)?;
    }
    if let Some(guard) = &preparation {
        guard.task.finishing()?;
    }
    broadcast(&app, &state)?;
    if let Some(guard) = &preparation {
        guard.task.succeed()?;
    }
    Ok(())
}
#[tauri::command]
async fn save_document(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
) -> Result<(), String> {
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    let (doc, path, stamp, file_version) = {
        let e = state.editor.lock().unwrap();
        e.ensure_not_dragging()?;
        (
            e.document.clone(),
            e.path.clone(),
            e.stamp(),
            e.file_version.clone(),
        )
    };
    let path = match path {
        Some(p) => p,
        None => match rfd::AsyncFileDialog::new()
            .add_filter("Universal 3D", &["u3d"])
            .set_file_name("Untitled.u3d")
            .save_file()
            .await
        {
            Some(f) => f.path().to_owned(),
            None => return Ok(()),
        },
    };
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let version = persistence::write_document(&path, &doc, file_version.as_ref())?;
        let state = handle.state::<State>();
        let mut recovery = state.recovery.lock().unwrap();
        let mut e = state.editor.lock().unwrap();
        e.saved(stamp, path)?;
        e.file_version = Some(version);
        if !e.dirty {
            recovery.clear();
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    broadcast(&app, &state)
}
#[tauri::command]
async fn open_document(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
) -> Result<(), String> {
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    let (stamp, dirty) = {
        let e = state.editor.lock().unwrap();
        e.ensure_not_dragging()?;
        (e.stamp(), e.dirty)
    };
    if dirty && !confirm_replace().await {
        return Ok(());
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("Universal 3D", &["u3d"])
        .pick_file()
        .await
    else {
        return Ok(());
    };
    let task_guard = state.load_tasks.begin(load_task::Kind::Open)?;
    let task = task_guard.task.clone();
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        task.check()?;
        let version = persistence::FileVersion::read(file.path())?;
        let doc = persistence::read_document_with_task(file.path(), &task)?;
        version.verify(file.path())?;
        let state = handle.state::<State>();
        let budget = state
            .editor
            .lock()
            .map_err(|e| e.to_string())?
            .snap_build_budget()?;
        let prepared = snapping::PreparedDocument::with_task_budget(doc, &task, budget)?;
        let mut recovery = state.recovery.lock().unwrap();
        let mut e = state.editor.lock().unwrap();
        e.ensure_unchanged(stamp)?;
        prepared.check_publication(&e)?;
        task.commit()?;
        e.replace_prepared_document(prepared, Some(file.path().to_owned()), false);
        e.file_version = Some(version);
        recovery.clear();
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    task_guard.task.finishing()?;
    notify(&app, &state, true)?;
    task_guard.task.succeed()
}
#[tauri::command]
fn get_load_profile(state: tauri::State<State>) -> Option<load_task::Profile> {
    state.load_tasks.profile()
}
#[tauri::command]
fn get_load_progress(state: tauri::State<State>) -> Option<load_task::Snapshot> {
    state.load_tasks.snapshot()
}
#[tauri::command]
fn cancel_load(state: tauri::State<State>, id: String) -> bool {
    state.load_tasks.cancel(&id)
}
#[tauri::command]
fn browse_simready() -> Result<(), String> {
    let url = "https://huggingface.co/spaces/nvidia/simready-central";
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let result = std::process::Command::new("xdg-open").arg(url).spawn();
    result.map(|_| ()).map_err(|e| e.to_string())
}
#[tauri::command]
async fn import_usd(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    source: Option<String>,
) -> Result<Option<usd::Report>, String> {
    let _operation = persistence::FileOperation::begin(&state.file_busy)?;
    if state.usd_busy.swap(true, Ordering::SeqCst) {
        return Err("USD import already running".into());
    }
    struct BusyGuard<'a>(&'a AtomicBool);
    impl Drop for BusyGuard<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _guard = BusyGuard(&state.usd_busy);
    state
        .editor
        .lock()
        .map_err(|e| e.to_string())?
        .ensure_not_dragging()?;
    let source = match source {
        Some(source)
            if source.len() <= 8192 && source.starts_with("https://huggingface.co/datasets/") =>
        {
            source
        }
        Some(_) => return Err("Invalid Hugging Face package URL".into()),
        None => match rfd::AsyncFileDialog::new()
            .add_filter("OpenUSD", &["usd", "usda", "usdc", "usdz"])
            .pick_file()
            .await
        {
            Some(file) => file.path().to_string_lossy().into_owned(),
            None => return Ok(None),
        },
    };
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("openusd");
    let task_guard = state.load_tasks.begin(load_task::Kind::Usd)?;
    let task = task_guard.task.clone();
    let worker_task = task.clone();
    let worker_app = app.clone();
    let cancel = task.cancel_arc();
    let prepared = tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
        worker_task.progress(load_task::Phase::Convert, 0, 0)?;
        let imported = usd::load_with_task(source, cache, cancel, &worker_task)?;
        let input = worker_app
            .state::<State>()
            .editor
            .lock()
            .map_err(|e| e.to_string())?
            .capture_usd_append()?;
        snapping::PreparedUsdAppend::build(input, imported, &worker_task)
    })
    .await
    .map_err(|e| e.to_string())??;
    let report = {
        let mut editor = state.editor.lock().map_err(|e| e.to_string())?;
        prepared.commit(&mut editor, &task)?
    };
    task.finishing()?;
    broadcast(&app, &state)?;
    task.succeed()?;
    Ok(Some(report))
}
#[tauri::command]
async fn open_tool_window(
    app: tauri::AppHandle,
    panel: String,
    title: String,
) -> Result<(), String> {
    let size = match panel.as_str() {
        "render-settings" => (680., 620.),
        "usd-import" => (620., 400.),
        "recovery" => (620., 520.),
        "preferences" => (560., 380.),
        _ => return Err("Unknown tool window".into()),
    };
    let label = format!("tool-{panel}");
    let focus = |window: tauri::WebviewWindow| -> Result<(), String> {
        window.show().map_err(|e| e.to_string())?;
        window.unminimize().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())
    };
    if let Some(window) = app.get_webview_window(&label) {
        return focus(window);
    }
    let window = tauri::WebviewWindowBuilder::new(
        &app,
        &label,
        tauri::WebviewUrl::App(format!("index.html?tool={panel}").into()),
    )
    .title(title)
    .inner_size(size.0, size.1)
    .min_inner_size(340., 260.)
    .center()
    .build();
    match window {
        Ok(_) => Ok(()),
        Err(error) => app
            .get_webview_window(&label)
            .map_or_else(|| Err(error.to_string()), focus),
    }
}

#[tauri::command]
fn close_tool_window(window: tauri::WebviewWindow) -> Result<(), String> {
    if !matches!(
        window.label(),
        "tool-render-settings" | "tool-usd-import" | "tool-recovery" | "tool-preferences"
    ) {
        return Err("This command is only available in tool windows".into());
    }
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
async fn float_panel(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    panel: String,
) -> Result<(), String> {
    if !["scene", "inspector", "timeline"].contains(&panel.as_str()) {
        return Err("Unknown panel".into());
    }
    let label = format!("panel-{panel}");
    if let Some(w) = app.get_webview_window(&label) {
        w.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }
    create_panel(&app, &panel)?;
    broadcast(&app, &state)?;
    save_workspace(&app)?;
    Ok(())
}
#[tauri::command]
fn dock_panel(
    app: tauri::AppHandle,
    state: tauri::State<State>,
    panel: String,
) -> Result<(), String> {
    if !["scene", "inspector", "timeline"].contains(&panel.as_str()) {
        return Err("Unknown panel".into());
    }
    if let Some(w) = app.get_webview_window(&format!("panel-{panel}")) {
        w.close().map_err(|e| e.to_string())?;
    }
    state
        .editor
        .lock()
        .unwrap()
        .floating
        .retain(|p| p != &panel);
    broadcast(&app, &state)?;
    save_workspace(&app)?;
    Ok(())
}
fn dock_target(x: f64, y: f64) -> Option<workspace::DockEdge> {
    use workspace::DockEdge::*;
    if !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) {
        return None;
    }
    [(x, Left), (1. - x, Right), (y, Top), (1. - y, Bottom)]
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(distance, _)| *distance <= 0.25)
        .map(|(_, edge)| edge)
}

#[test]
fn dock_target_uses_the_closest_edge() {
    use workspace::DockEdge::*;
    assert_eq!(dock_target(0.06, 0.15), Some(Left));
    assert_eq!(dock_target(0.9, 0.5), Some(Right));
    assert_eq!(dock_target(0.15, 0.06), Some(Top));
    assert_eq!(dock_target(0.5, 0.9), Some(Bottom));
    assert_eq!(dock_target(0.5, 0.5), None);
    assert_eq!(dock_target(-0.01, 0.5), None);
}

fn dock_preferences(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("workspace.json"))
}

#[tauri::command]
fn get_dock_layout(app: tauri::AppHandle) -> Result<workspace::DockLayout, String> {
    Ok(workspace::Workspace::load(&dock_preferences(&app)?).dock)
}

#[tauri::command]
fn set_dock_placement(
    app: tauri::AppHandle,
    panel: String,
    placement: workspace::DockPlacement,
) -> Result<(), String> {
    let state = app.state::<State>();
    let _write = state.workspace_write.lock().map_err(|e| e.to_string())?;
    let path = dock_preferences(&app)?;
    let mut layout = workspace::Workspace::load(&path);
    layout.dock.insert(panel, placement);
    layout.save(&path)?;
    app.emit_to("main", "dock-layout-changed", &layout.dock)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn drag_dock_panel(window: tauri::WebviewWindow, phase: String) -> Result<(), String> {
    if !matches!(phase.as_str(), "move" | "drop" | "cancel") {
        return Err("Unknown dock drag phase".into());
    }
    let panel = window
        .label()
        .strip_prefix("panel-")
        .ok_or("Expected a panel")?;
    let app = window.app_handle();
    let main = app
        .get_webview_window("main")
        .ok_or("Missing main window")?;
    let edge = if phase == "cancel" || main.is_minimized().map_err(|e| e.to_string())? {
        None
    } else {
        let cursor = window.cursor_position().map_err(|e| e.to_string())?;
        let origin = main.inner_position().map_err(|e| e.to_string())?;
        let size = main.inner_size().map_err(|e| e.to_string())?;
        dock_target(
            (cursor.x - f64::from(origin.x)) / f64::from(size.width),
            (cursor.y - f64::from(origin.y)) / f64::from(size.height),
        )
    };
    let target = edge.filter(|_| phase == "move");
    app.emit_to("main", "panel-dock-preview", target)
        .map_err(|e| e.to_string())?;
    if let Some(edge) = edge.filter(|_| phase == "drop") {
        use workspace::DockEdge::*;
        let size = match edge {
            Left | Right => 230,
            Top | Bottom => 140,
        };
        set_dock_placement(
            app.clone(),
            panel.into(),
            workspace::DockPlacement { edge, size },
        )?;
        save_workspace(app)?;
        dock_panel(app.clone(), app.state::<State>(), panel.into())?;
        app.emit_to("main", "panel-dock-complete", panel)
            .map_err(|e| e.to_string())?;
        main.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn set_viewport_rect(
    window: tauri::WebviewWindow,
    rect: viewport::ViewportRect,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window owns the embedded viewport".into());
    }
    #[cfg(target_os = "macos")]
    {
        let handle = window.app_handle().clone();
        let native_window = window.ns_window().map_err(|e| e.to_string())? as usize;
        let scale = window.scale_factor().map_err(|e| e.to_string())?;
        let (tx, rx) = std::sync::mpsc::channel();
        window
            .with_webview(move |web| {
                let state = handle.state::<State>();
                let result =
                    viewport::update(web.inner(), native_window as *mut _, rect, scale, &state)
                        .and_then(|created| {
                            if created {
                                broadcast(&handle, &state)
                            } else {
                                draw(&state)
                            }
                        });
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())?)
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = rect;
        Err("Embedded viewport is currently supported on macOS".into())
    }
}
#[tauri::command]
async fn open_viewport(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        app.get_webview_window("main")
            .ok_or("Missing main window")?
            .set_focus()
            .map_err(|e| e.to_string())?;
        app.emit_to("main", "viewport-focus", ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        open_detached_viewport(app).await
    }
}
#[cfg(not(target_os = "macos"))]
#[tauri::command]
async fn open_detached_viewport(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("viewport") {
        w.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }
    // Window and surface creation must stay on the native event loop thread.
    let handle = app.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let result = (|| {
            let window = tauri::WebviewWindowBuilder::new(
                &handle,
                "viewport",
                tauri::WebviewUrl::App("native-viewport.html".into()),
            )
            .transparent(true)
            .title("Universal 3D · wgpu Viewport")
            .inner_size(900., 650.)
            .build()
            .map_err(|e| e.to_string())?;
            match pollster::block_on(renderer::Renderer::new(Arc::new(window.clone()))) {
                Ok(r) => {
                    *handle.state::<State>().renderer.lock().unwrap() = Some(r);
                    broadcast(&handle, &handle.state::<State>())?;
                    Ok(())
                }
                Err(err) => {
                    let _ = window.close();
                    Err(err)
                }
            }
        })();
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())?)
        .await
        .map_err(|e| e.to_string())?
}
fn main() {
    let application = tauri::Builder::default()
        .menu(|app| {
            use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
            let quit =
                MenuItem::with_id(app, "quit", "Quit / 終了 / 退出", true, Some("CmdOrCtrl+Q"))?;
            let application = Submenu::with_items(app, "Universal 3D", true, &[&quit])?;
            let edit = Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::cut(app, None)?,
                    &PredefinedMenuItem::copy(app, None)?,
                    &PredefinedMenuItem::paste(app, None)?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?;
            let window = Submenu::with_items(
                app,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(app, None)?,
                    &PredefinedMenuItem::close_window(app, None)?,
                ],
            )?;
            #[cfg(target_os = "macos")]
            window.set_as_windows_menu_for_nsapp()?;
            Menu::with_items(app, &[&application, &edit, &window])
        })
        .on_menu_event(|app, event| {
            if event.id().as_ref() == "quit" {
                request_quit(app);
            }
        })
        .manage(State {
            quit_approved: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            editor: Mutex::new(Editor::new()),
            renderer: Mutex::new(None),
            workspace_write: Mutex::new(()),
            usd_busy: AtomicBool::new(false),
            file_busy: AtomicBool::new(false),
            cpu_busy: AtomicBool::new(false),
            cpu_cancel: AtomicBool::new(false),
            recovery: Mutex::new(persistence::RecoveryService::pending()),
            load_tasks: load_task::Tasks::default(),
            viewport_visible: AtomicBool::new(true),
        })
        .setup(|app| {
            let settings_path = app.path().app_config_dir()?.join("preferences.json");
            let settings = preferences::Preferences::load(&settings_path);
            app.set_theme(settings.appearance.theme());
            app.manage(Mutex::new(settings));
            let recovery_root = app.path().app_data_dir()?.join("recovery");
            start_recovery_scan(app.handle().clone(), recovery_root);
            start_recovery_worker(app.handle().clone());
            let path = app.path().app_config_dir()?.join("workspace.json");
            let layout = workspace::Workspace::load(&path);
            for panel in layout.floating {
                if let Err(error) = create_panel(app.handle(), &panel) {
                    eprintln!("Panel restore failed: {error}");
                }
            }
            broadcast(app.handle(), &app.state::<State>()).map_err(std::io::Error::other)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            preferences::get_preferences,
            preferences::set_preference,
            get_render_scene_info,
            get_material_nodes,
            sample_render_reference,
            compare_gpu_render_reference,
            choose_hdr_environment,
            set_viewport_ipr,
            set_viewport_denoise,
            set_viewport_ipr_region,
            set_viewport_ipr_display,
            poll_viewport_ipr,
            update_render_history,
            export_viewport_ipr,
            render_cpu_hdr,
            cancel_cpu_render,
            get_snap_diagnostics,
            trim_snap_cache,
            set_snap_cache_budget,
            get_recovery_state,
            restore_recovery,
            delete_recovery,
            execute,
            save_document,
            open_document,
            import_usd,
            get_load_progress,
            get_load_profile,
            cancel_load,
            browse_simready,
            open_tool_window,
            close_tool_window,
            float_panel,
            dock_panel,
            drag_dock_panel,
            get_dock_layout,
            set_dock_placement,
            open_viewport,
            set_viewport_rect
        ])
        .on_window_event(|window, event| {
            let app = window.app_handle();
            let s = app.state::<State>();
            match event {
                tauri::WindowEvent::Focused(false) if window.label() == "main" => {
                    let cancelled = s.editor.lock().unwrap().finish_transform(true);
                    if cancelled {
                        let _ = broadcast(app, &s);
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                    api.prevent_close();
                    request_quit(app);
                }

                tauri::WindowEvent::CloseRequested { .. }
                    if window.label().starts_with("panel-") =>
                {
                    if let Err(error) = save_workspace(app) {
                        eprintln!("Panel geometry save failed: {error}");
                    }
                }
                tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. }
                    if window.label() == "main" =>
                {
                    let _ = app.emit_to("main", "viewport-layout-needed", ());
                }
                #[cfg(target_os = "macos")]
                tauri::WindowEvent::Destroyed if window.label() == "main" => {
                    *s.renderer.lock().unwrap() = None;
                    viewport::destroy();
                }
                tauri::WindowEvent::Resized(size) if window.label() == "viewport" => {
                    if let Some(r) = s.renderer.lock().unwrap().as_mut() {
                        r.resize(size.width, size.height);
                    }
                    let _ = draw(&s);
                }
                tauri::WindowEvent::Destroyed if window.label() == "viewport" => {
                    *s.renderer.lock().unwrap() = None;
                    let _ = broadcast(app, &s);
                }
                tauri::WindowEvent::Destroyed if window.label().starts_with("panel-") => {
                    if s.quit_approved.load(Ordering::SeqCst) {
                        return;
                    }
                    s.editor
                        .lock()
                        .unwrap()
                        .floating
                        .retain(|p| format!("panel-{p}") != window.label());
                    let _ = broadcast(app, &s);
                    if let Err(error) = save_workspace(app) {
                        eprintln!("Workspace save failed: {error}");
                    }
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("Unable to start Universal 3D");
    application.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            let state = app.state::<State>();
            if !state.quit_approved.load(Ordering::SeqCst) {
                api.prevent_exit();
                request_quit(app);
            }
        }
    });
}

#[cfg(test)]
mod sync_tests {
    use super::*;
    fn state() -> State {
        State {
            quit_approved: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            editor: Mutex::new(Editor::new()),
            renderer: Mutex::new(None),
            workspace_write: Mutex::new(()),
            viewport_visible: AtomicBool::new(true),
            usd_busy: AtomicBool::new(false),
            file_busy: AtomicBool::new(false),
            cpu_busy: AtomicBool::new(false),
            cpu_cancel: AtomicBool::new(false),
            recovery: Mutex::new(persistence::RecoveryService::default()),
            load_tasks: load_task::Tasks::default(),
        }
    }
    #[test]
    fn snapshot_fences_pending_edits_and_requests_reset() {
        let state = state();
        state
            .editor
            .lock()
            .unwrap()
            .execute(Command::Add {
                kind: "sphere".into(),
            })
            .unwrap();
        let captured = snapshot(&state);
        assert_eq!(captured.metadata.revision, 1);
        let editor = state.editor.lock().unwrap();
        assert!(editor.pending.is_empty());
        assert!(editor.pending_reset);
        assert_eq!(captured.document, editor.document);
        drop(editor);
        assert_eq!(snapshot(&state).metadata.revision, 1);
    }
    #[test]
    fn update_payload_has_one_object_and_no_full_document() {
        let mut editor = Editor::new();
        for id in 2..=10_000 {
            let mut o = editor.document.objects[0].clone();
            o.id = id;
            editor.document.objects.push(o);
        }
        let mut object = editor.document.objects[7000].clone();
        object.position[0] = 2.;
        editor.execute(Command::Update { object }).unwrap();
        editor.revision = 1;
        let change = Change {
            base_revision: 0,
            patches: editor.pending.clone(),
            reset: None,
            outliner: None,
            selected: editor.document.selected,
            metadata: metadata(&editor, false),
        };
        let json = serde_json::to_value(&change).unwrap();
        assert!(json.get("document").is_none());
        assert_eq!(json["revision"], 1);
        assert_eq!(json["patches"][0]["objects"].as_array().unwrap().len(), 1);
        assert_eq!(json["patches"][0]["start"], 7000);
        assert!(serde_json::to_vec(&change).unwrap().len() < 1024);
    }
}
