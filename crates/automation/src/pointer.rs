//! The agent pointer: a second, clearly marked pointer that acts out an agent's command before it runs.
//!
//! Requests from the agent link ([`crate::agents::AgentLink`]) carry the window's context; a script's or a test's
//! (`--control`) do not and run as they always did. [`crate::ControlChannel::next_request`] holds a command while the
//! pointer moves to its button and its places, then hands it to the app once. The pointer draws itself after the
//! app's UI, so an app that does nothing still gets one: the button is found by the command's name in the window's
//! access tree.
//!
//! An app says where its work is with one call per frame, before it takes its requests: [`aim`].

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use craft_ui::runtime::windows::WindowHost;
use egui::{Align2, Color32, Context, FontId, Id, LayerId, Order, Pos2, Rect, Stroke, Vec2, ViewportId, pos2, vec2};
use serde_json::Value;

use crate::control::ControlRequest;

/// The most one request is acted out for, in seconds.
pub const BUDGET: f64 = 1.3;
/// The most a whole queue of requests is acted out for, in seconds: each gets a share of it.
pub const QUEUE_BUDGET: f64 = 6.0;
/// A request with less time than this left before its deadline runs at once.
const DEADLINE_MARGIN: std::time::Duration = std::time::Duration::from_secs(20);

const GLIDE: f64 = 0.22;
const LAND: f64 = 0.03;
const CLICK: f64 = 0.22;
const TRACE: f64 = 0.45;
/// How long the plan waits for a control that is not drawn yet, such as the buttons of a tab just opened.
const SETTLE: f64 = 0.12;
const RIPPLE: f64 = 0.6;
const GLOW: f64 = 1.5;
const FAILED: f64 = 2.4;
const REST: f64 = 2.0;
/// The glide into the resting place.
const PARK: f64 = 0.75;
/// How long a clicked button stays lit.
const LIT: f64 = 0.35;
/// How near the person's mouse makes the pointer see-through, and how faint it gets.
const NEAR: f32 = 80.0;
/// The squash and stretch as a batch lands.
const SQUASH: f64 = 0.32;
/// The glide to what a command changed, after it ran.
const AFTER: f64 = 0.25;
/// A command that comes again within this many seconds counts as a run of the same work.
const AGAIN: f64 = 3.0;
/// How long a batch's count shows once it landed.
const LANDED: f64 = 2.0;
/// The ring a batch makes as the pointer lands in its work: how far it spreads and for how long.
const RING: f32 = 40.0;
const RING_TIME: f64 = 0.7;
const FAILURE: Color32 = Color32::from_rgb(0xb3, 0x16, 0x1f);

/// One thing the pointer does for a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// Click the control with this name, wherever the window drew it.
    Control(String),
    /// Click this place.
    Click(Pos2),
    /// Press at the first place, follow the others and let go.
    Trace(Vec<Pos2>),
    /// Drag a box from the first place to the second.
    Box(Pos2, Pos2),
    /// Press at the first place and drag through the others with the arrow: a slider, or a turn of the view.
    Drag(Vec<Pos2>),
}

/// Where a command works on screen now. [`aim`] asks again every frame, so a place on a model or in a scrolled page
/// moves with the view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    /// The command's name in the app's own words.
    pub label: Option<String>,
    /// What the pointer does, in order. Empty: the button named by the command, when there is one.
    pub stops: Vec<Stop>,
    /// What the command changed, which lights up once it ran.
    pub changed: Vec<Rect>,
    /// The true outlines of what changed, such as the corners of a rotated shape: these light up instead of `changed`.
    pub outlines: Vec<Vec<Pos2>>,
    /// The canvas, whose corner the pointer rests in.
    pub canvas: Option<Rect>,
    /// Where the pointer rests once the command ran, instead of where it stopped.
    pub rests_at: Option<Pos2>,
    /// The place is behind the model: the pointer goes faint.
    pub behind: bool,
    /// The app's accent colour.
    pub accent: Option<Color32>,
}

/// The requests of one server the app has not taken yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    pub(crate) fn add(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn done(&self) {
        let _ = self.0.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }

    fn now(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
}

/// What a request from the agent link carries: the window it is acted out in.
#[derive(Clone)]
pub(crate) struct Link {
    ctx: Context,
    pub(crate) waiting: Waiting,
}

impl Link {
    pub(crate) fn new(host: &WindowHost) -> Self {
        let ctx = host.context().clone();
        ctx.add_plugin(Plugin::default());
        Self { ctx, waiting: Waiting::default() }
    }
}

/// One step of the show.
#[derive(Clone, Debug)]
enum Leg {
    Glide(usize),
    Click(usize),
    Trace(usize),
    Pause,
}

impl Leg {
    fn seconds(&self) -> f64 {
        match self {
            Self::Glide(_) => GLIDE + LAND,
            Self::Click(_) | Self::Pause => CLICK,
            Self::Trace(_) => TRACE,
        }
    }
}

