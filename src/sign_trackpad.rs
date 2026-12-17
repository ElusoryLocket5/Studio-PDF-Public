//! Cattura locale della firma in una vista AppKit. Nessun monitor di eventi:
//! il primo contatto deve iniziare sul riquadro, con l'acquisizione attiva.
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSBezierPath, NSButton, NSColor, NSCursor, NSEvent,
    NSEventModifierFlags, NSLineCapStyle, NSLineJoinStyle, NSTextField, NSTouch, NSTouchPhase,
    NSTouchType, NSTouchTypeMask, NSView, NSWindowDidResignKeyNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString};
use std::cell::{Cell, RefCell};
use studio_pdf::Result;

const W: f64 = 540.;
const H: f64 = 180.;
const MAX_POINTS: usize = 20_000;
type Point = [f32; 2];
type Strokes = Vec<Vec<Point>>;

// Le coordinate assolute di NSTouch hanno la stessa origine dei punti PDF.
// Centra il dispositivo nel foglio 3:1 con una sola scala per entrambi gli assi.
fn map_touch(p: NSPoint, size: NSSize) -> Option<Point> {
    if ![p.x, p.y, size.width, size.height]
        .iter()
        .all(|n| n.is_finite())
        || size.width <= 0.
        || size.height <= 0.
    {
        return None;
    }
    let scale = (W / size.width).min(H / size.height);
    let place =
        |v: f64, len: f64, axis: f64| (0.5 + (v.clamp(0., 1.) - 0.5) * (len * scale / axis)) as f32;
    Some([place(p.x, size.width, W), place(p.y, size.height, H)])
}

fn filtered(points: &[Point]) -> Vec<Point> {
    let mut result = points.to_vec();
    for (i, p) in points.windows(3).enumerate() {
        let delta = |a: Point, b: Point| [(a[0] - b[0]) * W as f32, (a[1] - b[1]) * H as f32];
        let a = delta(p[1], p[0]);
        let b = delta(p[2], p[1]);
        // Non arrotondare i cambi di direzione netti, né gli estremi.
        if a[0] * b[0] + a[1] * b[1] > 0. {
            let d = [b[0] - a[0], b[1] - a[1]];
            let weight = 0.2_f32.min(0.65 / d[0].hypot(d[1]).max(0.01));
            result[i + 1] = [
                p[1][0] + weight * d[0] / W as f32,
                p[1][1] + weight * d[1] / H as f32,
            ];
        }
    }
    result
}

#[derive(Default)]
struct Drawing {
    done: Strokes,
    pending: Vec<Point>,
    count: usize,
    limit: bool,
}

impl Drawing {
    fn push(&mut self, p: Point) {
        if self.limit
            || self.pending.last() == Some(&p)
            || !p.iter().all(|v| (0.0..=1.0).contains(v))
        {
            return;
        }
        if self.count + self.pending.len() >= MAX_POINTS {
            self.limit = true;
            return;
        }
        self.pending.push(p);
    }

    fn finish(&mut self, save: bool) -> bool {
        let valid = save && !self.limit && self.pending.len() >= 2;
        if valid {
            self.count += self.pending.len();
            self.done.push(filtered(&self.pending));
        }
        self.pending.clear();
        valid
    }

    // Il movimento minimo del cursore durante un clic fisico non deve
    // disegnare una macchia né impedire l'attivazione del trackpad.
    fn finish_mouse(&mut self, end: Point) -> bool {
        if self.pending.len() > 1 {
            self.push(end);
        }
        let dragged = self.pending.first().is_some_and(|start| {
            self.pending
                .iter()
                .any(|p| ((p[0] - start[0]) * W as f32).hypot((p[1] - start[1]) * H as f32) >= 2.)
        });
        self.finish(dragged)
    }

