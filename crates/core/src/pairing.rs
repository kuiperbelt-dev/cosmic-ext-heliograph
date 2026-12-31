//! Pairing as a state machine without I/O, and the verification code.

use sha2::{Digest, Sha256};

/// How far a pair request's timestamp may differ from our clock, in seconds.
pub const MAX_CLOCK_SKEW_SECS: u64 = 1800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairState {
    Unpaired,
    /// We asked; the phone has not answered.
    Requested,
    /// The phone asked; the user has not answered.
    Incoming,
    Paired,
}

impl PairState {
    pub fn as_str(self) -> &'static str {
        match self {
            PairState::Unpaired => "unpaired",
            PairState::Requested => "requested",
            PairState::Incoming => "incoming",
            PairState::Paired => "paired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// A `kdeconnect.pair` packet. `fresh` is whether its timestamp is within the allowed skew
    /// (a false pair packet carries none and counts as fresh).
    Peer {
        pair: bool,
        fresh: bool,
    },
    UserPair,
    UserAccept,
    UserReject,
    UserUnpair,
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    SendPair(bool),
    /// Store the peer's certificate as trusted.
    Trust,
    /// Delete the stored certificate.
    Untrust,
    /// Show the code and ask the user.
    AskUser,
    /// Remember the time of the pair request in play (ours when we ask).
    StartClock,
}

pub fn step(state: PairState, input: Input) -> (PairState, Vec<Effect>) {
    use Effect::*;
    use Input::*;
    use PairState::*;
    match (state, input) {
        (
            Unpaired,
            Peer {
                pair: true,
                fresh: true,
            },
        ) => (Incoming, vec![AskUser]),
        (
            Unpaired,
            Peer {
                pair: true,
                fresh: false,
            },
        ) => (Unpaired, vec![]),
        (Requested, Peer { pair: true, .. }) => (Paired, vec![Trust]),
        (Incoming, Peer { pair: true, .. }) => (Incoming, vec![]),
        (Paired, Peer { pair: true, .. }) => (Paired, vec![SendPair(true)]),
        (Requested | Incoming, Peer { pair: false, .. }) => (Unpaired, vec![]),
        (Paired, Peer { pair: false, .. }) => (Unpaired, vec![Untrust]),
        (Unpaired, Peer { pair: false, .. }) => (Unpaired, vec![]),
        (Unpaired, UserPair) => (Requested, vec![StartClock, SendPair(true)]),
        (Incoming, UserAccept) => (Paired, vec![Trust, SendPair(true)]),
        (Incoming, UserReject) => (Unpaired, vec![SendPair(false)]),
        (Requested, UserReject) => (Unpaired, vec![SendPair(false)]),
        (Paired, UserUnpair) => (Unpaired, vec![SendPair(false), Untrust]),
        (Requested, Timeout) => (Unpaired, vec![SendPair(false)]),
        (Incoming, Timeout) => (Unpaired, vec![SendPair(false)]),
        (s, _) => (s, vec![]),
    }
}

/// The code both screens show: the first 8 hex digits, uppercase, of the SHA-256 of the two
/// public keys (SubjectPublicKeyInfo DER, the larger first, as the Android app and the KDE
/// desktop order them) followed by the pair request's timestamp in decimal seconds.
pub fn verification_code(key_a: &[u8], key_b: &[u8], timestamp_secs: i64) -> String {
    let (first, second) = if key_a >= key_b {
        (key_a, key_b)
    } else {
        (key_b, key_a)
    };
    let mut h = Sha256::new();
    h.update(first);
    h.update(second);
    h.update(timestamp_secs.to_string().as_bytes());
    hex::encode(h.finalize())[..8].to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;
    use PairState::*;

    fn peer(pair: bool) -> Input {
        Input::Peer { pair, fresh: true }
    }

    #[test]
    fn code_matches_sha256_computed_outside_the_program() {
        // printf 'bbbaaa1700000000' | sha256sum | cut -c1-8
        assert_eq!(verification_code(b"aaa", b"bbb", 1_700_000_000), "1C061599");
        assert_eq!(verification_code(b"bbb", b"aaa", 1_700_000_000), "1C061599");
        assert_ne!(verification_code(b"aaa", b"bbb", 1_700_000_001), "1C061599");
    }

    #[test]
    fn the_phone_asks_and_the_user_accepts() {
        let (s, e) = step(Unpaired, peer(true));
        assert_eq!((s, e), (Incoming, vec![AskUser]));
        let (s, e) = step(Incoming, Input::UserAccept);
        assert_eq!((s, e), (Paired, vec![Trust, SendPair(true)]));
    }

    #[test]
    fn we_ask_and_the_phone_accepts() {
        let (s, e) = step(Unpaired, Input::UserPair);
        assert_eq!((s, e), (Requested, vec![StartClock, SendPair(true)]));
        assert_eq!(step(Requested, peer(true)), (Paired, vec![Trust]));
    }

    #[test]
    fn pressing_pair_does_not_accept_a_request_nobody_has_looked_at() {
        assert_eq!(step(Incoming, Input::UserPair), (Incoming, vec![]));
    }

    #[test]
    fn a_stale_request_is_ignored() {
        let (s, e) = step(
            Unpaired,
            Input::Peer {
                pair: true,
                fresh: false,
            },
        );
        assert_eq!((s, e), (Unpaired, vec![]));
    }

    #[test]
    fn rejection_and_cancel_from_the_phone_end_in_unpaired_without_trust() {
        assert_eq!(step(Requested, peer(false)), (Unpaired, vec![]));
        assert_eq!(step(Incoming, peer(false)), (Unpaired, vec![]));
    }

    #[test]
    fn unpairing_either_way_drops_trust() {
        assert_eq!(step(Paired, peer(false)), (Unpaired, vec![Untrust]));
        assert_eq!(
            step(Paired, Input::UserUnpair),
            (Unpaired, vec![SendPair(false), Untrust])
        );
    }

    #[test]
    fn nothing_trusts_without_an_accept() {
        for input in [peer(true), peer(false), Input::UserReject, Input::Timeout] {
            for s in [Unpaired, Requested, Incoming] {
                let (_, e) = step(s, input);
                let allowed = s == Requested && input == peer(true);
                assert_eq!(e.contains(&Trust), allowed, "{s:?} {input:?}");
            }
        }
    }

    #[test]
    fn timeouts_and_user_rejection_withdraw_the_request() {
        assert_eq!(
            step(Requested, Input::Timeout),
            (Unpaired, vec![SendPair(false)])
        );
        assert_eq!(
            step(Incoming, Input::UserReject),
            (Unpaired, vec![SendPair(false)])
        );
        assert_eq!(step(Paired, Input::Timeout), (Paired, vec![]));
    }
}