/// A command the pointer acts out or has just acted out.
#[derive(Clone)]
struct Act {
    id: usize,
    command: String,
    params: Value,
    /// How many commands the request runs (a batch), shown beside the name.
    steps: usize,
    /// Which of a run of the same command this is, from 1.
    count: usize,
    /// The button was just clicked for the same command: the pointer leaves it out.
    skip_button: bool,
    /// The command's own button, clicked or left out, which a repeat of the command leaves out.
    button: Option<Rect>,
    work: Work,
    /// The places of `work.stops`, and the button a stop is.
    places: Vec<(Vec<Pos2>, Option<Rect>)>,
    legs: Vec<Leg>,
    leg: usize,
    leg_began: f64,
    speed: f64,
    from: Pos2,
    planned: bool,
}

/// The pointer's state, kept and drawn by the window's context.
#[derive(Default)]
struct Plugin {
    off: bool,
    pos: Option<Pos2>,
    act: Option<Act>,
    /// The last command that ran, and when.
    ran: Option<(Act, f64)>,
    /// Where the pointer was when the last command ran: it glides from there to what the command changed.
    left: Option<Pos2>,
    /// A batch that just landed: how many commands it ran and when, for its count and its ring.
    landed: Option<(usize, f64)>,
    /// The time of the last frame drawn, for the eased values below.
    frame: f64,
    /// How see-through the person's mouse makes the pointer, from 0 (not at all), eased.
    near: f32,
    /// How faint the place behind the model makes it, eased.
    behind: f32,
    /// How much smaller it is while it rests, eased.
    resting: f32,
    /// How much it squishes as it presses, eased.
    pressed: f32,
    /// Where it was when it set off for its resting place, and when.
    park: Option<(Pos2, f64)>,
    /// A button it clicked, lit until then.
    lit: Option<(Rect, f64)>,
    /// An eased value is still on its way.
    settling: bool,
    /// The answers that arrived since the last frame: which request, and its error.
    answers: Arc<Mutex<Vec<(usize, Option<String>)>>>,
    glow: Option<f64>,
    failed: Option<(String, f64)>,
    ripples: Vec<(Pos2, f64)>,
    accent: Option<Color32>,
    /// What the pointer did, for the check every app runs.
    log: Vec<Played>,
}

/// One command the pointer acted out, for tests.
#[derive(Clone, Debug, PartialEq)]
pub struct Played {
    /// The command.
    pub command: String,
    /// The name shown beside the pointer.
    pub label: String,
    /// The buttons it clicked.
    pub buttons: Vec<Rect>,
    /// The places it went on the canvas.
    pub places: usize,
    /// How long it took, in seconds.
    pub seconds: f64,
    /// Which of a run of the same command it was, from 1.
    pub count: usize,
}

/// Turns the pointer on or off for a window.
pub fn set_shown(ctx: &Context, shown: bool) {
    ctx.add_plugin(Plugin::default());
    ctx.with_plugin(|p: &mut Plugin| p.off = !shown);
}

/// What the pointer acted out so far, for tests.
pub fn played(ctx: &Context) -> Vec<Played> {
    ctx.with_plugin(|p: &mut Plugin| p.log.clone()).unwrap_or_default()
}

/// Where the pointer is now, and what the command that ran last changed, for tests.
pub fn now_at(ctx: &Context) -> (Option<Pos2>, Vec<Rect>) {
    ctx.with_plugin(|p: &mut Plugin| (p.pos, p.ran.as_ref().map(|(ran, _)| ran.work.changed.clone()).unwrap_or_default())).unwrap_or_default()
}

/// Says where the command being acted out, or the one that ran last, works on screen: `work` gets its id, its
/// parameters and whether it already ran. Call it every frame before taking requests; it asks nothing while no agent works.
pub fn aim(ctx: &Context, work: impl FnOnce(&str, &Value, bool) -> Option<Work>) {
    let current = ctx.with_plugin(|p: &mut Plugin| {
        let ran = p.act.is_none();
        p.act.as_ref().or(p.ran.as_ref().map(|(act, _)| act)).map(|a| (a.command.clone(), a.params.clone(), ran))
    });
    let Some((command, params, ran)) = current.flatten() else { return };
    let Some(found) = work(&command, &params, ran) else { return };
    ctx.with_plugin(|p: &mut Plugin| {
        p.accent = found.accent.or(p.accent);
        if let Some(act) = p.act.as_mut().or(p.ran.as_mut().map(|(act, _)| act)) {
            act.work = found;
        }
    });
}

/// The command of a request that changes something, with its parameters. Reading, screenshots and the agent's own
/// clicks and keys are not acted out.
fn command(method: &str, params: &Value) -> Option<(String, Value, usize)> {
    // A batch is acted out as its first step, with the number of steps beside the name.
    if method == "command.batch" {
        let steps = params.get("steps").and_then(Value::as_array)?;
        let (id, inner) = command("command.run", steps.first()?)?.into_parts();
        return Some((id, inner, steps.len()));
    }
    if !matches!(method, "engine.execute" | "command" | "command.run" | "ui.menu.invoke" | "tools.call") {
        return None;
    }
    let id = ["command", "id", "name"].iter().find_map(|key| params.get(*key).and_then(Value::as_str))?;
    let last = id.rsplit('.').next().unwrap_or(id).to_ascii_lowercase();
    if ["inspect", "list", "get", "find", "describe", "info", "read", "query", "measure"].iter().any(|word| last.starts_with(word)) {
        return None;
    }
    let inner = params.get("params").or_else(|| params.get("arguments")).cloned().unwrap_or(Value::Null);
    Some((id.to_owned(), inner, 1))
}