    fn undo(&mut self) {
        self.finish(false);
        if let Some(line) = self.done.pop() {
            self.count -= line.len();
        }
        self.limit = false;
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    // CoreGraphics/CGRemoteOperation.h, boolean_t (32 bit) -> CGError.
    fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
}

// Limita il blocco del puntatore al singolo contatto sul riquadro. Non
// interferisce con una normale operazione di trascinamento col mouse.
struct Finger {
    identity: Retained<AnyObject>,
    held: bool,
}
impl Finger {
    fn new(touch: &NSTouch) -> Self {
        let identity = touch.identity();
        // SAFETY: chiamata sincrona sul main thread durante un contatto attivo.
        let held = unsafe { CGAssociateMouseAndMouseCursorPosition(0) == 0 };
        if held {
            NSCursor::hide();
        }
        Self { identity, held }
    }
    fn matches(&self, touch: &NSTouch) -> bool {
        let current = touch.identity();
        // SAFETY: NSTouch.identity implementa NSObjectProtocol, con isEqual:.
        unsafe { msg_send![&*self.identity, isEqual: &*current] }
    }
}

impl Drop for Finger {
    fn drop(&mut self) {
        if self.held {
            // SAFETY: bilancia soltanto un distacco riuscito. Il contatto
            // viene rilasciato anche su annullamento, perdita del focus e uscita.
            unsafe {
                CGAssociateMouseAndMouseCursorPosition(1);
            }
            NSCursor::unhide();
        }
    }
}

struct PadState {
    drawing: RefCell<Drawing>,
    armed: Cell<bool>,
    finger: RefCell<Option<Finger>>,
    mouse: Cell<bool>,
    ink: [u8; 3],
    width: f64,
    status: Retained<NSTextField>,
    accept: Retained<NSButton>,
    undo: Retained<NSButton>,
    clear: Retained<NSButton>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[name = "StudioPDFSignaturePad"]
    #[thread_kind = MainThreadOnly]
    #[ivars = PadState]
    struct Pad;

    // SAFETY: NSView conforms to NSObjectProtocol.
    unsafe impl NSObjectProtocol for Pad {}

    impl Pad {
        #[unsafe(method(drawRect:))]
        fn draw_pad(&self, _dirty: NSRect) {
            self.paint();
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::crosshairCursor());
        }

        #[unsafe(method(touchesBeganWithEvent:))]
        fn began(&self, event: &NSEvent) {
            let s = self.ivars();
            if !s.armed.get() || s.mouse.get() || !self.window().is_some_and(|w| w.isKeyWindow()) {
                return;
            }
            let touches = event.touchesMatchingPhase_inView(NSTouchPhase::Touching, Some(self));
            if touches.count() != 1 {
                self.stop(false);
                return;
            }
            if let Some(t) = touches.anyObject() {
                if t.r#type() != NSTouchType::Indirect
                    || t.isResting()
                    || t.phase() != NSTouchPhase::Began
                {
                    return;
                }
                if let Some(point) = map_touch(t.normalizedPosition(), t.deviceSize()) {
                    self.stop(false);
                    s.armed.set(true);
                    s.finger.replace(Some(Finger::new(&t)));
                    s.drawing.borrow_mut().push(point);
                    self.refresh();
                }
            }
        }

        #[unsafe(method(touchesMovedWithEvent:))]
        fn moved(&self, event: &NSEvent) {
            if self.ivars().finger.borrow().is_none() {
                return;
            }
            if !self.sample(event, NSTouchPhase::Touching) {
                self.stop(false);
            } else {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(touchesEndedWithEvent:))]
        fn ended(&self, event: &NSEvent) {
            let s = self.ivars();
            if s.finger.borrow().is_none() {
                return;
            }
            let last = self.sample(event, NSTouchPhase::Ended);
            s.finger.take();
            s.drawing.borrow_mut().finish(last);
            if !last || s.drawing.borrow().limit {
                s.armed.set(false);
            }
            self.refresh();
        }

        #[unsafe(method(touchesCancelledWithEvent:))]
        fn cancelled(&self, _event: &NSEvent) {
            if self.ivars().finger.borrow().is_some() {
                self.stop(false);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, event: &NSEvent) {
            let s = self.ivars();
            if s.armed.get() {
                self.stop(false);
                return;
            }
            if s.drawing.borrow().limit {
                return;
            }
            s.mouse.set(true);
            s.drawing.borrow_mut().push(self.mouse_point(event));
            self.refresh();
        }

        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, event: &NSEvent) {
            if self.ivars().mouse.get() {
                self.ivars()
                    .drawing
                    .borrow_mut()
                    .push(self.mouse_point(event));
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn up(&self, event: &NSEvent) {
            let s = self.ivars();
            if s.mouse.replace(false) {
                let drawn = s.drawing.borrow_mut().finish_mouse(self.mouse_point(event));
                s.armed.set(!drawn && !s.drawing.borrow().limit);
                self.refresh();
            }
        }

        #[unsafe(method(mouseCancelled:))]
        fn mouse_cancelled(&self, _event: &NSEvent) {
            self.stop(false);
        }

        #[unsafe(method(studioSignatureFocusLost:))]
        fn lost(&self, _notification: &NSNotification) {
            self.stop(false);
        }

        #[unsafe(method(studioSignaturePause:))]
        fn pause(&self, _sender: &NSButton) {
            if self.ivars().armed.get() {
                self.stop(true);
            } else if !self.ivars().drawing.borrow().limit && !self.ivars().mouse.get() {
                self.ivars().armed.set(true);
                self.refresh();
            }
        }

        #[unsafe(method(studioSignatureUndo:))]
        fn remove_line(&self, _sender: &NSButton) {
            self.stop(false);
            self.ivars().drawing.borrow_mut().undo();
            self.refresh();
        }

        #[unsafe(method(studioSignatureClear:))]
        fn erase(&self, _sender: &NSButton) {
            self.stop(false);
            *self.ivars().drawing.borrow_mut() = Drawing::default();
            self.refresh();
        }
    }
);

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

impl Pad {
    fn stop(&self, save: bool) {
        let s = self.ivars();
        s.finger.take();
        s.mouse.set(false);
        s.armed.set(false);
        s.drawing.borrow_mut().finish(save);
        self.refresh();
    }

