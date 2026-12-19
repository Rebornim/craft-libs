//! Throwaway: a log of tooltips, layers, presses and repaints for one test build. Never merged.

use egui::{Context, Id, LayerId, Rect, ViewportId};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// The log stops growing here.
const MOST_BYTES: usize = 40_000_000;
/// A wait between two passes worth a line, in seconds.
const IDLE: f64 = 0.25;

struct Shown {
    name: String,
    viewport: ViewportId,
    layer: LayerId,
    pass: u64,
    fade: f32,
    exiting: bool,
    rect: Rect,
    missed: u32,
}

struct Log {
    file: File,
    start: Instant,
    bytes: usize,
    last: HashMap<String, String>,
    shown: HashMap<Id, Shown>,
    tips: HashMap<Id, String>,
    asked: Option<f64>,
    ended: Option<Instant>,
    /// A line was written since the last pass ended.
    noted: bool,
    /// The pass brought a press or a release.
    pointer: bool,
}

impl Log {
    fn line(&mut self, text: &str) {
        if self.bytes > MOST_BYTES {
            return;
        }
        let line = format!("[{:9.3}] {text}\n", self.start.elapsed().as_secs_f64());
        self.bytes += line.len();
        self.noted = true;
        let _ = self.file.write_all(line.as_bytes());
    }
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

fn with<R>(run: impl FnOnce(&mut Log) -> R) -> Option<R> {
    LOG.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(run)
}

/// Starts the log in `file`.
pub fn start(file: File) {
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = Some(Log {
        file,
        start: Instant::now(),
        bytes: 0,
        last: HashMap::new(),
        shown: HashMap::new(),
        tips: HashMap::new(),
        asked: None,
        ended: None,
        noted: false,
        pointer: false,
    });
}

/// Writes one line.
pub fn log(text: impl AsRef<str>) {
    with(|log| log.line(text.as_ref()));
}

/// Writes `value` when it differs from the last one written under `key`.
pub fn changed(key: &str, value: String) {
    with(|log| {
        if log.last.get(key) != Some(&value) {
            log.line(&format!("{key}: {value}"));
            log.last.insert(key.to_owned(), value);
        }
    });
}

/// Whether the running pass brought a press or a release.
pub fn pointer_busy() -> bool {
    with(|log| log.pointer).unwrap_or(false)
}

/// The running pass brought a press or a release.
pub(crate) fn pointer_event() {
    with(|log| log.pointer = true);
}

/// What a tooltip's code decided this pass; a line when it differs from the last pass.
pub(crate) fn tip(id: Id, name: impl FnOnce() -> Option<String>, state: String) {
    let key = format!("tip {:x}", id.value());
    if with(|log| log.last.get(&key) == Some(&state)).unwrap_or(true) {
        return;
    }
    let name = name();
    with(|log| {
        if let Some(name) = name {
            log.tips.insert(id, name);
        }
        let name = log.tips.get(&id).cloned().unwrap_or_default();
        log.line(&format!("{key} {name:?} {state}"));
        log.last.insert(key, state);
    });
}

/// A layer the overlay host showed this pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layer(ctx: &Context, id: Id, kind: &str, layer: LayerId, fade: f32, exiting: bool, rect: Rect, place: impl FnOnce() -> String) {
    let (viewport, pass) = (ctx.viewport_id(), ctx.cumulative_pass_nr());
    with(|log| {
        let name = format!("{kind} {:x} {:?}", id.value(), log.tips.get(&id).cloned().unwrap_or_default());
        let tooltip = kind == "Tooltip";
        let news = log.shown.get(&id).is_none_or(|old| old.exiting != exiting || old.missed > 0 || (tooltip && !same(old.rect, rect)));
        if news {
            log.line(&format!("layer {name} exiting={exiting} fade={fade:.2} rect={} {}", show(rect), place()));
        }
        log.shown.insert(id, Shown { name, viewport, layer, pass, fade, exiting, rect, missed: 0 });
    });
}

fn same(a: Rect, b: Rect) -> bool {
    a.min.distance(b.min) < 0.5 && a.max.distance(b.max) < 0.5
}

/// A rect as "x0,y0..x1,y1".
pub fn show(rect: Rect) -> String {
    format!("{:.1},{:.1}..{:.1},{:.1}", rect.min.x, rect.min.y, rect.max.x, rect.max.y)
}