trait Parts {
    fn into_parts(self) -> (String, Value);
}

impl Parts for (String, Value, usize) {
    fn into_parts(self) -> (String, Value) {
        (self.0, self.1)
    }
}

/// Whether `request` may run now. A command is held until the pointer has acted it out.
pub(crate) fn ready(request: &ControlRequest) -> bool {
    let Some(link) = &request.link else { return true };
    let Some((command, params, steps)) = command(&request.method, &request.params) else { return true };
    let ctx = &link.ctx;
    let hurry = request.deadline.is_some_and(|at| at.saturating_duration_since(craft_ui::runtime::motion::now()) < DEADLINE_MARGIN);
    let host = WindowHost::of(ctx);
    if hurry || !host.visible() {
        ctx.with_plugin(|p: &mut Plugin| p.act = None);
        return true;
    }
    let id = request.dispatch.id();
    let now = ctx.input(|i| i.time);
    let centre = ctx.content_rect().center();
    let share = BUDGET.min(QUEUE_BUDGET / link.waiting.now().max(1) as f64);
    let ready = ctx.with_plugin(|p: &mut Plugin| {
        if p.off {
            return true;
        }
        if p.act.as_ref().is_none_or(|act| act.id != id) {
            let count = p.ran.as_ref().filter(|(ran, at)| ran.command == command && now - at < AGAIN).map_or(1, |(ran, _)| ran.count + 1);
            p.act = Some(Act {
                id,
                command,
                params,
                steps,
                count,
                skip_button: false,
                button: None,
                work: Work::default(),
                places: Vec::new(),
                legs: Vec::new(),
                leg: 0,
                leg_began: now,
                speed: 1.0,
                from: p.pos.unwrap_or(centre),
                planned: false,
            });
            // The app says where the work is at its next frame.
            return false;
        }
        p.step(&host, now, share)
    });
    ctx.request_repaint();
    ready.unwrap_or(true)
}

/// The app answered `request`.
pub(crate) fn answered(link: &Link, id: usize, reply: &Value) {
    let failed = (reply.get("ok").and_then(Value::as_bool) == Some(false))
        .then(|| reply.get("error").and_then(Value::as_str).unwrap_or("Didn't work").to_owned());
    if let Some(answers) = link.ctx.with_plugin(|p: &mut Plugin| p.answers.clone()) {
        answers.lock().unwrap_or_else(PoisonError::into_inner).push((id, failed));
        link.ctx.request_repaint();
    }
}

