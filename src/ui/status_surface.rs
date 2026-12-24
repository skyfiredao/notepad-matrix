use super::*;

#[derive(Clone, Copy)]
pub(super) enum StatusMenu {
    Language,
    Eol,
    Encoding,
}

impl MatrixWindow {
    pub(super) fn open_status_menu(
        &mut self,
        target: StatusMenu,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.file_busy
            || self.close_dialog
            || self.save_all_dialog
            || self.batch_editing_blocked()
        {
            return;
        }
        let event = match target {
            StatusMenu::Eol => MenuEvent::OpenSubmenu("edit-menu-eol"),
            StatusMenu::Language | StatusMenu::Encoding => {
                let selector = match target {
                    StatusMenu::Language => "language-menu-trigger",
                    _ => "encoding-menu-trigger",
                };
                let Some(root) = self
                    .menu_bar
                    .definitions()
                    .iter()
                    .position(|definition| definition.selector == selector)
                else {
                    return;
                };
                MenuEvent::OpenRoot(root)
            }
        };
        self.menu_input(event, window, cx);
        if self.menu_bar.mode() == MenuMode::Open {
            self.menu_ui.anchor = Some(position);
            self.menu_ui.submenu_only = matches!(target, StatusMenu::Eol);
            cx.notify();
        }
    }

