use crate::editor::{EditError, Selection};
use ropey::{LineType, Rope};

pub struct DocumentStatus {
    pub bytes: usize,
    pub lines: usize,
    pub line: usize,
    pub column: usize,
    pub position: usize,
    pub selected_chars: usize,
    pub selected_lines: usize,
    pub selection_count: usize,
    pub is_rectangular: bool,
    pub rect_max_width: usize,
    pub rect_uniform_width: bool,
    pub selected_lines_truncated: bool,
}

pub struct DocumentSummary {
    pub bytes: usize,
    pub characters: usize,
    pub words: usize,
    pub lines: usize,
    pub selected_characters: usize,
    pub selected_bytes: usize,
    pub selection_ranges: usize,
}

impl DocumentSummary {
    pub fn description(&self) -> String {
        fn count(value: usize) -> String {
            let digits = value.to_string();
            let mut result = String::new();
            for (index, digit) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index).is_multiple_of(3) {
                    result.push(',');
                }
                result.push(digit);
            }
            result
        }
        format!(
            "Characters (without line endings): {}\nWords: {}\nLines: {}\nDocument length: {}\n{} selected characters ({} bytes) in {} ranges",
            count(self.characters),
            count(self.words),
            count(self.lines),
            count(self.bytes),
            count(self.selected_characters),
            count(self.selected_bytes),
            count(self.selection_ranges)
        )
    }
}

pub fn summarize(
    text: &Rope,
    selection: Selection,
    unicode_mode: crate::files::UnicodeFormat,
    line_ending: crate::input::LineEnding,
) -> Result<DocumentSummary, EditError> {
    let status = measure(text, selection, 4)?;
    let range = selection.range();
    let mut characters = 0;
    let mut words = 0;
    let mut in_word = false;
    let delimiters = " \t\\.,;:!?()+\r\n-*/=][{}&~\"'`|@$%<>^";
    for ch in text.chars() {
        if ch != '\r' && ch != '\n' {
            characters += 1;
        }
        let word = !delimiters.contains(ch);
        if word && !in_word {
            words += 1;
        }
        in_word = word;
    }
    let mut selected_characters = text
        .slice(range.start.0..range.end.0)
        .chars()
        .filter(|ch| *ch != '\r' && *ch != '\n')
        .count();
    if matches!(
        unicode_mode,
        crate::files::UnicodeFormat::Utf16LeBom | crate::files::UnicodeFormat::Utf16BeBom
    ) {
        let eol_bytes = line_ending.as_str().len();
        characters = status.bytes.saturating_sub((status.lines - 1) * eol_bytes);
        let selected_line_breaks = text.byte_to_line_idx(range.end.0, LineType::LF_CR)
            - text.byte_to_line_idx(range.start.0, LineType::LF_CR);
        selected_characters = (range.end.0 - range.start.0)
            .wrapping_sub(selected_line_breaks * eol_bytes)
            .wrapping_mul(2);
    }
    Ok(DocumentSummary {
        bytes: status.bytes,
        characters,
        words,
        lines: status.lines,
        selected_characters,
        selected_bytes: range.end.0 - range.start.0,
        selection_ranges: usize::from(!range.is_empty()),
    })
}

pub fn measure(
    text: &Rope,
    selection: Selection,
    tab_width: usize,
) -> Result<DocumentStatus, EditError> {
    let range = selection.range();
    if range.end.0 > text.len() {
        return Err(EditError::InvalidRange);
    }
    if !text.is_char_boundary(range.start.0) || !text.is_char_boundary(range.end.0) {
        return Err(EditError::InvalidBoundary);
    }
    let row = text.byte_to_line_idx(selection.head.0, LineType::LF_CR);
    let start = text.line_to_byte_idx(row, LineType::LF_CR);
    let mut column = 0;
    let width = tab_width.max(1);
    for ch in text.slice(start..selection.head.0).chars() {
        if ch == '\t' {
            column += width - column % width;
        } else if ch == '\r' || ch == '\n' {
            break;
        } else {
            column += 1;
        }
    }
    let selected_lines = if range.is_empty() {
        0
    } else {
        text.byte_to_line_idx(range.end.0 - 1, LineType::LF_CR)
            - text.byte_to_line_idx(range.start.0, LineType::LF_CR)
            + 1
    };
    Ok(DocumentStatus {
        bytes: text.len(),
        lines: text.len_lines(LineType::LF_CR),
        line: row + 1,
        column: column + 1,
        position: selection.head.0 + 1,
        selected_chars: text.slice(range.start.0..range.end.0).len_chars(),
        selected_lines,
        selection_count: 1,
        is_rectangular: false,
        rect_max_width: 0,
        rect_uniform_width: true,
        selected_lines_truncated: false,
    })
}

