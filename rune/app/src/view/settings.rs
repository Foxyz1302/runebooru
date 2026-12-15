//! Settings panel and its modal layer.

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use crate::grid::layout::GridMode;
use crate::model::{PAGE_SIZE_OPTIONS, SourceChoice, page_size_index};
use crate::state::{AuthPhase, Shell};
use crate::util::env;
use crate::util::format::format_bytes;

use super::controls::{action_chip, modal_layer, slider_row, toggle};

/// Implemented desktop bindings, keys then what they do. Keep in lockstep
/// with `state::shortcuts` decisions and the `app::on_key` / grid-key
/// arms; the settings test pins the section's presence.
const SHORTCUT_ROWS: [(&str, &str); 10] = [
    (
        "Arrows PgUp/PgDn",
        "move on the grid · detail: ←/→ seek ∓10 s on video, prev/next on images · ↑/↓ prev/next post · PgUp/PgDn prev/next · Home/End first/last",
    ),
    (
        "Enter / Space",
        "open selected post (grid) · play/pause (detail video)",
    ),
    (
        "Esc",
        "close settings · detail: zoom, sheet, back · grid: search back",
    ),
    (
        "Tab or S",
        "toggle tags sheet (detail only; Tab elsewhere cycles focus)",
    ),
    (
        "Ctrl+C / Cmd+C",
        "copy image (detail) · video opens the copy menu (detail) · copy selected post link (grid); in a text field copies text",
    ),
    (
        "Ctrl+Shift+C / Cmd+Shift+C",
        "open the copy menu (detail, image or video)",
    ),
    ("Ctrl+F / Cmd+F or /", "focus search (grid)"),
    ("+ / −, 0", "zoom in/out step · reset to fit (detail)"),
    ("F", "fullscreen (detail video)"),
    ("M / L", "mute / loop (detail video)"),
];

fn shortcut_row(keys: &str, description: &str, theme: &tok::Theme) -> El {
    row()
        .key(format!("shortcut-row-{keys}"))
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            el().min_w(128.0)
                .px(8.0)
                .py(3.0)
                .center()
                .radius(6.0)
                .fill(theme.control_track)
                .child(
                    text(keys.to_owned())
                        .font(type_::MONO_CAPTION)
                        .color(theme.text),
                ),
        )
        .child(
            text(description.to_owned())
                .font(type_::LABEL)
                .color(theme.text_secondary)
                .grow(1.0)
                .min_w(0.0),
        )
}

