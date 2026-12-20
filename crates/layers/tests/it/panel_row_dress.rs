//! The looks a host sets on a `LayersPanel`'s rows: the room round their pictures, the quiet mask slot and the soft
//! dress.

use craft_layers::testing;
use craft_layers::ui::blend_pair::{BlendArrangement, BlendPair};
use craft_layers::ui::mock::FakeLayers;
use craft_layers::ui::options::LayersSettings;
use craft_layers::ui::panel::{LayersEvent, LayersPanel};
use craft_layers::ui::tree::{LayerInfo, LayerKind, LayerPart, LayerTree as _};
use craft_ui::contract::{Show as _, Tracked};
use craft_ui::list::{RowDress, ThumbAir, ThumbPoints, ThumbSize};
use craft_ui::runtime::env::with_env;
use craft_ui::testing::{Fixture, pointer, trial};
use egui::{Rect, Vec2};
use std::cell::RefCell;
use std::rc::Rc;

/// A layer in an open group.
const INSIDE: &str = "Inside";
/// The group it is in.
const GROUP: &str = "Group";

/// What a host sets on the rows.
#[derive(Clone, Copy, Default)]
struct Look {
    air: u16,
    quiet_slot: bool,
    dress: RowDress,
}

/// A panel of one group and its layer, which has an empty mask slot, in `look`, and the events it reported.
fn panel(look: Look) -> (Fixture, Rc<RefCell<Vec<LayersEvent<u32>>>>) {
    let mut tree = FakeLayers::default();
    let group = tree.add(None, LayerInfo::new(GROUP, LayerKind::Group), true);
    tree.add(Some(group), inside(), false);
    let tree = Tracked::new(tree);
    let mut settings = LayersSettings::default();
    settings.options.thumbnail_size = ThumbSize::Custom(ThumbPoints::new(52));
    let events: Rc<RefCell<Vec<_>>> = Rc::default();
    let sink = Rc::clone(&events);
    let mut fixture = Fixture::new(move |ui| {
        let set = |overrides: &mut craft_ui::runtime::env::Overrides| {
            overrides.values.set(look.dress).set(ThumbAir::new(look.air));
        };
        let out = with_env(ui, set, |ui| {
            let panel = LayersPanel::new(&tree).settings(&settings);
            let panel = if look.quiet_slot { panel.quiet_mask_slot() } else { panel };
            panel.show(ui)
        });
        sink.borrow_mut().extend(out.events);
    });
    fixture.room(Vec2::new(420.0, 400.0)).settle();
    (fixture, events)
}

fn inside() -> LayerInfo {
    let mut info = LayerInfo::new(INSIDE, LayerKind::Pixel);
    info.mask_slot = true;
    info
}

/// The rects of the inner layer's row, its picture and its empty mask slot.
fn inner_row(fixture: &Fixture) -> [Rect; 3] {
    let row = fixture.by_label(INSIDE).expect("the layer's row");
    let thumb = |part| testing::thumb_rect(fixture.ctx(), row.node.into(), &inside(), part).expect("the row's thumbnail");
    [row.rect, thumb(LayerPart::Pixels), thumb(LayerPart::LayerMask)]
}

fn eye(fixture: &Fixture, name: &str) -> Rect {
    fixture.by_label(&format!("Visibility {name}")).expect("the row's eye").rect
}

/// More air makes the picture smaller, not the row.
#[trial]
fn a_row_keeps_its_height_and_gives_its_picture_the_air_asked_for() {
    let [row, picture, _] = inner_row(&panel(Look::default()).0);
    let [airy_row, airy_picture, _] = inner_row(&panel(Look { air: 14, ..Look::default() }).0);
    assert_eq!(airy_row.height(), row.height(), "the row's height is its thumbnail size");
    assert!(airy_picture.height() < picture.height(), "the picture leaves the air: {airy_picture:?} against {picture:?}");
    assert!(airy_row.contains_rect(airy_picture), "{airy_picture:?} in {airy_row:?}");
}

/// The quiet slot is smaller than the picture beside it, so the row's middle stays free, and a click on it still asks
/// for the mask's menu and selects nothing.
#[trial]
fn a_quiet_mask_slot_is_small_and_still_answers_a_click() {
    let (mut fixture, events) = panel(Look { quiet_slot: true, ..Look::default() });
    let [row, picture, slot] = inner_row(&fixture);
    assert!(slot.width() < picture.width(), "the slot is a small mark: {slot:?} beside {picture:?}");
    assert!(!slot.contains(row.center()), "the row's middle is free: {slot:?} in {row:?}");
    events.borrow_mut().clear();
    fixture.click_at(slot.center()).idle(3);
    assert!(!events.borrow().iter().any(|event| matches!(event, LayersEvent::Select(_))), "the slot selects nothing: {:?}", events.borrow());
}

/// A soft row sets its blend mode and its opacity as two lines of text, closer than two controls.
#[trial]
fn a_soft_rows_blend_column_is_two_close_lines() {
    let lines = |dress| {
        let tree = FakeLayers::default();
        let modes = tree.blend_modes(false, "normal");
        let mut fixture = Fixture::new(move |ui| {
            let set = |overrides: &mut craft_ui::runtime::env::Overrides| {
                overrides.values.set(dress);
            };
            let _ = with_env(ui, set, |ui| {
                BlendPair::new(modes.clone(), "normal", 100.0).arrangement(BlendArrangement::StackedText).name(INSIDE).show(ui)
            });
        });
        fixture.room(Vec2::new(120.0, 52.0)).settle();
        let percent = fixture.texts().iter().find(|run| run.text.starts_with("100")).expect("the percent").rect;
        let mode = fixture.by_label(&format!("Blend Mode of {INSIDE}")).expect("the mode").rect;
        percent.center().y - mode.center().y
    };
    let (soft, standard) = (lines(RowDress::Soft), lines(RowDress::Standard));
    assert!(soft < standard, "the soft row's lines stand closer: {soft} against {standard}");
}

/// In the soft dress a row's eye moves in with its level, and answers where it is drawn.
#[trial]
fn a_soft_rows_eye_is_set_in_with_its_row_and_toggles_there() {
    let (standard, _) = panel(Look::default());
    assert_eq!(eye(&standard, INSIDE).left(), eye(&standard, GROUP).left(), "standard rows keep their eyes in one column");

    let (mut fixture, events) = panel(Look { dress: RowDress::Soft, quiet_slot: true, air: 14 });
    let (outer, inner) = (eye(&fixture, GROUP), eye(&fixture, INSIDE));
    assert!(inner.left() > outer.left(), "the inner eye is set in: {inner:?} under {outer:?}");
    events.borrow_mut().clear();
    fixture.frame(vec![pointer::moved(inner.center())]).idle(1);
    fixture.click_at(inner.center()).idle(2);
    assert!(events.borrow().iter().any(|event| matches!(event, LayersEvent::Toggle(_))), "the eye toggles: {:?}", events.borrow());
}
