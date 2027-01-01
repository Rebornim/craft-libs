//! The agent pointer: a second, clearly marked pointer that acts out an agent's command before it runs.
//!
//! Requests from the agent link ([`crate::agents::AgentLink`]) carry the window's context; a script's or a test's
//! (`--control`) do not and run as they always did. [`crate::ControlChannel::next_request`] holds a command while the
//! pointer moves to its button and its places, then hands it to the app once. The pointer draws itself after the
//! app's UI, so an app that does nothing still gets one: the button is found by the command's name in the window's
//! access tree.
//!
//! An app says where its work is with one call per frame, before it takes its requests: [`aim`].
//!
//! Many things at once: a command that names many things boxes them, clicks its button once and stays on it while
//! they change. A run of the same command is acted out in full twice, then quickly, with a ring that fills as each
//! one lands and closes when the run ends. Once a command ran the pointer goes to what it changed; nothing is drawn
//! over or round it.
//!
//! What every app gets the same way: the command is held until the pointer has landed; a place the app cannot find
//! is [`Stop::Missing`], where the pointer stays put (never a stand-in place) and [`Played::missed`] counts it; a
//! question that changes nothing is [`Work::looking`], where the pointer does not move; the keys of a shortcut are
//! [`Work::keys`], drawn as a key beside the pointer; no words are drawn under it but its name (`Agent`, or `Error`
//! when the command failed): what it does is seen in the window itself. Where the app drew its own places is noted
//! with [`note`] and found again with [`noted`]. A control the app found itself, such as a menu item, is
//! [`Stop::Press`] and lights up as it is clicked; the command runs on the last click, so the app closes a menu it
//! opened when the command has run, not before.
//!
//! The person and the agent share the window. While the agent clicks through a command the person's own clicks, drags
//! and keys are refused on the spot, never queued, and the pointer gives a small sideways shake; Esc is always taken
//! and stops the agent ([`gate`]). A command the app does without its show, because its clicks would break what the
//! person is doing, parks the pointer with a turning mark ([`quiet`]). Once stopped the pointer rests, grey, and every
//! further command of the agent is refused ([`refused`]) until it calls [`RESUME`]. With [`set_locked`] the person's
//! input is refused the whole time the agent works.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use craft_ui::runtime::access::Role;
use craft_ui::runtime::windows::WindowHost;
use egui::{Align2, Color32, Context, FontId, Id, LayerId, Order, Pos2, Rect, Shape, Stroke, Vec2, ViewportId, pos2, vec2};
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
/// The time of each further click of a double or triple click
const AGAIN_CLICK: f64 = 0.12;
/// How long a glide waits at most for its place to show before it goes on without it.
const LATER: f64 = 1.2;
/// How long the pointer stays on a place the app held it on for its own click, once that click is given.
const CLICK_AFTER: f64 = 0.06;
/// How long a press squeezes the pointer before it springs back, within its click.
const SQUEEZE: f64 = 0.13;
/// A stroke's time; a long one takes up to `TRACE_LONG` times as long.
const TRACE: f64 = 0.45;
const TRACE_LONG: f32 = 2.2;
/// How long the plan waits for a control that is not drawn yet, such as the buttons of a tab just opened.
const SETTLE: f64 = 0.12;
/// The most the plan waits while the app brings the work into view, such as a list scrolling to a row.
const COMING: f64 = 1.0;
const RIPPLE: f64 = 0.6;
/// How long the action's name and its job's shape stay once it ran.
const GLOW: f64 = 1.5;
const FAILED: f64 = 2.4;
/// Quiet time before it goes home: long enough that the agent thinking between commands never reads as done.
const REST: f64 = 30.0;
/// The glide into the resting place.
const PARK: f64 = 0.75;
/// How long a clicked button stays lit, and how quickly it goes out.
const LIT: f64 = 0.35;
const LIT_OUT: f64 = 0.08;
/// How near the person's mouse makes the pointer see-through, and how faint it gets.
const NEAR: f32 = 80.0;
/// How long after the person's mouse last moved it still makes the pointer see-through near it: a mouse left lying
/// where it is is no one reaching for what the pointer covers
const NEAR_MOVED: f64 = 1.0;
/// How long the small check beside the pointer shows that what it rests on is already as asked, and its fade at the end.
const ALREADY: f64 = 0.8;
const ALREADY_OUT: f64 = 0.12;
/// The squash and stretch as a command on many things lands.
const SQUASH: f64 = 0.32;
/// The glide to what a command changed, after it ran.
const AFTER: f64 = 0.25;
/// A command that comes again within this many seconds counts as a run of the same work.
const AGAIN: f64 = 3.0;
/// How many of a run are acted out in full; the rest go quickly, at this share of the time, without the button.
const FULL: usize = 2;
const QUICK: f64 = 0.5;
/// How long a batch's count shows once it landed.
const LANDED: f64 = 2.0;
/// The ring a command on many things makes as it lands on its button: how far it spreads and for how long.
const RING: f32 = 40.0;
const RING_TIME: f64 = 0.7;
/// A run's ring: its radius, and how long the run is quiet before it counts as ended and the ring closes.
const RUN_RING: f32 = 17.0;
const RUN_QUIET: f64 = 0.8;
/// How many things a run's ring has room for before it makes room for more.
const RUN_SLOTS: usize = 8;
const FAILURE: Color32 = Color32::from_rgb(0xb3, 0x16, 0x1f);
/// How long a command's keys stay once it stops asking for them, and a right-click's.
const KEY_HOLD: f64 = 1.2;
const KEY_BRIEF: f64 = 0.35;
/// How many passes a place the app noted counts as drawn: one gone from the window is gone for the pointer.
const NOTED: u64 = 2;
/// How long the pointer shakes when the person's input is refused, and how far.
const SHAKE: f64 = 0.45;
const SHAKE_WIDTH: f32 = 3.2;
/// How long the parked pointer's turning mark stays after a command the app did without its show.
const BUSY: f64 = 1.5;
/// How long after its last command the agent counts as working for Esc: the time it takes to think between commands.
const WORKING: f64 = 5.0;
/// The stopped pointer's colour.
const GREY: Color32 = Color32::from_rgb(0x8b, 0x8e, 0x94);

/// The method an agent calls to go on once the person stopped it with Esc and said so in the chat.
pub const RESUME: &str = "agent.resume";
/// The error every command of the agent gets once the person stopped it, until it calls [`RESUME`].
pub const STOPPED: &str = "The person pressed Esc and stopped the agent. Ask them in the chat whether to go on, and only once they say so call agent.resume before any other command.";

/// One thing the pointer does for a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// Click the control with this name, wherever the window drew it.
    Control(String),
    /// Click this place.
    Click(Pos2),
    /// Click the control the window drew here, such as an item of a menu the app opened for the pointer: it lights
    /// up under the pointer as a named button does.
    Press(Rect),
    /// Go to this place without pressing: where a thing will land, or a thing a key works on.
    Hop(Pos2),
    /// Press at the first place, follow the others and let go.
    Trace(Vec<Pos2>),
    /// Drag a box from the first place to the second: a selection, or a new shape's box.
    Box(Pos2, Pos2),
    /// Press at the first place and drag through the others with the arrow: a slider, or a turn of the view.
    Drag(Vec<Pos2>),
    /// Stay where the pointer is and press nothing, on purpose: a key pressed where it is.
    Stay,
    /// The place the command works on is not on screen: the pointer stays where it is, presses nothing and counts it
    /// in [`Played::missed`], never going to another place instead. The text says what was looked for.
    Missing(String),
    /// A place an earlier stop brings on screen, such as a row under a disclosure the pointer opens: clicked once the
    /// app names it on the way (the same stop, now a click), counted in [`Played::missed`] if it never shows.
    Later(String),
}

/// Where a command works on screen now. [`aim`] asks again every frame, so a place on a model or in a scrolled page
/// moves with the view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    /// The command's name in the app's own words.
    pub label: Option<String>,
    /// What the pointer does, in order. Empty: the button named by the command, when there is one.
    pub stops: Vec<Stop>,
    /// What the command changed: the pointer goes to it once it ran. More than one: the pointer stays on the
    /// command's button while they change.
    pub changed: Vec<Rect>,
    /// The true outlines of what changed, such as the corners of a rotated shape: a shape being moved carries its
    /// outline along.
    pub outlines: Vec<Vec<Pos2>>,
    /// The canvas, whose corner the pointer rests in.
    pub canvas: Option<Rect>,
    /// Where the pointer rests once the command ran, instead of where it stopped.
    pub rests_at: Option<Pos2>,
    /// The place is behind the model: the pointer goes faint.
    pub behind: bool,
    /// The app's accent colour.
    pub accent: Option<Color32>,
    /// The app is still bringing the work into view, such as a list scrolling to its row: the pointer waits a moment.
    pub coming: bool,
    /// A question that changes nothing: the pointer stays where it is and its caption starts `Looking:`.
    pub looking: bool,
    /// The keys of the command's shortcut, or a key held with its click, drawn as a key beside the pointer while the
    /// command is acted out and a moment after.
    pub keys: Option<Keys>,
    /// Every stop is a real step the app makes through its window: a run of the same command keeps them all.
    pub whole: bool,
    /// The app rings each click as it gives it ([`clicked`]): the pointer's own arrival on a stop does not ring, so
    /// no ring comes before the click or after what it clicked is gone.
    pub rings: bool,
    /// What the pointer's name must not cover near it (text and controls beside the one it works): the name goes to
    /// the side of the pointer clear of them.
    pub clear: Vec<Rect>,
    /// Where the pointer waits while its next place does not show yet, once what it stood on (a menu's pick, a dialog's
    /// button) is gone: on the work, never on whatever came under it.
    pub waits_at: Option<Pos2>,
}

/// Keys the pointer shows beside it, in plain ASCII (`Ctrl+D`, `R + click`), and how long they stay once the command
/// stops asking for them; the next command takes them away.
#[derive(Clone, Debug, PartialEq)]
pub struct Keys {
    /// The keys, as a person reads them.
    pub text: String,
    /// Seconds they stay after the last frame that asked for them.
    pub hold: f64,
}

impl Keys {
    /// Keys that stay a moment once the command ran.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), hold: KEY_HOLD }
    }

    /// A key that goes as soon as the click it came with is done, such as the right-click that opens a menu.
    pub fn brief(text: impl Into<String>) -> Self {
        Self { text: text.into(), hold: KEY_BRIEF }
    }
}

/// The requests of one server the app has not taken yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    pub(crate) fn add(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn done(&self) {
        let mut n = self.0.load(Ordering::Acquire);
        while n > 0 {
            match self.0.compare_exchange_weak(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(now) => n = now,
            }
        }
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

/// How the pointer works a place.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Click,
    Hop,
    Trace,
    Box,
    Drag,
    /// Nowhere to go: the pointer stays where it is.
    Stay,
}

/// A place of a command's stops, found on screen.
#[derive(Clone, Debug)]
struct Place {
    /// What the place is while it is not found: a button the window does not show.
    missed: Option<String>,
    path: Vec<Pos2>,
    /// The button the place is, for a control.
    button: Option<Rect>,
    how: How,
}

/// One step of the show.
#[derive(Clone, Debug)]
enum Leg {
    Glide(usize),
    Click(usize),
    Trace(usize),
    Pause,
}

/// A command the pointer acts out or has just acted out.
#[derive(Clone)]
struct Act {
    id: usize,
    command: String,
    params: Value,
    /// The app gave its clicks for it ([`clicked`]): each rang as it was given, so it lands with no ring of its own.
    app_clicked: bool,
    /// How many commands the request runs (a batch), shown beside the name.
    steps: usize,
    /// Which of a run of the same command this is, from 1.
    count: usize,
    /// The button was just clicked for the same command: the pointer leaves it out and goes quickly.
    skip_button: bool,
    /// A later one of a run with no button of its own: the app hops straight to the work.
    quick: bool,
    /// The command's own button, clicked or left out, which a repeat of the command leaves out.
    button: Option<Rect>,
    work: Work,
    /// The places of `work.stops`.
    places: Vec<Place>,
    /// The legs, each with its time before `speed`.
    legs: Vec<(Leg, f64)>,
    leg: usize,
    leg_began: f64,
    speed: f64,
    from: Pos2,
    /// How long the running glide has waited for its place, which the window does not show yet.
    waited: f64,
    planned: bool,
    /// The selection box drawn so far.
    boxed: Option<Rect>,
    /// The app said what it changed, after it ran.
    after: bool,
    /// The stops the app named that were not found on screen, as the plan was made.
    missed: Vec<String>,
}