/// `toolShape.insertText` as its words.
fn words(id: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    for c in id.chars() {
        if c.is_ascii_uppercase() || !c.is_alphanumeric() {
            out.push(String::new());
        }
        if c.is_alphanumeric()
            && let Some(word) = out.last_mut()
        {
            word.extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// A control's name without its shortcut, dots and case: `Paint (1)` is `paint`.
fn plain(name: &str) -> String {
    let name = name.split(" (").next().unwrap_or(name);
    name.trim().trim_end_matches(['…', '.', ':']).to_lowercase()
}

/// The names a command's button may have, best first: for `shape.insertRect`, `insert rect`, `rect`, `shape` ….
/// Verbs that alone name no button of their own.
const BARE: [&str; 14] = ["new", "set", "add", "insert", "toggle", "create", "delete", "remove", "select", "open", "close", "apply", "edit", "go"];

fn names(command: &str, label: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = label.map(plain).into_iter().collect();
    let parts: Vec<Vec<String>> = command.split('.').map(words).collect();
    if let Some(last) = parts.last() {
        out.push(last.join(" "));
        if let [.., owner, _] = parts.as_slice() {
            out.push(format!("{} {}", last.join(" "), owner.join(" ")));
            out.push(format!("{} {}", owner.join(" "), last.join(" ")));
        }
        // A command that adds or sets a thing is usually started by the button named for that thing.
        if let [verb, thing @ ..] = last.as_slice()
            && matches!(verb.as_str(), "insert" | "add" | "new" | "set" | "toggle" | "create")
        {
            // A bare verb (`slide.new`) has no thing of its own: the group's word alone names a menu, not this button
            out.push(thing.join(" "));
        }
    }
    // A group's own word (`slide`, `arrange`, `view`) is the menu bar's, never the command's button
    let groups: Vec<String> = parts.iter().rev().skip(1).map(|p| p.join(" ")).collect();
    out.retain(|n| !n.is_empty() && !groups.contains(n));
    // A single loose word ("material", "remove") names many controls: only the app's own label may be one word
    // A bare verb ("new", "set", "remove") is every menu's: only a command's own word that names a thing or a style
    let own = parts.last().map(|last| last.join(" ")).filter(|own| !BARE.contains(&own.as_str())).unwrap_or_default();
    out.retain(|n| n.contains(' ') || label.is_some_and(|l| plain(l) == *n) || *n == own);
    let plurals: Vec<String> = out.iter().map(|n| format!("{n}s")).collect();
    out.extend(plurals);
    out
}

/// Where the window drew the clickable control with one of `wanted` as its name, the first name first.
fn control(host: &WindowHost, wanted: &[String]) -> Option<Rect> {
    let tree = host.access_tree_view(ViewportId::ROOT)?;
    let screen = host.context().content_rect();
    let controls: Vec<(String, Rect)> = tree
        .keys()
        .into_iter()
        .filter(|key| tree.declares_key(*key, craft_ui::runtime::egui::access::Declared::Click))
        .filter_map(|key| Some((plain(tree.name_of(key)?), tree.bounds_of(key)?)))
        .filter(|(_, rect)| rect.is_finite() && rect.is_positive() && screen.contains(rect.center()))
        .collect();
    wanted.iter().find_map(|name| controls.iter().find(|(found, _)| found == name).map(|(_, rect)| *rect))
}

/// A glide: smooth start and stop, slowing into a soft landing.
fn glide(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    (1.0 - (1.0 - smooth).powf(1.9)) as f32
}

/// Moves `value` towards `target` at `rate` a second, the same however often frames come.
fn towards(value: f32, target: f32, rate: f32, dt: f32) -> f32 {
    value + (target - value) * (1.0 - (-dt * rate).exp())
}

fn smoothstep(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

fn ease(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - (1.0 - t).powi(3)) as f32
}

/// The point `t` (0 to 1) along `path`.
fn along(path: &[Pos2], t: f32) -> Option<Pos2> {
    let total: f32 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = total * t.clamp(0.0, 1.0);
    for pair in path.windows(2) {
        let length = pair[0].distance(pair[1]);
        if left <= length {
            return Some(pair[0].lerp(pair[1], if length > 0.0 { left / length } else { 1.0 }));
        }
        left -= length;
    }
    path.last().copied()
}

/// The shape the pointer takes for its job.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    Point,
    Draw,
    Type,
    Move,
    Fill,
}

impl Act {
    /// The job of the command, from its stops and its name.
    fn job(&self) -> Job {
        let words = words(&self.command).join(" ");
        let has = |any: &[&str]| any.iter().any(|word| words.split(' ').any(|w| w == *word));
        if self.work.stops.iter().any(|stop| matches!(stop, Stop::Trace(_) | Stop::Box(..))) {
            Job::Draw
        } else if has(&["fill", "color", "colour", "recolor"]) {
            Job::Fill
        } else if has(&["text", "type", "write", "rename", "typing"]) || words.contains("text box") {
            Job::Type
        } else if has(&["move", "nudge", "position", "orbit", "pan"]) || self.work.stops.iter().any(|stop| matches!(stop, Stop::Drag(_))) {
            Job::Move
        } else {
            Job::Point
        }
    }

    /// How far through its running leg the show is, from 0 to 1.
    fn leg_share(&self, now: f64) -> f64 {
        self.legs.get(self.leg).map_or(1.0, |leg| ((now - self.leg_began) / (leg.seconds() * self.speed).max(1e-6)).clamp(0.0, 1.0))
    }

    fn label(&self) -> String {
        let name = self.name();
        let name = if self.steps > 1 { format!("Adding {}: {name}", self.steps) } else { name };
        // The app's own caption already names what differs between repeats
        if self.count > 1 && self.work.label.is_none() { format!("{name}  ×{}", self.count) } else { name }
    }

    fn name(&self) -> String {
        self.work.label.clone().unwrap_or_else(|| {
            // `transition.set` reads `Set transition`: a bare verb takes the thing it works on
            let parts: Vec<&str> = self.command.split('.').collect();
            let last = words(parts.last().unwrap_or(&""));
            let bare = matches!(last.as_slice(), [verb] if ["set", "add", "remove", "apply", "toggle", "new", "delete", "insert", "options", "timing"].contains(&verb.as_str()));
            let mut text = match (bare, parts.len()) {
                (true, 2..) => format!("{} {}", last.join(" "), words(parts[parts.len() - 2]).join(" ")),
                _ => last.join(" "),
            };
            if let Some(first) = text.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            text
        })
    }

    /// Finds the places again: the view may have moved since the last frame.
    fn place(&mut self, host: &WindowHost) {
        let finds_itself = self.work.stops.is_empty();
        let own = [Stop::Control(String::new())];
        let stops: &[Stop] = if finds_itself { &own } else { &self.work.stops };
        let screen = host.context().content_rect();
        let mut fresh: Vec<(Vec<Pos2>, Option<Rect>)> = stops
            .iter()
            .filter_map(|stop| match stop {
                Stop::Control(name) => {
                    let wanted = if name.is_empty() { names(&self.command, self.work.label.as_deref()) } else { vec![plain(name)] };
                    control(host, &wanted).map(|rect| (vec![rect.center()], Some(rect)))
                }
                Stop::Click(at) => Some((vec![*at], None)),
                Stop::Trace(path) | Stop::Drag(path) => Some((path.clone(), None)),
                Stop::Box(from, to) => Some((vec![*from, *to], None)),
            })
            .filter(|(path, _)| !path.is_empty() && path.iter().all(|p| p.is_finite() && screen.contains(*p)))
            .collect();
        if self.skip_button && fresh.len() > 1 && fresh.first().is_some_and(|(_, button)| button.is_some()) {
            fresh.remove(0);
        }
        // Once planned, a control that closes (a gallery, a menu) must not shift the legs onto other places
        if !self.planned || fresh.len() == self.places.len() {
            self.places = fresh;
        }
    }

    fn plan(&mut self, now: f64, share: f64, last_button: Option<Rect>) {
        self.button = self.places.first().and_then(|(_, button)| *button);
        // The same command again: its button was just clicked, so the pointer goes straight to the work.
        if self.count > 1
            && let Some(last) = last_button
            && self.places.len() > 1
            && self.places.first().is_some_and(|(_, button)| *button == Some(last))
        {
            self.places.remove(0);
            self.skip_button = true;
        }
        for (i, (path, _)) in self.places.iter().enumerate() {
            self.legs.push(Leg::Glide(i));
            self.legs.push(if path.len() > 1 { Leg::Trace(i) } else { Leg::Click(i) });
        }
        if self.legs.is_empty() {
            self.legs.push(Leg::Pause);
        }
        let total: f64 = self.legs.iter().map(Leg::seconds).sum();
        self.speed = (share / total).min(1.0);
        self.leg_began = now;
        self.planned = true;
    }

    /// The place the running leg is about.
    fn place_now(&self) -> Option<(&Leg, &(Vec<Pos2>, Option<Rect>))> {
        let leg = self.legs.get(self.leg)?;
        let (Leg::Glide(i) | Leg::Click(i) | Leg::Trace(i)) = leg else { return None };
        Some((leg, self.places.get(*i)?))
    }
}

impl Plugin {
    /// Moves the show on to `now`; true once the command may run.
    fn step(&mut self, host: &WindowHost, now: f64, share: f64) -> bool {
        let Some(act) = self.act.as_mut() else { return true };
        act.place(host);
        // A tab the app opened for this command draws its buttons a frame later: wait for them, briefly
        if !act.planned && act.places.len() < act.work.stops.len().max(1) && now - act.leg_began < SETTLE {
            return false;
        }
        if !act.planned {
            let last_button = self.ran.as_ref().and_then(|(ran, _)| ran.button);
            act.plan(now, share, last_button);
            self.log.push(Played {
                command: act.command.clone(),
                label: act.label(),
                buttons: act.places.iter().filter_map(|(_, rect)| *rect).collect(),
                places: act.places.iter().filter(|(_, rect)| rect.is_none()).count(),
                seconds: act.legs.iter().map(Leg::seconds).sum::<f64>() * act.speed,
                count: act.count,
            });
        }
        loop {
            let Some(leg) = act.legs.get(act.leg).cloned() else { break };
            let length = leg.seconds() * act.speed;
            let t = ((now - act.leg_began) / length.max(1e-6)).min(1.0);
            match &leg {
                Leg::Glide(i) => {
                    if let Some(to) = act.places.get(*i).and_then(|(path, _)| path.first()) {
                        self.pos = Some(act.from.lerp(*to, glide(t * (GLIDE + LAND) / GLIDE)));
                    }
                }
                Leg::Trace(i) => {
                    if let Some((path, _)) = act.places.get(*i) {
                        self.pos = along(path, t as f32).or(self.pos);
                    }
                }
                Leg::Click(i) => self.pos = act.places.get(*i).and_then(|(path, _)| path.first().copied()).or(self.pos),
                Leg::Pause => self.pos = Some(act.from),
            }
            if t < 1.0 {
                return false;
            }
            act.leg_began += length;
            act.leg += 1;
            act.from = self.pos.unwrap_or(act.from);
            if matches!(act.legs.get(act.leg), Some(Leg::Click(_) | Leg::Trace(_))) {
                self.ripples.push((act.from, act.leg_began));
            }
        }
        self.glow = None;
        self.failed = None;
        self.ran = self.act.take().map(|act| (act, now));
        self.left = self.pos;
        true
    }

    /// Takes in the answers that arrived, and lets go of what is over.
    fn settle(&mut self, now: f64) {
        let answers = std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner));
        for (id, error) in answers {
            if self.ran.as_ref().is_some_and(|(act, _)| act.id == id) {
                match error {
                    Some(error) => self.failed = Some((error, now)),
                    None => {
                        self.glow = Some(now);
                        let steps = self.ran.as_ref().map_or(1, |(ran, _)| ran.steps);
                        self.landed = (steps > 1).then_some((steps, now));
                    }
                }
            }
        }
        self.ripples.retain(|(_, at)| now - at < RIPPLE);
        if self.failed.as_ref().is_some_and(|(_, at)| now - at > FAILED) {
            self.failed = None;
        }
        if self.glow.is_some_and(|at| now - at > GLOW) {
            self.glow = None;
        }
        if self.landed.is_some_and(|(_, at)| now - at > LANDED) {
            self.landed = None;
        }
    }

    fn paint(&mut self, ctx: &Context, now: f64, pos: Pos2) {
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("craft_agent_pointer")));
        let accent = self.accent.unwrap_or_else(|| ctx.global_style().visuals.selection.bg_fill.to_opaque());
        let dt = ((now - self.frame).clamp(0.0, 0.1)) as f32;
        self.frame = now;
        let place = self.act.as_ref().and_then(Act::place_now).map(|(leg, (path, button))| (leg.clone(), (path.clone(), *button)));
        let place = place.as_ref().map(|(leg, rest)| (leg, rest));

        // The eased values, as the demo has them: each moves smoothly towards its target
        let mouse = ctx.pointer_hover_pos().map(|at| at.distance(pos + vec2(8.0, 14.0)));
        let near = match mouse {
            Some(distance) if distance < NEAR => 1.0 - (0.15 + 0.35 * distance / NEAR),
            _ => 0.0,
        };
        let hidden = self.act.as_ref().or(self.ran.as_ref().map(|(act, _)| act)).is_some_and(|act| act.work.behind);
        let resting = self.park.is_some();
        let pressing = matches!(place, Some((Leg::Click(_) | Leg::Trace(_), _)));
        let before = [self.near, self.behind, self.resting, self.pressed];
        self.near = towards(self.near, near, 14.0, dt);
        self.behind = towards(self.behind, if hidden { 0.78 } else { 0.0 }, 9.0, dt);
        self.resting = towards(self.resting, if resting { 0.2 } else { 0.0 }, 6.0, dt);
        self.pressed = towards(self.pressed, if pressing { 0.15 } else { 0.0 }, if pressing { 38.0 } else { 20.0 }, dt);
        self.settling = before.iter().zip([self.near, self.behind, self.resting, self.pressed]).any(|(a, b)| (a - b).abs() > 0.0005);
        let alpha = (1.0 - self.near) * (1.0 - self.behind);
        let act = self.act.as_ref();
        let colour = if self.failed.is_some() { FAILURE } else { accent };

        // What changed glows: in fast, out slowly
        if let (Some(at), Some((ran, _))) = (self.glow, &self.ran) {
            let f = ((now - at) / GLOW).clamp(0.0, 1.0) as f32;
            let fade = (f * 12.0).min(1.0) * (1.0 - f).powf(0.8);
            let glow = accent.gamma_multiply(0.38 * fade);
            if ran.work.outlines.is_empty() {
                for rect in &ran.work.changed {
                    painter.rect_filled(rect.expand(3.0), 4.0, glow);
                }
            }
            for outline in ran.work.outlines.iter().filter(|outline| outline.len() > 2) {
                // Grown 3 px from its middle, like the boxes
                let mid = outline.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2()) / outline.len() as f32;
                let grown: Vec<Pos2> = outline.iter().map(|p| *p + (*p - mid.to_pos2()).normalized() * 3.0).collect();
                painter.add(egui::Shape::convex_polygon(grown, glow, Stroke::NONE));
            }
        }
        // A button it clicks lights up and stays lit a moment
        if let Some((Leg::Click(_), (_, Some(button)))) = place {
            self.lit = Some((*button, now + LIT));
        }
        if let Some((button, until)) = self.lit {
            let left = ((until - now) / 0.1).clamp(0.0, 1.0) as f32;
            if left > 0.0 {
                painter.rect_filled(button, 5.0, accent.gamma_multiply(0.55 * left));
            } else {
                self.lit = None;
            }
        }
        // A shape being moved travels with the pointer, as its outline
        if let (Some((Leg::Trace(_), (path, _))), Some(Act { work, .. })) = (place, act)
            && let Some(start) = path.first()
            && !work.outlines.is_empty()
        {
            let by = pos - *start;
            for outline in work.outlines.iter().filter(|outline| outline.len() > 2) {
                let mut moved: Vec<Pos2> = outline.iter().map(|p| *p + by).collect();
                moved.push(moved[0]);
                painter.extend(egui::Shape::dashed_line(&moved, Stroke::new(1.6, accent), 6.0, 4.0));
            }
        }
        // A box being drawn stretches out behind the pointer
        if let (Some((Leg::Trace(_), (path, _))), Some(Act { work, .. })) = (place, act)
            && let [from, _] = path.as_slice()
            && work.stops.iter().any(|s| matches!(s, Stop::Box(..)))
        {
            let outline = Rect::from_two_pos(*from, pos);
            painter.rect_filled(outline, 0.0, accent.gamma_multiply(0.14));
            painter.rect_stroke(outline, 0.0, Stroke::new(1.6, Color32::WHITE), egui::StrokeKind::Middle);
        }
        for (at, began) in &self.ripples {
            let k = ((now - began) / RIPPLE).clamp(0.0, 1.0) as f32;
            painter.circle_stroke(*at, 6.0 + 22.0 * k, Stroke::new(3.0 * (1.0 - k) + 0.5, colour.gamma_multiply((1.0 - k) * alpha)));
        }

        // A batch lands with one clean ring where the pointer arrives in its work
        if let Some((_, at)) = self.landed {
            let k = ((now - at - AFTER) / RING_TIME) as f32;
            if (0.0..1.0).contains(&k) {
                let spread = 1.0 - (1.0 - k).powi(4);
                let fade = (1.0 - k).powf(1.5);
                // Clear inside, the accent towards the edge, as in the demo
                painter.circle_stroke(pos, RING * spread * 0.8, Stroke::new(RING * spread * 0.4, accent.gamma_multiply(0.15 * fade)));
                painter.circle_stroke(pos, RING * spread, Stroke::new(2.6 * (1.0 - k) + 0.3, Color32::WHITE.gamma_multiply(0.9 * fade)));
            }
        }

        let shake = self.failed.as_ref().map_or(0.0, |(_, at)| {
            let t = (now - at) as f32;
            if t < 0.45 { (t * 42.0).sin() * 2.0 * (1.0 - t / 0.45) } else { 0.0 }
        });
        let pos = pos + vec2(shake, 0.0);
        // Squash and stretch as a batch lands
        let squash = self.landed.map_or(0.0, |(_, at)| {
            let k = (now - at - AFTER) / SQUASH;
            if (0.0..1.0).contains(&k) { ((k * std::f64::consts::PI * 1.5).cos() * (1.0 - k) * 0.26) as f32 } else { 0.0 }
        });
        let size = (1.0 - self.resting) * (1.0 - self.pressed);
        let scale = vec2(size * (1.0 + squash * 0.8), size * (1.0 - squash));
        // Away from the buttons the pointer takes the shape of its job: draw, type, move or fill
        let job = match (act, place) {
            (Some(act), Some((leg, (_, None)))) if !matches!(leg, Leg::Glide(_)) || act.leg_share(now) > 0.55 => act.job(),
            // The job's shape stays while its name does, once it ran on the work itself (not on a button)
            (None, _) if self.failed.is_none() => self
                .ran
                .as_ref()
                .filter(|(ran, at)| now - at < GLOW && ran.places.last().is_some_and(|(_, button)| button.is_none()))
                .map_or(Job::Point, |(ran, _)| ran.job()),
            _ => Job::Point,
        };
        let (fill, edge) = (colour.gamma_multiply(alpha), Color32::WHITE.gamma_multiply(alpha));
        match job {
            Job::Point => arrow(&painter, pos, scale, fill, edge),
            Job::Draw => cross(&painter, pos, fill, edge),
            Job::Type => text_bar(&painter, pos, fill, edge),
            Job::Move => hand(&painter, pos, fill, edge),
            Job::Fill => fill_drop(&painter, pos, fill, edge),
        }
        let name = match (&self.failed, self.landed) {
            (Some((error, _)), _) => format!("! {}", clip(said(error))),
            (None, Some((steps, _))) if act.is_none() => format!("{steps} done"),
            _ => "Agent".to_owned(),
        };
        let under = if self.failed.is_some() { vec2(6.0, 27.0) } else { vec2(15.0, 18.0) };
        // The name and the action's label move as one block: near the bottom edge both go above the pointer
        let mut at = pos + under;
        let stack = 19.0 + 5.0 + 22.0;
        if at.y + stack + 4.0 > ctx.content_rect().bottom() {
            at.y = pos.y - stack - 6.0;
        }
        let below = tag(&painter, at, &name, colour, ink(colour), alpha);
        // The action's name stays a moment after it ran, while what it changed glows
        let named = act.or(self.ran.as_ref().filter(|(_, at)| now - at < GLOW).map(|(ran, _)| ran));
        if let Some(act) = named {
            tag(&painter, below, &act.label(), CHIP, Color32::WHITE, alpha);
        }
    }
}

