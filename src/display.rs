// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! The guest's screen from the host: a VZVirtualMachineView kept on screen in a tiny window,
//! shots read from the IOSurface its layers show, clicks and keys sent to it as NSEvents, which
//! VZ hands to the guest's pointer and keyboard; `open` moves the view into a normal window.
//!
//! The tiny window is Vitrine's `DisplaySink` (Apache-2.0,
//! https://github.com/vitrine-vm/vitrine/blob/main/Sources/VitrineVZ/DisplaySink.swift): a view
//! presents the display only while it is in a window that is composited, so the window is opaque,
//! 4×4 points, at desktop level + 1, below every app's window.

use std::path::Path;
use std::time::Duration;
use std::{fs, io, thread};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{
  NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBitmapImageFileType,
  NSBitmapImageRep, NSColorSpace, NSEvent, NSEventModifierFlags, NSEventType, NSScreen, NSView,
  NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CGAffineTransform;
use objc2_core_graphics::{
  CGEvent, CGEventField, CGScrollEventUnit, CGWindowLevelForKey, CGWindowLevelKey,
};
use objc2_core_image::CIImage;
use objc2_foundation::{NSDictionary, NSPoint, NSProcessInfo, NSRect, NSSize, NSString};
use objc2_io_surface::IOSurfaceRef;
use objc2_quartz_core::CALayer;
use objc2_virtualization::{VZVirtualMachine, VZVirtualMachineView};

use crate::bad;
use crate::vm::{Host, Screen};

/// The Mac's main display; none off the main thread or with no display, as over SSH with no
/// session.
pub fn host() -> Option<Host> {
  let mtm = MainThreadMarker::new()?;
  let screen = NSScreen::mainScreen(mtm)?;
  let size = screen.frame().size;
  Some(Host {
    size: (size.width, size.height),
    room: room(&screen, mtm),
    scale: screen.backingScaleFactor(),
  })
}

/// The style of `open`'s window.
fn style() -> NSWindowStyleMask {
  NSWindowStyleMask::Titled
    | NSWindowStyleMask::Closable
    | NSWindowStyleMask::Miniaturizable
    | NSWindowStyleMask::Resizable
}

/// The points `open`'s window has for its content on the display: its visible area, the menu bar
/// and the Dock out, less the title bar.
fn room(screen: &NSScreen, mtm: MainThreadMarker) -> (f64, f64) {
  let room = NSWindow::contentRectForFrameRect_styleMask(screen.visibleFrame(), style(), mtm).size;
  (room.width, room.height)
}

/// One input event, done on the main thread; the waits between them are the caller's.
pub enum Act {
  Move(f64, f64),
  Button {
    x: f64,
    y: f64,
    right: bool,
    down: bool,
    clicks: isize,
  },
  Key(u16, bool),
  /// The wheel turned a notch, down or up, where the pointer is.
  Wheel(bool),
}

pub struct Display {
  view: Retained<VZVirtualMachineView>,
  /// The tiny window's content, which holds the view while no window is open.
  holder: Retained<NSView>,
  window: Option<Retained<NSWindow>>,
  /// The screen the VM runs with, which its config may since have changed.
  pub screen: Screen,
  title: String,
  /// Modifiers held by the keys sent so far.
  flags: NSEventModifierFlags,
  /// The mouse button held, right or not: a move then is a drag.
  held: Option<bool>,
  _sink: Retained<NSWindow>,
}

impl Display {
  pub fn new(
    mtm: MainThreadMarker,
    machine: &VZVirtualMachine,
    screen: Screen,
    title: &str,
  ) -> Self {
    let origin =
      NSScreen::mainScreen(mtm).map(|x| x.frame().origin).unwrap_or(NSPoint::new(0.0, 0.0));
    let tiny = NSSize::new(4.0, 4.0);
    // SAFETY: a window made and used on the main thread, kept by `Display`.
    let sink = unsafe {
      NSWindow::initWithContentRect_styleMask_backing_defer(
        NSWindow::alloc(mtm),
        NSRect::new(origin, tiny),
        NSWindowStyleMask::Borderless,
        NSBackingStoreType::Buffered,
        false,
      )
    };

    unsafe { sink.setReleasedWhenClosed(false) };
    sink.setIgnoresMouseEvents(true);
    sink.setHasShadow(false);
    sink.setLevel(CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize + 1);
    sink.setCollectionBehavior(
      NSWindowCollectionBehavior::Stationary
        | NSWindowCollectionBehavior::IgnoresCycle
        | NSWindowCollectionBehavior::CanJoinAllSpaces,
    );

    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(screen.width, screen.height));
    // SAFETY: the view shows the VM, both alive while `Display` is.
    let view = unsafe {
      let view = VZVirtualMachineView::initWithFrame(VZVirtualMachineView::alloc(mtm), frame);
      view.setVirtualMachine(Some(machine));
      view.setAutomaticallyReconfiguresDisplay(false);
      view.setCapturesSystemKeys(false);
      view
    };

    let holder =
      NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), tiny));
    holder.addSubview(&view);
    sink.setContentView(Some(&holder));
    sink.orderFrontRegardless();

    let flags = NSEventModifierFlags::empty();
    let (window, held) = (None, None);
    Self { view, holder, window, screen, title: title.into(), flags, held, _sink: sink }
  }

  /// The screen as a bitmap, scaled by `k`, opaque: Linux's framebuffer is XRGB, its unused byte
  /// zero, which an image reads as alpha.
  fn image(&self, k: f64) -> io::Result<Retained<NSBitmapImageRep>> {
    let surface = surface(&self.view).ok_or_else(|| later("the screen has no frame yet"))?;
    let t = CGAffineTransform { a: k, b: 0.0, c: 0.0, d: k, tx: 0.0, ty: 0.0 };
    // SAFETY: the surface is an IOSurface (checked by `surface`), kept alive by the layer.
    let image = unsafe {
      let surface = &*(Retained::as_ptr(&surface) as *const IOSurfaceRef);
      let image = CIImage::imageWithIOSurface(surface);
      image.imageBySettingAlphaOneInExtent(image.extent()).imageByApplyingTransform(t)
    };

    Ok(NSBitmapImageRep::initWithCIImage(NSBitmapImageRep::alloc(), &image))
  }

  /// Writes a PNG of the screen at the shot's size, a pixel a point, or `full`, at the display's
  /// own pixels; returns its size in pixels.
  pub fn shot(&self, path: &Path, full: bool) -> io::Result<(isize, isize)> {
    let rep = self.image(if full { 1.0 } else { 1.0 / self.screen.scale })?;
    let none = NSDictionary::new();
    // SAFETY: no properties, which the method takes as a dictionary of property keys to objects.
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &none) };
    let png = png.ok_or_else(|| later("the shot can't be written as PNG"))?;
    let written = fs::write(path, png.to_vec());
    written.map_err(|e| bad(format!("{}: can't be written: {e}", path.display())))?;
    Ok((rep.pixelsWide(), rep.pixelsHigh()))
  }

  /// The share of the screen that isn't dark, from 0 to 1: a system starting up shows a black
  /// screen with a logo or text, a desktop is lit.
  pub fn lit(&self) -> io::Result<f64> {
    let rep = self.image(64.0 / (self.screen.width * self.screen.scale))?;
    let rgb = NSColorSpace::deviceRGBColorSpace();
    let (w, h) = (rep.pixelsWide(), rep.pixelsHigh());
    let mut n = 0;
    for y in 0..h {
      for x in 0..w {
        let color = rep.colorAtX_y(x, y).and_then(|x| x.colorUsingColorSpace(&rgb));
        n += color.is_some_and(|x| x.brightnessComponent() > 0.15) as isize;
      }
    }

    Ok(n as f64 / (w * h).max(1) as f64)
  }

  pub fn act(&mut self, act: Act) -> io::Result<()> {
    let window = self.view.window().ok_or_else(|| bad("the screen isn't shown"))?;
    let now = NSProcessInfo::processInfo().systemUptime();
    let number = window.windowNumber();

    // The button held after this event, which a move then drags.
    let (kind, x, y, clicks, held) = match act {
      Act::Key(code, down) => return self.key(code, down, number, now),
      Act::Wheel(down) => return self.wheel(down),
      Act::Move(x, y) => match self.held {
        None => (NSEventType::MouseMoved, x, y, 0, None),
        Some(false) => (NSEventType::LeftMouseDragged, x, y, 1, Some(false)),
        Some(true) => (NSEventType::RightMouseDragged, x, y, 1, Some(true)),
      },
      Act::Button { x, y, right, down, clicks } => {
        let kind = match (right, down) {
          (false, true) => NSEventType::LeftMouseDown,
          (false, false) => NSEventType::LeftMouseUp,
          (true, true) => NSEventType::RightMouseDown,
          (true, false) => NSEventType::RightMouseUp,
        };

        (kind, x, y, clicks, down.then_some(right))
      }
    };

    let at = self.point(x, y)?;
    let pressure = if held.is_some() { 1.0 } else { 0.0 };

    let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
      kind,
      at,
      NSEventModifierFlags::empty(),
      now,
      number,
      None,
      0,
      clicks,
      pressure,
    );
    let mut e = e.ok_or_else(|| bad("no mouse event"))?;

    // An event made this way says button 0 whatever its type, and VZ reads the button from it.
    let right = [NSEventType::RightMouseDown, NSEventType::RightMouseUp];
    if right.contains(&kind) || kind == NSEventType::RightMouseDragged {
      let cg = e.CGEvent().ok_or_else(|| bad("no mouse event"))?;
      CGEvent::set_integer_value_field(Some(&cg), CGEventField::MouseEventButtonNumber, 1);
      e = NSEvent::eventWithCGEvent(&cg).ok_or_else(|| bad("no mouse event"))?;
    }

    match kind {
      NSEventType::LeftMouseDown => self.view.mouseDown(&e),
      NSEventType::LeftMouseUp => self.view.mouseUp(&e),
      NSEventType::RightMouseDown => self.view.rightMouseDown(&e),
      NSEventType::RightMouseUp => self.view.rightMouseUp(&e),
      NSEventType::LeftMouseDragged => self.view.mouseDragged(&e),
      NSEventType::RightMouseDragged => self.view.rightMouseDragged(&e),
      _ => self.view.mouseMoved(&e),
    }

    self.held = held;
    Ok(())
  }

  /// A notch of the wheel, down as the wheel turned towards the person: CG's delta is the
  /// content's, negative down. VZ passes the pixels to its digitizer's high-resolution wheel,
  /// where a notch is 120 (a line event gives 10, which Linux adds up to no notch).
  fn wheel(&self, down: bool) -> io::Result<()> {
    let delta = if down { -120 } else { 120 };
    let cg = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, delta, 0, 0);
    let cg = cg.ok_or_else(|| bad("no scroll event"))?;
    let e = NSEvent::eventWithCGEvent(&cg).ok_or_else(|| bad("no scroll event"))?;
    self.view.scrollWheel(&e);
    Ok(())
  }

  /// A key down or up; a modifier as `flagsChanged`, as a keyboard sends it, with its device bit:
  /// VZ reads a modifier flag without one as the key released.
  fn key(&mut self, code: u16, down: bool, window: isize, now: f64) -> io::Result<()> {
    let modifier = MODIFIERS.iter().find(|x| x.0 == code);
    if let Some((_, flag, bit)) = modifier {
      let both = NSEventModifierFlags(flag.0 | bit);
      match down {
        true => self.flags |= both,
        false => self.flags &= NSEventModifierFlags(!both.0),
      }
    }

    let kind = match (modifier.is_some(), down) {
      (true, _) => NSEventType::FlagsChanged,
      (false, true) => NSEventType::KeyDown,
      (false, false) => NSEventType::KeyUp,
    };

    let empty = NSString::new();
    let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
      kind,
      NSPoint::new(0.0, 0.0),
      self.flags,
      now,
      window,
      None,
      &empty,
      &empty,
      false,
      code,
    );
    let e = e.ok_or_else(|| bad("no key event"))?;

    match kind {
      NSEventType::FlagsChanged => self.view.flagsChanged(&e),
      NSEventType::KeyDown => self.view.keyDown(&e),
      _ => self.view.keyUp(&e),
    }

    Ok(())
  }

  /// The shot's size now: the display's, which the guest may have changed since it started.
  fn size(&self) -> (f64, f64) {
    let Screen { width, height, scale } = self.screen;
    let Some(surface) = surface(&self.view) else { return (width, height) };
    // SAFETY: as in `image`.
    let surface = unsafe { &*(Retained::as_ptr(&surface) as *const IOSurfaceRef) };
    (surface.width() as f64 / scale, surface.height() as f64 / scale)
  }

  /// A shot's pixel in the view's window: the view shows the display scaled to fit, centered.
  fn point(&self, x: f64, y: f64) -> io::Result<NSPoint> {
    let (w, h) = self.size();
    if x >= w || y >= h {
      return Err(bad(format!("({x}, {y}) is outside the {w}×{h} screen")));
    }

    let b = self.view.bounds().size;
    let k = (b.width / w).min(b.height / h);
    let (ox, oy) = ((b.width - w * k) / 2.0, (b.height - h * k) / 2.0);
    let (px, py) = (ox + (x + 0.5) * k, oy + (y + 0.5) * k);
    let py = if self.view.isFlipped() { py } else { b.height - py };
    Ok(self.view.convertPoint_toView(NSPoint::new(px, py), None))
  }

  /// Shows the VM in a normal window, made the first time; the app gets a Dock icon meanwhile.
  pub fn open(&mut self, mtm: MainThreadMarker) -> io::Result<()> {
    let app = NSApplication::sharedApplication(mtm);
    let window = match &self.window {
      Some(x) => x.clone(),
      None => {
        let Screen { width: w, height: h, .. } = self.screen;
        let k = NSScreen::mainScreen(mtm).map_or(1.0, |x| self.screen.fit(room(&x, mtm)));
        // SAFETY: a window made and used on the main thread, kept in `self.window`.
        let window = unsafe {
          NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w * k, h * k)),
            style(),
            NSBackingStoreType::Buffered,
            false,
          )
        };

        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(&self.title));
        window.setContentAspectRatio(NSSize::new(w, h));
        self.view.removeFromSuperview();
        window.setContentView(Some(&self.view));
        window.center();
        self.window = Some(window.clone());
        window
      }
    };

    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&self.view));
    app.activate();
    Ok(())
  }

  /// Puts the view back in the tiny window once the person has closed the VM's window.
  pub fn tick(&mut self, mtm: MainThreadMarker) {
    let closed = self.window.as_ref().is_some_and(|x| !x.isVisible() && !x.isMiniaturized());
    if !closed {
      return;
    }

    if let Some(window) = self.window.take() {
      window.setContentView(None);
    }

    let Screen { width: w, height: h, .. } = self.screen;
    self.view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
    self.holder.addSubview(&self.view);
    NSApplication::sharedApplication(mtm)
      .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
  }
}