/// A run of the same command: how many of it landed, which failed, and its ring.
struct Run {
    command: String,
    landed: usize,
    failed: Vec<usize>,
    /// The share of the ring drawn, eased.
    shown: f32,
    /// When the last one landed, or the run began.
    last: f64,
    /// When the run ended and its ring closed.
    closed: Option<f64>,
}

impl Run {
    const OUT: f64 = 1.0;

    fn over(&self, now: f64) -> bool {
        self.closed.is_some_and(|at| now - at > Self::OUT)
    }

    /// The share of the ring the things that landed fill: one slot each, always a gap left while the run goes on.
    fn target(&self) -> f32 {
        if self.closed.is_some() {
            return 1.0;
        }
        self.landed as f32 / self.slots() as f32
    }

    fn slots(&self) -> usize {
        RUN_SLOTS.max(self.landed + 1)
    }
}

/// The answers that arrived since the last frame: which request, and its error.
type Answers = Arc<Mutex<Vec<(usize, Option<String>)>>>;

/// A mouse press the pointer shows beside it, as it shows keys.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    Right,
}

/// How long after a ring of a double or triple click the next starts.
const SECOND_RING: f64 = 0.14;
/// How long a right click's mouse shows beside the pointer.
const PRESS_SHOWN: f64 = 0.7;

/// The pointer's state, kept and drawn by the window's context.
#[derive(Default)]
struct Plugin {
    off: bool,
    /// The window shows something the pointer must not be seen on, such as a slide show to an audience: it still acts
    /// there, undrawn ([`set_hidden`]).
    hidden: bool,
    /// It was drawn in the window's last pass ([`drawn`]).
    drawn: bool,
    pos: Option<Pos2>,
    act: Option<Act>,
    /// The last command that ran, and when.
    ran: Option<(Act, f64)>,
    /// Where the pointer was when the last command ran: it glides from there to what the command changed.
    left: Option<Pos2>,
    /// A command on many things, or a batch, that just landed: how many commands it ran, when and where, for its ring.
    landed: Option<(usize, f64, Pos2)>,
    /// The button its ring landed on, when it landed on one.
    landed_on: Option<Rect>,
    /// A run of the same command, for its ring.
    run: Option<Run>,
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
    /// A button it clicked, lit until then, and whether it was in a menu, list or dialog over the window: once that
    /// closed, no light stays where it was.
    lit: Option<(Rect, f64, bool)>,
    /// An eased value is still on its way.
    settling: bool,
    /// The answers that arrived since the last frame: which request, and its error.
    answers: Answers,
    failed: Option<(String, f64)>,
    /// A click's ripple: where, when and how big.
    ripples: Vec<(Pos2, f64, f32)>,
    /// Where and when the app last clicked for the pointer ([`clicked`])
    clicked: Option<(Pos2, f64)>,
    /// The keys shown beside the pointer, until when.
    keys: Option<(String, f64)>,
    accent: Option<Color32>,
    /// What the pointer did, for the check every app runs.
    log: Vec<Played>,
    /// The app holds the show where it is ([`pause`]), and the time of the show's last step.
    paused: bool,
    stepped: Option<f64>,
    /// The person stopped the agent with Esc: the pointer rests, grey, until the agent resumes.
    stopped: bool,
    /// The person's input is refused the whole time the agent works.
    locked: bool,
    /// The request the app does without its show ([`quiet`]), and until when the turning mark shows.
    quiet: Option<usize>,
    busy_until: f64,
    /// When the person's input was last refused: the pointer shakes.
    shaken: Option<f64>,
    /// When the agent last worked: a command started, ran or was done without its show.
    worked: Option<f64>,
    /// The canvas the app named last, whose corner the pointer rests in.
    canvas: Option<Rect>,
    /// The person's buttons and keys whose press was refused, so that their release is too, and the buttons they hold.
    refused_buttons: Vec<egui::PointerButton>,
    refused_keys: Vec<egui::Key>,
    held: Vec<egui::PointerButton>,
    /// The agent is clicking: the person's pointer moves are kept from the window, so its hover stays the agent's
    showing: bool,
    /// When the person last typed (a key or text the window took).
    typed: Option<f64>,
    /// Where the person's own mouse last was in the window, as their input brings it: the window's pointer may be the
    /// agent's.
    person: Option<Pos2>,
    /// When the person's own mouse last moved.
    person_moved: Option<f64>,
    /// When the app said what the pointer rests on is already as asked ([`already`]), and where the pointer was: a small
    /// check beside it while it stays there.
    already: Option<(f64, Option<Pos2>)>,
    /// Which side of the tip its name went last: it stays there while that side is about as clear as the clearest.
    side: usize,
    /// A light taken off a control whose menu closed under it: not lit again while the pointer still stands there.
    unlit: Option<Rect>,
    /// Reading commands the app acts out all the same, as it shows them in the window ([`act_out_reads`]).
    shown_reads: Vec<String>,
    /// The mouse button the app just pressed for the pointer that is not a plain click, shown beside it until then.
    press: Option<(Press, f64)>,
    /// How grey the stopped pointer is and how much the turning mark shows, eased.
    grey: f32,
    busy: f32,
}

/// What the person's own input did in a frame, as [`gate`] saw it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gate {
    /// Presses, keys and text of the person's that were refused (dropped) because the agent was clicking or the person's
    /// input is locked.
    pub refused: usize,
    /// The person pressed Esc while the agent worked: the agent stopped, and the app takes back what the command it was
    /// doing did so far.
    pub stopped: bool,
    /// A mouse button of the person's is held.
    pub held: bool,
    /// Seconds since the person last typed text the window took.
    pub typed: Option<f64>,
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
    /// The boxes it drew.
    pub boxes: usize,
    /// How long it took, in seconds.
    pub seconds: f64,
    /// Which of a run of the same command it was, from 1.
    pub count: usize,
    /// It went quickly, without its button: a later one of a run.
    pub quick: bool,
    /// What the command works on that was not on screen, so the pointer stayed put: each one a place the app could
    /// not find, or a button no control of the window is named for. Empty when everything was found.
    pub missed: Vec<String>,
}

/// Sorts the person's own input of a frame (`input`, before any injected input joins it): while the agent clicks
/// through a command (`routing`, or the pointer's own show) or the person's input is locked while the agent works, their
/// presses, keys, text and wheel are dropped and the pointer shakes. Esc always goes through, and stops an agent at
/// work. The app calls it every frame from its raw input hook.
pub fn gate(ctx: &Context, input: &mut egui::RawInput, routing: bool) -> Gate {
    let now = ctx.input(|i| i.time);
    let gate = ctx.with_plugin(|p: &mut Plugin| p.gate(&mut input.events, routing, now)).unwrap_or_default();
    if gate.refused > 0 || gate.stopped {
        ctx.request_repaint();
    }
    gate
}

/// Whether the person's input is refused the whole time the agent works: the app's setting.
pub fn set_locked(ctx: &Context, locked: bool) {
    ctx.with_plugin(|p: &mut Plugin| p.locked = locked);
}

/// Whether the person stopped the agent with Esc and it has not resumed.
pub fn stopped(ctx: &Context) -> bool {
    ctx.with_plugin(|p: &mut Plugin| p.stopped).unwrap_or(false)
}

/// The agent goes on after the person stopped it ([`RESUME`]): true when it was stopped.
pub fn resume(ctx: &Context) -> bool {
    ctx.request_repaint();
    ctx.with_plugin(|p: &mut Plugin| std::mem::take(&mut p.stopped)).unwrap_or(false)
}

/// The request being acted out runs without its show, as the app does it at once: its clicks would break what the
/// person is doing. The pointer parks with a turning mark.
pub fn quiet(ctx: &Context) {
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| {
        if let Some(act) = p.act.take() {
            p.quiet = Some(act.id);
        }
        (p.keys, p.lit) = (None, None);
        p.busy_until = now + BUSY;
        p.worked = Some(now);
    });
    ctx.request_repaint();
}

/// The error a request from the agent gets now: the person stopped the agent, and the request changes something. Reading
/// and [`RESUME`] are never refused.
pub fn refused(request: &ControlRequest) -> Option<String> {
    let link = request.link.as_ref()?;
    if reads(&request.method, &request.params) {
        return None;
    }
    link.ctx.with_plugin(|p: &mut Plugin| p.stopped).unwrap_or(false).then(|| STOPPED.to_owned())
}

/// A request that changes nothing in the window: a question, a picture of it, or one about the agent itself such as
/// [`RESUME`].
fn reads(method: &str, params: &Value) -> bool {
    method.starts_with("agent.")
        || method.ends_with("inspect")
        || matches!(method, "engine.commands" | "ui.screenshot" | "ui.tree" | "ui.access")
        || (matches!(method, "engine.execute" | "command" | "command.run" | "tools.call") && command(method, params).is_none())
}

/// Turns the pointer on or off for a window.
pub fn set_shown(ctx: &Context, shown: bool) {
    ctx.add_plugin(Plugin::default());
    ctx.with_plugin(|p: &mut Plugin| p.off = !shown);
}

/// Keeps the pointer, its name, rings and keys from being drawn in the window, such as while it presents to an
/// audience, while it still acts there: shown again, it is where its acting left it.
pub fn set_hidden(ctx: &Context, hidden: bool) {
    ctx.add_plugin(Plugin::default());
    ctx.with_plugin(|p: &mut Plugin| p.hidden = hidden);
}

/// Whether the pointer was drawn in the window's last pass, for tests.
pub fn drawn(ctx: &Context) -> bool {
    ctx.with_plugin(|p: &mut Plugin| p.drawn).unwrap_or(false)
}

/// What the pointer acted out so far, for tests.
pub fn played(ctx: &Context) -> Vec<Played> {
    ctx.with_plugin(|p: &mut Plugin| p.log.clone()).unwrap_or_default()
}

/// Where the pointer is now, and what the command that ran last changed, for tests.
pub fn now_at(ctx: &Context) -> (Option<Pos2>, Vec<Rect>) {
    ctx.with_plugin(|p: &mut Plugin| (p.pos, p.ran.as_ref().map(|(ran, _)| ran.work.changed.clone()).unwrap_or_default())).unwrap_or_default()
}

/// Which of a run of the same command the one being acted out is, from 1; 0 while none is.
pub fn run_count(ctx: &Context) -> usize {
    ctx.with_plugin(|p: &mut Plugin| p.act.as_ref().map_or(0, |act| act.count)).unwrap_or(0)
}

/// The selection box the pointer has drawn so far for the command it acts out, once it started one: the app selects
/// the things the command names as the box takes them in.
pub fn boxing(ctx: &Context) -> Option<Rect> {
    ctx.with_plugin(|p: &mut Plugin| p.act.as_ref().and_then(|act| act.boxed)).flatten()
}

/// The request being acted out now, before it runs: its id (one per request), its command and its parameters.
pub fn acting(ctx: &Context) -> Option<(usize, String, Value)> {
    ctx.with_plugin(|p: &mut Plugin| p.act.as_ref().map(|act| (act.id, act.command.clone(), act.params.clone()))).flatten()
}

/// Holds the show where it is until the pointer's next step: the time since its last step does not count. An app calls
/// it while it still works a step the pointer stands on, such as typing into a field the pointer clicked.
pub fn pause(ctx: &Context) {
    ctx.with_plugin(|p: &mut Plugin| p.paused = true);
}

/// Which of the command's stops (its index in [`Work::stops`]) the pointer is working now, while it acts one out: an
/// app that does the stops' input itself holds the show ([`pause`]) on a stop until it has given it.
pub fn stop_now(ctx: &Context) -> Option<usize> {
    ctx.with_plugin(|p: &mut Plugin| {
        let act = p.act.as_ref()?;
        let (leg, _) = act.legs.get(act.leg)?;
        let (Leg::Glide(i) | Leg::Click(i) | Leg::Trace(i)) = leg else { return None };
        Some(*i + usize::from(act.skip_button))
    })
    .flatten()
}

/// The app clicked at `at` for the pointer, which stands there: its ring shows now, with the click, not when the
/// pointer's own press comes (once a menu it closed is gone).
pub fn clicked(ctx: &Context, at: Pos2) {
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| {
        p.ripples.push((at, now, 1.0));
        p.clicked = Some((at, now));
        p.app_clicked();
    });
}

