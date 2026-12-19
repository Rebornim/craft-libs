//! `PopupLook`: what a popup's surface draws under each look.

use craft_theme::{Contrast, Mode};
use craft_ui::buttons::Button;
use craft_ui::contract::{Bind, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::popover::Popover;
use craft_ui::style::PopupLook;
use craft_ui::testing::{Fixture, trial};
use egui::epaint::RectShape;

/// The surface an open popover draws under `look`: the largest bordered or filled rect under its body.
fn surface(look: PopupLook) -> Vec<RectShape> {
    let mut fixture = Fixture::new(|ui| {
        let opener = Button::new("Brush").show(ui);
        let mut is_open = true;
        Popover::new("Brush options", Bind::bound(&mut is_open)).opened_by(&opener).show(ui, |ui, _| {
            let _ = Text::new("Brush options body").show(ui);
        });
    });
    fixture.root_value(look);
    fixture.theme(Mode::Dark, Contrast::Standard).settle();
    let shapes = fixture.frame_shapes();
    let body = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(run) if run.galley.text() == "Brush options body" => Some(run.visual_bounding_rect()),
            _ => None,
        })
        .expect("the body is painted");
    shapes
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.rect.contains_rect(body) && rect.rect.width() < 2.0 * body.width() => Some(rect),
            _ => None,
        })
        .collect()
}

/// A card rounds the theme's popup further and draws another edge; a tool menu has a fill of its own as well.
#[trial]
fn each_popup_look_draws_a_surface_of_its_own() {
    let radius = |rects: &[RectShape]| rects.iter().map(|rect| rect.corner_radius.nw).max().expect("a surface");
    let fills = |rects: &[RectShape]| rects.iter().map(|rect| rect.fill).filter(|fill| fill.a() == 255).collect::<Vec<_>>();
    let edges = |rects: &[RectShape]| rects.iter().map(|rect| rect.stroke.color).filter(|edge| edge.a() > 0).collect::<Vec<_>>();
    let (theme, card, tool) = (surface(PopupLook::Theme), surface(PopupLook::Card), surface(PopupLook::Tool));
    assert!(radius(&card) > radius(&theme), "{card:?} against {theme:?}");
    assert_eq!(fills(&card), fills(&theme), "a card keeps the theme's fill");
    assert_ne!(edges(&card), edges(&theme), "and has another edge");
    assert_ne!(fills(&tool), fills(&theme), "a tool menu has a fill of its own");
}