/// The IOSurface the view's layers show: VZ's framebuffer.
fn surface(view: &NSView) -> Option<Retained<AnyObject>> {
  let cls = AnyClass::get(c"IOSurface")?;

  fn find(layer: &CALayer, cls: &AnyClass) -> Option<Retained<AnyObject>> {
    // SAFETY: reading a layer's contents and sublayers on the main thread.
    if let Some(x) = unsafe { layer.contents() } {
      // SAFETY: isKindOfClass: on an object.
      let ok: bool = unsafe { msg_send![&*x, isKindOfClass: cls] };
      if ok {
        return Some(x);
      }
    }

    let subs = unsafe { layer.sublayers() }?;
    subs.iter().find_map(|x| find(&x, cls))
  }

  if let Some(x) = view.layer().and_then(|x| find(&x, cls)) {
    return Some(x);
  }

  view.subviews().iter().find_map(|x| surface(&x))
}

/// A shot's failure that a moment may get past: `shot` tries again.
fn later(msg: &str) -> io::Error {
  io::Error::new(io::ErrorKind::WouldBlock, msg)
}

// MARK: Keys

/// Modifier key codes, their flag and their left-hand device bit (IOKit's NX_DEVICE*KEYMASK).
const MODIFIERS: [(u16, NSEventModifierFlags, usize); 4] = [
  (0x37, NSEventModifierFlags::Command, 0x08),
  (0x38, NSEventModifierFlags::Shift, 0x02),
  (0x3A, NSEventModifierFlags::Option, 0x20),
  (0x3B, NSEventModifierFlags::Control, 0x01),
];