pub(crate) fn settings_panel(
    shell: &Shell,
    theme: &tok::Theme,
    safe: [f32; 4],
) -> Option<El> {
    if !shell.settings.open {
        return None;
    }
    if env::empty_settings() {
        return Some(
            col().key("settings-panel")
                .w(380.0)
                .padding(16.0)
                .radius(12.0)
                .fill(theme.card),
        );
    }
    let model = shell.model()?;
    let settings = model
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let choice = model.choice();
    let spec = shell.grid.spec;
    // Size to content (capped by the padded modal row): a full-height panel
    // left a large empty area below the last setting on tall screens.
    let max_panel_h = (shell.grid.viewport_height.get() - safe[0] - safe[2] - 24.0).max(160.0);
    let mut panel = col()
        .key("settings-panel")
        .w(380.0)
        .max_h(max_panel_h)
        .padding(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(theme.card)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text("settings").font(type_::TITLE).color(theme.text))
                .child(
                    el().key("settings-close")
                        .role("button")
                        .label("Close settings")
                        .focusable(true)
                        .keyboard_focus_only()
                        .h(28.0)
                        .px(10.0)
                        .center()
                        .radius(7.0)
                        .fill(theme.control_track)
                        .on_press(|s: &mut Shell| s.settings.open = false)
                        .child(
                            text("close")
                                .font(type_::LABEL)
                                .color(theme.text)
                                .a11y_hidden(),
                        ),
                ),
        )
        .child(
            text("source")
                .font(type_::LABEL)
                .color(theme.text_secondary),
        );
    for source in [
        SourceChoice::Fixture,
        SourceChoice::Gelbooru,
        SourceChoice::Sankaku,
    ] {
        panel =
            panel.child(
                row()
                    .key(format!("source-{}", source.stored_id()))
                    .w_full()
                    .h(36.0)
                    .role("button")
                    .label(format!("Use {}", source.label()))
                    .checked(source == choice)
                    .focusable(true)
                    .keyboard_focus_only()
                    .cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut Shell| s.switch_source(source))
                    .child(
                        col()
                            .gap(1.0)
                            .a11y_hidden()
                            .child(text(source.label()).font(type_::LABEL).color(
                                if source == choice {
                                    tok::accent(0, true)
                                } else {
                                    theme.text
                                },
                            ))
                            .child(
                                text(source.description())
                                    .font(type_::MONO_CAPTION)
                                    .color(theme.text_secondary),
                            ),
                    ),
            );
    }
    if choice.kind().is_some() {
        let phase = &shell.settings.auth_phase;
        let stored = model.has_stored_account();
        let (status, status_color) = match phase {
            AuthPhase::SignedIn { user } => (format!("signed in as {user}"), theme.text),
            AuthPhase::SignedOut if stored => (
                "not signed in · saved login kept".to_owned(),
                theme.text_secondary,
            ),
            AuthPhase::SignedOut => ("not signed in".to_owned(), theme.text_secondary),
            AuthPhase::Restoring => (
                "signing in with saved login…".to_owned(),
                theme.text_secondary,
            ),
            AuthPhase::SigningIn => ("signing in…".to_owned(), theme.text_secondary),
            AuthPhase::Failed { reason } => (format!("sign-in failed: {reason}"), theme.text),
        };
        let in_flight = phase.is_in_flight();
        panel = panel
            .child(
                text("account")
                    .font(type_::LABEL)
                    .color(theme.text_secondary),
            )
            .child(
                text(status)
                    .key("account-status")
                    .font(type_::BODY)
                    .color(status_color)
                    .w(340.0)
                    .truncate(),
            )
            .child(
                text_input(&shell.settings.user_field, type_::BODY)
                    .key("account-user")
                    .label("User")
                    .placeholder("user id", theme.text_secondary)
                    .color(theme.text)
                    .h(32.0)
                    .py(7.0)
                    .w(340.0)
                    .px(10.0)
                    .radius(7.0)
                    .fill(theme.control_track)
                    .single_line()
                    .on_edit(|s: &mut Shell| &mut s.settings.user_field),
            )
            .child(
                text_input(&shell.settings.key_field, type_::BODY)
                    .key("account-key")
                    .label("API key")
                    .placeholder("api key", theme.text_secondary)
                    .color(theme.text)
                    .h(32.0)
                    .py(7.0)
                    .w(340.0)
                    .px(10.0)
                    .radius(7.0)
                    .fill(theme.control_track)
                    .single_line()
                    .secure()
                    .on_edit(|s: &mut Shell| &mut s.settings.key_field),
            );
        if choice == SourceChoice::Gelbooru {
            panel = panel.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .items_center()
                    .child(
                        text_input(&shell.settings.paste_field, type_::BODY)
                            .key("account-paste-field")
                            .label("Paste Gelbooru credentials")
                            .placeholder("paste user_id & api_key", theme.text_secondary)
                            .color(theme.text)
                            .h(32.0)
                            .py(7.0)
                            .w(282.0)
                            .px(10.0)
                            .radius(7.0)
                            .fill(theme.control_track)
                            .single_line()
                            .secure()
                            .on_edit(|s: &mut Shell| &mut s.settings.paste_field),
                    )
                    .child(action_chip(
                        "account-paste",
                        "paste",
                        false,
                        theme,
                        |s: &mut Shell| s.paste_account(),
                    )),
            );
        }
        let mut actions = row().gap(6.0).items_center().child(action_chip(
            "account-signin",
            if in_flight { "signing in…" } else { "sign in" },
            false,
            theme,
            |s: &mut Shell| s.sign_in(),
        ));
        if matches!(phase, AuthPhase::SignedIn { .. }) {
            actions = actions.child(action_chip(
                "account-signout",
                "sign out",
                false,
                theme,
                |s: &mut Shell| s.sign_out(),
            ));
        } else if stored {
            actions = actions.child(action_chip(
                "account-forget",
                "forget saved login",
                false,
                theme,
                |s: &mut Shell| s.forget_saved_login(),
            ));
        }
        panel = panel.child(actions);
        if !shell.settings.notice.is_empty() {
            panel = panel.child(
                text(shell.settings.notice.clone())
                    .key("account-notice")
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .w(340.0)
                    .truncate(),
            );
        }
    }
    panel = panel
        .child(
            text("layout")
                .font(type_::LABEL)
                .color(theme.text_secondary),
        )
        .child(
            row()
                .gap(6.0)
                .child(action_chip(
                    "layout-waterfall",
                    "waterfall",
                    shell.grid.mode == GridMode::Waterfall,
                    theme,
                    |s: &mut Shell| {
                        if s.grid.mode != GridMode::Waterfall {
                            s.toggle_layout();
                        }
                    },
                ))
                .child(action_chip(
                    "layout-justified",
                    "justified",
                    shell.grid.mode == GridMode::Justified,
                    theme,
                    |s: &mut Shell| {
                        if s.grid.mode != GridMode::Justified {
                            s.toggle_layout();
                        }
                    },
                )),
        )
        .child(slider_row(
            "tile width",
            format!("{} px", spec.tile_width as u32),
            "tile-slider",
            spec.tile_width,
            160.0,
            420.0,
            1.0,
            theme,
            |s, value| s.set_tile_width(value),
        ))
        .child(slider_row(
            "row height",
            format!("{} px", spec.row_height as u32),
            "row-slider",
            spec.row_height,
            140.0,
            360.0,
            1.0,
            theme,
            |s, value| s.set_row_height(value),
        ))
        .child(slider_row(
            "posts per page",
            format!("{} posts", model.page_size()),
            "page-size-slider",
            page_size_index(settings.page_size) as f32,
            0.0,
            (PAGE_SIZE_OPTIONS.len() - 1) as f32,
            1.0,
            theme,
            |s, value| s.set_page_size_index(value),
        ));
    // Drag-to-scroll is a desktop mouse affordance; on Android it would
    // claim the touch pan instead of scrolling, so don't offer it there.
    if !cfg!(target_os = "android") {
        panel = panel.child(toggle(
            "drag-toggle",
            "drag to scroll",
            shell.grid.drag.enabled.get(),
            theme,
            |s| s.toggle_drag_scroll(),
        ));
    }
    panel = panel.child(toggle(
            "edge-paging-toggle",
            "page at zoom edge",
            settings.edge_paging,
            theme,
            |s| s.toggle_edge_paging(),
        ))
        .child(toggle(
            "bottom-ui-toggle",
            "controls at bottom",
            settings.bottom_ui,
            theme,
            |s| s.toggle_bottom_ui(),
        ))
        .child(toggle(
            "thumb-fade-toggle",
            "fade in thumbnails",
            settings.thumb_fade,
            theme,
            |s| s.toggle_thumb_fade(),
        ))
        .child(toggle(
            "animate-thumbs-toggle",
            "animate thumbnails",
            settings.animate_thumbs,
            theme,
            |s| s.toggle_animate_thumbs(),
        ))
        .child(toggle(
            "prefetch-thumbs-toggle",
            "prefetch thumbnails",
            settings.prefetch_thumbs,
            theme,
            |s| s.toggle_prefetch_thumbs(),
        ))
        .child(toggle(
            "tile-overlays-toggle",
            "tile overlays",
            settings.tile_overlays,
            theme,
            |s| s.toggle_tile_overlays(),
        ))
        .child(toggle(
            "rounded-tiles-toggle",
            "rounded tiles",
            settings.rounded_tiles,
            theme,
            |s| s.toggle_rounded_tiles(),
        ))
        .child(toggle(
            "frosted-glass-toggle",
            "frosted glass",
            settings.frosted_glass,
            theme,
            |s| s.toggle_frosted_glass(),
        ))
        .child(toggle(
            "detail-background-toggle",
            "detail background",
            settings.detail_background,
            theme,
            |s| s.toggle_detail_background(),
        ))
        .child(toggle(
            "sheet-opaque-toggle",
            "opaque sheet",
            settings.sheet_opaque,
            theme,
            |s| s.toggle_sheet_opaque(),
        ))
        .child(slider_row(
            "neighbor preload",
            format!("{} posts", settings.preload_neighbors),
            "preload-slider",
            settings.preload_neighbors as f32,
            0.0,
            5.0,
            1.0,
            theme,
            |s, value| s.set_preload_neighbors(value),
        ))
        .child(slider_row(
            "large image gate",
            if settings.large_image_mb == 0 {
                "off".to_owned()
            } else {
                format!("{} MB", settings.large_image_mb)
            },
            "large-gate-slider",
            settings.large_image_mb as f32,
            0.0,
            100.0,
            5.0,
            theme,
            |s, value| s.set_large_image_mb(value),
        ))
        .child(text("video").font(type_::LABEL).color(theme.text_secondary))
        .child(slider_row(
            "volume",
            format!("{}%", settings.video_volume),
            "volume-slider",
            settings.video_volume as f32,
            0.0,
            100.0,
            1.0,
            theme,
            |s, value| s.set_volume(value),
        ))
        .child(toggle(
            "video-mute",
            "mute",
            settings.video_muted,
            theme,
            |s| s.toggle_muted(),
        ))
        .child(toggle(
            "video-loop",
            "loop",
            settings.video_loop,
            theme,
            |s| s.toggle_loop(),
        ))
        .child(toggle("hud-toggle", "hud", settings.perf_hud, theme, |s| {
            s.toggle_hud()
        }));
    // Clone-blur ambience runs on both platforms (its default differs:
    // on on desktop, off on Android until device-measured — see
    // `default_video_ambience` in core config), so the toggle shows
    // everywhere and controls both.
    panel = panel.child(toggle(
        "video-ambience-toggle",
        "video ambience",
        settings.video_ambience,
        theme,
        |s| s.toggle_video_ambience(),
    ));
    // Desktop keyboard bindings (state::shortcuts). Listed exactly as
    // implemented; absent on Android, where there is no keyboard.
    if !cfg!(target_os = "android") {
        panel = panel.child(
            text("keyboard shortcuts")
                .key("shortcuts-section")
                .font(type_::LABEL)
                .color(theme.text_secondary),
        );
        for (keys, description) in SHORTCUT_ROWS {
            panel = panel.child(shortcut_row(keys, description, theme));
        }
    }
    panel = panel
        .child(text("cache").font(type_::LABEL).color(theme.text_secondary))
        .child(
            text(model.cache_root.display().to_string())
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .truncate(),
        )
        .child(
            row()
                .w_full()
                .justify_center()
                .gap(6.0)
                .items_center()
                .child(
                    text(format!("{}", format_bytes(shell.settings.cache_bytes)))
                        .font(type_::LABEL)
                        .color(theme.text),
                )
                .child(action_chip("cache-scan", "rescan", false, theme, |s| {
                    s.scan_cache()
                }))
                .child(action_chip(
                    "cache-clear",
                    if shell.settings.cache_clear_armed {
                        "clear?"
                    } else {
                        "clear"
                    },
                    shell.settings.cache_clear_armed,
                    theme,
                    |s| s.clear_cache_click(),
                )),
        )
        .child(
            text(format!("build {}", crate::build_stamp()))
                .key("build-stamp")
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .truncate(),
        );
    Some(modal_layer(
        "settings-layer",
        "settings-scrim",
        "Settings",
        panel,
        "settings",
        theme,
        safe,
        |s: &mut Shell| s.settings.open = false,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use leafbooru_core::config::{SOURCE_GELBOORU, StoredSettings};
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use serde_json::Value;

    use crate::model::AppModel;
    use crate::state::{AuthPhase, Shell};
    use crate::tests::TestEnv;
    use crate::view::view;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn find_a11y<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn has_state(node: &Value, state: &str) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|value| value == state))
    }

    fn open_settings(rt: &mut Runtime<Shell>) {
        rt.update(|shell, _| shell.open_settings());
        frame(rt, 2);
    }

    fn gelbooru_model(env: &TestEnv, user: &str, key: &str) -> Arc<AppModel> {
        let mut settings = StoredSettings::default();
        settings.source = SOURCE_GELBOORU.to_owned();
        settings.gelbooru.user = user.to_owned();
        settings.gelbooru.key = key.to_owned();
        Arc::new(
            AppModel::with_paths(settings, env.config_path(), env.cache_root())
                .expect("gelbooru model"),
        )
    }

    #[test]
    fn settings_modal_prunes_background() {
        let env = TestEnv::new("modal-prunes");
        let mut rt = Runtime::new(
            env.shell_with_posts(20),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 3);
        let tile_key = rt
            .state
            .test_item_keys()
            .into_iter()
            .next()
            .expect("the grid mounts a tile");
        assert!(
            find_a11y(&rt.accessibility_json(), &tile_key).is_some(),
            "{tile_key} is in the tree before the modal opens"
        );

        open_settings(&mut rt);
        let tree = rt.accessibility_json();
        assert!(
            find_a11y(&tree, &tile_key).is_none(),
            "{tile_key} must be pruned while the settings modal is open"
        );
        let panel = find_a11y(&tree, "settings-panel").expect("the dialog panel is in the tree");
        assert_eq!(panel["role"], "dialog");
        assert_eq!(panel["name"], "Settings");
        assert!(
            has_state(panel, "modal"),
            "the dialog reports the modal state: {panel}"
        );
    }

    #[test]
    fn settings_escape_works_with_search_focus() {
        let env = TestEnv::new("escape-search");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 2);
        let (x, y) = rt.find("query").expect("the search field shows");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        frame(&mut rt, 2);
        assert_eq!(
            rt.presented_focus_key(),
            Some("query"),
            "the search field owns focus"
        );

        open_settings(&mut rt);
        assert!(rt.state.settings.open);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);
        assert!(
            !rt.state.settings.open,
            "Escape closes settings with the search field focused"
        );
        assert!(
            find_a11y(&rt.accessibility_json(), "settings-panel").is_none(),
            "the dialog leaves the accessibility tree"
        );
        assert_eq!(
            rt.presented_focus_key(),
            Some("settings"),
            "focus returns to the settings trigger"
        );
    }

    #[test]
    fn controls_are_tab_reachable() {
        let env = TestEnv::new("controls-focusable");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        open_settings(&mut rt);

        let elements = rt.elements();
        for key in [
            "settings-close",
            "source-fixture",
            "source-gelbooru",
            "source-sankaku",
            "tile-slider",
            "row-slider",
            "page-size-slider",
            "drag-toggle",
            "edge-paging-toggle",
            "thumb-fade-toggle",
            "animate-thumbs-toggle",
            "prefetch-thumbs-toggle",
            "tile-overlays-toggle",
            "rounded-tiles-toggle",
            "frosted-glass-toggle",
            "volume-slider",
            "video-mute",
            "video-loop",
            "hud-toggle",
            "cache-scan",
            "cache-clear",
        ] {
            let element = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} is mounted"));
            assert!(element.focusable, "{key} is a Tab stop");
        }

        let controls = [
            "settings-close",
            "source-fixture",
            "source-gelbooru",
            "source-sankaku",
            "layout-waterfall",
            "layout-justified",
            "tile-slider",
            "row-slider",
            "page-size-slider",
            "drag-toggle",
            "edge-paging-toggle",
            "bottom-ui-toggle",
            "thumb-fade-toggle",
            "animate-thumbs-toggle",
            "prefetch-thumbs-toggle",
            "tile-overlays-toggle",
            "rounded-tiles-toggle",
            "frosted-glass-toggle",
            "preload-slider",
            "large-gate-slider",
            "volume-slider",
            "video-mute",
            "video-loop",
            "hud-toggle",
            "cache-scan",
            "cache-clear",
        ];
        let mut focused = Vec::new();
        for _ in 0..12 {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            frame(&mut rt, 1);
            focused.extend(rt.presented_focus_key().map(str::to_owned));
        }
        assert!(
            focused.iter().all(|key| controls.contains(&key.as_str())),
            "Tab stays inside the settings dialog: {focused:?}"
        );
        assert!(
            focused
                .iter()
                .any(|key| key.contains("slider") || key.contains("toggle")),
            "Tab reaches the sliders and switches: {focused:?}"
        );
    }

    #[test]
    fn gelbooru_paste_fills_fields() {
        let env = TestEnv::new("account-paste");
        let model = gelbooru_model(&env, "", "");
        let mut shell = Shell::with_model(Ok(model));
        shell.open_settings();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 2);
        assert!(rt.find("account-paste").is_some(), "the paste action shows");
        assert!(
            rt.find("account-signin").is_some(),
            "the sign-in action shows"
        );
        assert!(
            rt.find("account-save").is_none(),
            "saving is part of sign in now"
        );
        assert!(
            rt.find("account-signout").is_none(),
            "sign out is only offered for a live session"
        );

        rt.update(|shell, _| {
            shell.settings.paste_field.text = "&user_id=42&api_key=sekrit-key".to_owned();
            shell.paste_account();
        });
        frame(&mut rt, 2);

        assert_eq!(rt.state.settings.user_field.text, "42");
        assert_eq!(rt.state.settings.key_field.text, "sekrit-key");
        assert_eq!(rt.state.settings.auth_status, "pasted");
        assert!(
            rt.state.settings.paste_field.text.is_empty(),
            "the paste scratch field is cleared"
        );
        let tree = rt.accessibility_json().to_string();
        assert!(
            !tree.contains("sekrit-key"),
            "the key never reaches the accessibility tree"
        );

        rt.update(|shell, _| {
            shell.settings.paste_field.text = "nothing useful".to_owned();
            shell.paste_account();
        });
        frame(&mut rt, 1);
        assert_eq!(
            rt.state.settings.auth_status,
            "paste needs user_id and api_key"
        );
        assert_eq!(
            rt.state.settings.user_field.text, "42",
            "a failed paste keeps the fields"
        );
    }

    #[test]
    fn account_panel_reports_the_session_state() {
        let env = TestEnv::new("account-status");
        let model = gelbooru_model(&env, "", "");
        let mut shell = Shell::with_model(Ok(model));
        shell.open_settings();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 2);

        let tree = rt.accessibility_json();
        assert!(find_a11y(&tree, "account-signin").is_some());
        assert!(find_a11y(&tree, "account-save").is_none());
        assert!(find_a11y(&tree, "account-signout").is_none());
        let status = find_a11y(&tree, "account-status").expect("account status");
        assert_eq!(status["name"], "not signed in");

        rt.update(|shell, _| {
            shell.settings.auth_phase = AuthPhase::SignedIn {
                user: "42".to_owned(),
            };
        });
        frame(&mut rt, 2);
        let tree = rt.accessibility_json();
        let status = find_a11y(&tree, "account-status").expect("account status");
        assert_eq!(status["name"], "signed in as 42");
        assert!(
            find_a11y(&tree, "account-signout").is_some(),
            "a live session offers sign out"
        );

        rt.update(|shell, _| {
            shell.settings.auth_phase = AuthPhase::Restoring;
        });
        frame(&mut rt, 2);
        assert_eq!(
            find_a11y(&rt.accessibility_json(), "account-status")
                .expect("account status")["name"],
            "signing in with saved login…"
        );

        rt.update(|shell, _| {
            shell.settings.auth_phase = AuthPhase::Failed {
                reason: "login rejected".to_owned(),
            };
        });
        frame(&mut rt, 2);
        let name = find_a11y(&rt.accessibility_json(), "account-status").expect("account status")
            ["name"]
            .as_str()
            .expect("a status label")
            .to_owned();
        assert!(
            name.contains("login rejected"),
            "the failure reason is visible: {name}"
        );
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn shortcuts_section_lists_implemented_bindings_on_desktop() {
        let env = TestEnv::new("shortcuts-section");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 2);
        assert!(
            rt.find("shortcuts-section").is_none(),
            "no shortcuts section while settings are closed"
        );

        open_settings(&mut rt);
        assert!(
            rt.find("shortcuts-section").is_some(),
            "desktop settings list the keyboard shortcuts"
        );
        for row in [
            "Ctrl+C / Cmd+C",
            "Ctrl+Shift+C / Cmd+Shift+C",
            "Tab or S",
            "Ctrl+F / Cmd+F or /",
            "+ / −, 0",
        ] {
            assert!(
                rt.find(&format!("shortcut-row-{row}")).is_some(),
                "binding row {row} is listed"
            );
        }
        let tree = rt.accessibility_json().to_string();
        for needle in ["video opens the copy menu", "toggle tags sheet", "focus search (grid)"] {
            assert!(tree.contains(needle), "the list describes {needle:?}");
        }
    }

    #[test]
    fn sign_out_clears_session_keeps_fields() {
        let env = TestEnv::new("account-signout");
        let model = gelbooru_model(&env, "42", "sekrit-key");
        model.authenticate().expect("Gelbooru login is local");
        assert!(model.is_authenticated(), "the test starts signed in");
        let mut shell = Shell::with_model(Ok(model.clone()));
        shell.open_settings();
        assert_eq!(shell.settings.user_field.text, "42");

        shell.sign_out();

        assert!(!model.is_authenticated(), "sign out drops the live session");
        let stored = model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .account(SOURCE_GELBOORU)
            .clone();
        assert_eq!(stored.user, "42", "the stored account survives");
        assert_eq!(stored.key, "sekrit-key", "the stored key survives");
        assert_eq!(shell.settings.user_field.text, "42");
        assert_eq!(shell.settings.key_field.text, "sekrit-key");
        assert_eq!(shell.settings.auth_status, "signed out");
    }
}