/// The app clicked `times` times in a row at `at` for the pointer (a double or triple click): a ring for each, one a
/// moment after the other, and no words.
pub fn clicked_times(ctx: &Context, at: Pos2, times: u8) {
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| {
        for k in 0..times.max(1) {
            p.ripples.push((at, now + SECOND_RING * f64::from(k), 1.0));
        }
        p.clicked = Some((at, now));
        p.app_clicked();
    });
}

/// The app pressed the right mouse button at `at` for the pointer: its ring, and a mouse with its right button filled
/// beside the pointer a moment, as the keys show.
pub fn right_clicked(ctx: &Context, at: Pos2) {
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| {
        p.ripples.push((at, now, 1.0));
        p.clicked = Some((at, now));
        p.press = Some((Press::Right, now + PRESS_SHOWN));
        p.app_clicked();
    });
}

/// What the pointer rests on is already as the command asks (a toggle already on, a choice already made): a small check
/// beside it a moment, in the accent, with no click and no words.
pub fn already(ctx: &Context) {
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| p.already = Some((now, p.pos)));
}

/// What the app clicked is gone (a menu closed, a view ended): its ring and light go with it, never left on what was
/// under it.
pub fn unring(ctx: &Context) {
    ctx.with_plugin(|p: &mut Plugin| {
        p.ripples.clear();
        p.lit = None;
        p.landed = None;
    });
}

/// Reading commands this app acts out all the same, because it does them in the window where they show (a Find box):
/// they are held for the pointer like any other command. They are still never refused once the person stopped the
/// agent.
pub fn act_out_reads(ctx: &Context, commands: &[&str]) {
    ctx.add_plugin(Plugin::default());
    ctx.with_plugin(|p: &mut Plugin| p.shown_reads = commands.iter().map(|command| (*command).to_owned()).collect());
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
    let now = ctx.input(|i| i.time);
    ctx.with_plugin(|p: &mut Plugin| {
        p.accent = found.accent.or(p.accent);
        p.canvas = found.canvas.or(p.canvas);
        // Keys show while the command is acted out, and their moment after
        if let (Some(keys), Some(_)) = (&found.keys, &p.act) {
            p.keys = Some((ascii(&keys.text), now + keys.hold));
        }
        if let Some(act) = p.act.as_mut() {
            // A command the app does not act out (it only stays) is no part of a run: no ring fills or ticks for it
            if found.stops == [Stop::Stay] && p.run.as_ref().is_some_and(|run| run.command == act.command && run.closed.is_none()) {
                p.run = None;
            }
            act.work = found;
        } else if let Some((act, _)) = p.ran.as_mut() {
            // The caption says what the command did as it was acted out: what it removed or renamed is still named
            let label = act.work.label.take();
            act.work = Work { label: label.or(found.label.clone()), ..found };
            act.after = true;
        }
    });
}

/// Notes where the window drew a place of its own this pass (a row, a picker, a field), by `key`, for [`noted`].
pub fn note(ctx: &Context, key: impl std::hash::Hash + std::fmt::Debug, rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(Id::unique(("craft agent pointer place", key)), (rect, pass)));
}

/// Takes back a place noted with [`note`]: the window no longer shows it.
pub fn forget(ctx: &Context, key: impl std::hash::Hash + std::fmt::Debug) {
    ctx.data_mut(|data| data.remove::<(Rect, u64)>(Id::unique(("craft agent pointer place", key))));
}

/// Where the window drew the place noted as `key` this pass or just before; none once it is gone, never where it was.
pub fn noted(ctx: &Context, key: impl std::hash::Hash + std::fmt::Debug) -> Option<Rect> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<(Rect, u64)>(Id::unique(("craft agent pointer place", key))))
        .filter(|(rect, at)| pass.saturating_sub(*at) <= NOTED && rect.is_finite())
        .map(|(rect, _)| rect)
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
    if reading_word(id) {
        return None;
    }
    let inner = params.get("params").or_else(|| params.get("arguments")).cloned().unwrap_or(Value::Null);
    Some((id.to_owned(), inner, 1))
}

/// A reading command the app acts out all the same ([`act_out_reads`]), with its parameters.
fn shown_read(method: &str, params: &Value, shown: impl Fn(&str) -> bool) -> Option<(String, Value, usize)> {
    if !matches!(method, "engine.execute" | "command" | "command.run" | "ui.menu.invoke" | "tools.call") {
        return None;
    }
    let id = ["command", "id", "name"].iter().find_map(|key| params.get(*key).and_then(Value::as_str))?;
    if !shown(id) {
        return None;
    }
    let inner = params.get("params").or_else(|| params.get("arguments")).cloned().unwrap_or(Value::Null);
    Some((id.to_owned(), inner, 1))
}

