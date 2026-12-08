use std::io;

use gpui::{AnyElement, IntoElement, Styled};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::dialog_font;

pub(super) struct NativeTextViewOptions {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) inset_x: f64,
    pub(super) inset_y: f64,
    pub(super) editable: bool,
    pub(super) selectable: bool,
    pub(super) scroller_style: Option<isize>,
    pub(super) accessibility_label: Option<&'static str>,
}

pub(super) struct NativeTextViewStyle {
    pub(super) foreground: u32,
    pub(super) background: u32,
    pub(super) selection: Option<(u32, u32)>,
    pub(super) appearance_dark: Option<bool>,
    pub(super) scroller_knob: Option<isize>,
    pub(super) sync_clip_background: bool,
    pub(super) rtl: bool,
}

pub(super) struct NativeTextView {
    scroll: Retained<AnyObject>,
    text: Retained<AnyObject>,
}

pub(super) fn native_rgb(value: u32) -> Retained<AnyObject> {
    unsafe {
        msg_send![
            class!(NSColor),
            colorWithSRGBRed: f64::from((value >> 16) & 255) / 255.,
            green: f64::from((value >> 8) & 255) / 255.,
            blue: f64::from(value & 255) / 255.,
            alpha: 1f64
        ]
    }
}

impl NativeTextView {
    pub(super) fn new(options: NativeTextViewOptions, value: &str) -> io::Result<Self> {
        unsafe {
            let frame = NSRect::new(
                NSPoint::new(0., 0.),
                NSSize::new(options.width, options.height),
            );
            let scroll: Allocated<AnyObject> = msg_send![class!(NSScrollView), alloc];
            if Allocated::as_ptr(&scroll).is_null() {
                return Err(io::Error::other(
                    "macOS could not allocate the native scroll view",
                ));
            }
            let scroll: Option<Retained<AnyObject>> = msg_send![scroll, initWithFrame: frame];
            let scroll = scroll.ok_or_else(|| {
                io::Error::other("macOS could not initialize the native scroll view")
            })?;
            let text: Allocated<AnyObject> = msg_send![class!(NSTextView), alloc];
            if Allocated::as_ptr(&text).is_null() {
                return Err(io::Error::other(
                    "macOS could not allocate the native text view",
                ));
            }
            let text: Option<Retained<AnyObject>> = msg_send![text, initWithFrame: frame];
            let text = text.ok_or_else(|| {
                io::Error::other("macOS could not initialize the native text view")
            })?;
            let _: () = msg_send![&*text, setRichText: false];
            let _: () = msg_send![&*text, setEditable: options.editable];
            let _: () = msg_send![&*text, setSelectable: options.selectable];
            let _: () = msg_send![&*text, setAllowsUndo: true];
            let _: () = msg_send![&*text, setAutomaticQuoteSubstitutionEnabled: false];
            let _: () = msg_send![&*text, setAutomaticDashSubstitutionEnabled: false];
            let _: () = msg_send![&*text, setAutomaticSpellingCorrectionEnabled: false];
            let _: () = msg_send![&*text, setHorizontallyResizable: false];
            let _: () = msg_send![&*text, setVerticallyResizable: true];
            let _: () = msg_send![&*text, setMinSize: NSSize::new(0., options.height)];
            let _: () = msg_send![&*text, setMaxSize: NSSize::new(options.width, f64::MAX)];
            let _: () = msg_send![
                &*text,
                setTextContainerInset: NSSize::new(options.inset_x, options.inset_y)
            ];
            let container: *mut AnyObject = msg_send![&*text, textContainer];
            let _: () = msg_send![container, setWidthTracksTextView: true];
            let _: () = msg_send![
                container,
                setContainerSize: NSSize::new(options.width, f64::MAX)
            ];
            let font = dialog_font::native_font();
            let _: () = msg_send![&*text, setFont: &*font];
            if let Some(label) = options.accessibility_label {
                let _: () =
                    msg_send![&*text, setAccessibilityLabel: &*NSString::from_str(label)];
            }
            let _: () = msg_send![&*text, setString: &*NSString::from_str(value)];
            let _: () = msg_send![&*scroll, setBorderType: 0usize];
            let _: () = msg_send![&*scroll, setHasVerticalScroller: true];
            let _: () = msg_send![&*scroll, setHasHorizontalScroller: false];
            if let Some(scroller_style) = options.scroller_style {
                let _: () = msg_send![&*scroll, setScrollerStyle: scroller_style];
            }
            let _: () = msg_send![&*scroll, setAutohidesScrollers: false];
            let _: () = msg_send![&*scroll, setDocumentView: &*text];
            Ok(Self { scroll, text })
        }
    }

