use super::*;

impl MatrixWindow {
    pub(super) fn start_html_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.html_export_enabled
            || self.file_busy
            || self.close_dialog
            || self.save_all_dialog
            || self.batch_editing_blocked()
        {
            return;
        }
        if self.editor().marked_range().is_some() {
            self.notify_editor_error(
                "HTML export during active composition is not implemented yet".into(),
                cx,
            );
            return;
        }
        let directory = self
            .disk_file()
            .and_then(|file| file.path().parent())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = format!("{}.html", self.workspace.active().name());
        let prompt = cx.prompt_for_new_path(&directory, Some(&suggested));
        let executor = cx.background_executor().clone();
        self.file_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let selected = match prompt.await {
                Ok(Ok(path)) => Ok(path),
                Ok(Err(error)) => Err(io::Error::other(error.to_string())),
                Err(error) => Err(io::Error::other(format!(
                    "HTML export path chooser disconnected: {error}"
                ))),
            };
            let result = match selected {
                Ok(Some(path)) => {
                    let inputs = view.update_in(cx, |view, _, _| {
                        let rope = view.editor().display_snapshot();
                        let language = view.workspace.active().language();
                        let profile = view.editor_style_profile();
                        let tab_width = view.workspace.active_tab_width();
                        let zoom_delta = view.editor_zoom_delta();
                        let dark = view.dark;
                        let style_config = view.style_config.config.clone();
                        let udl = match language {
                            crate::syntax::Language::UserDefined(id) => view.udl.registry.definition(id).cloned(),
                            _ => None,
                        };
                        (rope, language, profile, tab_width, zoom_delta, dark, style_config, udl)
                    });
                    match inputs {
                        Ok((rope, language, profile, tab_width, zoom_delta, dark, style_config, udl)) => {
                            executor
                                .spawn(async move {
                                    let text = rope.to_string();
                                    let exported = match language {
                                        crate::syntax::Language::Builtin(id) => match crate::languages::catalog()
                                            .map_err(|error| crate::html_export::HtmlExportError::Builtin(error.to_string()))
                                            .and_then(|catalog| {
                                                catalog.by_id(id).ok_or(crate::html_export::HtmlExportError::MissingDefinition(u64::from(id)))
                                            }) {
                                            Ok(definition) => {
                                                let effective = style_config.effective_language(definition, dark);
                                                crate::html_export::serialize_builtin_definition_html_with_resolver(
                                                    &text,
                                                    &effective,
                                                    tab_width,
                                                    |style_id| {
                                                        style_config.appearance(
                                                            Some(&effective),
                                                            style_id,
                                                            dark,
                                                            &profile,
                                                            zoom_delta,
                                                        )
                                                    },
                                                )
                                            }
                                            Err(error) => Err(error),
                                        },
                                        crate::syntax::Language::UserDefined(id) => match udl.as_ref() {
                                            Some(definition) => crate::html_export::serialize_udl_html_with_profile(
                                                &text,
                                                definition,
                                                tab_width,
                                                &profile,
                                                zoom_delta,
                                            ),
                                            None => Err(crate::html_export::HtmlExportError::MissingDefinition(id)),
                                        },
                                        _ => crate::html_export::serialize_html_with_profile(
                                            &text, language, dark, tab_width, &profile,
                                        ),
                                    };
                                    let html = exported.map_err(|error| io::Error::other(error.to_string()))?;
                                    let snapshot = crate::editor::Document::new(&html).save_snapshot();
                                    crate::files::DiskFile::save_as_unicode(
                                        &path,
                                        &snapshot,
                                        crate::files::UnicodeFormat::Utf8(crate::files::Utf8Format::Plain),
                                        crate::files::OverwritePolicy::Confirmed,
                                    )
                                    .map(Some)
                                })
                                .await
                        }
                        Err(error) => Err(io::Error::other(error.to_string())),
                    }
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.file_busy = false;
                match result {
                    Ok(Some(_)) => view.editor_error = None,
                    Ok(None) => {}
                    Err(error) => {
                        view.notify_editor_error(format!("HTML export failed: {error}"), cx)
                    }
                }
                view.editor_focus.focus(window, cx);
                cx.notify();
            }) {
                eprintln!("HTML export completion could not reach its window: {error}");
            }
        })
        .detach();
    }
}
