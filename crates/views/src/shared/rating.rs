//! The row of stars that shows how many stars the listener gave a song or an album, where the
//! provider keeps ratings on the account, as Subsonic and Navidrome do. Clicking a star gives the
//! song or the album that many, and clicking the star it already holds takes the rating back.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Pixels, RenderOnce, Window, div, px, svg};
use i18n::t;
use music::{Album, Rating, Track};
use state::Sonora;
use ui::{ActiveTheme as _, Perch, Theme, Tipped as _};

/// How many stars a rating may have.
const STARS: u8 = 5;
/// The side of a star, as a share of a control's height.
const STAR: f32 = 0.58;
/// The clickable square around a star, as a share of a control's height.
const HIT: f32 = 0.9;
/// The opacity of a star the listener has not filled.
const EMPTY: f32 = 0.3;
/// The opacity of the row while its rating is on its way to the provider.
const BUSY: f32 = 0.5;

/// How wide the row of stars stands: one hit area a star.
pub(crate) fn width(cx: &App) -> Pixels {
    px(hit(cx.theme()) * STARS as f32)
}

/// How large the clickable square around one star is, which follows the height of a control.
fn hit(theme: &Theme) -> f32 {
    (theme.metrics.control / px(1.) * HIT).round()
}

/// What a row of stars rates: a song or an album.
#[derive(Clone)]
enum Rated {
    Track(Track),
    Album(Album),
}

/// The five stars of one song or album, filled up to how many the listener gave it. It is placed
/// only where `Ratings::can_rate` or `Ratings::can_rate_album` says the provider keeps ratings, so
/// a service without them never shows a star control.
#[derive(IntoElement)]
pub(crate) struct Stars {
    id: &'static str,
    rated: Rated,
}

impl Stars {
    /// The stars of `track`, named `id` so the row stays the same element as the song changes.
    pub(crate) fn track(id: &'static str, track: &Track) -> Self {
        Self {
            id,
            rated: Rated::Track(track.clone()),
        }
    }

    /// The stars of `album`, named `id` so the row stays the same element as the album changes.
    pub(crate) fn album(id: &'static str, album: &Album) -> Self {
        Self {
            id,
            rated: Rated::Album(album.clone()),
        }
    }
}

impl RenderOnce for Stars {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let ratings = Sonora::global(cx).ratings.clone();
        let root = self.id;
        let rated = self.rated;
        let (pending, current) = {
            let ratings = ratings.read(cx);
            match &rated {
                Rated::Track(track) => (
                    track.id.as_ref().is_some_and(|id| ratings.pending(id)),
                    ratings.rating(track),
                ),
                Rated::Album(album) => (
                    ratings.pending_album(&album.id),
                    ratings.rating_album(album),
                ),
            }
        };
        let side = px((hit(&theme) * STAR).round());
        div()
            .flex()
            .flex_none()
            .items_center()
            .when(pending, |row| row.opacity(BUSY))
            .children((1..=STARS).map(|stars| {
                let held = current.is_some_and(|rating| rating.stars() == stars);
                let filled = current.is_some_and(|rating| stars <= rating.stars());
                let label = match held {
                    true => t!("rating-clear-stars", stars = stars),
                    false => t!("rating-stars", stars = stars),
                };
                let color = match filled {
                    true => theme.primary,
                    false => theme.muted_foreground.opacity(EMPTY),
                };
                let ratings = ratings.clone();
                let rated = rated.clone();
                div()
                    .id((root, usize::from(stars)))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(hit(&theme)))
                    .rounded_full()
                    .tip_label(label, Perch::Above)
                    .when(!pending, |star| {
                        star.cursor_pointer()
                            .hover(|style| style.bg(theme.control_hover))
                            .on_click(move |_, _, cx| {
                                let next = match held {
                                    true => None,
                                    false => Rating::new(stars),
                                };
                                ratings.update(cx, |ratings, cx| match &rated {
                                    Rated::Track(track) => ratings.rate(track, next, cx),
                                    Rated::Album(album) => ratings.rate_album(album, next, cx),
                                });
                            })
                    })
                    .child(
                        svg()
                            .path(icons::path("icons/star.svg"))
                            .size(side)
                            .flex_none()
                            .text_color(color),
                    )
            }))
    }
}