    fn sample(&self, event: &NSEvent, phase: NSTouchPhase) -> bool {
        let touches = event.touchesMatchingPhase_inView(phase, Some(self));
        if touches.count() != 1 {
            return false;
        }
        let Some(t) = touches.anyObject() else {
            return false;
        };
        let s = self.ivars();
        if !s.finger.borrow().as_ref().is_some_and(|f| f.matches(&t)) {
            return false;
        }
        let Some(p) = map_touch(t.normalizedPosition(), t.deviceSize()) else {
            return false;
        };
        s.drawing.borrow_mut().push(p);
        !s.drawing.borrow().limit
    }

    fn mouse_point(&self, event: &NSEvent) -> Point {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        [
            (p.x / W).clamp(0., 1.) as f32,
            (p.y / H).clamp(0., 1.) as f32,
        ]
    }

    fn refresh(&self) {
        let s = self.ivars();
        let (limit, ready) = {
            let drawing = s.drawing.borrow();
            (drawing.limit, !drawing.done.is_empty())
        };
        let idle = !s.mouse.get() && s.finger.borrow().is_none();
        let text = if limit {
            crate::language::tr("Tratto troppo lungo. Annulla l’ultimo tratto o cancella tutto.")
        } else if s.armed.get() {
            crate::language::tr("Trackpad attivo. Firma con un dito. Premi Spazio per fermarti.")
        } else if ready {
            crate::language::tr(
                "Firma pronta. Premi Invio per usarla o fai clic nel riquadro per continuare.",
            )
        } else {
            crate::language::tr("Fai clic nel riquadro per iniziare, oppure trascina con il mouse.")
        };
        s.status.setStringValue(&NSString::from_str(text));
        s.accept.setEnabled(ready && idle && !limit);
        s.undo.setEnabled(ready && idle);
        s.clear.setEnabled((ready || limit) && idle);
        self.setNeedsDisplay(true);
    }

    fn paint(&self) {
        let s = self.ivars();
        let frame = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            rect(1., 1., W - 2., H - 2.),
            10.,
            10.,
        );
        let [r, g, b] = s.ink.map(|c| f64::from(c) / 255.);
        let light = 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.72;
        let paper = if light { 0.13 } else { 1. };
        NSColor::colorWithDeviceWhite_alpha(paper, 1.).setFill();
        frame.fill();
        if s.armed.get() {
            NSColor::controlAccentColor().setStroke();
            frame.setLineWidth(2.);
        } else {
            NSColor::separatorColor().setStroke();
        }
        frame.stroke();
        frame.addClip();
        NSColor::colorWithDeviceWhite_alpha(0.5, 0.28).setStroke();
        NSBezierPath::strokeLineFromPoint_toPoint(
            NSPoint::new(12., H * 0.28),
            NSPoint::new(W - 12., H * 0.28),
        );
        let path = NSBezierPath::bezierPath();
        path.setLineCapStyle(NSLineCapStyle::Round);
        path.setLineJoinStyle(NSLineJoinStyle::Round);
        path.setLineWidth(s.width);
        let point = |p: Point| NSPoint::new(f64::from(p[0]) * W, f64::from(p[1]) * H);
        let drawing = s.drawing.borrow();
        let preview = filtered(&drawing.pending);
        for line in drawing.done.iter().chain(std::iter::once(&preview)) {
            if let Some((start, rest)) = line.split_first() {
                path.moveToPoint(point(*start));
                for p in rest {
                    path.lineToPoint(point(*p));
                }
            }
        }
        NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.).setStroke();
        path.stroke();
        if let Some(last) = preview.last() {
            let p = point(*last);
            NSColor::controlAccentColor().setFill();
            NSBezierPath::bezierPathWithOvalInRect(rect(p.x - 3., p.y - 3., 6., 6.)).fill();
        }
    }
}

