use super::*;

impl MatrixWindow {
    pub(super) fn mime_transform(
        &mut self,
        operation: crate::mime::MimeOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.mime_enabled
            || self.file_busy
            || self.close_dialog
            || self.save_all_dialog
            || self.batch_editing_blocked()
        {
            return;
        }
        let selections = self.editor().selections();
        if selections.ranges().iter().all(|range| range.selection.range().is_empty()) {
            return;
        }
        if self.editor().marked_range().is_some() {
            self.notify_editor_error(
                "MIME transform during active composition is not implemented yet".into(),
                cx,
            );
            return;
        }
        let mut bytes = self.editor().document().byte_snapshot();
        let mut order: Vec<_> = (0..selections.ranges().len()).collect();
        order.sort_by_key(|&index| selections.ranges()[index].selection.range().start);
        let mut replacements = Vec::with_capacity(order.len());
        for &index in &order {
            let range = selections.ranges()[index].selection.range();
            if range.is_empty() {
                replacements.push((index, range, None));
                continue;
            }
            let selected = match bytes.slice(range.start.0..range.end.0) {
                Ok(slice) => slice.to_vec(),
                Err(error) => {
                    self.notify_editor_error(error.to_string(), cx);
                    return;
                }
            };
            match crate::mime::transform_bytes(&selected, operation) {
                Ok(text) => replacements.push((index, range, Some(text.into_bytes()))),
                Err(error) => {
                    self.notify_editor_error(error.to_string(), cx);
                    return;
                }
            }
        }
        let mut next_selections = selections.clone();
        let mut edits = crate::editor::LineEdits::default();
        let mut shift = 0isize;
        let mut converted_spans = Vec::new();
        for (index, range, converted) in replacements {
            let Some(converted) = converted else { continue; };
            let start = match range.start.0.checked_add_signed(shift) {
                Some(value) => value,
                None => {
                    self.editor_changed(Err(crate::editor::EditError::InvalidRange), window, cx);
                    return;
                }
            };
            let end = match range.end.0.checked_add_signed(shift) {
                Some(value) => value,
                None => {
                    self.editor_changed(Err(crate::editor::EditError::InvalidRange), window, cx);
                    return;
                }
            };
            if let Err(error) = edits.change_bytes(&mut bytes, start..end, &converted) {
                self.editor_changed(Err(error), window, cx);
                return;
            }
            let old_len = end - start;
            let new_len = converted.len();
            next_selections.map_edit(start, old_len, 0);
            next_selections.map_edit(start, 0, new_len);
            shift += new_len as isize - old_len as isize;
            converted_spans.push((index, start, new_len));
        }
        let mut final_ranges = next_selections.ranges().to_vec();
        for (index, start, new_len) in converted_spans {
            final_ranges[index].selection = Selection {
                anchor: ByteOffset(start),
                head: ByteOffset(start + new_len),
            };
            final_ranges[index].anchor_virtual = 0;
            final_ranges[index].head_virtual = 0;
        }
        let result = self
            .editor_mut()
            .commit_prepared_bytes(bytes, next_selections, edits)
            .map(|()| {
                self.editor_mut()
                    .document_mut()
                    .set_multi_selection_ranges(&final_ranges);
            });
        self.editor_changed(result, window, cx);
        self.editor_focus.focus(window, cx);
    }
}