impl egui::Plugin for Plugin {
    fn debug_name(&self) -> &'static str {
        "craft agent pointer"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.off || ctx.viewport_id() != ViewportId::ROOT {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.settle(now);
        // Once a command ran, the pointer goes to what it changed and stays there.
        let changed = self.ran.as_ref().and_then(|(ran, at)| Some((changed_place(&ran.work.changed, &ctx.content_rect())?, *at)));
        if self.act.is_none()
            && let Some((to, at)) = changed
            && let Some(from) = self.left
        {
            self.pos = Some(from.lerp(to, ease(((now - at) / AFTER).min(1.0))));
        }
        // After a quiet spell it parks in the canvas corner, a little smaller, until the next job
        let quiet = self.act.is_none() && self.failed.is_none() && self.ran.as_ref().is_some_and(|(ran, at)| now - at > REST && ran.work.rests_at.is_none());
        if quiet && let Some(canvas) = self.ran.as_ref().and_then(|(ran, _)| ran.work.canvas) {
            let corner = canvas.right_bottom() - vec2(76.0, 48.0);
            let (from, began) = *self.park.get_or_insert((self.pos.unwrap_or(corner), now));
            self.pos = Some(from.lerp(corner, smoothstep((now - began) / PARK)));
        } else {
            self.park = None;
        }
        if self.act.is_none()
            && let Some(at) = self.ran.as_ref().and_then(|(ran, _)| ran.work.rests_at)
        {
            self.pos = Some(at);
        }
        let Some(pos) = self.pos else { return };
        self.paint(&ctx, now, pos);
        if self.act.is_some() || self.ran.as_ref().is_some_and(|(_, at)| now - at < REST + PARK + 1.0) || !self.ripples.is_empty() || self.settling {
            ctx.request_repaint();
        }
    }
}