/// A repaint the runtime asked for.
pub(crate) fn asked(viewport: ViewportId, seconds: f64) {
    if viewport == ViewportId::ROOT {
        with(|log| log.asked = Some(log.asked.map_or(seconds, |before| before.min(seconds))));
    }
}

/// The pass begins.
pub(crate) fn begin_pass(ctx: &Context) {
    if with(|_| ()).is_none() || ctx.viewport_id() != ViewportId::ROOT {
        return;
    }
    let (window, focused) = ctx.input(|input| (input.viewport().clone(), input.focused));
    let monitors = super::windows::WindowHost::of(ctx).monitors();
    changed(
        "window",
        format!(
            "content={} inner={} outer={} ppp={} native={:?} zoom={} monitor_size={:?} max={:?} full={:?} min={:?} focused={focused} usable={} monitors={monitors:?}",
            show(ctx.content_rect()),
            window.inner_rect.map_or("none".into(), show),
            window.outer_rect.map_or("none".into(), show),
            ctx.pixels_per_point(),
            window.native_pixels_per_point,
            ctx.zoom_factor(),
            window.monitor_size,
            window.maximized,
            window.fullscreen,
            window.minimized,
            show(super::egui::areas::safe_rect_raw(ctx)),
        ),
    );
    let causes = ctx.repaint_causes().iter().take(4).map(ToString::to_string).collect::<Vec<_>>().join(" | ");
    let first = ctx.current_pass_index() == 0;
    with(|log| {
        let gap = log.ended.map_or(0.0, |ended| ended.elapsed().as_secs_f64());
        if gap > IDLE {
            let visible: Vec<_> =
                log.shown.values().map(|shown| format!("{} fade={:.2} exiting={}", shown.name, shown.fade, shown.exiting)).collect();
            let late = log.asked.is_some_and(|asked| gap > asked + IDLE);
            log.line(&format!(
                "no frames for {gap:.2} s; asked for one after {:?} s{}; on screen: {visible:?}; woken by {causes}",
                log.asked,
                if late { " LATE" } else { "" }
            ));
        }
        if first {
            log.asked = None;
        }
    });
}

/// The pass ends.
pub(crate) fn end_pass(ctx: &Context) {
    if with(|_| ()).is_none() {
        return;
    }
    let (viewport, pass) = (ctx.viewport_id(), ctx.cumulative_pass_nr());
    let discard = ctx.will_discard();
    let quiet: Vec<(Id, LayerId)> = with(|log| {
        log.shown.iter().filter(|(_, shown)| shown.viewport == viewport && shown.pass != pass).map(|(id, shown)| (*id, shown.layer)).collect()
    })
    .unwrap_or_default();
    // egui's memory is read before the log's lock is taken again
    let quiet: Vec<(Id, bool)> = quiet.into_iter().map(|(id, layer)| (id, ctx.memory(|memory| memory.areas().visible_last_frame(&layer)))).collect();
    with(|log| {
        for (id, painted) in quiet {
            let Some(shown) = log.shown.get_mut(&id) else { continue };
            shown.missed += 1;
            let text = match shown.missed {
                1 => Some(format!("layer {} STOPPED RUNNING at fade={:.2} exiting={}", shown.name, shown.fade, shown.exiting)),
                3 if painted => Some(format!("layer {} STILL PAINTED though its code does not run", shown.name)),
                _ => None,
            };
            if shown.missed >= 2 && !painted {
                log.shown.remove(&id);
            }
            if let Some(text) = text {
                log.line(&text);
            }
        }
        if viewport != ViewportId::ROOT {
            return;
        }
        let moving = log.shown.values().any(|shown| shown.exiting || shown.fade < 1.0);
        if log.noted || moving {
            let shown: Vec<_> =
                log.shown.values().map(|shown| format!("{} {:.2}{}", shown.name, shown.fade, if shown.exiting { " exiting" } else { "" })).collect();
            let asked = log.asked;
            log.line(&format!("  pass {pass} discard={discard} asked={asked:?} layers={shown:?}"));
        }
        log.noted = false;
        log.pointer = false;
        log.ended = Some(Instant::now());
    });
}
