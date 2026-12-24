use crate::byte_buffer::ByteBuffer;
use crate::byte_text::{ByteUnit, ByteValue};
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PrintGeometry {
    pub width: f64,
    pub height: f64,
    pub inset: f64,
    pub body_top: f64,
    pub body_bottom: f64,
    pub number_width: f64,
    pub line_height: f64,
    pub space_width: f64,
    pub tab_size: usize,
    pub form_feed_page_break: bool,
}

impl PrintGeometry {
    pub fn validate(self) -> io::Result<Self> {
        let values = [self.width, self.height, self.inset, self.body_top, self.body_bottom,
            self.number_width, self.line_height, self.space_width];
        if values.iter().any(|value| !value.is_finite()) || self.width <= 0. || self.height <= 0.
            || self.line_height <= 0. || self.space_width <= 0. || self.inset < 0.
            || self.number_width < 0. || self.body_top < 0. || self.body_bottom > self.height
            || self.body_bottom < self.body_top + self.line_height
            || self.left() + self.space_width > self.width - self.inset {
            return Err(io::Error::other("print geometry is invalid"));
        }
        Ok(self)
    }

    fn left(self) -> f64 { self.inset + self.number_width }

    fn right(self) -> f64 { (self.width - self.inset).max(self.left() + self.space_width) }