/// Whether a command only reads: its last part is a reading word alone or one that starts a longer name
/// (`find`, `getSize`), not a word that merely begins with one (`reading`, `information`)
fn reading_word(id: &str) -> bool {
    let last = id.rsplit('.').next().unwrap_or(id);
    ["inspect", "list", "get", "find", "describe", "info", "read", "query", "measure"].iter().any(|word| {
        last.get(..word.len()).is_some_and(|head| head.eq_ignore_ascii_case(word))
            && last[word.len()..].chars().next().is_none_or(|next| !next.is_ascii_lowercase())
    })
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
    let ctx = &link.ctx;
    let shown = |id: &str| ctx.with_plugin(|p: &mut Plugin| p.shown_reads.iter().any(|read| read == id)).unwrap_or(false);
    let Some((command, params, steps)) = command(&request.method, &request.params).or_else(|| shown_read(&request.method, &request.params, shown))
    else {
        return true;
    };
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
        // Stopped: the app refuses it ([`refused`]); done without its show: the app does it at once
        if p.stopped {
            p.act = None;
            return true;
        }
        if p.off || p.quiet == Some(id) {
            return true;
        }
        if p.act.as_ref().is_none_or(|act| act.id != id) {
            p.worked = Some(now);
            let count = p.ran.as_ref().filter(|(ran, at)| ran.command == command && now - at < AGAIN).map_or(1, |(ran, _)| ran.count + 1);
            p.follow_run(&command, count, now);
            p.unlit = None;
            // The keys of the command before go as this one starts
            p.keys = None;
            // A command that finds nothing on screen still shows its name where the pointer is
            let from = *p.pos.get_or_insert(centre);
            p.act = Some(Act {
                id,
                command,
                params,
                steps,
                count,
                skip_button: false,
                quick: false,
                button: None,
                work: Work::default(),
                places: Vec::new(),
                legs: Vec::new(),
                leg: 0,
                leg_began: now,
                speed: 1.0,
                from,
                waited: 0.0,
                planned: false,
                boxed: None,
                after: false,
                missed: Vec::new(),
                app_clicked: false,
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

/// Where the window drew the clickable control with one of `wanted` as its name, the first name first. A name the
/// app gave on purpose that a tab and a button share (a Home tab and a toolbar's Home) is the tab.
fn control(host: &WindowHost, wanted: &[String], given: bool) -> Option<Rect> {
    let tree = host.access_tree_view(ViewportId::ROOT)?;
    let screen = host.context().content_rect();
    let controls: Vec<(String, Rect, bool)> = tree
        .keys()
        .into_iter()
        .filter(|key| tree.declares_key(*key, craft_ui::runtime::egui::access::Declared::Click))
        .filter_map(|key| Some((plain(tree.name_of(key)?), tree.bounds_of(key)?, tree.role_of(key) == Some(Role::TAB))))
        .filter(|(_, rect, _)| rect.is_finite() && rect.is_positive() && screen.contains(rect.center()))
        .collect();
    wanted.iter().find_map(|name| {
        let found: Vec<&(String, Rect, bool)> = controls.iter().filter(|(found, ..)| found == name).collect();
        found.iter().find(|(.., tab)| given && *tab).or(found.first()).map(|(_, rect, _)| *rect)
    })
}

/// Whether the window still draws a clickable control where `button` was.
fn still_shown(host: &WindowHost, button: Rect) -> bool {
    let Some(tree) = host.access_tree_view(ViewportId::ROOT) else { return true };
    tree.keys()
        .into_iter()
        .filter(|key| tree.declares_key(*key, craft_ui::runtime::egui::access::Declared::Click))
        .filter_map(|key| tree.bounds_of(key))
        .any(|rect| (rect.min - button.min).length() < 2.0 && (rect.max - button.max).length() < 2.0)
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
    let total = length(path);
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

fn length(path: &[Pos2]) -> f32 {
    path.windows(2).map(|w| w[0].distance(w[1])).sum()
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
        } else if has(&["text", "type", "write", "rename", "typing"]) {
            Job::Type
        } else if has(&["move", "nudge", "position", "orbit", "pan"]) || self.work.stops.iter().any(|stop| matches!(stop, Stop::Drag(_))) {
            Job::Move
        } else {
            Job::Point
        }
    }

    /// How long the running leg takes, in seconds.
    fn leg_time(&self) -> f64 {
        self.legs.get(self.leg).map_or(0.0, |(leg, seconds)| {
            // A drag or a box goes at its own pace however many stops share the request's time, so where it goes shows
            let dragged = matches!(leg, Leg::Trace(i) if self.places.get(*i).is_some_and(|place| matches!(place.how, How::Drag | How::Box)));
            if dragged && !self.skip_button { seconds * self.speed.max(1.0) } else { seconds * self.speed }
        })
    }

    /// How far through its running leg the show is, from 0 to 1.
    fn leg_share(&self, now: f64) -> f64 {
        ((now - self.leg_began) / self.leg_time().max(1e-6)).clamp(0.0, 1.0)
    }

    fn label(&self) -> String {
        let name = self.name();
        let name = if self.work.looking && !name.starts_with("Looking") { format!("Looking: {name}") } else { name };
        let name = if self.steps > 1 { format!("Adding {}: {name}", self.steps) } else { name };
        // The app's own caption already names what differs between repeats
        let name = if self.count > 1 && self.work.label.is_none() { format!("{name}  x{}", self.count) } else { name };
        ascii(&name)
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

    /// It changed many things: the pointer stays on its button while they change.
    fn many(&self) -> bool {
        self.work.changed.len() > 1
    }

    /// It changed many things from its button, and the pointer is still on it: the landing ring is the button's.
    fn lands_on_button(&self) -> bool {
        self.many() && self.places.last().is_some_and(|place| place.button.is_some())
    }

    /// Finds the places again: the view may have moved since the last frame.
    fn place(&mut self, host: &WindowHost) {
        // A question goes nowhere: the pointer stays where it is
        let looking = [Stop::Stay];
        let finds_itself = self.work.stops.is_empty() && !self.work.looking;
        let own = [Stop::Control(String::new())];
        let stops: &[Stop] = if self.work.looking {
            &looking
        } else if finds_itself {
            &own
        } else {
            &self.work.stops
        };
        let screen = host.context().content_rect();
        let mut missed = Vec::new();
        let mut fresh: Vec<Place> = Vec::new();
        for stop in stops {
            let found = match stop {
                Stop::Control(name) => {
                    let given = !name.is_empty();
                    let wanted = if given { vec![plain(name)] } else { names(&self.command, self.work.label.as_deref()) };
                    let found = control(host, &wanted, given).map(|rect| Place {
                        missed: None,
                        path: vec![rect.center()],
                        button: Some(rect),
                        how: How::Click,
                    });
                    let looked = if given { format!("button {name:?}") } else { "its own button".to_owned() };
                    if found.is_none() && finds_itself {
                        missed.push(looked.clone());
                    }
                    // A button the command names but the window does not show yet (one that comes on with a selection the
                    // pointer is making) keeps its place in the order, to be found on the way
                    found.or_else(|| (!finds_itself).then(|| Place { missed: Some(looked), path: Vec::new(), button: None, how: How::Click }))
                }
                Stop::Click(at) => Some(Place { missed: None, path: vec![*at], button: None, how: How::Click }),
                Stop::Press(rect) => Some(Place { missed: None, path: vec![rect.center()], button: Some(*rect), how: How::Click }),
                Stop::Hop(at) => Some(Place { missed: None, path: vec![*at], button: None, how: How::Hop }),
                Stop::Trace(path) => Some(Place { missed: None, path: path.clone(), button: None, how: How::Trace }),
                Stop::Drag(path) => Some(Place { missed: None, path: path.clone(), button: None, how: How::Drag }),
                Stop::Box(from, to) => Some(Place { missed: None, path: vec![*from, *to], button: None, how: How::Box }),
                Stop::Stay => Some(Place { missed: None, path: Vec::new(), button: None, how: How::Stay }),
                Stop::Later(what) => Some(Place { missed: Some(what.clone()), path: Vec::new(), button: None, how: How::Click }),
                Stop::Missing(what) => {
                    missed.push(if what.is_empty() { "its place".to_owned() } else { what.clone() });
                    Some(Place { missed: None, path: Vec::new(), button: None, how: How::Stay })
                }
            };
            match found {
                Some(place) if place.path.iter().all(|p| p.is_finite() && screen.contains(*p)) => fresh.push(place),
                // Off the window: the pointer does not go there, nor anywhere else instead
                Some(_) => missed.push("a place off the window".to_owned()),
                None => {}
            }
        }
        if !self.planned {
            self.missed = missed;
        }
        if self.skip_button && !fresh.is_empty() {
            fresh.remove(0);
        }
        if !self.planned {
            self.places = fresh;
        } else if fresh.len() == self.places.len() {
            // Once planned, a control that closes (a gallery, a menu) keeps its place
            for (i, (old, new)) in self.places.iter_mut().zip(fresh).enumerate() {
                if new.path.is_empty() {
                    // A place still to come that the app no longer goes to (a drag that would end where it starts): its
                    // legs take no time, so the pointer does not stand where it was for them
                    if new.how == How::Stay && old.how != How::Stay && old.path.is_empty() {
                        for (leg, seconds) in self.legs.iter_mut().skip(self.leg) {
                            if matches!(leg, Leg::Glide(at) | Leg::Click(at) | Leg::Trace(at) if *at == i) {
                                *seconds = 0.0;
                            }
                        }
                        *old = new;
                    }
                    continue;
                }
                // A place found late that is a drag: its click still to come becomes the drag
                if matches!(new.how, How::Box | How::Drag) {
                    for (leg, seconds) in self.legs.iter_mut().skip(self.leg + 1) {
                        if matches!(leg, Leg::Click(at) if *at == i) {
                            *leg = Leg::Trace(i);
                            *seconds = GLIDE + LAND;
                        }
                    }
                }
                *old = new;
            }
        }
    }

    fn plan(&mut self, now: f64, share: f64, last_button: Option<Rect>) {
        self.button = self.places.first().and_then(|place| place.button);
        // Later in a run of the same command: its button was just clicked, so the pointer goes straight to the work. A
        // command that is only its button (a toggle) still shows its click
        if self.count > FULL
            && self.places.len() > 1
            && !self.work.whole
            && let Some(last) = last_button
            && self.button == Some(last)
        {
            self.places.remove(0);
            self.skip_button = true;
        }
        for (i, place) in self.places.iter().enumerate() {
            // Staying put takes no time of its own
            if place.how == How::Stay {
                continue;
            }
            // A click again where the last one was (a double or triple click) is pressed where the pointer stands,
            // quicker than a first click
            let again = place.how == How::Click
                && !place.path.is_empty()
                && i.checked_sub(1)
                    .and_then(|before| self.places.get(before))
                    .is_some_and(|before| before.how == How::Click && before.path == place.path);
            if !again {
                self.legs.push((Leg::Glide(i), GLIDE + LAND));
            }
            match place.how {
                How::Hop | How::Stay => {}
                How::Click => self.legs.push((Leg::Click(i), if again { AGAIN_CLICK } else { CLICK })),
                // A box or a drag goes at the pace of a glide; a stroke slower, the longer it is
                How::Box | How::Drag => self.legs.push((Leg::Trace(i), GLIDE + LAND)),
                How::Trace => self.legs.push((Leg::Trace(i), TRACE * f64::from((length(&place.path) / 260.0).clamp(1.0, TRACE_LONG)))),
            }
        }
        if self.legs.is_empty() && !self.skip_button {
            self.legs.push((Leg::Pause, CLICK));
        }
        let total: f64 = self.legs.iter().map(|(_, seconds)| seconds).sum();
        // Later in a run with no button of its own: the app hops straight to the work
        self.quick = self.count > FULL && !self.work.whole && !self.skip_button && self.button.is_none() && !self.places.is_empty();
        // A hop goes at a glide's own pace: only a run that leaves out its button goes faster
        let quick = if self.skip_button { QUICK } else { 1.0 };
        self.speed = if total > 0.0 { (share / total).min(1.0) * quick } else { quick };
        self.leg_began = now;
        self.planned = true;
    }

    /// The place the running leg is about.
    fn place_now(&self) -> Option<(&Leg, &Place)> {
        let (leg, _) = self.legs.get(self.leg)?;
        let (Leg::Glide(i) | Leg::Click(i) | Leg::Trace(i)) = leg else { return None };
        Some((leg, self.places.get(*i)?))
    }
}

impl Plugin {
    /// The command being acted out, or the one that just ran, had a click given by the app.
    fn app_clicked(&mut self) {
        if let Some(act) = self.act.as_mut() {
            act.app_clicked = true;
        } else if let Some((ran, _)) = self.ran.as_mut() {
            ran.app_clicked = true;
        }
    }

    /// The person's own input of a frame, sorted: see [`gate`].
    fn gate(&mut self, events: &mut Vec<egui::Event>, routing: bool, now: f64) -> Gate {
        let showing = self.act.is_some() || routing;
        let since = self.worked.map_or(f64::INFINITY, |at| now - at);
        let working = showing || since < WORKING;
        let refuse = !self.stopped && (showing || (self.locked && since < REST));
        let mut gate = Gate::default();
        self.showing = showing && !self.stopped;
        events.retain(|event| self.keep(event, refuse, working, now, &mut gate));
        if gate.refused > 0 && self.shaken.is_none_or(|at| now - at > SHAKE) {
            self.shaken = Some(now);
        }
        gate.held = !self.held.is_empty();
        gate.typed = self.typed.map(|at| (now - at).max(0.0));
        gate
    }

    /// Whether the person's `event` goes to the window: Esc always does, and stops an agent at work; the rest is refused
    /// with `refuse`.
    fn keep(&mut self, event: &egui::Event, refuse: bool, working: bool, now: f64, gate: &mut Gate) -> bool {
        use egui::Event;
        match event {
            Event::Key { key: egui::Key::Escape, pressed: true, .. } => {
                if working && !self.stopped {
                    self.stop(now);
                    gate.stopped = true;
                }
                true
            }
            Event::PointerButton { button, pressed, .. } => self.button(*button, *pressed, refuse, gate),
            Event::Key { key, pressed, .. } => self.key(*key, *pressed, refuse, gate),
            Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut | Event::MouseWheel { .. } | Event::Zoom(_) => {
                if refuse {
                    gate.refused += 1;
                } else if matches!(event, Event::Text(_) | Event::Paste(_)) {
                    self.typed = Some(now);
                }
                !refuse
            }
            Event::PointerMoved(at) => {
                if self.person.is_none_or(|was| was.distance(*at) > 1.0) {
                    self.person_moved = Some(now);
                }
                self.person = Some(*at);
                !self.showing
            }
            Event::PointerGone => {
                self.person = None;
                !self.showing
            }
            _ => true,
        }
    }

    /// A press or release of the person's: a refused press takes its release with it.
    fn button(&mut self, button: egui::PointerButton, pressed: bool, refuse: bool, gate: &mut Gate) -> bool {
        if !pressed {
            let refused = self.refused_buttons.iter().position(|b| *b == button).map(|at| self.refused_buttons.remove(at));
            self.held.retain(|b| *b != button);
            return refused.is_none();
        }
        if refuse {
            self.refused_buttons.push(button);
            gate.refused += 1;
        } else if !self.held.contains(&button) {
            self.held.push(button);
        }
        !refuse
    }

    /// A key of the person's: a refused press takes its release with it. A key alone is no typing (a shortcut, an
    /// arrow): typing is the text it brings.
    fn key(&mut self, key: egui::Key, pressed: bool, refuse: bool, gate: &mut Gate) -> bool {
        if !pressed {
            return self.refused_keys.iter().position(|k| *k == key).map(|at| self.refused_keys.remove(at)).is_none();
        }
        if refuse {
            if !self.refused_keys.contains(&key) {
                self.refused_keys.push(key);
            }
            gate.refused += 1;
        }
        !refuse
    }

    /// The pointer moves where it is: it shakes, or its turning mark turns.
    fn lively(&self, now: f64) -> bool {
        self.shaken.is_some_and(|at| now - at < SHAKE) || self.busy > 0.02 || now < self.busy_until
    }

    /// The person stopped the agent: what it was showing goes, and it rests, grey.
    fn stop(&mut self, now: f64) {
        self.stopped = true;
        (self.act, self.quiet, self.keys, self.lit, self.failed) = (None, None, None, None, None);
        (self.landed, self.landed_on) = (None, None);
        self.ripples.clear();
        if let Some(run) = self.run.as_mut() {
            run.closed.get_or_insert(now);
        }
    }

    /// A run of the same command goes on, begins or ends as a command comes.
    fn follow_run(&mut self, command: &str, count: usize, now: f64) {
        let same = self.run.as_ref().is_some_and(|run| run.command == command && !run.over(now));
        if count > 1 && same {
            if let Some(run) = self.run.as_mut() {
                run.closed = None;
            }
        } else if count > 1 {
            self.run = Some(Run { command: command.to_owned(), landed: count - 1, failed: Vec::new(), shown: 0.0, last: now, closed: None });
        } else if let Some(run) = self.run.as_mut() {
            run.closed.get_or_insert(now);
        }
    }

    /// Moves the show on to `now`; true once the command may run.
    fn step(&mut self, host: &WindowHost, now: f64, share: f64) -> bool {
        let Some(act) = self.act.as_mut() else { return true };
        // Held by the app since the last step: the show takes up where it was
        let last = self.stepped.replace(now);
        let held = std::mem::take(&mut self.paused) && act.planned;
        if held && let Some(last) = last {
            let frozen = act.leg_began + (now - last).max(0.0);
            // Held on a click's place while the app gives its own click there: the click's moment runs on, all but its
            // end, so the pointer goes on soon after the app's click instead of standing out the whole moment again
            act.leg_began = if matches!(act.legs.get(act.leg), Some((Leg::Click(_), _))) {
                let time = act.leg_time();
                frozen.min(act.leg_began.max(now - (time - CLICK_AFTER.min(time))))
            } else {
                frozen
            };
        }
        act.place(host);
        // Held: the pointer stays where it is this frame, never running on through legs whose time had already gone
        if held {
            return false;
        }
        // A tab the app opened for this command draws its buttons a frame later: wait for them, briefly
        let found = act.places.iter().filter(|place| !place.path.is_empty() || place.how == How::Stay).count();
        if !act.planned && !act.work.looking && found < act.work.stops.len().max(1) && now - act.leg_began < SETTLE {
            return false;
        }
        if !act.planned && act.work.coming && now - act.leg_began < COMING {
            return false;
        }
        if !act.planned {
            let last_button = self.ran.as_ref().and_then(|(ran, _)| ran.button);
            act.plan(now, share, last_button);
        }
        let ripple = if act.skip_button { 0.6 } else { 1.0 };
        let app_click = self.clicked;
        while let Some((leg, _)) = act.legs.get(act.leg).cloned() {
            let time = act.leg_time();
            let t = ((now - act.leg_began) / time.max(1e-6)).min(1.0);
            match &leg {
                Leg::Glide(i) => {
                    if let Some(to) = act.places.get(*i).and_then(|place| place.path.first()) {
                        self.pos = Some(act.from.lerp(*to, glide(t * (GLIDE + LAND) / GLIDE)));
                    } else if act.places.get(*i).is_some_and(|place| place.missed.is_some()) && act.waited < LATER {
                        // Its place comes with what the click before opens (a dialog, a new shape): the glide starts
                        // once it shows, from where the pointer is, never jumping onto it part way
                        let dt = last.map_or(0.0, |last| (now - last).max(0.0));
                        act.waited += dt;
                        act.leg_began = now;
                        // What it stood on is gone (a menu's pick): it waits on the work instead of on what came under it
                        if let (Some(to), Some(at)) = (act.work.waits_at, self.pos) {
                            self.pos = Some(at.lerp(to, 1.0 - (-(dt as f32) * 14.0).exp()));
                            act.from = self.pos.unwrap_or(act.from);
                        }
                        return false;
                    }
                }
                Leg::Trace(i) => {
                    if let Some(place) = act.places.get(*i) {
                        let k = if place.how == How::Trace { t as f32 } else { glide(t * (GLIDE + LAND) / GLIDE) };
                        self.pos = along(&place.path, k).or(self.pos);
                        if let (How::Box, Some(from), Some(at)) = (place.how, place.path.first(), self.pos) {
                            act.boxed = Some(Rect::from_two_pos(*from, at));
                        }
                    }
                }
                Leg::Click(i) => self.pos = act.places.get(*i).and_then(|place| place.path.first().copied()).or(self.pos),
                Leg::Pause => self.pos = Some(act.from),
            }
            // A pick the app clicked whose menu or dialog is gone with the click: nothing is left there to stand on, so the
            // pointer goes on at once instead of standing out the end of the click on what came under it
            let gone = matches!(leg, Leg::Click(i) if act.places.get(i).and_then(|place| place.button).is_some_and(|button| {
                app_click.is_some_and(|(at, _)| button.expand(2.0).contains(at)) && !still_shown(host, button)
            }));
            if t < 1.0 && !gone {
                return false;
            }
            act.leg_began = if gone { now.min(act.leg_began + time) } else { act.leg_began + time };
            act.leg += 1;
            act.waited = 0.0;
            act.from = self.pos.unwrap_or(act.from);
            // Only a press on something ripples: a button never found is not pressed
            // A click the app already gave there rang with it
            let rung = self.clicked.is_some_and(|(at, when)| at.distance(act.from) < 12.0 && now - when < RIPPLE);
            if let Some((Leg::Click(i) | Leg::Trace(i), _)) = act.legs.get(act.leg)
                && act.places.get(*i).is_some_and(|place| !place.path.is_empty())
                && !rung
                && !act.work.rings
            {
                self.ripples.push((act.from, act.leg_began, ripple));
            }
            // A glide that ends on a click, or where a drag starts, stands there a frame at least, however short the
            // legs are: the app sees the pointer at that stop, and may hold it there for its own press, before it goes on
            if matches!(leg, Leg::Glide(_)) && matches!(act.legs.get(act.leg), Some((Leg::Click(_) | Leg::Trace(_), _))) {
                // A drag goes its whole way from where it starts, however long the pointer stood there first: the time
                // it stood is not taken off the drag, which would jump to its end
                if matches!(act.legs.get(act.leg), Some((Leg::Trace(_), _))) {
                    act.leg_began = act.leg_began.max(now);
                }
                return false;
            }
        }
        self.log.push(Played {
            command: act.command.clone(),
            label: act.label(),
            buttons: act.places.iter().filter_map(|place| place.button).collect(),
            places: act.places.iter().filter(|place| place.button.is_none() && !place.path.is_empty()).count(),
            boxes: act.places.iter().filter(|place| place.how == How::Box).count(),
            seconds: act.legs.iter().map(|(_, seconds)| seconds).sum::<f64>() * act.speed,
            count: act.count,
            quick: act.skip_button || act.quick,
            // What was never found: what the plan missed, and the buttons that did not show on the way
            missed: act
                .missed
                .iter()
                .cloned()
                .chain(act.places.iter().filter(|place| place.path.is_empty()).filter_map(|place| place.missed.clone()))
                .collect(),
        });
        self.failed = None;
        self.worked = Some(now);
        self.ran = self.act.take().map(|act| (act, now));
        self.left = self.pos;
        true
    }

    /// Takes in the answers that arrived, and lets go of what is over.
    fn settle(&mut self, now: f64) {
        let answers = std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner));
        let mut early = Vec::new();
        for (id, error) in answers {
            let Some((ran, at)) = self.ran.as_ref().filter(|(act, _)| act.id == id) else { continue };
            // What it changed comes from the app at its next frame: the answer waits for it, briefly
            if !ran.after && now - at < SETTLE {
                early.push((id, error));
                continue;
            }
            let (steps, count, on_button, app_clicked) = (ran.steps, ran.count, ran.lands_on_button(), ran.app_clicked);
            if count > 1
                && let Some(run) = self.run.as_mut().filter(|run| run.command == ran.command)
            {
                if error.is_some() {
                    run.failed.push(run.landed);
                }
                run.landed += 1;
                run.last = now;
            }
            match error {
                Some(error) => self.failed = Some((error, now)),
                None => {
                    // The app's own clicks rang as they were given: after them, the ring would land on what is left there
                    self.landed = (!app_clicked && (steps > 1 || on_button)).then_some((steps, now, self.pos.unwrap_or_default()));
                    self.landed_on = if on_button { ran.places.last().and_then(|place| place.button) } else { None };
                }
            }
        }
        self.answers.lock().unwrap_or_else(PoisonError::into_inner).extend(early);
        self.ripples.retain(|(_, at, _)| now - at < RIPPLE);
        if self.failed.as_ref().is_some_and(|(_, at)| now - at > FAILED) {
            self.failed = None;
        }
        if self.landed.is_some_and(|(_, at, _)| now - at > LANDED) {
            (self.landed, self.landed_on) = (None, None);
        }
        // A run ends once it has been quiet a moment: its ring closes
        let idle = self.act.is_none();
        if let Some(run) = self.run.as_mut()
            && run.closed.is_none()
            && idle
            && now - run.last > RUN_QUIET
        {
            run.closed = Some(now);
        }
        if self.run.as_ref().is_some_and(|run| run.over(now)) {
            self.run = None;
        }
    }

    fn paint(&mut self, ctx: &Context, now: f64, pos: Pos2) {
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("craft_agent_pointer")));
        let accent = self.accent.unwrap_or_else(|| ctx.global_style().visuals.selection.bg_fill.to_opaque());
        let dt = ((now - self.frame).clamp(0.0, 0.1)) as f32;
        self.frame = now;
        let place = self.act.as_ref().and_then(Act::place_now).map(|(leg, place)| (leg.clone(), place.clone()));
        let place = place.as_ref().map(|(leg, place)| (leg, place));

        // The eased values, as the demo has them: each moves smoothly towards its target
        // The window's pointer standing on the agent's is the agent's own input (a click or a drag it makes), not a person
        // Only the person's own mouse: the window's pointer is the agent's while it clicks and types
        // It stays solid while it acts, and by a mouse the person left lying where it is: only their mouse moving up to it
        // at rest makes it see-through
        let moving = self.person_moved.is_some_and(|at| now - at < NEAR_MOVED);
        let mouse = self
            .person
            .filter(|at| at.distance(pos) > 2.0 && moving && self.act.is_none())
            .map(|at| at.distance(pos + vec2(8.0, 14.0)));
        let near = match mouse {
            Some(distance) if distance < NEAR => 1.0 - (0.15 + 0.35 * distance / NEAR),
            _ => 0.0,
        };
        let hidden = self.act.as_ref().or(self.ran.as_ref().map(|(act, _)| act)).is_some_and(|act| act.work.behind);
        let resting = self.park.is_some();
        // A click squeezes the pointer a moment and lets it spring back; a drag holds it pressed
        let pressing = match (place, self.act.as_ref()) {
            (Some((Leg::Click(_), place)), Some(act)) => !place.path.is_empty() && now - act.leg_began < SQUEEZE.min(act.leg_time()),
            (Some((Leg::Trace(_), _)), _) => true,
            _ => false,
        };
        let before = [self.near, self.behind, self.resting, self.pressed, self.grey, self.busy];
        self.near = towards(self.near, near, 14.0, dt);
        self.behind = towards(self.behind, if hidden { 0.78 } else { 0.0 }, 9.0, dt);
        self.resting = towards(self.resting, if resting { 0.2 } else { 0.0 }, 6.0, dt);
        self.pressed = towards(self.pressed, if pressing { 0.15 } else { 0.0 }, if pressing { 38.0 } else { 20.0 }, dt);
        self.grey = towards(self.grey, if self.stopped { 1.0 } else { 0.0 }, 6.0, dt);
        self.busy = towards(self.busy, if self.act.is_none() && now < self.busy_until && !self.stopped { 1.0 } else { 0.0 }, 8.0, dt);
        let after = [self.near, self.behind, self.resting, self.pressed, self.grey, self.busy];
        self.settling = before.iter().zip(after).any(|(a, b)| (a - b).abs() > 0.0005);
        let alpha = (1.0 - self.near) * (1.0 - self.behind);
        // Stopped, it greys; red stays for a command that failed
        let accent = mix(accent, GREY, self.grey);
        let colour = if self.failed.is_some() { FAILURE } else { accent };

        self.paint_lit(ctx, &painter, accent, place, now);
        let act = self.act.as_ref();
        // A shape being moved travels with the pointer, as its outline
        if let (Some((Leg::Trace(_), Place { path, how: How::Drag | How::Trace, .. })), Some(Act { work, .. })) = (place, act)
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
        // A box being drawn stretches out behind the pointer: a thin line in the accent, barely filled
        if let (Some((Leg::Trace(_), Place { how: How::Box, .. })), Some(Act { boxed: Some(drawn), .. })) = (place, act) {
            painter.rect_filled(*drawn, 0.0, accent.gamma_multiply(0.06));
            painter.rect_stroke(drawn.shrink(0.5), 0.0, Stroke::new(1.2, accent.gamma_multiply(0.95)), egui::StrokeKind::Middle);
        }
        for (at, began, size) in &self.ripples {
            // A second click's ring starts a moment after the first's
            if *began > now {
                continue;
            }
            let k = ((now - began) / RIPPLE).clamp(0.0, 1.0) as f32;
            painter.circle_stroke(
                *at,
                (6.0 + 22.0 * k) * size,
                Stroke::new((3.0 * (1.0 - k) + 0.5) * size, colour.gamma_multiply((1.0 - k) * alpha)),
            );
        }

        // A command on many things lands with one clean ring on its button
        // The ring stays where it landed, on the button, should the pointer go on to the next command
        if let Some((_, at, pos)) = self.landed {
            let k = ((now - at - AFTER) / RING_TIME) as f32;
            if (0.0..1.0).contains(&k) {
                let r = RING * (1.0 - (1.0 - k).powi(4));
                let fade = (1.0 - k).powf(1.5) * alpha;
                // A soft rim in the accent, clear inside, under a thin white line, as in the demo
                rim(&painter, pos, r, accent.gamma_multiply(0.3 * fade));
                painter.circle_stroke(pos, r, Stroke::new(2.6 * (1.0 - k) + 0.3, Color32::WHITE.gamma_multiply(0.9 * fade)));
            }
        }
        // A run's ring fills a slot as each of it lands, and closes when the run ends
        // It is drawn only off the controls: on one, its ring and tick would read as the control's own (a ticked box)
        let on_control = match (place, act) {
            (Some((_, place)), _) => place.button.is_some() || place.how == How::Hop,
            (None, None) => {
                self.ran.as_ref().is_some_and(|(ran, _)| ran.places.last().is_some_and(|place| place.button.is_some() || place.how == How::Hop))
            }
            (None, Some(_)) => false,
        };
        // A run of commands each acted out whole, click by click, shows each as it goes: no ring of the run beside it
        let whole = act.or(self.ran.as_ref().map(|(ran, _)| ran)).is_some_and(|act| act.work.whole);
        let run_alpha =
            self.run.as_mut().and_then(|run| paint_run(run, &painter, pos, now, dt, accent, if on_control || whole { 0.0 } else { alpha }));

        let shake = self.failed.as_ref().map_or(0.0, |(_, at)| {
            let t = (now - at) as f32;
            if t < 0.45 { (t * 42.0).sin() * 2.0 * (1.0 - t / 0.45) } else { 0.0 }
        });
        // The person's input refused: a small plain shake sideways, in the pointer's own colour
        let pos = pos + vec2(shake + shaking(self.shaken, now), 0.0);
        // Squash and stretch as a command on many things lands
        let squash = self.landed.filter(|_| self.act.is_none()).map_or(0.0, |(_, at, _)| {
            let k = (now - at - AFTER) / SQUASH;
            if (0.0..1.0).contains(&k) { ((k * std::f64::consts::PI * 1.5).cos() * (1.0 - k) * 0.26) as f32 } else { 0.0 }
        });
        // The whole pointer shrinks a little at rest; only its body squeezes on a press and squashes on a landing
        let size = 1.0 - self.resting;
        let body = 1.0 - self.pressed;
        let scale = vec2(size * body * (1.0 + squash * 0.8), size * body * (1.0 - squash));
        // Away from the buttons the pointer takes the shape of its job: draw, type, move or fill
        // A click the app gives through its window (a thumbnail, a cell) is a plain click whatever the command: the arrow.
        // So is the hop on to the work after a way's last pick (a menu's item, a dialog's button): it only rests there
        let clicked = |act: &Act, place: &Place| {
            let after_pick = place.how == How::Hop
                && act.places.last().is_some_and(|last| std::ptr::eq(last, place))
                && act.places.len() >= 2
                && act.places[act.places.len() - 2].button.is_some();
            act.work.whole && (place.how == How::Click || after_pick)
        };
        let job = match (act, place) {
            (Some(act), Some((leg, place @ Place { button: None, .. })))
                if (!matches!(leg, Leg::Glide(_)) || act.leg_share(now) > 0.55) && !clicked(act, place) =>
            {
                act.job()
            }
            // The job's shape stays while its name does, once it ran on the work itself (not on a button)
            (None, _) if self.failed.is_none() => self
                .ran
                .as_ref()
                .filter(|(ran, at)| now - at < GLOW && ran.places.last().is_some_and(|place| place.button.is_none() && !clicked(ran, place)))
                .map_or(Job::Point, |(ran, _)| ran.job()),
            _ => Job::Point,
        };
        let (fill, edge) = (colour.gamma_multiply(alpha), Color32::WHITE.gamma_multiply(alpha));
        busy(&painter, pos + vec2(6.0, 9.0) * size, 17.0 * size, now, accent, self.busy * alpha);
        match job {
            Job::Point => arrow(&painter, pos, scale, fill, edge),
            Job::Draw => glyph(&painter, pos, scale, CROSS, false, fill, edge),
            Job::Type => glyph(&painter, pos, scale, TYPE, false, fill, edge),
            Job::Move => glyph(&painter, pos, scale, HAND, false, fill, edge),
            Job::Fill => glyph(&painter, pos, scale, DROP, true, fill, edge),
        }
        if let Some((closed, fade)) = run_alpha {
            check(&painter, pos, size, ((now - closed) / 0.2).clamp(0.0, 1.0) as f32, accent, fade * alpha);
        }
        // Already as asked: a small check above and to the right of the tip, drawn in quickly, gone with a short fade
        // It goes once the pointer moves on: it is about what the pointer rests on
        if self.already.is_some_and(|(_, at)| at.is_some_and(|at| at.distance(pos) > 6.0)) {
            self.already = None;
        }
        if let Some(since) = self.already.map(|(at, _)| now - at) {
            if since < ALREADY {
                let fade = (((ALREADY - since) / ALREADY_OUT).clamp(0.0, 1.0)) as f32;
                already_badge(&painter, pos + vec2(19.0, -9.0) * size, size, (since / 0.12).clamp(0.0, 1.0) as f32, accent, fade * alpha);
            } else {
                self.already = None;
            }
        }
        // Only the pointer's name shows: what it does is seen in the window, never said in words under it
        let name = match (&self.failed, self.landed) {
            (Some(_), _) => "Error".to_owned(),
            (None, Some((steps, ..))) if act.is_none() && steps > 1 => format!("{steps} done"),
            _ => "Agent".to_owned(),
        };
        let under = if self.failed.is_some() { vec2(6.0, 27.0) } else { vec2(15.0, 18.0) } * size;
        // The name's own size, so it sits right by the tip on whichever side it goes
        let room = vec2(painter.layout_no_wrap(name.clone(), FontId::proportional(13.0 * size), Color32::WHITE).size().x + 12.0 * size, 19.0 * size);
        let gap = 3.0 * size;
        // Below and to the right by the tail, else below and to the left, above and to the right, above and to the left,
        // each touching the tip
        let sides = [
            pos + under,
            pos2(pos.x - room.x - gap, pos.y + gap),
            pos2(pos.x + gap, pos.y - room.y - gap),
            pos2(pos.x - room.x - gap, pos.y - room.y - gap),
        ];
        let screen = ctx.content_rect();
        // Clear of a tooltip the window shows by the pointer, of the keys beside it, of the field being typed in and the
        // control worked (the value being set), and of what the app keeps clear (a value, a box beside it)
        let mut keep: Vec<(Rect, f32)> = tooltips(ctx).into_iter().map(|tip| (tip, 8.0)).collect();
        let worked = self.worked_rects(ctx, place);
        if let Some((keys, _)) = &self.keys {
            keep.push((keycap_rect(&painter, pos, keys, &worked), 8.0));
        }
        keep.extend(worked.iter().copied());
        // And of the words of the controls about the tip (a button's caption, a field's label), less than of the above
        keep.extend(words_near(ctx, pos).into_iter().map(|rect| (rect, 2.0)));
        // Always one of the sides touching the tip, so the name goes with the pointer: what it keeps clear only picks
        // which. The first side that covers nothing kept; with none, the side that covers least, weighted. Off the
        // window it is no side.
        let cost = |at: &Pos2| {
            let named = Rect::from_min_size(*at, room);
            screen.contains_rect(named).then(|| covered(named, &keep))
        };
        let costs: Vec<Option<f32>> = sides.iter().map(cost).collect();
        // The side it had stays while it covers at most a fifth of the name more than the clearest: no flicker as it moves
        self.side = side_kept(&costs, self.side, room.x * room.y * 0.2);
        tag(&painter, sides[self.side], &name, colour, ink(colour), alpha, size);
    }

    /// The button it clicks, lit up a moment with its own words still readable on it; a button that is gone (a menu
    /// that closed) takes its light and its landing ring with it.
    fn paint_lit(&mut self, ctx: &Context, painter: &egui::Painter, accent: Color32, place: Option<(&Leg, &Place)>, now: f64) {
        // A menu on its way out (fading as it closes) is still in the window's tree: the light of its pick goes with it at
        // once, and is not lit again, never left floating where the menu was
        let shut = !craft_ui::runtime::overlay::any_open(ctx, craft_ui::runtime::overlay::OpenFilter::Keys);
        let layered = |button: &Rect| ctx.layer_id_at(button.center()).is_some_and(|layer| layer.order != Order::Background);
        if self.lit.is_some() || self.landed_on.is_some() {
            let host = WindowHost::of(ctx);
            // One that was over a menu goes once what shows there is not (its menu closed, the menus behind it still open)
            // One over a menu also goes a moment after the app clicked it: the click closes its menu, which may still be
            // fading out, still in the window's tree, while the pointer goes on
            let picked = |button: &Rect| self.clicked.is_some_and(|(at, when)| button.expand(2.0).contains(at) && now - when >= 0.05);
            if let Some((button, _, over)) = self.lit
                && (!still_shown(&host, button) || (over && (shut || !layered(&button) || picked(&button))))
            {
                self.lit = None;
                self.unlit = over.then_some(button);
            }
            if self.landed_on.is_some_and(|button| !still_shown(&host, button)) {
                (self.landed, self.landed_on) = (None, None);
            }
        }
        // A button it clicks lights up and stays lit a moment; once the click closed its menu the pointer still stands
        // there, but what shows there now is not lit
        // It lights as soon as the pointer stands on it: an app that holds the pointer there before its click (a menu's
        // pick) shows the pick lit while it waits
        let on = |button: &Rect| self.pos.is_some_and(|at| button.contains(at));
        if let Some((Leg::Click(_) | Leg::Glide(_), Place { button: Some(button), .. })) = place
            && (matches!(place, Some((Leg::Click(_), _))) || on(button))
            && still_shown(&WindowHost::of(ctx), *button)
            && !(shut && layered(button))
            && self.unlit != Some(*button)
        {
            self.lit = Some((*button, now + LIT, !shut && layered(button)));
        }
        if let Some((button, until, _)) = self.lit {
            let left = ((until - now) / LIT_OUT).clamp(0.0, 1.0) as f32;
            if left > 0.0 {
                // The light goes over the control, which still shows through it: a field keeps its value readable, and
                // nothing behind a dialog comes through
                painter.rect_filled(button, 5.0, accent.gamma_multiply(0.22 * left));
                painter.rect_stroke(button.expand(1.0), 5.0, Stroke::new(3.0, accent.gamma_multiply(left)), egui::StrokeKind::Outside);
                painter.rect_stroke(button.expand(1.0), 5.0, Stroke::new(1.0, Color32::WHITE.gamma_multiply(0.9 * left)), egui::StrokeKind::Inside);
            } else {
                self.lit = None;
            }
        }
    }

    /// What the pointer's name and keys keep clear of, each with its weight: the field being typed in (the window's
    /// focus, a field's size) and the control the pointer works or worked last (the value being set) most, then what the
    /// app keeps clear.
    fn worked_rects(&self, ctx: &Context, place: Option<(&Leg, &Place)>) -> Vec<(Rect, f32)> {
        let screen = ctx.content_rect();
        let field = ctx
            .memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
            .map(|response| response.rect)
            .filter(|rect| rect.is_positive() && rect.width() < screen.width() * 0.4);
        let act = self.act.as_ref().or(self.ran.as_ref().map(|(act, _)| act));
        let control = match place {
            Some((_, place)) => place.button,
            None => self.act.is_none().then(|| self.ran.as_ref().and_then(|(ran, _)| ran.places.last()?.button)).flatten(),
        };
        // A field, a row or a button: a big control (a picture, a thumbnail) shows round the name
        let small = |rect: &Rect| rect.is_finite() && rect.height() < 60.0;
        let mut out: Vec<(Rect, f32)> = field.into_iter().chain(control.filter(small)).filter(small).map(|rect| (rect, 8.0)).collect();
        out.extend(act.map_or(&[][..], |act| &act.work.clear[..]).iter().map(|rect| (*rect, 1.0)));
        out
    }

    /// The keys of the command beside the pointer, until their time is up.
    fn paint_keys(&mut self, ctx: &Context, now: f64, pos: Pos2) {
        if self.keys.as_ref().is_some_and(|(_, until)| now > *until) {
            self.keys = None;
        }
        if let Some((keys, _)) = &self.keys {
            let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("craft_agent_pointer")));
            let place = self.act.as_ref().and_then(Act::place_now).map(|(leg, place)| (leg.clone(), place.clone()));
            let worked = self.worked_rects(ctx, place.as_ref().map(|(leg, place)| (leg, place)));
            keycap(&painter, keycap_rect(&painter, pos, keys, &worked), keys, (1.0 - self.near) * (1.0 - self.behind));
        }
        if self.press.is_some_and(|(_, until)| now > until) {
            self.press = None;
        }
        if let Some((Press::Right, _)) = self.press {
            let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("craft_agent_pointer")));
            mouse(&painter, pos, (1.0 - self.near) * (1.0 - self.behind));
        }
    }
}