    pub(super) fn value(&self) -> Option<String> {
        unsafe {
            let marked: Bool = msg_send![&*self.text, hasMarkedText];
            if marked.as_bool() {
                return None;
            }
            let string: *const NSString = msg_send![&*self.text, string];
            string.as_ref().map(ToString::to_string)
        }
    }

    pub(super) fn set_value(&self, value: &str) {
        unsafe {
            let _: () = msg_send![&*self.text, setString: &*NSString::from_str(value)];
        }
    }

    pub(super) fn set_editable(&self, editable: bool, selectable: bool) {
        unsafe {
            let _: () = msg_send![&*self.text, setEditable: editable];
            let _: () = msg_send![&*self.text, setSelectable: selectable];
        }
    }

    pub(super) fn set_accessibility_label(&self, label: &str) {
        unsafe {
            let _: () = msg_send![&*self.text, setAccessibilityLabel: &*NSString::from_str(label)];
        }
    }

    pub(super) fn sync_style(&self, style: NativeTextViewStyle) {
        let foreground = native_rgb(style.foreground);
        let background = native_rgb(style.background);
        unsafe {
            if let Some(dark) = style.appearance_dark {
                let appearance_name = NSString::from_str(if dark {
                    "NSAppearanceNameDarkAqua"
                } else {
                    "NSAppearanceNameAqua"
                });
                let appearance: *mut AnyObject =
                    msg_send![class!(NSAppearance), appearanceNamed: &*appearance_name];
                let _: () = msg_send![&*self.scroll, setAppearance: appearance];
            }
            let _: () = msg_send![&*self.text, setTextColor: &*foreground];
            let _: () = msg_send![&*self.text, setAlignment: if style.rtl { 1usize } else { 0usize }];
            let _: () = msg_send![&*self.text, setInsertionPointColor: &*foreground];
            let _: () = msg_send![&*self.text, setBackgroundColor: &*background];
            let _: () = msg_send![&*self.scroll, setBackgroundColor: &*background];
            if style.sync_clip_background {
                let _: () = msg_send![&*self.text, setDrawsBackground: true];
                let _: () = msg_send![&*self.scroll, setDrawsBackground: true];
                let clip: *mut AnyObject = msg_send![&*self.scroll, contentView];
                let _: () = msg_send![clip, setBackgroundColor: &*background];
                let _: () = msg_send![clip, setDrawsBackground: true];
            }
            if let Some((selection_bg, selection_fg)) = style.selection {
                let selection_background = native_rgb(selection_bg);
                let selection_text = native_rgb(selection_fg);
                let attributes: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), new];
                let _: () = msg_send![
                    &*attributes,
                    setObject: &*selection_background,
                    forKey: &*NSString::from_str("NSBackgroundColor")
                ];
                let _: () = msg_send![
                    &*attributes,
                    setObject: &*selection_text,
                    forKey: &*NSString::from_str("NSColor")
                ];
                let _: () = msg_send![&*self.text, setSelectedTextAttributes: &*attributes];
            }
            if let Some(knob) = style.scroller_knob {
                let _: () = msg_send![&*self.scroll, setScrollerKnobStyle: knob];
            }
        }
    }

    pub(super) fn focused(&self) -> bool {
        unsafe {
            let window: *mut AnyObject = msg_send![&*self.text, window];
            if window.is_null() {
                return false;
            }
            let responder: *mut AnyObject = msg_send![window, firstResponder];
            responder == (&*self.text as *const AnyObject).cast_mut()
        }
    }

    pub(super) fn canvas_element(&self, hidden: Option<bool>) -> AnyElement {
        let scroll = self.scroll.clone();
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Ok(handle) = HasWindowHandle::window_handle(window)
                    && let RawWindowHandle::AppKit(handle) = handle.as_raw()
                {
                    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
                    let top = f64::from(f32::from(bounds.top()));
                    let height = f64::from(f32::from(bounds.size.height));
                    let y = if view.isFlipped() {
                        top
                    } else {
                        view.bounds().size.height - top - height
                    };
                    let frame = NSRect::new(
                        NSPoint::new(f64::from(f32::from(bounds.left())), y),
                        NSSize::new(f64::from(f32::from(bounds.size.width)), height),
                    );
                    unsafe {
                        let _: () = msg_send![&*scroll, setFrame: frame];
                        if let Some(hidden) = hidden {
                            let _: () = msg_send![&*scroll, setHidden: hidden];
                        }
                        let parent: *mut AnyObject = msg_send![&*scroll, superview];
                        if parent != (view as *const NSView).cast_mut().cast::<AnyObject>() {
                            let _: () = msg_send![view, addSubview: &*scroll];
                        }
                    }
                }
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl Drop for NativeTextView {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.scroll, removeFromSuperview];
        }
    }
}