    pub(super) fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = self.native_locale();
        let localized = |id, fallback| crate::localization::localized_string(&locale, id).unwrap_or(fallback);
        let count = |value: usize| {
            let digits = value.to_string();
            let mut result = String::new();
            for (index, digit) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index).is_multiple_of(3) {
                    result.push(',');
                }
                result.push(digit);
            }
            result
        };
        let snapshot = self.editor().document().byte_snapshot();
        let tab_width = self.workspace.active_tab_width();
        let (size_text, position_text) =
            match crate::status::measure_selections_bytes(&snapshot, &self.editor().selections(), tab_width) {
                Ok(status) => {
                    let selection = if status.selection_count <= 1 && !status.is_rectangular {
                        if status.selected_chars == 0 {
                            format!("{}{}", localized("statusbar-Pos", "Pos: "), count(status.position))
                        } else {
                            format!(
                                "{}{} | {}",
                                localized("statusbar-Sel", "Sel: "),
                                count(status.selected_chars),
                                count(status.selected_lines)
                            )
                        }
                    } else if status.is_rectangular {
                        let op = if status.rect_uniform_width { " = " } else { " -> " };
                        format!(
                            "{}{}x{}{}{}",
                            localized("statusbar-Sel", "Sel: "),
                            count(status.selection_count),
                            count(status.rect_max_width),
                            op,
                            count(status.selected_chars)
                        )
                    } else {
                        let lines_text = if status.selected_lines_truncated {
                            "...".to_owned()
                        } else {
                            count(status.selected_lines)
                        };
                        format!(
                            "{} {} : {} | {}",
                            localized("statusbar-Sel-number", "Sel"),
                            count(status.selection_count),
                            count(status.selected_chars),
                            lines_text
                        )
                    };
                    (
                        localized("statusbar-length-lines", "length: $STR_REPLACE1$    lines: $STR_REPLACE2$")
                            .replace("$STR_REPLACE1$", &count(status.bytes))
                            .replace("$STR_REPLACE2$", &count(status.lines)),
                        format!(
                            "{}    {}",
                            localized("statusbar-Ln-Col", "Ln: $STR_REPLACE1$    Col: $STR_REPLACE2$")
                                .replace("$STR_REPLACE1$", &count(status.line))
                                .replace("$STR_REPLACE2$", &count(status.column)),
                            selection
                        ),
                    )
                }
                Err(error) => ("Status unavailable".into(), error.to_string()),
            };
        let format = match self.workspace.active().byte_code_page() {
            Some(crate::files::ByteFormatCodePage::Unspecified) => "ANSI",
            Some(crate::files::ByteFormatCodePage::CodePage(codepage)) => crate::codepages::GROUPS
                .iter()
                .flat_map(|group| group.entries)
                .find(|entry| entry.codepage == codepage)
                .map_or("ANSI", |entry| entry.label),
            None => match self.workspace.active().format() {
                crate::files::UnicodeFormat::Utf8(crate::files::Utf8Format::Plain) => "UTF-8",
                crate::files::UnicodeFormat::Utf8(crate::files::Utf8Format::Bom) => "UTF-8-BOM",
                crate::files::UnicodeFormat::Utf16LeBom => "UTF-16 LE BOM",
                crate::files::UnicodeFormat::Utf16BeBom => "UTF-16 BE BOM",
            },
        };
        let eol = match self.editor().line_ending() {
            crate::input::LineEnding::CrLf => "Windows (CR LF)",
            crate::input::LineEnding::Lf => "Unix (LF)",
            crate::input::LineEnding::Cr => "Macintosh (CR)",
        };
        let typing_mode = if self.editor().overwrite() {
            "OVR"
        } else {
            "INS"
        };
        let panel = |id: &'static str,
                     label: String,
                     text: String,
                     action: Option<Box<dyn gpui::Action>>| {
            let interactive = action.is_some();
            let context_menu = match id {
                "status-language" => Some(StatusMenu::Language),
                "status-eol" => Some(StatusMenu::Eol),
                "status-encoding" => Some(StatusMenu::Encoding),
                _ => None,
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Status)
                .aria_label(label)
                .when(interactive, |panel| {
                    panel.aria_description(if id == "status-insert-mode" {
                        "Click to toggle insert/overwrite mode"
                    } else {
                        "Double-click to open"
                    })
                })
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .px(px(2.))
                .when(id == "status-language", |panel| {
                    panel.flex_grow(1.).flex_shrink(1.).flex_basis(px(120.)).min_w(px(40.))
                })
                .when(id == "status-document-size", |panel| {
                    panel.flex_shrink(1.).flex_basis(px(220.)).max_w(px(220.)).min_w(px(48.))
                })
                .when(id == "status-position", |panel| {
                    panel.flex_shrink(1.).flex_basis(px(260.)).max_w(px(260.)).min_w(px(48.))
                })
                .when(id == "status-eol", |panel| {
                    panel.flex_shrink(1.).flex_basis(px(110.)).max_w(px(110.)).min_w(px(36.))
                })
                .when(id == "status-encoding", |panel| {
                    panel.flex_shrink(1.).flex_basis(px(120.)).max_w(px(120.)).min_w(px(40.))
                })
                .when(id == "status-insert-mode", |panel| {
                    panel.flex_shrink(1.).flex_basis(px(45.)).max_w(px(45.)).min_w(px(32.))
                })
                .border_l_1()
                .border_color(rgb(if self.dark { 0x646464 } else { 0xa0a0a0 }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseUpEvent, window, cx| {
                        if let Some(target) = context_menu {
                            view.open_status_menu(target, event.position, window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_click(
                    cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                        let clicks = if id == "status-insert-mode" { 1 } else { 2 };
                        if event.click_count() == clicks {
                            if let Some(target) = context_menu {
                                view.open_status_menu(target, event.position(), window, cx);
                            } else if let Some(action) = &action {
                                window.dispatch_action(action.boxed_clone(), cx);
                            }
                        }
                        cx.stop_propagation();
                    }),
                )
                .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().child(text))
        };
        div()
            .id("status-bar")
            .debug_selector(|| "status-bar".into())
            .role(Role::Status)
            .aria_label("Status bar")
            .w_full()
            .h(px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(rgb(if self.dark { 0xe0e0e0 } else { 0x000000 }))
            .bg(rgb(if self.dark { 0x2b2b2b } else { 0xf0f0f0 }))
            .border_t_1()
            .border_color(rgb(if self.dark { 0x646464 } else { 0xa0a0a0 }))
            .child(panel(
                "status-language",
                match self.workspace.active().language() {
                    crate::syntax::Language::UserDefined(id) => match self.udl.registry.definition(id) {
                        Some(definition) => format!("User Defined language file - {}", definition.name),
                        None => "User Defined file".into(),
                    },
                    other => other.description().into(),
                },
                match self.workspace.active().language() {
                    crate::syntax::Language::UserDefined(id) => match self.udl.registry.definition(id) {
                        Some(definition) => format!("User Defined language file - {}", definition.name),
                        None => "User Defined file".into(),
                    },
                    other => other.description().into(),
                },
                Some(Box::new(OpenLanguageMenu)),
            ))
            .child(panel(
                "status-document-size",
                size_text.clone(),
                size_text,
                Some(Box::new(ShowSummary)),
            ))
            .child(panel(
                "status-position",
                position_text.clone(),
                position_text,
                Some(Box::new(ShowGoTo)),
            ))
            .child(panel(
                "status-eol",
                format!("Line endings: {eol}"),
                eol.into(),
                Some(Box::new(OpenEolMenu)),
            ))
            .child(panel(
                "status-encoding",
                format!("Encoding: {format}"),
                format.into(),
                Some(Box::new(OpenEncodingMenu)),
            ))
            .child(panel(
                "status-insert-mode",
                format!("Typing mode: {typing_mode}"),
                typing_mode.into(),
                Some(Box::new(ToggleOverwrite)),
            ))
            .child(
                div()
                    .id("status-resize-indicator")
                    .w(px(24.))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_end()
                    .justify_end()
                    .text_color(rgb(0x909090))
                    .child("◢"),
            )
            .into_any_element()
    }
}