/// macOS's virtual key codes of the US layout's keys, as the characters they type unshifted.
const CHARS: &[(char, u16)] = &[
  ('a', 0),
  ('s', 1),
  ('d', 2),
  ('f', 3),
  ('h', 4),
  ('g', 5),
  ('z', 6),
  ('x', 7),
  ('c', 8),
  ('v', 9),
  ('b', 11),
  ('q', 12),
  ('w', 13),
  ('e', 14),
  ('r', 15),
  ('y', 16),
  ('t', 17),
  ('1', 18),
  ('2', 19),
  ('3', 20),
  ('4', 21),
  ('6', 22),
  ('5', 23),
  ('=', 24),
  ('9', 25),
  ('7', 26),
  ('-', 27),
  ('8', 28),
  ('0', 29),
  (']', 30),
  ('o', 31),
  ('u', 32),
  ('[', 33),
  ('i', 34),
  ('p', 35),
  ('l', 37),
  ('j', 38),
  ('\'', 39),
  ('k', 40),
  (';', 41),
  ('\\', 42),
  (',', 43),
  ('/', 44),
  ('n', 45),
  ('m', 46),
  ('.', 47),
  (' ', 49),
  ('`', 50),
];

/// The characters typed with Shift, and the key's unshifted character.
const SHIFTED: &[(char, char)] = &[
  ('~', '`'),
  ('!', '1'),
  ('@', '2'),
  ('#', '3'),
  ('$', '4'),
  ('%', '5'),
  ('^', '6'),
  ('&', '7'),
  ('*', '8'),
  ('(', '9'),
  (')', '0'),
  ('_', '-'),
  ('+', '='),
  ('{', '['),
  ('}', ']'),
  ('|', '\\'),
  (':', ';'),
  ('"', '\''),
  ('<', ','),
  ('>', '.'),
  ('?', '/'),
];