/// Where the pointer goes to show what a command changed: the middle of the first changed thing that is on screen
fn changed_place(changed: &[Rect], screen: &Rect) -> Option<Pos2> {
    changed.iter().find(|rect| rect.is_finite() && rect.is_positive() && screen.contains(rect.center())).map(Rect::center)
}

/// An error without the command's id in front: `` `layer.remove`: no layer 9 `` reads `no layer 9`.
fn said(error: &str) -> &str {
    error.strip_prefix('`').and_then(|rest| rest.split_once("`: ")).map_or(error, |(_, why)| why)
}

fn clip(text: &str) -> String {
    let mut line: String = text.lines().next().unwrap_or("").chars().take(60).collect();
    if line.len() < text.len() {
        line.push('…');
    }
    line
}

/// Black or white, whichever reads on `on`.
fn ink(on: Color32) -> Color32 {
    let light = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    if 0.2126 * light(on.r()) + 0.7152 * light(on.g()) + 0.0722 * light(on.b()) > 0.3 { Color32::from_rgb(0x15, 0x16, 0x1a) } else { Color32::WHITE }
}

/// A label at `at`; the place for the next one below it.
fn tag(painter: &egui::Painter, at: Pos2, text: &str, fill: Color32, ink: Color32, alpha: f32) -> Pos2 {
    let chip = ink == Color32::WHITE && fill == CHIP;
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(13.0), ink);
    let screen = painter.ctx().content_rect();
    let size = vec2(galley.size().x + if chip { 16.0 } else { 12.0 }, if chip { 22.0 } else { 19.0 });
    let at = pos2(at.x.min(screen.right() - size.x - 4.0), at.y.min(screen.bottom() - size.y - 4.0));
    let rect = Rect::from_min_size(at, size);
    painter.rect_filled(rect, if chip { 5.0 } else { 4.0 }, fill.gamma_multiply(alpha));
    if chip {
        painter.rect_stroke(rect, 5.0, Stroke::new(1.0, Color32::from_rgb(0x55, 0x57, 0x5d).gamma_multiply(alpha)), egui::StrokeKind::Inside);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), ink.gamma_multiply(alpha));
    rect.left_bottom() + vec2(0.0, 5.0)
}

