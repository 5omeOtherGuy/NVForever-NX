//! Co-op: the host's "Extra co-op games" choice for the whole party (`nvf_play::extra_games`).
//!
//! The host's own row decides; `replication` sends it to each guest (`Effect::Games`, when it
//! changes and when a guest's stream starts) and stores what a guest hears in
//! [`Coop::host_extra`]. This system carries the two between the session and the game's
//! [`ExtraGames`] resource: the host's value out, a guest's heard value in, and, outside a
//! session, the game's own row again.

use super::Coop;
use bevy::prelude::*;
use nvf_play::extra_games::ExtraGames;

pub(super) fn sync_extra_games(mut coop: ResMut<Coop>, games: Option<ResMut<ExtraGames>>) {
    let Some(mut games) = games else { return };
    let (extra, heard) = target(coop.is_host(), coop.is_guest(), games.own(), coop.host_extra);
    if coop.extra_games != extra && coop.is_host() {
        coop.extra_games = extra;
    }
    if !coop.is_guest() && coop.host_extra.is_some() {
        coop.host_extra = None;
    }
    if games.host() != heard {
        games.set_host(heard);
    }
}

/// What the host sends, and what the game follows: a host sends its own row and follows it; a
/// guest follows what it heard (nothing yet: off, until the host's first word, whatever its
/// own row says); a game
/// in no session follows its own row.
fn target(host: bool, guest: bool, own: bool, heard: Option<bool>) -> (bool, Option<bool>) {
    match (host, guest) {
        (true, _) => (own, None),
        (_, true) => (own, Some(heard.unwrap_or(false))),
        _ => (own, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_sends_its_own_row_and_a_guest_follows_the_host() {
        assert_eq!(target(true, false, true, Some(false)), (true, None), "the host's row counts for itself");
        assert_eq!(target(false, true, true, Some(false)), (true, Some(false)), "a guest follows what it heard");
        assert_eq!(target(false, true, true, None), (true, Some(false)), "before the host's word: off, not the guest's own row");
        assert_eq!(target(false, false, true, Some(true)), (true, None), "no session: the game's own row");
    }
}