const NAMES: &[(&str, u16)] = &[
  ("enter", 36),
  ("return", 36),
  ("tab", 48),
  ("space", 49),
  ("backspace", 51),
  ("esc", 53),
  ("escape", 53),
  ("cmd", 0x37),
  ("command", 0x37),
  ("super", 0x37),
  ("win", 0x37),
  ("meta", 0x37),
  ("shift", 0x38),
  ("capslock", 57),
  ("alt", 0x3A),
  ("option", 0x3A),
  ("opt", 0x3A),
  ("ctrl", 0x3B),
  ("control", 0x3B),
  ("f1", 122),
  ("f2", 120),
  ("f3", 99),
  ("f4", 118),
  ("f5", 96),
  ("f6", 97),
  ("f7", 98),
  ("f8", 100),
  ("f9", 101),
  ("f10", 109),
  ("f11", 103),
  ("f12", 111),
  ("insert", INSERT),
  ("home", 115),
  ("pageup", 116),
  ("delete", 117),
  ("del", 117),
  ("end", 119),
  ("pagedown", 121),
  ("left", 123),
  ("right", 124),
  ("down", 125),
  ("up", 126),
];

const SHIFT: u16 = 0x38;
/// The Help key, where a Mac keyboard has Insert. VZ sends nothing for it, nor for any other code.
pub const INSERT: u16 = 114;