/// The dark chip under the name, which names the action.
const CHIP: Color32 = Color32::from_rgb(0x17, 0x18, 0x1a);

const ARROW: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 17.0), (4.5, 13.0), (7.5, 20.0), (10.5, 18.8), (7.5, 12.0), (13.0, 12.0)];

fn arrow(painter: &egui::Painter, at: Pos2, scale: Vec2, fill: Color32, edge: Color32) {
    let points: Vec<Pos2> = ARROW.iter().map(|(x, y)| at + vec2(*x * scale.x, *y * scale.y)).collect();
    let mut mesh = egui::Mesh::default();
    for point in &points {
        mesh.colored_vertex(*point, fill);
    }
    for [a, b, c] in [[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]] {
        mesh.add_triangle(a, b, c);
    }
    painter.add(egui::Shape::closed_line(points.clone(), Stroke::new(1.5, edge)));
    painter.add(mesh);
}

/// A text bar, for typing.
fn text_bar(painter: &egui::Painter, at: Pos2, fill: Color32, edge: Color32) {
    let lines = [[vec2(-5.0, -11.0), vec2(5.0, -11.0)], [vec2(0.0, -11.0), vec2(0.0, 11.0)], [vec2(-5.0, 11.0), vec2(5.0, 11.0)]];
    for (width, colour) in [(5.0, edge), (2.2, fill)] {
        for [a, b] in lines {
            painter.line_segment([at + a, at + b], Stroke::new(width, colour));
        }
    }
}