/// Where the window shows a tooltip now.
fn tooltips(ctx: &Context) -> Vec<Rect> {
    ctx.memory(|memory| {
        memory
            .layer_ids()
            .filter(|layer| layer.order == Order::Tooltip && memory.areas().is_visible(layer))
            .filter_map(|layer| memory.area_rect(layer.id))
            .collect()
    })
}

/// The side whose cost is least, of those on the window (`None` off it), unless the side `had` costs at most `slack`
/// more: then that one.
fn side_kept(costs: &[Option<f32>], had: usize, slack: f32) -> usize {
    let best = costs.iter().enumerate().filter_map(|(side, cost)| cost.map(|cost| (side, cost))).min_by(|a, b| a.1.total_cmp(&b.1));
    let kept = costs.get(had).copied().flatten();
    match best {
        Some((_, cost)) if kept.is_some_and(|kept| kept <= cost + slack) => had,
        Some((side, _)) => side,
        None => 0,
    }
}

/// The named controls about the tip at `at`, small enough to be a caption or a label, not a panel.
fn words_near(ctx: &Context, at: Pos2) -> Vec<Rect> {
    let host = WindowHost::of(ctx);
    let Some(tree) = host.access_tree_view(ViewportId::ROOT) else { return Vec::new() };
    let about = Rect::from_center_size(at, vec2(260.0, 120.0));
    tree.keys()
        .into_iter()
        .filter(|key| tree.name_of(*key).is_some_and(|name| !name.trim().is_empty()))
        .filter_map(|key| tree.bounds_of(key))
        .filter(|rect| rect.is_finite() && rect.is_positive() && rect.height() < 40.0 && rect.width() < 320.0 && rect.intersects(about))
        .collect()
}