/// The keys that type `c`: Shift first when it needs it.
pub fn chord(c: char) -> Option<Vec<u16>> {
  let code = |c: char| CHARS.iter().find(|x| x.0 == c).map(|x| x.1);
  match c {
    '\n' => Some(vec![36]),
    '\t' => Some(vec![48]),
    'A'..='Z' => Some(vec![SHIFT, code(c.to_ascii_lowercase())?]),
    _ => match SHIFTED.iter().find(|x| x.0 == c) {
      Some((_, base)) => Some(vec![SHIFT, code(*base)?]),
      None => Some(vec![code(c)?]),
    },
  }
}

/// `cmd+shift+t`'s key codes, in order; a character typed with Shift brings it.
pub fn combo(spec: &str) -> io::Result<Vec<u16>> {
  let key = |name: &str| -> Option<Vec<u16>> {
    let lower = name.to_ascii_lowercase();
    if let Some((_, code)) = NAMES.iter().find(|x| x.0 == lower) {
      return Some(vec![*code]);
    }

    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
      (Some(c), None) => chord(c.to_ascii_lowercase()),
      _ => None,
    }
  };

  // `+` alone, or last after another `+`, is the key itself.
  let spec = spec.trim();
  let mut names: Vec<&str> = spec.split('+').collect();
  if spec.ends_with("++") || spec == "+" {
    names.retain(|x| !x.is_empty());
    names.push("+");
  }

  let mut codes = Vec::new();
  for x in names {
    for code in key(x).ok_or_else(|| bad(format!("unknown key {x:?} in {spec:?}")))? {
      if !codes.contains(&code) {
        codes.push(code);
      }
    }
  }

  Ok(codes)
}