pub fn summarize_selections(
    text: &Rope,
    raw_bytes: &crate::byte_buffer::ByteBuffer,
    selections: &crate::editor::SelectionSet,
    unicode_mode: crate::files::UnicodeFormat,
    line_ending: crate::input::LineEnding,
) -> Result<DocumentSummary, EditError> {
    let error = |error: crate::byte_buffer::InvalidByteRange| EditError::Storage(error.to_string());
    let mut characters = 0;
    let mut words = 0;
    let mut in_word = false;
    let delimiters = " \t\\.,;:!?()+\r\n-*/=][{}&~\"'`|@$%<>^";
    for ch in text.chars() {
        if ch != '\r' && ch != '\n' {
            characters += 1;
        }
        let word = !delimiters.contains(ch);
        if word && !in_word {
            words += 1;
        }
        in_word = word;
    }
    let bytes = raw_bytes.len();
    let lines = raw_bytes.line_count();
    let mut selected_bytes = 0usize;
    let mut selected_characters = 0usize;
    let mut selection_ranges = 0usize;
    let mut selected_eol_bytes = 0usize;
    for item in selections.ranges() {
        let range = item.selection.range();
        if range.end.0 > bytes {
            return Err(EditError::InvalidRange);
        }
        if range.is_empty() {
            continue;
        }
        selection_ranges += 1;
        selected_bytes += range.end.0 - range.start.0;
        for unit in raw_bytes.units_in(range.start.0..range.end.0).map_err(error)? {
            match unit.value {
                crate::byte_text::ByteValue::Scalar('\r' | '\n') => selected_eol_bytes += 1,
                _ => selected_characters += 1,
            }
        }
    }
    if matches!(
        unicode_mode,
        crate::files::UnicodeFormat::Utf16LeBom | crate::files::UnicodeFormat::Utf16BeBom
    ) {
        let eol_bytes = line_ending.as_str().len();
        characters = bytes.saturating_sub(lines.saturating_sub(1) * eol_bytes);
        selected_characters = selected_bytes
            .saturating_sub(selected_eol_bytes)
            .saturating_mul(2);
    }
    Ok(DocumentSummary {
        bytes,
        characters,
        words,
        lines,
        selected_characters,
        selected_bytes,
        selection_ranges,
    })
}

pub fn measure_selections_bytes(
    bytes: &crate::byte_buffer::ByteBuffer,
    selections: &crate::editor::SelectionSet,
    tab_width: usize,
) -> Result<DocumentStatus, EditError> {
    let primary = selections.primary().selection;
    let mut status = measure_bytes(bytes, primary, tab_width)?;
    let count = selections.ranges().len();
    status.selection_count = count;
    status.is_rectangular = selections.is_rectangular();
    if count <= 1 && !status.is_rectangular {
        return Ok(status);
    }
    let error = |error: crate::byte_buffer::InvalidByteRange| EditError::Storage(error.to_string());
    let mut selected_chars = 0usize;
    let mut covered_lines = std::collections::BTreeSet::new();
    let compute_lines = !status.is_rectangular && count <= 99;
    status.selected_lines_truncated = !status.is_rectangular && count > 99;
    let mut rect_max_width = 0usize;
    let mut rect_uniform_width = true;
    for (index, item) in selections.ranges().iter().enumerate() {
        let range = item.selection.range();
        if range.end.0 > bytes.len() {
            return Err(EditError::InvalidRange);
        }
        let line_chars = if range.is_empty() {
            0
        } else {
            bytes.count_characters(range.start.0..range.end.0, usize::MAX).map_err(error)?
        };
        if status.is_rectangular {
            if index == 0 {
                rect_max_width = line_chars;
            } else if line_chars != rect_max_width {
                rect_uniform_width = false;
                if line_chars > rect_max_width {
                    rect_max_width = line_chars;
                }
            }
        }
        if compute_lines {
            let first = bytes.line_index(range.start.0).map_err(error)?;
            let last = if range.is_empty() {
                first
            } else {
                bytes.line_index(range.end.0 - 1).map_err(error)?
            };
            for line in first..=last {
                covered_lines.insert(line);
            }
        }
        if range.is_empty() {
            continue;
        }
        selected_chars += line_chars;
    }
    status.selected_chars = selected_chars;
    status.selected_lines = covered_lines.len();
    status.rect_max_width = rect_max_width;
    status.rect_uniform_width = rect_uniform_width;
    Ok(status)
}

pub fn measure_bytes(
    bytes: &crate::byte_buffer::ByteBuffer,
    selection: Selection,
    tab_width: usize,
) -> Result<DocumentStatus, EditError> {
    let range = selection.range();
    if range.end.0 > bytes.len() { return Err(EditError::InvalidRange); }
    let error = |error: crate::byte_buffer::InvalidByteRange| EditError::Storage(error.to_string());
    let row = bytes.line_index(selection.head.0).map_err(error)?;
    let selected_lines = if range.is_empty() { 0 } else {
        bytes.line_index(range.end.0 - 1).map_err(error)? - bytes.line_index(range.start.0).map_err(error)? + 1
    };
    Ok(DocumentStatus {
        bytes: bytes.len(),
        lines: bytes.line_count(),
        line: row + 1,
        column: bytes.column(selection.head.0, tab_width).map_err(error)? + 1,
        position: selection.head.0 + 1,
        selected_chars: bytes.count_characters(range.start.0..range.end.0, usize::MAX).map_err(error)?,
        selected_lines,
        selection_count: 1,
        is_rectangular: false,
        rect_max_width: 0,
        rect_uniform_width: true,
        selected_lines_truncated: false,
    })
}
