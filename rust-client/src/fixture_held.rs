//! Observe one synthetic held-item placement without writing to world or inventory.
//!
//! Java's ACK confirms receipt of a sequence, not success. Block Update has no
//! actor or sequence. Even both together cannot attribute placement on a shared
//! world. Only a controlled single-writer peer with no pre-queued writes to the
//! target lets this observer label the fixture result Accepted.

use crate::{
    block_registry::is_air,
    block_updates::BlockMutation,
    client_inventory::HOTBAR_SLOTS,
    interactions::MAX_SEQUENCE,
    inventory_wire::{ItemStack, MAX_STACK_COUNT},
    terrain_view::network_preview_voxel,
};

pub const CONFIRMATION_WINDOW_MS: u64 = 2_000;
const MAX_OBSERVED_BLOCK_UPDATES: usize = 4096;
const EXACT_WORLD_XZ: i32 = 1 << 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldSnapshot {
    pub slot: u8,
    pub item: ItemStack,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlacementIntent {
    pub sequence: u32,
    pub source: HeldSnapshot,
    pub target: [i32; 3],
    /// A raw air state read from a loaded, authoritative cell before sending.
    pub prior_state: u32,
    /// The controlled fixture's expected raw state. The observer does not
    /// invent a registry mapping from the source item's ID to a block state.
    pub expected_state: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObservationStamp {
    /// Strictly increasing across proposals, ACKs and complete update batches.
    pub ordinal: u64,
    /// Monotonic local time, not wall time, in milliseconds.
    pub monotonic_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementStatus {
    Proposed,
    Accepted,
    NotConfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementObserverError {
    Pending,
    InvalidSequence,
    InvalidHeldSnapshot,
    InvalidTarget,
    InvalidPriorState,
    InvalidExpectedState,
    StaleObservation,
    ClockOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlacementObservation {
    pub intent: PlacementIntent,
    pub status: PlacementStatus,
    pub ack_seen: bool,
    pub expected_update_seen: bool,
}

struct Attempt {
    observation: PlacementObservation,
    deadline: u64,
}

#[derive(Default)]
pub struct PlacementObserver {
    single_writer_fixture: bool,
    attempt: Option<Attempt>,
    last_sequence: u32,
    last_ordinal: Option<u64>,
    clock_ms: u64,
}

impl PlacementObserver {
    /// Unattributed observer. Even both packet signals are not success.
    pub fn new() -> Self {
        Self::default()
    }

    /// Only for an exclusive synthetic fixture with coordinated writes and a
    /// fresh receive trace. Do not use on a public or multi-writer endpoint.
    pub fn controlled_fixture() -> Self {
        Self {
            single_writer_fixture: true,
            ..Self::default()
        }
    }

    pub fn status(&self) -> Option<PlacementStatus> {
        self.observation().map(|observation| observation.status)
    }

    pub fn observation(&self) -> Option<PlacementObservation> {
        self.attempt.as_ref().map(|attempt| attempt.observation)
    }

    /// Start immediately before submitting a successfully encoded click.
    /// Call invalidate if delivery is uncertain or the target stops being
    /// authoritative, for example on reset, unload, or disconnect.
    pub fn propose(
        &mut self,
        intent: PlacementIntent,
        stamp: ObservationStamp,
    ) -> Result<(), PlacementObserverError> {
        self.validate_proposal(intent)?;
        let deadline = stamp
            .monotonic_ms
            .checked_add(CONFIRMATION_WINDOW_MS)
            .ok_or(PlacementObserverError::ClockOverflow)?;
        if !self.advance(stamp) {
            return Err(PlacementObserverError::StaleObservation);
        }
        if self.status() == Some(PlacementStatus::Proposed) {
            return Err(PlacementObserverError::Pending);
        }
        self.last_sequence = intent.sequence;
        self.attempt = Some(Attempt {
            deadline,
            observation: PlacementObservation {
                intent,
                status: PlacementStatus::Proposed,
                ack_seen: false,
                expected_update_seen: false,
            },
        });
        Ok(())
    }

    pub fn observe_ack(&mut self, sequence: u32, stamp: ObservationStamp) {
        if !self.advance(stamp) {
            return;
        }
        if let Some(observation) = self.pending() {
            if sequence == observation.intent.sequence {
                observation.ack_seen = true;
            }
        }
        self.resolve();
    }

    /// Observe only after the complete decoded batch has been authoritatively
    /// applied. Last write to the target in that atomic batch wins. A different
    /// target state leaves this attempt unconfirmed instead of chasing a later
    /// coincidentally matching block.
    pub fn observe_updates(&mut self, updates: &[BlockMutation], stamp: ObservationStamp) {
        if !self.advance(stamp) {
            return;
        }
        if updates.len() > MAX_OBSERVED_BLOCK_UPDATES {
            self.invalidate();
            return;
        }
        if let Some(observation) = self.pending() {
            if let Some(last) = updates
                .iter()
                .rev()
                .find(|entry| [entry.x, entry.y, entry.z] == observation.intent.target)
            {
                if last.state_id == observation.intent.expected_state {
                    observation.expected_update_seen = true;
                } else {
                    observation.status = PlacementStatus::NotConfirmed;
                }
            }
        }
        self.resolve();
    }

    pub fn expire(&mut self, monotonic_ms: u64) {
        if monotonic_ms < self.clock_ms {
            return;
        }
        self.clock_ms = monotonic_ms;
        if self
            .attempt
            .as_ref()
            .is_some_and(|attempt| monotonic_ms >= attempt.deadline)
        {
            self.invalidate();
        }
    }

    pub fn invalidate(&mut self) {
        if let Some(observation) = self.pending() {
            observation.status = PlacementStatus::NotConfirmed;
        }
    }

    fn advance(&mut self, stamp: ObservationStamp) -> bool {
        if stamp.monotonic_ms < self.clock_ms
            || self
                .last_ordinal
                .is_some_and(|ordinal| stamp.ordinal <= ordinal)
        {
            return false;
        }
        self.last_ordinal = Some(stamp.ordinal);
        self.expire(stamp.monotonic_ms);
        true
    }

    fn pending(&mut self) -> Option<&mut PlacementObservation> {
        self.attempt
            .as_mut()
            .map(|attempt| &mut attempt.observation)
            .filter(|observation| observation.status == PlacementStatus::Proposed)
    }

    fn resolve(&mut self) {
        let single_writer_fixture = self.single_writer_fixture;
        if let Some(observation) = self.pending() {
            if observation.ack_seen && observation.expected_update_seen {
                observation.status = if single_writer_fixture {
                    PlacementStatus::Accepted
                } else {
                    PlacementStatus::NotConfirmed
                };
            }
        }
    }

    fn validate_proposal(&self, intent: PlacementIntent) -> Result<(), PlacementObserverError> {
        if intent.sequence <= self.last_sequence || intent.sequence > MAX_SEQUENCE {
            return Err(PlacementObserverError::InvalidSequence);
        }
        let HeldSnapshot { slot, item } = intent.source;
        if usize::from(slot) >= HOTBAR_SLOTS
            || !(1..=i32::MAX as u32).contains(&item.item_id)
            || !(1..=MAX_STACK_COUNT).contains(&item.count)
        {
            return Err(PlacementObserverError::InvalidHeldSnapshot);
        }
        let [x, y, z] = intent.target;
        if !(-EXACT_WORLD_XZ..EXACT_WORLD_XZ).contains(&x)
            || !(-EXACT_WORLD_XZ..EXACT_WORLD_XZ).contains(&z)
            || !(-2048..2048).contains(&y)
        {
            return Err(PlacementObserverError::InvalidTarget);
        }
        if !is_air(intent.prior_state) {
            return Err(PlacementObserverError::InvalidPriorState);
        }
        if is_air(intent.expected_state) || network_preview_voxel(intent.expected_state).is_none() {
            return Err(PlacementObserverError::InvalidExpectedState);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTENT: PlacementIntent = PlacementIntent {
        sequence: 4,
        source: HeldSnapshot {
            slot: 0,
            item: ItemStack {
                item_id: 1,
                count: 2,
            },
        },
        target: [8, 2, 7],
        prior_state: 0,
        expected_state: 1,
    };
    const EXACT: BlockMutation = BlockMutation {
        x: 8,
        y: 2,
        z: 7,
        state_id: 1,
    };
    const OTHER_CELL: BlockMutation = BlockMutation { x: 9, ..EXACT };
    const WRONG_STATE: BlockMutation = BlockMutation {
        state_id: 10,
        ..EXACT
    };

    fn stamp(ordinal: u64, monotonic_ms: u64) -> ObservationStamp {
        ObservationStamp {
            ordinal,
            monotonic_ms,
        }
    }

    #[test]
    fn controlled_fixture_requires_both_signals_in_either_order() {
        for ack_first in [true, false] {
            let mut tracker = PlacementObserver::controlled_fixture();
            tracker.propose(INTENT, stamp(1, 10)).unwrap();
            if ack_first {
                tracker.observe_ack(4, stamp(2, 10));
            } else {
                tracker.observe_updates(&[EXACT], stamp(2, 10));
            }
            assert_eq!(tracker.status(), Some(PlacementStatus::Proposed));
            if ack_first {
                tracker.observe_updates(&[OTHER_CELL, EXACT], stamp(3, 11));
            } else {
                tracker.observe_ack(4, stamp(3, 11));
            }
            assert_eq!(
                tracker.observation(),
                Some(PlacementObservation {
                    intent: INTENT,
                    status: PlacementStatus::Accepted,
                    ack_seen: true,
                    expected_update_seen: true,
                })
            );
        }
    }

    #[test]
    fn even_both_packets_do_not_attribute_a_generic_world_change() {
        let mut tracker = PlacementObserver::new();
        tracker.propose(INTENT, stamp(1, 10)).unwrap();
        tracker.observe_updates(&[EXACT], stamp(2, 12));
        tracker.observe_ack(4, stamp(3, 14));
        assert_eq!(tracker.status(), Some(PlacementStatus::NotConfirmed));
        let observation = tracker.observation().unwrap();
        assert!(observation.ack_seen && observation.expected_update_seen);
    }

    #[test]
    fn stale_unrelated_and_late_evidence_cannot_confirm() {
        let mut tracker = PlacementObserver::controlled_fixture();
        tracker.observe_updates(&[EXACT], stamp(1, 10));
        tracker.propose(INTENT, stamp(2, 11)).unwrap();
        tracker.observe_updates(&[EXACT], stamp(1, 12)); // stale ordinal
        tracker.observe_updates(&[EXACT], stamp(3, 10)); // clock regression
        tracker.observe_updates(&[OTHER_CELL], stamp(4, 12));
        tracker.observe_ack(3, stamp(5, 13));
        tracker.observe_ack(5, stamp(6, 13));
        assert!(!tracker.observation().unwrap().ack_seen);
        tracker.observe_ack(4, stamp(7, 14));
        assert_eq!(tracker.status(), Some(PlacementStatus::Proposed));
        tracker.observe_updates(&[EXACT], stamp(8, 11 + CONFIRMATION_WINDOW_MS));
        assert_eq!(tracker.status(), Some(PlacementStatus::NotConfirmed));
        assert!(!tracker.observation().unwrap().expected_update_seen);
    }

    #[test]
    fn atomic_last_cell_value_wins_and_reset_never_changes_held_snapshot() {
        let mut tracker = PlacementObserver::controlled_fixture();
        tracker.propose(INTENT, stamp(1, 10)).unwrap();
        tracker.observe_ack(4, stamp(2, 11));
        tracker.observe_updates(&[EXACT, WRONG_STATE], stamp(3, 12));
        tracker.observe_updates(&[EXACT], stamp(4, 13));
        assert_eq!(tracker.status(), Some(PlacementStatus::NotConfirmed));
        let next = PlacementIntent {
            sequence: 6,
            ..INTENT
        };
        tracker.propose(next, stamp(5, 14)).unwrap();
        tracker.observe_ack(4, stamp(6, 15));
        tracker.invalidate();
        tracker.observe_ack(6, stamp(7, 16));
        assert_eq!(
            tracker.observation(),
            Some(PlacementObservation {
                intent: next,
                status: PlacementStatus::NotConfirmed,
                ack_seen: false,
                expected_update_seen: false,
            })
        );
    }

    #[test]
    fn refuses_unbounded_invalid_or_unverified_intents_and_overlaps() {
        let mut tracker = PlacementObserver::controlled_fixture();
        for (intent, error) in [
            (
                PlacementIntent {
                    sequence: 0,
                    ..INTENT
                },
                PlacementObserverError::InvalidSequence,
            ),
            (
                PlacementIntent {
                    target: [0, 2048, 0],
                    ..INTENT
                },
                PlacementObserverError::InvalidTarget,
            ),
            (
                PlacementIntent {
                    prior_state: 1,
                    ..INTENT
                },
                PlacementObserverError::InvalidPriorState,
            ),
            (
                PlacementIntent {
                    expected_state: 0,
                    ..INTENT
                },
                PlacementObserverError::InvalidExpectedState,
            ),
            (
                PlacementIntent {
                    expected_state: 7, // Polished andesite remains unsupported.
                    ..INTENT
                },
                PlacementObserverError::InvalidExpectedState,
            ),
            (
                PlacementIntent {
                    expected_state: 0x8007,
                    ..INTENT
                },
                PlacementObserverError::InvalidExpectedState,
            ),
            (
                PlacementIntent {
                    source: HeldSnapshot {
                        slot: 9,
                        ..INTENT.source
                    },
                    ..INTENT
                },
                PlacementObserverError::InvalidHeldSnapshot,
            ),
        ] {
            assert_eq!(tracker.propose(intent, stamp(1, 2)), Err(error));
        }
        assert_eq!(
            tracker.propose(INTENT, stamp(1, u64::MAX)),
            Err(PlacementObserverError::ClockOverflow)
        );
        tracker.propose(INTENT, stamp(1, 2)).unwrap();
        let next = PlacementIntent {
            sequence: 5,
            ..INTENT
        };
        assert_eq!(
            tracker.propose(next, stamp(2, 3)),
            Err(PlacementObserverError::Pending)
        );
        tracker.expire(2 + CONFIRMATION_WINDOW_MS);
        assert_eq!(tracker.status(), Some(PlacementStatus::NotConfirmed));
        assert_eq!(
            tracker.propose(INTENT, stamp(3, 3000)),
            Err(PlacementObserverError::InvalidSequence)
        );
        tracker.propose(next, stamp(3, 3000)).unwrap();
        tracker.observe_updates(&vec![EXACT; MAX_OBSERVED_BLOCK_UPDATES + 1], stamp(4, 3001));
        assert_eq!(tracker.status(), Some(PlacementStatus::NotConfirmed));
    }
}
