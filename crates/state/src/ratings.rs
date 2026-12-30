//! The stars the listener gave their songs and albums, where the provider keeps ratings on the
//! account, as Subsonic and Navidrome do. A rating changes at once on screen and then with the
//! provider, which puts the old stars back when it refuses.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::features::Ratings as RatingApi;
use music::{Album, ItemId, MediaKind, Rating, Track, TrackId};

use crate::{Io, Outcome, Session, SessionEvent, Toasts, join};

/// What a rating belongs to: a song or an album, by the provider's own id of it. A server may use
/// one id for a song and for an album, so the kind is part of the key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    kind: MediaKind,
    id: String,
}

impl Key {
    /// The key of a provider's song, or `None` for a file or a station, which no provider rates.
    fn track(id: &TrackId) -> Option<Self> {
        let id = id.provider().filter(|id| !id.is_empty())?;
        Some(Self {
            kind: MediaKind::Track,
            id: id.to_owned(),
        })
    }

    /// The key of a provider's album, or `None` for an album of the music folder, which keeps no
    /// ratings.
    fn album(id: &ItemId) -> Option<Self> {
        match id.is_local() || id.is_empty() {
            true => None,
            false => Some(Self {
                kind: MediaKind::Album,
                id: id.as_str().to_owned(),
            }),
        }
    }
}

pub struct Ratings {
    session: Entity<Session>,
    io: Io,
    /// The stars the listener gave a song or an album since signing in, by its key, with `None`
    /// for a rating taken back. A thing the map leaves out reads the stars it was listed with.
    overrides: HashMap<Key, Option<Rating>>,
    /// The songs and albums whose rating is on its way to the provider. They take no other rating
    /// until it lands, so two writes never race each other to the provider.
    pending: HashSet<Key>,
    /// Ratings on their way to the provider.
    writes: Vec<Task<()>>,
}

impl Ratings {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            // a rating still on its way belongs to the account that left
            SessionEvent::SignedOut | SessionEvent::SignedIn => {
                this.overrides.clear();
                this.pending.clear();
                this.writes.clear();
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();
        Self {
            session,
            io,
            overrides: HashMap::new(),
            pending: HashSet::new(),
            writes: Vec::new(),
        }
    }

    /// Whether the listener can rate `track`: a song of a provider that keeps ratings.
    pub fn can_rate(&self, track: &TrackId, cx: &App) -> bool {
        Key::track(track).is_some() && self.rating_api(Shelf::of_track(track), cx).is_some()
    }

    /// Whether the listener can rate `album`: an album of a provider that keeps ratings.
    pub fn can_rate_album(&self, album: &ItemId, cx: &App) -> bool {
        Key::album(album).is_some() && self.rating_api(Shelf::of(album), cx).is_some()
    }

    /// The provider of the ratings on `shelf`, where it keeps them.
    fn rating_api(&self, shelf: Shelf, cx: &App) -> Option<Arc<dyn RatingApi>> {
        self.session
            .read(cx)
            .features_of(shelf)
            .get::<dyn RatingApi>()
    }

    /// How many stars `track` holds: the rating the listener just gave it on screen, or the one
    /// the provider listed it with.
    pub fn rating(&self, track: &Track) -> Option<Rating> {
        self.stars(track.id.as_ref().and_then(Key::track), track.meta.rating)
    }

    /// How many stars `album` holds: the rating the listener just gave it on screen, or the one
    /// the provider listed it with.
    pub fn rating_album(&self, album: &Album) -> Option<Rating> {
        self.stars(Key::album(&album.id), album.rating)
    }

    /// The stars `key` holds: the rating the listener gave it since signing in, which is `None`
    /// where they took it back, or `listed`, the stars the provider listed it with, where they
    /// never touched it.
    fn stars(&self, key: Option<Key>, listed: Option<Rating>) -> Option<Rating> {
        match key.and_then(|key| self.overrides.get(&key)) {
            Some(stars) => *stars,
            None => listed,
        }
    }

    /// Whether a rating of `track` is on its way to the provider.
    pub fn pending(&self, track: &TrackId) -> bool {
        Key::track(track).is_some_and(|key| self.pending.contains(&key))
    }

    /// Whether a rating of `album` is on its way to the provider.
    pub fn pending_album(&self, album: &ItemId) -> bool {
        Key::album(album).is_some_and(|key| self.pending.contains(&key))
    }

    /// Gives `track` `rating` stars, or takes its rating back when it is `None`. The stars change
    /// at once and go back to what they were when the provider refuses. A rating asked for while
    /// the last one for the same track is on its way is ignored.
    pub fn rate(&mut self, track: &Track, rating: Option<Rating>, cx: &mut Context<Self>) {
        let Some(track_id) = track.id.as_ref() else {
            return;
        };
        let Some(key) = Key::track(track_id) else {
            return;
        };
        let Some(client) = self.rating_api(Shelf::of_track(track_id), cx) else {
            return;
        };
        self.send(key, client, rating, cx);
    }

    /// Gives `album` `rating` stars, or takes its rating back when it is `None`, as `rate` does
    /// for a song.
    pub fn rate_album(&mut self, album: &Album, rating: Option<Rating>, cx: &mut Context<Self>) {
        let Some(key) = Key::album(&album.id) else {
            return;
        };
        let Some(client) = self.rating_api(Shelf::of(&album.id), cx) else {
            return;
        };
        self.send(key, client, rating, cx);
    }

    /// Writes `rating` for `key` through `client`, showing it at once. A rating asked for while
    /// the last one for the same song or album is on its way is ignored.
    fn send(
        &mut self,
        key: Key,
        client: Arc<dyn RatingApi>,
        rating: Option<Rating>,
        cx: &mut Context<Self>,
    ) {
        if !self.pending.insert(key.clone()) {
            return;
        }
        let previous = self.overrides.insert(key.clone(), rating);
        cx.notify();
        let asked = key.clone();
        let write = self
            .io
            .spawn(async move { client.set_rating(asked.kind, &asked.id, rating).await });
        self.writes.retain(|task| !task.is_ready());
        self.writes.push(cx.spawn(async move |this, cx| {
            let done = join(write).await;
            this.update(cx, |this, cx| {
                this.pending.remove(&key);
                match crate::settled(done, cx) {
                    Ok(()) => cx.notify(),
                    Err(reason) => {
                        log::warn!("ratings: cannot rate {:?} {}: {reason}", key.kind, key.id);
                        match previous {
                            Some(stars) => {
                                this.overrides.insert(key, stars);
                            }
                            None => {
                                this.overrides.remove(&key);
                            }
                        }
                        Toasts::show(Outcome::Failed, "toast-rating-failed", cx);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }
}