pub(super) fn capture(color: [u8; 3], width: f32) -> Result<Option<Strokes>> {
    let mtm = MainThreadMarker::new().ok_or("Apri il trackpad dalla finestra principale.")?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(crate::language::tr(
        "Firma sul trackpad",
    )));
    alert.setInformativeText(&NSString::from_str(
        crate::language::tr("Porta il puntatore sul riquadro e fai clic o premi Spazio. Solleva il dito, poi firma senza premere. Solleva il dito tra un tratto e l’altro. Premi Spazio per fermarti ed Esc per annullare.")
    ));
    let accept = alert.addButtonWithTitle(&NSString::from_str(crate::language::tr("Usa firma")));
    let cancel = alert.addButtonWithTitle(&NSString::from_str(crate::language::tr("Annulla")));
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., W, 246.));
    let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    status.setFrame(rect(0., 42., W, 20.));
    let button = |title: &str, x: f64, length: f64| {
        // SAFETY: il target e il selettore vengono collegati dopo la creazione della vista.
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm)
        };
        b.setFrame(rect(x, 3., length, 32.));
        b
    };
    let pause = button(crate::language::tr("Avvia / ferma  ␣"), 0., 160.);
    pause.setKeyEquivalent(&NSString::from_str(" "));
    pause.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
    let undo = button(crate::language::tr("Annulla tratto"), W - 278., 144.);
    undo.setKeyEquivalent(&NSString::from_str("z"));
    undo.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    let clear = button(crate::language::tr("Cancella tutto"), W - 133., 133.);
    let state = PadState {
        drawing: RefCell::default(),
        armed: Cell::new(false),
        finger: RefCell::default(),
        mouse: Cell::new(false),
        ink: color,
        width: if width.is_finite() {
            f64::from(width.clamp(0.5, 6.))
        } else {
            2.
        },
        status: status.clone(),
        accept,
        undo: undo.clone(),
        clear: clear.clone(),
    };
    let allocated = Pad::alloc(mtm).set_ivars(state);
    // SAFETY: NSView inizializzata sul main thread dopo le ivar Rust.
    let pad: Retained<Pad> =
        unsafe { msg_send![super(allocated), initWithFrame: rect(0.,66.,W,H)] };
    pad.setAllowedTouchTypes(NSTouchTypeMask::Indirect);
    pad.setWantsRestingTouches(false);
    let actions = [
        (&pause, sel!(studioSignaturePause:)),
        (&undo, sel!(studioSignatureUndo:)),
        (&clear, sel!(studioSignatureClear:)),
    ];
    for (b, selector) in actions {
        // SAFETY: i tre metodi prendono NSButton e restano validi per l'intera finestra.
        unsafe {
            b.setTarget(Some(&pad));
            b.setAction(Some(selector));
        }
        content.addSubview(b);
    }
    content.addSubview(&pad);
    content.addSubview(&status);
    alert.setAccessoryView(Some(&content));
    pad.refresh();
    let center = NSNotificationCenter::defaultCenter();
    let window = alert.window();
    // SAFETY: registrazione limitata alla finestra del dialogo sul main thread.
    unsafe {
        center.addObserver_selector_name_object(
            &pad,
            sel!(studioSignatureFocusLost:),
            Some(NSWindowDidResignKeyNotification),
            Some(&window),
        );
    }
    let accepted = alert.runModal() == NSAlertFirstButtonReturn;
    pad.stop(false);
    // SAFETY: scollega le azioni e l'osservatore prima di rilasciare la vista.
    unsafe {
        center.removeObserver_name_object(
            &pad,
            Some(NSWindowDidResignKeyNotification),
            Some(&window),
        );
        for (b, _) in actions {
            b.setTarget(None);
            b.setAction(None);
        }
    }
    if !accepted {
        return Ok(None);
    }
    let mut drawing = pad.ivars().drawing.borrow_mut();
    if drawing.limit || drawing.done.is_empty() {
        return Err("Disegna almeno un tratto prima di usare la firma.".into());
    }
    Ok(Some(std::mem::take(&mut drawing.done)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackpad_native_handlers_registered() {
        use objc2::ClassType;
        let class = Pad::class();
        assert_eq!(class.superclass(), Some(NSView::class()));
        for selector in [
            sel!(touchesBeganWithEvent:),
            sel!(touchesMovedWithEvent:),
            sel!(touchesEndedWithEvent:),
            sel!(touchesCancelledWithEvent:),
            sel!(mouseDown:),
            sel!(mouseDragged:),
            sel!(mouseUp:),
            sel!(studioSignatureFocusLost:),
            sel!(studioSignaturePause:),
            sel!(studioSignatureUndo:),
            sel!(studioSignatureClear:),
        ] {
            assert!(class.instance_method(selector).is_some());
        }
    }

    #[test]
    fn trackpad_click_does_not_leave_ink_and_mouse_drag_works() {
        let mut d = Drawing::default();
        d.push([0.3, 0.2]);
        d.push([0.301, 0.202]);
        assert!(!d.finish_mouse([0.301, 0.203]));
        d.push([0.3, 0.2]);
        d.push([0.6, 0.7]);
        assert!(d.finish_mouse([0.9, 0.8]));
        assert_eq!(d.done.len(), 1);
        assert_eq!(d.done[0].last(), Some(&[0.9, 0.8]));
    }

    #[test]
    fn trackpad_uniform_scale_and_pdf_origin() {
        let surface = NSSize::new(300., 200.);
        let corner = map_touch(NSPoint::new(0., 0.), surface).unwrap();
        let other = map_touch(NSPoint::new(1., 1.), surface).unwrap();
        assert_eq!(corner, [0.25, 0.]);
        assert_eq!(other, [0.75, 1.]);
        let ratio = (other[0] - corner[0]) * W as f32 / ((other[1] - corner[1]) * H as f32);
        assert_eq!(ratio, 1.5);
        assert_eq!(
            map_touch(NSPoint::new(0.5, 0.5), NSSize::new(600., 100.)),
            Some([0.5, 0.5])
        );
        assert!(map_touch(NSPoint::new(f64::NAN, 0.), surface).is_none());
        assert!(map_touch(NSPoint::new(1., 1.), NSSize::new(1., 0.)).is_none());
    }

    #[test]
    fn trackpad_separate_lines_cancellation_and_undo() {
        let mut d = Drawing::default();
        for p in [[0., 0.], [0.2, 0.5], [1., 0.]] {
            d.push(p);
        }
        assert!(d.finish(true));
        let first = d.done.clone();
        d.push([0.4, 0.2]);
        d.push([0.6, 0.7]);
        assert!(!d.finish(false));
        assert_eq!(d.done, first);
        d.push([0.7, 0.6]);
        d.push([0.7, 0.6]);
        d.push([f32::INFINITY, 0.]);
        assert!(!d.finish(true));
        d.push([0.3, 0.2]);
        d.push([0.9, 0.2]);
        assert!(d.finish(true));
        assert_eq!(d.done.len(), 2);
        assert_eq!(d.done[1], [[0.3, 0.2], [0.9, 0.2]]);
        assert_eq!(d.count, 5);
        d.undo();
        assert_eq!(d.done, first);
        assert_eq!(d.count, 3);
        d.undo();
        assert!(d.done.is_empty());
    }

    #[test]
    fn trackpad_preview_matches_ink_and_preserves_corners() {
        let mut d = Drawing::default();
        let path = [[0., 0.], [0.1, 0.21], [0.2, 0.4], [0.22, 0.1], [0.3, 0.8]];
        for p in path {
            d.push(p);
        }
        let preview = filtered(&d.pending);
        assert_eq!(preview[0], path[0]);
        assert_ne!(preview[1], path[1]);
        assert_eq!(preview[2..], path[2..]);
        assert!(d.finish(true));
        assert_eq!(d.done[0], preview);
        let profile = studio_pdf::esign::Profile {
            name: "Prova".into(),
            mode: 1,
            strokes: d.done,
            aspect: 3.,
            pen_width: 2.,
            ..Default::default()
        };
        assert!(profile.validate().is_ok());
    }

    #[test]
    fn trackpad_never_keeps_a_partial_line_when_full() {
        let mut d = Drawing::default();
        d.push([0., 0.]);
        d.push([0., 1.]);
        d.finish(true);
        for i in 0..MAX_POINTS {
            d.push([i as f32 / MAX_POINTS as f32, 0.5]);
        }
        assert!(d.limit);
        assert!(!d.finish(true));
        assert_eq!(d.done.len(), 1);
        assert_eq!(d.count, 2);
        d.undo();
        assert!(!d.limit);
    }
}