/// How much of `rect` the kept rects cover, each by its weight.
fn covered(rect: Rect, keep: &[(Rect, f32)]) -> f32 {
    keep.iter()
        .map(|(kept, weight)| {
            let over = rect.intersect(*kept);
            if over.is_positive() { over.area() * weight } else { 0.0 }
        })
        .sum()
}

/// Where keys go beside the pointer's tip at `at`: above and to the left of it, else above and to the right, left of
/// it, below and to the left, else just above, below or beside the field or control worked. The first that covers
/// nothing of the pointer itself or of `worked` (the field being typed in, the value being set), else the one covering
/// least.
fn keycap_rect(painter: &egui::Painter, at: Pos2, keys: &str, worked: &[(Rect, f32)]) -> Rect {
    let size = painter.layout_no_wrap(keys.to_owned(), FontId::proportional(13.0), Color32::WHITE).size() + vec2(14.0, 8.0);
    let screen = painter.ctx().content_rect();
    let fit = |corner: Pos2| pos2(corner.x.clamp(screen.left() + 2.0, screen.right() - size.x - 2.0), corner.y.clamp(screen.top() + 2.0, screen.bottom() - size.y - 2.0));
    let mut corners = vec![
        pos2(at.x - size.x - 10.0, at.y - size.y - 22.0),
        pos2(at.x + 10.0, at.y - size.y - 22.0),
        pos2(at.x - size.x - 14.0, at.y - size.y / 2.0),
        pos2(at.x - size.x - 10.0, at.y + 26.0),
    ];
    for (around, _) in worked.iter().filter(|(_, weight)| *weight > 1.0) {
        corners.push(pos2(at.x - size.x - 10.0, around.top() - size.y - 4.0));
        corners.push(pos2(at.x - size.x - 10.0, around.bottom() + 4.0));
        corners.push(pos2(around.left() - size.x - 6.0, around.center().y - size.y / 2.0));
        corners.push(pos2(around.right() + 6.0, around.center().y - size.y / 2.0));
    }
    let mut keep = worked.to_vec();
    keep.push((Rect::from_min_size(at - vec2(2.0, 2.0), vec2(18.0, 24.0)), 4.0));
    corners
        .into_iter()
        .map(fit)
        .map(|corner| Rect::from_min_size(corner, size))
        .map(|rect| (rect, covered(rect, &keep)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(Rect::from_min_size(fit(pos2(at.x - size.x - 10.0, at.y - size.y - 22.0)), size), |(rect, _)| rect)
}

/// Keys drawn as a key at `rect` beside the pointer ([`keycap_rect`]).
fn keycap(painter: &egui::Painter, rect: Rect, keys: &str, alpha: f32) {
    let galley = painter.layout_no_wrap(keys.to_owned(), FontId::proportional(13.0), Color32::WHITE);
    painter.rect_filled(rect.translate(vec2(0.0, 3.0)), 5.0, Color32::from_rgb(0x0b, 0x0c, 0x0e).gamma_multiply(alpha));
    painter.rect_filled(rect, 5.0, CHIP.gamma_multiply(alpha));
    painter.rect_stroke(rect, 5.0, Stroke::new(1.2, Color32::from_rgb(0x8a, 0x8d, 0x93).gamma_multiply(alpha)), egui::StrokeKind::Inside);
    painter.galley(rect.min + vec2(7.0, 4.0), galley, Color32::WHITE.gamma_multiply(alpha));
}

/// A mouse with its right button filled, above and to the left of the pointer's tip where keys show: a right click,
/// with no words.
fn mouse(painter: &egui::Painter, at: Pos2, alpha: f32) {
    let size = vec2(18.0, 26.0);
    let screen = painter.ctx().content_rect();
    let corner = pos2((at.x - size.x - 12.0).max(screen.left() + 2.0), (at.y - size.y - 22.0).max(screen.top() + 2.0));
    let body = Rect::from_min_size(corner, size);
    let edge = Stroke::new(1.4, Color32::WHITE.gamma_multiply(alpha));
    painter.rect_filled(body.translate(vec2(0.0, 2.0)), 9.0, Color32::from_rgb(0x0b, 0x0c, 0x0e).gamma_multiply(alpha));
    painter.rect_filled(body, 9.0, CHIP.gamma_multiply(alpha));
    // The right button, filled, above the line across the mouse and right of the line down its middle
    let right = Rect::from_min_max(pos2(body.center().x, body.top()), pos2(body.right(), body.top() + size.y * 0.42));
    painter.rect_filled(right, egui::CornerRadius { ne: 9, ..egui::CornerRadius::ZERO }, Color32::WHITE.gamma_multiply(alpha));
    painter.rect_stroke(body, 9.0, edge, egui::StrokeKind::Inside);
    painter.line_segment([pos2(body.left(), right.bottom()), pos2(body.right(), right.bottom())], edge);
    painter.line_segment([pos2(body.center().x, body.top()), pos2(body.center().x, right.bottom())], edge);
}

/// Text in plain ASCII, as every font the pointer may draw with has it: typographic marks become their plain forms
/// (` · ` a colon, `°` ` deg`, `×` `x`, `…` `...`, curly quotes straight ones), anything else past ASCII a `?`.
fn ascii(text: &str) -> String {
    let text = text.replace(" \u{b7} ", ": ");
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            _ if c.is_ascii() => out.push(c),
            '\u{b0}' => out.push_str(" deg"),
            '\u{d7}' => out.push('x'),
            '\u{2026}' => out.push_str("..."),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201c}' | '\u{201d}' => out.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
            '\u{2192}' => out.push_str("->"),
            '\u{2190}' => out.push_str("<-"),
            '\u{b7}' | '\u{2022}' => out.push('-'),
            '\u{a0}' => out.push(' '),
            _ => out.push('?'),
        }
    }
    out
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
        self.drawn = false;
        let now = ctx.input(|i| i.time);
        self.settle(now);
        // Once a command ran, the pointer goes to what it changed and stays there; a command on many things leaves it
        // on its button while they change
        let changed = self
            .ran
            .as_ref()
            .filter(|(ran, at)| (ran.after || now - at > SETTLE) && !ran.many() && !ran.work.looking)
            .and_then(|(ran, at)| Some((changed_place(&ran.work.changed, &ctx.content_rect())?, *at)));
        if self.act.is_none()
            && let Some((to, at)) = changed
            && let Some(from) = self.left
        {
            self.pos = Some(from.lerp(to, ease(((now - at) / AFTER).min(1.0))));
        }
        // After a quiet spell it parks in the canvas corner, a little smaller, until the next job; stopped, or busy with a
        // command done without its show, it parks at once
        let quiet =
            self.act.is_none() && self.failed.is_none() && self.ran.as_ref().is_some_and(|(ran, at)| now - at > REST && ran.work.rests_at.is_none());
        let aside = self.act.is_none() && (self.stopped || now < self.busy_until);
        let canvas = self.ran.as_ref().and_then(|(ran, _)| ran.work.canvas).or(self.canvas).or_else(|| aside.then(|| ctx.content_rect()));
        if (quiet || aside)
            && let Some(canvas) = canvas
        {
            let corner = canvas.right_bottom() - vec2(76.0, 48.0);
            let (from, began) = *self.park.get_or_insert((self.pos.unwrap_or(corner), now));
            self.pos = Some(from.lerp(corner, smoothstep((now - began) / PARK)));
        } else {
            self.park = None;
        }
        if self.act.is_none()
            && !aside
            && let Some(at) = self.ran.as_ref().and_then(|(ran, _)| ran.work.rests_at)
        {
            self.pos = Some(at);
        }
        let Some(pos) = self.pos else { return };
        if self.hidden {
            // Nothing of what it does while hidden shows once it is drawn again: no ring, light or key left over
            (self.keys, self.press, self.lit, self.landed, self.landed_on, self.already) = (None, None, None, None, None, None);
            self.ripples.clear();
        } else {
            self.paint(&ctx, now, pos);
            self.paint_keys(&ctx, now, pos);
            self.drawn = true;
        }
        let busy = self.act.is_some() || self.run.is_some() || !self.ripples.is_empty() || self.settling || self.keys.is_some() || self.already.is_some() || self.lively(now);
        if busy {
            ctx.request_repaint();
        } else if let Some((_, at)) = &self.ran {
            let quiet = now - at;
            if quiet < REST {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(REST - quiet));
            } else if quiet < REST + PARK + 1.0 {
                ctx.request_repaint();
            }
        }
    }
}