    fn advance(self, value: ByteValue, width: f64, x: f64) -> f64 {
        if value == ByteValue::Scalar('\t') {
            let tab = self.space_width * self.tab_size.max(1) as f64;
            tab - (x - self.left()) % tab
        } else { width }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PrintCheckpoint {
    pub source: usize,
    pub line: usize,
    first_row: bool,
    previous_cr: bool,
    previous_whitespace: bool,
}

#[derive(Clone, Copy)]
pub(super) struct PrintUnitMetrics {
    pub style: usize,
    pub width: f64,
}

pub(super) trait PrintMetrics {
    fn measure(&mut self, value: ByteValue, source: Range<usize>) -> io::Result<PrintUnitMetrics>;
    fn measure_text(&mut self, style: usize, text: &str) -> io::Result<f64>;
}

pub(super) enum PrintRun {
    Text { source: Range<usize>, style: usize, x: f64, y: f64, width: f64 },
    Tab { style: usize, x: f64, y: f64, width: f64 },
    Representation { value: ByteValue, style: usize, x: f64, y: f64, width: f64 },
    Number { line: usize, y: f64 },
}

struct PendingRun {
    source: Range<usize>,
    style: usize,
    x: f64,
    y: f64,
    text: String,
    width: f64,
}

fn flush_run(
    pending: &mut Option<PendingRun>,
    x: &mut f64,
    metrics: &mut impl PrintMetrics,
    emit: &mut impl FnMut(PrintRun) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(run) = pending.take() {
        let exact_width = measured_text(metrics, run.style, &run.text)?;
        *x = run.x + exact_width;
        emit(PrintRun::Text {
            source: run.source,
            style: run.style,
            x: run.x,
            y: run.y,
            width: exact_width,
        })?;
    }
    Ok(())
}

pub(super) struct PrintPageIndex {
    geometry: PrintGeometry,
    range: Range<usize>,
    first_line: usize,
    pages: Vec<PrintCheckpoint>,
}

struct PrintPageEnd {
    next: Option<PrintCheckpoint>,
    has_items: bool,
    last_was_eol: bool,
}

impl PrintPageIndex {
    pub fn build_cancellable(
        bytes: &ByteBuffer,
        range: Range<usize>,
        first_line: usize,
        geometry: PrintGeometry,
        metrics: &mut impl PrintMetrics,
        cancelled: &AtomicBool,
    ) -> io::Result<Self> {
        let geometry = geometry.validate()?;
        if range.start > range.end || range.end > bytes.len() {
            return Err(io::Error::other("print range is outside the document"));
        }
        let mut checkpoint = PrintCheckpoint {
            source: range.start, line: first_line, first_row: true,
            previous_cr: false, previous_whitespace: true,
        };
        let mut pages = Vec::new();
        let mut previous_was_eol = false;
        loop {
            check_cancelled(Some(cancelled))?;
            let end = scan_page(bytes, range.end, checkpoint, geometry, metrics, Some(cancelled), |_| Ok(()))?;
            if end.next.is_none() && !end.has_items && (end.last_was_eol || previous_was_eol) && !pages.is_empty() {
                break;
            }
            pages.push(checkpoint);
            let Some(next) = end.next else { break; };
            if next.source == checkpoint.source && next.line == checkpoint.line
                && next.first_row == checkpoint.first_row && next.previous_cr == checkpoint.previous_cr
                && next.previous_whitespace == checkpoint.previous_whitespace {
                return Err(io::Error::other("print pagination did not advance"));
            }
            checkpoint = next;
            previous_was_eol = end.last_was_eol;
        }
        Ok(Self { geometry, range, first_line, pages })
    }

    pub fn page_count(&self) -> usize { self.pages.len() }

    pub fn geometry(&self) -> PrintGeometry { self.geometry }

    pub fn matches(&self, range: &Range<usize>, first_line: usize, geometry: PrintGeometry) -> bool {
        self.range == *range && self.first_line == first_line && self.geometry == geometry
    }

    pub fn draw_page_runs(
        &self,
        bytes: &ByteBuffer,
        page: usize,
        metrics: &mut impl PrintMetrics,
        emit: impl FnMut(PrintRun) -> io::Result<()>,
    ) -> io::Result<()> {
        let checkpoint = page.checked_sub(1).and_then(|page| self.pages.get(page)).copied()
            .ok_or_else(|| io::Error::other("print page is outside the document"))?;
        scan_page(bytes, self.range.end, checkpoint, self.geometry, metrics, None, emit)?;
        Ok(())
    }
}

fn whitespace(value: ByteValue) -> bool {
    matches!(value, ByteValue::Scalar(character) if character.is_whitespace())
}

fn eol(value: ByteValue) -> bool {
    matches!(value, ByteValue::Scalar('\r' | '\n'))
}

fn measured(
    metrics: &mut impl PrintMetrics,
    value: ByteValue,
    source: Range<usize>,
) -> io::Result<PrintUnitMetrics> {
    let result = metrics.measure(value, source)?;
    if !result.width.is_finite() || result.width < 0. {
        return Err(io::Error::other("print text measurement is invalid"));
    }
    Ok(result)
}

fn measured_text(
    metrics: &mut impl PrintMetrics,
    style: usize,
    text: &str,
) -> io::Result<f64> {
    let width = metrics.measure_text(style, text)?;
    if !width.is_finite() || width < 0. {
        return Err(io::Error::other("print text measurement is invalid"));
    }
    Ok(width)
}

fn word_width(
    bytes: &ByteBuffer,
    range: Range<usize>,
    max_width: f64,
    metrics: &mut impl PrintMetrics,
    cancelled: Option<&AtomicBool>,
) -> io::Result<f64> {
    let start = range.start;
    let selected = bytes.units_in(range).map_err(io::Error::other)?;
    let mut width = 0.;
    let mut approx_run_width = 0.;
    let mut run_style: Option<usize> = None;
    let mut run_text = String::new();
    for unit in selected {
        check_cancelled(cancelled)?;
        if whitespace(unit.value) { break; }
        let metric = measured(metrics, unit.value, start + unit.range.start..start + unit.range.end)?;
        if print_unit_is_representation(unit.value) {
            if let Some(style) = run_style.take() {
                width += measured_text(metrics, style, &run_text)?;
                run_text.clear();
                approx_run_width = 0.;
            }
            width += metric.width;
        } else if let ByteValue::Scalar(ch) = unit.value {
            if run_style != Some(metric.style) {
                if let Some(style) = run_style.replace(metric.style) {
                    width += measured_text(metrics, style, &run_text)?;
                    run_text.clear();
                    approx_run_width = 0.;
                }
            }
            run_text.push(ch);
            approx_run_width += metric.width;
            if width + approx_run_width > max_width {
                let exact = measured_text(metrics, metric.style, &run_text)?;
                if width + exact > max_width {
                    return Ok(width + exact);
                }
                approx_run_width = exact;
            }
        }
        if width > max_width { return Ok(width); }
    }
    if let Some(style) = run_style {
        width += measured_text(metrics, style, &run_text)?;
    }
    Ok(width)
}

fn scan_page(
    bytes: &ByteBuffer,
    end: usize,
    mut checkpoint: PrintCheckpoint,
    geometry: PrintGeometry,
    metrics: &mut impl PrintMetrics,
    cancelled: Option<&AtomicBool>,
    mut emit: impl FnMut(PrintRun) -> io::Result<()>,
) -> io::Result<PrintPageEnd> {
    let selected = bytes.units_in(checkpoint.source..end).map_err(io::Error::other)?;
    let start = checkpoint.source;
    let left = geometry.left();
    let right = geometry.right();
    let mut x = left;
    let mut y = geometry.body_top;
    let mut has_items = false;
    let mut last_was_eol = false;
    let mut pending: Option<PendingRun> = None;
    for ByteUnit { range, value } in selected {
        check_cancelled(cancelled)?;
        let source = start + range.start..start + range.end;
        if value == ByteValue::Scalar('\n') && checkpoint.previous_cr {
            flush_run(&mut pending, &mut x, metrics, &mut emit)?;
            checkpoint.source = source.end;
            checkpoint.previous_cr = false;
            checkpoint.previous_whitespace = true;
            last_was_eol = true;
            continue;
        }
        if value == ByteValue::Scalar('\u{000c}') && geometry.form_feed_page_break {
            flush_run(&mut pending, &mut x, metrics, &mut emit)?;
            checkpoint.source = source.end;
            checkpoint.first_row = true;
            checkpoint.previous_cr = false;
            checkpoint.previous_whitespace = true;
            let next = (source.end < end).then_some(checkpoint);
            return Ok(PrintPageEnd { next, has_items, last_was_eol: false });
        }
        if eol(value) {
            flush_run(&mut pending, &mut x, metrics, &mut emit)?;
            if checkpoint.first_row && geometry.number_width > 0. {
                emit(PrintRun::Number { line: checkpoint.line, y })?;
                has_items = true;
            }
            checkpoint.line += 1;
            checkpoint.source = source.end;
            checkpoint.first_row = true;
            checkpoint.previous_cr = value == ByteValue::Scalar('\r');
            checkpoint.previous_whitespace = true;
            last_was_eol = true;
            x = left;
            y += geometry.line_height;
            if y + geometry.line_height > geometry.body_bottom {
                return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
            }
            continue;
        }
        let metric = measured(metrics, value, source.clone())?;
        if !whitespace(value) && checkpoint.previous_whitespace && x > left {
            let width = word_width(bytes, source.start..end, right - left, metrics, cancelled)?;
            if width <= right - left && x + width > right {
                flush_run(&mut pending, &mut x, metrics, &mut emit)?;
                x = left;
                y += geometry.line_height;
                checkpoint.first_row = false;
                if y + geometry.line_height > geometry.body_bottom {
                    checkpoint.source = source.start;
                    return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
                }
            }
        }
        if value == ByteValue::Scalar('\t') {
            flush_run(&mut pending, &mut x, metrics, &mut emit)?;
            let mut advance = geometry.advance(value, metric.width, x);
            if x + advance > right && x > left {
                x = left;
                y += geometry.line_height;
                checkpoint.first_row = false;
                if y + geometry.line_height > geometry.body_bottom {
                    checkpoint.source = source.start;
                    return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
                }
                advance = geometry.advance(value, metric.width, x);
            }
            if checkpoint.first_row && x == left && geometry.number_width > 0. {
                emit(PrintRun::Number { line: checkpoint.line, y })?;
                checkpoint.first_row = false;
            }
            let paint_width = advance.min((right - x).max(0.));
            emit(PrintRun::Tab { style: metric.style, x, y, width: paint_width })?;
            has_items = true;
            x += advance;
        } else if print_unit_is_representation(value) {
            flush_run(&mut pending, &mut x, metrics, &mut emit)?;
            if x + metric.width > right && x > left {
                x = left;
                y += geometry.line_height;
                checkpoint.first_row = false;
                if y + geometry.line_height > geometry.body_bottom {
                    checkpoint.source = source.start;
                    return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
                }
            }
            if checkpoint.first_row && x == left && geometry.number_width > 0. {
                emit(PrintRun::Number { line: checkpoint.line, y })?;
                checkpoint.first_row = false;
            }
            let paint_width = metric.width.min((right - x).max(0.));
            emit(PrintRun::Representation { value, style: metric.style, x, y, width: paint_width })?;
            has_items = true;
            x += paint_width;
        } else if let ByteValue::Scalar(ch) = value {
            let extends = pending.as_ref().is_some_and(|run| {
                run.style == metric.style && run.y == y && run.source.end == source.start
            });
            if extends {
                let run = pending.as_mut().expect("checked");
                let approx_width = run.width + metric.width;
                run.text.push(ch);
                let new_width = if run.x + approx_width + metric.width * 2.0 > right {
                    measured_text(metrics, run.style, &run.text)?
                } else {
                    approx_width
                };
                if run.x + new_width > right && x > left {
                    run.text.pop();
                    flush_run(&mut pending, &mut x, metrics, &mut emit)?;
                    x = left;
                    y += geometry.line_height;
                    checkpoint.first_row = false;
                    if y + geometry.line_height > geometry.body_bottom {
                        checkpoint.source = source.start;
                        return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
                    }
                    if checkpoint.first_row && x == left && geometry.number_width > 0. {
                        emit(PrintRun::Number { line: checkpoint.line, y })?;
                        checkpoint.first_row = false;
                    }
                    let text = ch.to_string();
                    let width = measured_text(metrics, metric.style, &text)?;
                    pending = Some(PendingRun { source: source.clone(), style: metric.style, x, y, text, width });
                    x += width;
                } else {
                    run.source.end = source.end;
                    run.width = new_width;
                    x = run.x + new_width;
                }
            } else {
                flush_run(&mut pending, &mut x, metrics, &mut emit)?;
                let text = ch.to_string();
                let width = measured_text(metrics, metric.style, &text)?;
                if x + width > right && x > left {
                    x = left;
                    y += geometry.line_height;
                    checkpoint.first_row = false;
                    if y + geometry.line_height > geometry.body_bottom {
                        checkpoint.source = source.start;
                        return Ok(PrintPageEnd { next: Some(checkpoint), has_items, last_was_eol });
                    }
                }
                if checkpoint.first_row && x == left && geometry.number_width > 0. {
                    emit(PrintRun::Number { line: checkpoint.line, y })?;
                    checkpoint.first_row = false;
                }
                pending = Some(PendingRun { source: source.clone(), style: metric.style, x, y, text, width });
                x += width;
            }
            has_items = true;
        }
        checkpoint.source = source.end;
        checkpoint.previous_cr = false;
        checkpoint.previous_whitespace = whitespace(value);
        last_was_eol = false;
    }
    flush_run(&mut pending, &mut x, metrics, &mut emit)?;
    Ok(PrintPageEnd { next: None, has_items, last_was_eol })
}

pub(super) fn line_number_sample(max_line: usize) -> String {
    let digits = max_line.max(1).to_string().len().max(5);
    format!("{}   ", "9".repeat(digits))
}

fn check_cancelled(cancelled: Option<&AtomicBool>) -> io::Result<()> {
    if cancelled.is_some_and(|cancelled| cancelled.load(Ordering::Relaxed)) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "print pagination was replaced"));
    }
    Ok(())
}