pub type Do<'a> = &'a dyn Fn(Act) -> io::Result<()>;

fn pause(ms: u64) {
  thread::sleep(Duration::from_millis(ms));
}

/// Presses the keys in order and releases them in reverse.
fn press(codes: &[u16], act: Do) -> io::Result<()> {
  down(codes, act)?;
  up(codes, act)
}

fn down(codes: &[u16], act: Do) -> io::Result<()> {
  for code in codes {
    act(Act::Key(*code, true))?;
    pause(5);
  }

  Ok(())
}

fn up(codes: &[u16], act: Do) -> io::Result<()> {
  for code in codes.iter().rev() {
    act(Act::Key(*code, false))?;
    pause(5);
  }

  Ok(())
}

pub fn pointer(x: f64, y: f64, right: Option<bool>, clicks: isize, act: Do) -> io::Result<String> {
  act(Act::Move(x, y))?;
  pause(50);
  let Some(right) = right else { return Ok(String::new()) };
  for n in 1..=clicks.clamp(1, 3) {
    act(Act::Button { x, y, right, down: true, clicks: n })?;
    pause(30);
    act(Act::Button { x, y, right, down: false, clicks: n })?;
    pause(60);
  }

  Ok(String::new())
}

/// Presses the left button at `from`, moves to `to` in steps, stays a moment and lets go, as a
/// person drags: an app starts a drag once the pointer goes a few pixels with the button down, a
/// drop target takes it once it has seen the pointer over it. A failed step lets the button go.
pub fn drag(from: (f64, f64), to: (f64, f64), act: Do) -> io::Result<String> {
  let ((x, y), (x2, y2)) = (from, to);
  // The target checked first: a point off the screen fails only when a step reaches it.
  act(Act::Move(x2, y2))?;
  act(Act::Move(x, y))?;
  pause(50);
  act(Act::Button { x, y, right: false, down: true, clicks: 1 })?;

  let mut at = from;
  let moved = (|| {
    pause(150);
    let steps = 20;
    for i in 1..=steps {
      let k = i as f64 / steps as f64;
      let next = (x + (x2 - x) * k, y + (y2 - y) * k);
      act(Act::Move(next.0, next.1))?;
      at = next;
      pause(25);
    }

    pause(300);
    act(Act::Move(x2, y2))
  })();

  pause(100);
  act(Act::Button { x: at.0, y: at.1, right: false, down: false, clicks: 1 })?;
  pause(100);
  moved.map(|_| String::new())
}