/// A run's ring round the pointer: a slot fills as each of the run lands, a failed one in red; it closes into a
/// full ring and a check once the run ends. Returns when it closed and how strongly it shows, for the check.
fn paint_run(run: &mut Run, painter: &egui::Painter, pos: Pos2, now: f64, dt: f32, accent: Color32, alpha: f32) -> Option<(f64, f32)> {
    run.shown = towards(run.shown, run.target(), if run.closed.is_some() { 22.0 } else { 14.0 }, dt);
    let fade = run.closed.map_or(1.0, |at| 1.0 - ((now - at - 0.75) / 0.25).clamp(0.0, 1.0) as f32) * alpha;
    if fade <= 0.0 {
        return None;
    }
    let centre = pos + vec2(5.0, 8.0);
    painter.circle_stroke(centre, RUN_RING, Stroke::new(1.0, Color32::WHITE.gamma_multiply(0.3 * fade)));
    let top = -std::f32::consts::FRAC_PI_2;
    let turn = std::f32::consts::TAU;
    arc(painter, centre, RUN_RING, top, top + run.shown * turn, Stroke::new(2.5, accent.gamma_multiply(fade)));
    let slot = turn / run.slots() as f32;
    for i in run.failed.iter().filter(|i| **i < run.landed) {
        let from = top + *i as f32 * slot;
        arc(painter, centre, RUN_RING, from + 0.06, from + slot - 0.06, Stroke::new(2.5, FAILURE.gamma_multiply(fade)));
    }
    run.closed.map(|at| (at, fade))
}

/// Where the pointer goes to show what a command changed: the middle of the first changed thing that is on screen
fn changed_place(changed: &[Rect], screen: &Rect) -> Option<Pos2> {
    changed.iter().find(|rect| rect.is_finite() && rect.is_positive() && screen.contains(rect.center())).map(Rect::center)
}

/// A ring's soft rim: clear inside, `colour` towards its edge at `r`.
fn rim(painter: &egui::Painter, centre: Pos2, r: f32, colour: Color32) {
    if r <= 1.0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    let steps = 48;
    for i in 0..=steps {
        let angle = i as f32 / steps as f32 * std::f32::consts::TAU;
        let out = vec2(angle.cos(), angle.sin());
        mesh.colored_vertex(centre + out * r * 0.6, Color32::TRANSPARENT);
        mesh.colored_vertex(centre + out * r, colour);
    }
    for i in 0..steps {
        let at = 2 * i;
        mesh.add_triangle(at, at + 1, at + 2);
        mesh.add_triangle(at + 1, at + 3, at + 2);
    }
    painter.add(mesh);
}

/// An arc round `centre` from angle `from` to `to`, with round ends.
fn arc(painter: &egui::Painter, centre: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) {
    if to - from < 0.01 {
        return;
    }
    let steps = ((to - from) * r / 3.0).ceil().max(2.0) as usize;
    let points: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / steps as f32;
            centre + vec2(angle.cos(), angle.sin()) * r
        })
        .collect();
    for end in [points[0], points[steps]] {
        painter.circle_filled(end, stroke.width / 2.0, stroke.color);
    }
    painter.add(Shape::line(points, stroke));
}