/// An open hand, for moving.
fn hand(painter: &egui::Painter, at: Pos2, fill: Color32, edge: Color32) {
    let palm = Rect::from_center_size(at + vec2(0.0, 4.0), vec2(14.0, 12.0));
    painter.rect_filled(palm.expand(1.5), 5.0, edge);
    for x in [-5.0_f32, -1.7, 1.7, 5.0] {
        let top = if x.abs() < 3.0 { -9.0 } else { -6.0 };
        painter.line_segment([at + vec2(x, top), at + vec2(x, 2.0)], Stroke::new(5.0, edge));
    }
    painter.rect_filled(palm, 4.5, fill);
    for x in [-5.0_f32, -1.7, 1.7, 5.0] {
        let top = if x.abs() < 3.0 { -9.0 } else { -6.0 };
        painter.line_segment([at + vec2(x, top), at + vec2(x, 2.0)], Stroke::new(2.6, fill));
    }
}

/// A drop, for filling.
fn fill_drop(painter: &egui::Painter, at: Pos2, fill: Color32, edge: Color32) {
    let tip = at + vec2(0.0, -12.0);
    let centre = at + vec2(0.0, 3.0);
    for (grow, colour) in [(1.6, edge), (0.0, fill)] {
        let radius = 6.5 + grow;
        painter.add(egui::Shape::convex_polygon(
            vec![tip + vec2(0.0, -grow), centre + vec2(radius * 0.92, -radius * 0.4), centre + vec2(-radius * 0.92, -radius * 0.4)],
            colour,
            Stroke::NONE,
        ));
        painter.circle_filled(centre, radius, colour);
    }
}

fn cross(painter: &egui::Painter, at: Pos2, fill: Color32, edge: Color32) {
    for (width, colour, reach) in [(6.0, edge, 11.5), (3.0, fill, 10.0)] {
        for arm in [vec2(1.0, 0.0), vec2(0.0, 1.0)] {
            let reach: Vec2 = arm * reach;
            painter.line_segment([at - reach, at + reach], Stroke::new(width, colour));
        }
    }
}