pub(super) fn print_language_has_styles(language: crate::syntax::Language) -> bool {
    matches!(language, crate::syntax::Language::Builtin(_) | crate::syntax::Language::Json
        | crate::syntax::Language::UserDefined(_))
}

pub(super) fn print_unit_text(value: ByteValue) -> String {
    const C0: [&str; 32] = [
        "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "HT", "LF", "VT", "FF", "CR", "SO", "SI",
        "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS", "RS", "US",
    ];
    const C1: [&str; 32] = [
        "PAD", "HOP", "BPH", "NBH", "IND", "NEL", "SSA", "ESA", "HTS", "HTJ", "VTS", "PLD", "PLU", "RI", "SS2", "SS3",
        "DCS", "PU1", "PU2", "STS", "CCH", "MW", "SPA", "EPA", "SOS", "SGCI", "SCI", "CSI", "ST", "OSC", "PM", "APC",
    ];
    match value {
        ByteValue::Invalid(byte) => format!("x{byte:02X}"),
        ByteValue::Scalar(character) => match character {
            '\0'..='\u{1f}' => C0[character as usize].into(),
            '\u{7f}' => "DEL".into(),
            '\u{80}'..='\u{9f}' => C1[character as usize - 0x80].into(),
            '\u{2028}' => "LS".into(),
            '\u{2029}' => "PS".into(),
            _ => character.to_string(),
        },
    }
}

pub(super) fn print_unit_is_representation(value: ByteValue) -> bool {
    match value {
        ByteValue::Invalid(_) => true,
        ByteValue::Scalar(character) => matches!(character, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}'),
    }
}