/// The check a run's ring closes into, drawn over the pointer as far as `k` (0 to 1).
fn check(painter: &egui::Painter, at: Pos2, size: f32, k: f32, accent: Color32, alpha: f32) {
    if k <= 0.0 || alpha <= 0.0 {
        return;
    }
    let c = vec2(6.0, 9.0);
    let points = [c + vec2(-5.5, 0.5), c + vec2(-1.5, 4.5), c + vec2(6.0, -4.0)].map(|p| at + p * size);
    let first = points[0].distance(points[1]);
    let all = first + points[1].distance(points[2]);
    let reach = k * all;
    let mut line = vec![points[0]];
    if reach <= first {
        line.push(points[0].lerp(points[1], reach / first));
    } else {
        line.push(points[1]);
        line.push(points[1].lerp(points[2], (reach - first) / (all - first)));
    }
    for (width, colour) in [(4.6, Color32::WHITE), (2.4, accent)] {
        let stroke = Stroke::new(width * size, colour.gamma_multiply(alpha));
        for end in [line[0], line[line.len() - 1]] {
            painter.circle_filled(end, stroke.width / 2.0, stroke.color);
        }
        painter.add(Shape::line(line.clone(), stroke));
    }
}

/// The pointer's own small round badge in the accent with a white check drawn in as far as `k` (0 to 1), centred at
/// `at`: what it rests on is already as asked. A badge, not a bare tick, so it never reads as the control's own tick.
fn already_badge(painter: &egui::Painter, at: Pos2, size: f32, k: f32, accent: Color32, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let r = 7.5 * size;
    painter.circle_filled(at + vec2(0.0, 1.5), r, Color32::from_rgb(0x0b, 0x0c, 0x0e).gamma_multiply(0.35 * alpha));
    painter.circle_filled(at, r, accent.gamma_multiply(alpha));
    painter.circle_stroke(at, r, Stroke::new(1.2, Color32::WHITE.gamma_multiply(alpha)));
    let points = [vec2(-3.6, 0.2), vec2(-1.0, 2.8), vec2(3.8, -2.6)].map(|p| at + p * size);
    let first = points[0].distance(points[1]);
    let all = first + points[1].distance(points[2]);
    let reach = k * all;
    let mut line = vec![points[0]];
    if reach <= first {
        line.push(points[0].lerp(points[1], reach / first));
    } else {
        line.push(points[1]);
        line.push(points[1].lerp(points[2], (reach - first) / (all - first)));
    }
    painter.add(Shape::line(line, Stroke::new(1.8 * size, ink(accent).gamma_multiply(alpha))));
}

/// How far sideways the pointer is as it shakes off the person's refused input.
fn shaking(since: Option<f64>, now: f64) -> f32 {
    let t = since.map_or(f32::INFINITY, |at| (now - at) as f32);
    if (0.0..SHAKE as f32).contains(&t) { (t * 42.0).sin() * SHAKE_WIDTH * (1.0 - t / SHAKE as f32) } else { 0.0 }
}

/// Busy where it rests, doing a command without its show: a short arc turning round it, no words.
fn busy(painter: &egui::Painter, centre: Pos2, r: f32, now: f64, accent: Color32, alpha: f32) {
    if alpha <= 0.02 {
        return;
    }
    let from = (now * 5.2 % std::f64::consts::TAU) as f32;
    painter.circle_stroke(centre, r, Stroke::new(1.0, Color32::WHITE.gamma_multiply(0.25 * alpha)));
    arc(painter, centre, r, from, from + 1.9, Stroke::new(2.4, accent.gamma_multiply(0.9 * alpha)));
}

/// `a` turned `k` (0 to 1) of the way to `b`.
fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    if k <= 0.0 {
        return a;
    }
    let k = k.min(1.0);
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    Color32::from_rgba_unmultiplied(channel(a.r(), b.r()), channel(a.g(), b.g()), channel(a.b(), b.b()), a.a())
}

/// Black or white, whichever reads on `on`.
fn ink(on: Color32) -> Color32 {
    let light = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    if 0.2126 * light(on.r()) + 0.7152 * light(on.g()) + 0.0722 * light(on.b()) > 0.3 { Color32::from_rgb(0x15, 0x16, 0x1a) } else { Color32::WHITE }
}

/// A label at `at`, at `size` (1 is full size); the place for the next one below it.
fn tag(painter: &egui::Painter, at: Pos2, text: &str, fill: Color32, ink: Color32, alpha: f32, size: f32) -> Pos2 {
    let chip = ink == Color32::WHITE && fill == CHIP;
    let font = FontId::proportional(13.0 * size);
    let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), ink);
    let screen = painter.ctx().content_rect();
    let pad = if chip { 16.0 } else { 12.0 };
    let tall = if chip { 22.0 } else { 19.0 };
    let room = vec2(galley.size().x + pad * size, tall * size);
    let at = pos2(at.x.min(screen.right() - room.x - 4.0), at.y.min(screen.bottom() - room.y - 4.0));
    let rect = Rect::from_min_size(at, room);
    let round = if chip { 5.0 } else { 4.0 };
    painter.rect_filled(rect, round * size, fill.gamma_multiply(alpha));
    if chip {
        painter.rect_stroke(rect, 5.0 * size, Stroke::new(1.0, Color32::from_rgb(0x55, 0x57, 0x5d).gamma_multiply(alpha)), egui::StrokeKind::Inside);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, ink.gamma_multiply(alpha));
    rect.left_bottom() + vec2(0.0, 5.0 * size)
}

/// The dark chip under the name, which names the action.
const CHIP: Color32 = Color32::from_rgb(0x17, 0x18, 0x1a);

/// The dark rim outside a pointer's white edge, faded as the edge is.
fn dark_edge(edge: Color32) -> Color32 {
    CHIP.gamma_multiply(f32::from(edge.a()) / 255.0)
}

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
    // A dark rim outside the white edge: the arrow reads on an accent-filled button as on a pale one
    painter.add(egui::Shape::closed_line(points.clone(), Stroke::new(4.0, dark_edge(edge))));
    painter.add(egui::Shape::closed_line(points.clone(), Stroke::new(1.5, edge)));
    painter.add(mesh);
}

/// A job's shape, the first demo's own drawing (its hotspot at 0, 0): a white 5 px edge under a 2.2 px line in the
/// accent, filled where the shape is solid.
fn glyph(painter: &egui::Painter, at: Pos2, scale: Vec2, lines: &[(bool, &[(f32, f32)])], solid: bool, fill: Color32, edge: Color32) {
    let width = (scale.x + scale.y) / 2.0;
    for (line_width, colour) in [(6.5, dark_edge(edge)), (5.0, edge), (2.2, fill)] {
        for (closed, points) in lines {
            let points: Vec<Pos2> = points.iter().map(|(x, y)| at + vec2(*x * scale.x, *y * scale.y)).collect();
            if solid && *closed {
                painter.add(Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
            }
            let stroke = Stroke::new(line_width * width, colour);
            if *closed {
                painter.add(Shape::closed_line(points, stroke));
            } else {
                for end in [points[0], points[points.len() - 1]] {
                    painter.circle_filled(end, stroke.width / 2.0, colour);
                }
                painter.add(Shape::line(points, stroke));
            }
        }
    }
}

const CROSS: &[(bool, &[(f32, f32)])] = &[(false, &[(-11.0, 0.0), (11.0, 0.0)]), (false, &[(0.0, -11.0), (0.0, 11.0)])];

const TYPE: &[(bool, &[(f32, f32)])] = &[
    (
        false,
        &[
            (-5.0, -11.0),
            (-3.83, -10.94),
            (-2.81, -10.75),
            (-1.95, -10.44),
            (-1.25, -10.0),
            (-0.70, -9.44),
            (-0.31, -8.75),
            (-0.08, -7.94),
            (0.0, -7.0),
            (0.0, 7.0),
            (-0.08, 7.94),
            (-0.31, 8.75),
            (-0.70, 9.44),
            (-1.25, 10.0),
            (-1.95, 10.44),
            (-2.81, 10.75),
            (-3.83, 10.94),
            (-5.0, 11.0),
        ],
    ),
    (false, &[(5.0, -11.0), (3.83, -10.94), (2.81, -10.75), (1.95, -10.44), (1.25, -10.0), (0.70, -9.44), (0.31, -8.75), (0.08, -7.94), (0.0, -7.0)]),
    (false, &[(0.0, 7.0), (0.08, 7.94), (0.31, 8.75), (0.70, 9.44), (1.25, 10.0), (1.95, 10.44), (2.81, 10.75), (3.83, 10.94), (5.0, 11.0)]),
];
const HAND: &[(bool, &[(f32, f32)])] = &[
    (false, &[(6.0, -1.0), (6.0, -6.0), (5.62, -7.18), (4.62, -7.90), (3.38, -7.90), (2.38, -7.18), (2.0, -6.0)]),
    (false, &[(2.0, -2.0), (2.0, -8.0), (1.62, -9.18), (0.62, -9.90), (-0.62, -9.90), (-1.62, -9.18), (-2.0, -8.0), (-2.0, -6.0)]),
    (false, &[(-2.0, -1.50), (-2.0, -6.0), (-2.38, -7.18), (-3.38, -7.90), (-4.62, -7.90), (-5.62, -7.18), (-6.0, -6.0), (-6.0, 2.0)]),
    (
        false,
        &[
            (6.0, -4.0),
            (6.38, -5.18),
            (7.38, -5.90),
            (8.62, -5.90),
            (9.62, -5.18),
            (10.0, -4.0),
            (10.0, 2.0),
            (9.90, 3.25),
            (9.61, 4.47),
            (9.13, 5.63),
            (8.47, 6.70),
            (7.66, 7.66),
            (6.70, 8.47),
            (5.63, 9.13),
            (4.47, 9.61),
            (3.25, 9.90),
            (2.0, 10.0),
            (0.0, 10.0),
            (-0.81, 9.97),
            (-1.56, 9.90),
            (-2.25, 9.77),
            (-2.89, 9.60),
            (-3.49, 9.38),
            (-4.04, 9.12),
            (-4.57, 8.82),
            (-5.06, 8.47),
            (-5.54, 8.09),
            (-5.99, 7.66),
            (-9.59, 4.06),
            (-10.09, 2.97),
            (-9.88, 1.79),
            (-9.03, 0.95),
            (-7.85, 0.74),
            (-6.76, 1.24),
            (-5.0, 3.0),
        ],
    ),
];
const DROP: &[(bool, &[(f32, f32)])] = &[(
    true,
    &[
        (0.0, 0.0),
        (1.44, 1.99),
        (2.75, 3.76),
        (3.93, 5.35),
        (4.98, 6.80),
        (5.88, 8.12),
        (6.62, 9.36),
        (7.22, 10.53),
        (7.65, 11.68),
        (7.91, 12.83),
        (8.0, 14.0),
        (7.90, 15.25),
        (7.61, 16.47),
        (7.13, 17.63),
        (6.47, 18.70),
        (5.66, 19.66),
        (4.70, 20.47),
        (3.63, 21.13),
        (2.47, 21.61),
        (1.25, 21.90),
        (0.0, 22.0),
        (-1.25, 21.90),
        (-2.47, 21.61),
        (-3.63, 21.13),
        (-4.70, 20.47),
        (-5.66, 19.66),
        (-6.47, 18.70),
        (-7.13, 17.63),
        (-7.61, 16.47),
        (-7.90, 15.25),
        (-8.0, 14.0),
        (-7.91, 12.83),
        (-7.65, 11.68),
        (-7.22, 10.53),
        (-6.62, 9.36),
        (-5.88, 8.12),
        (-4.98, 6.80),
        (-3.93, 5.36),
        (-2.75, 3.76),
        (-1.44, 1.98),
    ],
)];

#[cfg(test)]
pub(crate) mod tests {
    use craft_ui::testing::trial;

    use super::{ascii, reading_word};

    #[trial]
    fn only_a_reading_word_makes_a_command_a_read() {
        for id in ["text.find", "shape.getBounds", "slides.list", "doc.inspect", "deck.readMeta"] {
            assert!(reading_word(id), "{id} only reads");
        }
        for id in ["view.reading", "insert.information", "shape.fill", "slide.listen"] {
            assert!(!reading_word(id), "{id} changes something");
        }
    }

    #[trial]
    fn captions_come_out_in_plain_ascii() {
        for said in ["Rotate 15\u{b0}", "Table 3 \u{d7} 4", "Type \u{201c}Hello\u{201d}\u{2026}", "Add fill \u{b7} Steel", "Gr\u{fc}n \u{2192} Blau"]
        {
            let plain = ascii(said);
            assert!(plain.is_ascii(), "{plain}");
            // Every word of plain ASCII it had is still there
            for word in said.split(' ').filter(|word| word.is_ascii() && !word.is_empty()) {
                assert!(plain.contains(word), "{plain} lost {word}");
            }
        }
    }
}