/// Turns the wheel `n` notches at a point, down, or up when negative, a notch at a time as a
/// wheel turns.
pub fn scroll(x: f64, y: f64, n: i32, act: Do) -> io::Result<String> {
  act(Act::Move(x, y))?;
  pause(50);
  for _ in 0..n.unsigned_abs() {
    act(Act::Wheel(n > 0))?;
    pause(30);
  }

  Ok(String::new())
}

pub fn typing(text: &str, act: Do) -> io::Result<String> {
  let chords: Vec<Vec<u16>> = text
    .chars()
    .map(|c| {
      chord(c).ok_or_else(|| bad(format!("can't type {c:?}: only the US layout's characters")))
    })
    .collect::<io::Result<_>>()?;

  for x in chords {
    press(&x, act)?;
    pause(10);
  }

  Ok(String::new())
}

/// Presses the keys and releases them, or with `hold` only presses them, or only releases them
/// (false), in reverse.
pub fn keys(spec: &str, hold: Option<bool>, act: Do) -> io::Result<String> {
  let codes = combo(spec)?;
  match hold {
    None => press(&codes, act)?,
    Some(true) => down(&codes, act)?,
    Some(false) => up(&codes, act)?,
  }

  Ok(String::new())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn chords() {
    assert_eq!(chord('a'), Some(vec![0]));
    assert_eq!(chord('A'), Some(vec![SHIFT, 0]));
    assert_eq!(chord('!'), Some(vec![SHIFT, 18]));
    assert_eq!(chord('\n'), Some(vec![36]));
    assert_eq!(chord('é'), None);
    for c in (' '..='~').filter(|x| *x != '\x7f') {
      assert!(chord(c).is_some(), "{c:?}");
    }
  }

  #[test]
  fn combos() {
    assert_eq!(combo("cmd+space").unwrap(), vec![0x37, 49]);
    assert_eq!(combo("Ctrl+Alt+T").unwrap(), vec![0x3B, 0x3A, 17]);
    assert_eq!(combo("enter").unwrap(), vec![36]);
    assert_eq!(combo("insert+n").unwrap(), vec![INSERT, 45]);
    assert_eq!(combo("cmd++").unwrap(), vec![0x37, SHIFT, 24]);
    assert_eq!(combo("cmd+?").unwrap(), vec![0x37, SHIFT, 44]);
    assert_eq!(combo("shift+!").unwrap(), vec![SHIFT, 18]);
    assert!(combo("cmd+nope").is_err());
  }

  #[test]
  fn drag_off_screen() {
    // A screen of 100 pixels: nothing pressed for a target past it.
    let pressed = std::cell::Cell::new(false);
    let act = |x: Act| {
      pressed.set(pressed.get() || matches!(x, Act::Button { .. }));
      match x {
        Act::Move(x, y) if x > 100.0 || y > 100.0 => Err(bad("off the screen")),
        _ => Ok(()),
      }
    };

    assert!(drag((10.0, 10.0), (200.0, 10.0), &act).is_err());
    assert!(!pressed.get());
  }
}
