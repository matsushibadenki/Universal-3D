mod animation_benchmark;
mod context_menu;
mod input;
mod panel_preferences;
mod persistence;
mod property_demo;
mod render_benchmark;
mod workspace;
use std::sync::Arc;
use tauri::{Emitter, Listener, Manager};
use unge_core::*;
use unge_render::{LabelCatalog, LabelText, NodeLabels, SurfaceRenderer};
use unge_tauri::Engine;

fn labels(registry: &unge_executor::Registry) -> LabelCatalog {
    let mut catalog = LabelCatalog::new();
    for type_id in ["math.number", "math.add", "example.adjust"] {
        let definition = registry.definition(type_id).unwrap();
        let title = &definition.name;
        let value = LabelText {
            en: "Value".into(),
            ja: "値".into(),
            zh_cn: "数值".into(),
        };
        catalog.insert(
            type_id.into(),
            NodeLabels {
                symbol: match type_id {
                    "math.number" => "#",
                    "example.adjust" => "ƒ",
                    _ => "+",
                }
                .into(),
                caption: LabelText {
                    en: definition.description.en.clone(),
                    ja: definition.description.ja.clone(),
                    zh_cn: definition.description.zh_cn.clone(),
                },
                tone: if type_id == "math.number" {
                    unge_render::NodeTone::Mint
                } else if type_id == "example.adjust" {
                    unge_render::NodeTone::Violet
                } else {
                    unge_render::NodeTone::Blue
                },
                title: LabelText {
                    en: title.en.clone(),
                    ja: title.ja.clone(),
                    zh_cn: title.zh_cn.clone(),
                },
                inputs: [
                    ("value".into(), value.clone()),
                    (
                        "a".into(),
                        LabelText {
                            en: "A".into(),
                            ja: "入力 A".into(),
                            zh_cn: "输入 A".into(),
                        },
                    ),
                    (
                        "b".into(),
                        LabelText {
                            en: "B".into(),
                            ja: "入力 B".into(),
                            zh_cn: "输入 B".into(),
                        },
                    ),
                ]
                .into(),
                outputs: [("value".into(), value)].into(),
            },
        );
    }
    catalog
}
fn initial_document(registry: &unge_executor::Registry) -> Document {
    let mut editor = Editor::new(Document::default(), 100).unwrap();
    let mut commands = Vec::new();
    let mut ids = Vec::new();
    // A connected composition leaves room to read names and follow each cable.
    let positions = [
        (64., 104.),
        (64., 324.),
        (380., 434.),
        (380., 170.),
        (696., 270.),
        (1012., 270.),
    ];
    for (i, (x, y)) in positions.into_iter().enumerate() {
        let mut node = registry
            .definition(if i == 5 {
                "example.adjust"
            } else if i >= 3 {
                "math.add"
            } else {
                "math.number"
            })
            .unwrap()
            .instantiate();
        if i < 3 {
            node.properties
                .insert("value".into(), [20, 22, 8][i].into());
        }
        ids.push(node.id);
        commands.push(Command::AddNode {
            node,
            rect: Rect {
                x,
                y,
                width: 224.,
                height: 128.,
            },
        });
    }
    for (source, target, port) in [
        (0, 3, "a"),
        (1, 3, "b"),
        (3, 4, "a"),
        (2, 4, "b"),
        (4, 5, "value"),
    ] {
        commands.push(Command::Connect {
            edge: Edge {
                id: Id::new_v4(),
                from: Endpoint {
                    node: ids[source],
                    port: "value".into(),
                },
                to: Endpoint {
                    node: ids[target],
                    port: port.into(),
                },
            },
        });
    }
    let group_id = Id::new_v4();
    commands.push(Command::SetGroup {
        id: group_id,
        group: Some(unge_core::Group {
            id: group_id,
            label: "20 + 22 = 42".into(),
            nodes: [ids[0], ids[1], ids[3]].into(),
        }),
    });
    editor.execute(Command::Batch { commands }).unwrap();
    editor.document().clone()
}
fn redraw(app: &tauri::AppHandle) {
    let Some(engine) = app.try_state::<Engine>() else {
        return;
    };
    let composition = app.state::<workspace::Composition>();
    if composition.is_transitioning() {
        return;
    }
    if let Ok(appearance) = engine.appearance("controls") {
        let native = match appearance.theme {
            unge_render::Theme::Dark => tauri::Theme::Dark,
            unge_render::Theme::Light => tauri::Theme::Light,
        };
        if let Some(canvas) = app.get_window(composition.canvas_label())
            && canvas.theme().ok() != Some(native)
            && let Err(error) = canvas.set_theme(Some(native))
        {
            eprintln!("native theme: {error}");
        }
        if let Some(controls) = app.get_webview_window("controls")
            && controls.theme().ok() != Some(native)
            && let Err(error) = controls.set_theme(Some(native))
        {
            eprintln!("control theme: {error}");
        }
    }
    if let Some(panel) = app.get_window("inspector")
        && let Ok(view) = engine.view_state("controls")
        && panel.title().ok().as_deref() != Some(workspace::panel_title(view.locale))
    {
        let _ = panel.set_title(workspace::panel_title(view.locale));
    }
    if let Some(canvas) = app.get_window(composition.canvas_label())
        && let Ok(size) = canvas.inner_size()
    {
        let physical = [size.width, size.height];
        let scale = canvas.scale_factor().unwrap_or(1.0);
        if let Err(error) = composition.resize_panel(app, physical, scale) {
            eprintln!("panel layout: {error}");
        }
        if let Err(error) = engine.draw_scaled_region(
            "controls",
            physical,
            composition.layout(physical, scale).graph,
            scale,
        ) {
            eprintln!("{}: {}", error.code, error.message);
        }
    }
}
#[tauri::command]
fn set_reduced_motion(
    webview: tauri::Webview,
    engine: tauri::State<'_, Engine>,
    reduced: bool,
) -> std::result::Result<(), unge_tauri::ApiError> {
    engine.set_reduced_motion(webview.label(), reduced)
}
fn main() {
    let mut context = tauri::generate_context!();
    if std::env::args().any(|arg| arg == "--benchmark-surface") {
        render_benchmark::run(context);
        return;
    }
    if std::env::args().any(|arg| arg == "--benchmark-animation") {
        animation_benchmark::run(context);
        return;
    }
    let storage = match persistence::Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .on_menu_event(context_menu::on_menu_event)
        .invoke_handler(tauri::generate_handler![
            unge_tauri::dispatch,
            set_reduced_motion,
            unge_tauri::inspect,
            unge_tauri::node_properties,
            unge_tauri::selection_summary,
            unge_tauri::appearance,
            unge_tauri::accessible_nodes,
            unge_tauri::groups,
            unge_tauri::start_execution,
            unge_tauri::current_execution,
            unge_tauri::execution_status,
            unge_tauri::cancel_execution,
            workspace::panel_layout,
            workspace::canvas_editor,
            workspace::set_panel_floating,
        ])
        .setup(move |app| {
            let registry = Arc::new(property_demo::registry());
            let execution = unge_executor::RunService::new(
                registry.clone(),
                unge_executor::Scheduler::new(4, 128),
                unge_executor::RunLimits::default(),
            );
            let engine = storage
                .engine(initial_document(&registry), registry.clone())?
                .with_execution(execution.clone());
            // Validate pairing before views can edit; keep this writer for stdio.
            let mut provider = if storage.stdio {
                let provider = unge_acx::Provider::new(
                    Arc::new(engine.clone()),
                    registry.clone(),
                    unge_acx::Policy::math_demo(),
                );
                Some(if let Some(path) = &storage.replay {
                    provider.with_journal(path, Default::default())?
                } else {
                    provider
                })
            } else {
                None
            };
            engine
                .set_labels(labels(&registry))
                .map_err(|e| e.message)?;
            engine
                .register_view(
                    "controls",
                    Viewport {
                        origin: [0., 0.],
                        zoom: 1.,
                        size: [1280., 640.],
                    },
                )
                .map_err(|e| e.message)?;
            let composition = workspace::Composition::new(false);
            app.manage(panel_preferences::Store::load(None));
            let canvas = tauri::WebviewWindowBuilder::new(
                app,
                composition.canvas_label(),
                tauri::WebviewUrl::App("canvas.html".into()),
            )
            .title("UNGE")
            .inner_size(1280., 800.)
            .min_inner_size(720., 400.)
            .visible(false)
            .build()?;
            // The canvas uses a native wgpu surface. Keep its WebView off that surface.
            canvas.as_ref().hide()?;
            app.manage(composition);
            app.manage(context_menu::Actions::default());
            let size = canvas.inner_size()?;
            let renderer = pollster::block_on(SurfaceRenderer::new(
                Arc::new(canvas.clone()),
                [size.width, size.height],
            ))?;
            engine
                .attach_renderer("controls", renderer)
                .map_err(|e| e.message)?;
            tauri::WebviewWindowBuilder::new(
                app,
                "controls",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title(workspace::panel_title(unge_core::Locale::En))
            .inner_size(380., 720.)
            .min_inner_size(320., 400.)
            .build()?;
            app.wry_plugin(input::InputBridge {
                app: app.handle().clone(),
                engine: engine.clone(),
            });
            app.manage(engine);
            redraw(app.handle());
            canvas.show()?;
            let restore = app.handle().clone();
            tauri::async_runtime::spawn_blocking(move || panel_preferences::initialize(&restore));
            let handle = app.handle().clone();
            app.listen("unge://changed", move |_| {
                let main = handle.clone();
                let _ = handle.run_on_main_thread(move || redraw(&main));
            });
            if let Some(provider) = provider.take() {
                let engine = app.state::<Engine>().inner().clone();
                let handle = app.handle().clone();
                let controls = app
                    .get_webview("controls")
                    .ok_or("controls window missing")?;
                std::thread::spawn(move || {
                    let mut provider = provider
                        .with_execution(execution, unge_tauri::execution_observer(controls))
                        .expect("same host registry");
                    let result = unge_acx::serve(
                        &mut provider,
                        std::io::stdin().lock(),
                        std::io::stdout().lock(),
                        || {
                            if let Ok(summary) =
                                engine.dispatch("controls", unge_tauri::Request::Summary)
                            {
                                let _ = handle.emit("unge://changed", summary);
                            }
                        },
                    );
                    if let Err(error) = result {
                        eprintln!("ACX transport: {error}");
                    }
                    // In pipe mode the parent owns the example process lifetime.
                    handle.exit(0);
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let Some(composition) = window.app_handle().try_state::<workspace::Composition>()
            else {
                return;
            };
            if matches!(
                event,
                tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::ScaleFactorChanged { .. }
                    | tauri::WindowEvent::CloseRequested { .. }
            ) {
                window.state::<panel_preferences::Store>().capture(window);
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "inspector" {
                    api.prevent_close();
                    if !composition.is_transitioning() && composition.is_floating() {
                        let app = window.app_handle().clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            if let Err(error) = workspace::move_panel(&app, false) {
                                eprintln!("{}: {}", error.code, error.message);
                            }
                        });
                    }
                } else if window.label() == "workspace" && composition.is_transitioning() {
                    api.prevent_close();
                }
            }
            if (window.label() == composition.canvas_label() || window.label() == "inspector")
                && matches!(
                    event,
                    tauri::WindowEvent::Resized(_)
                        | tauri::WindowEvent::ScaleFactorChanged { .. }
                        | tauri::WindowEvent::Focused(true)
                )
            {
                redraw(window.app_handle());
            }
            if matches!(window.label(), "controls" | "workspace" | "canvas")
                && matches!(event, tauri::WindowEvent::Destroyed)
            {
                if let Some(inspector) = window.app_handle().get_window("inspector") {
                    let _ = inspector.destroy();
                }
                let _ = window.state::<Engine>().remove_view("controls");
                if window.label() != "canvas"
                    && let Some(canvas) = window.app_handle().get_window("canvas")
                {
                    let _ = canvas.close();
                }
            }
        })
        .build(context)
        .expect("Tauri host failed")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                // All geometry is already in Rust memory, even after window destruction.
                if let Some(store) = app.try_state::<panel_preferences::Store>() {
                    store.save();
                }
            }
        });
}
