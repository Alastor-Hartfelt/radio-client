//! Timing policy for the explicitly scoped desktop Direct mining fixture.
use crate::{
    interactions::DigAction, offline_session::FixtureMiningHand, terrain_view::PreviewMaterial,
    voxel_target::Hit,
};

// Exact dry/grounded 26.2 continuation-tick thresholds for the fixture.
pub(crate) const MAX_MINING_FRAME_GAP_MS: f64 = 200.0;
type MiningHand = (FixtureMiningHand, usize); // tool class and selected slot
pub(crate) type MiningTarget = (Hit, u32, MiningHand);

fn mining_ticks(material: u32, hand: FixtureMiningHand) -> Option<u8> {
    let dirt = PreviewMaterial::Soil as u32;
    let stone = PreviewMaterial::Stone as u32;
    match (material, hand) {
        (m, FixtureMiningHand::Empty) if m == dirt => Some(15),
        (m, FixtureMiningHand::WoodenPickaxe) if m == stone => Some(23),
        (m, FixtureMiningHand::StonePickaxe) if m == stone => Some(12),
        _ => None,
    }
}

pub(crate) fn mining_supported(material: u32, hand: FixtureMiningHand) -> bool {
    mining_ticks(material, hand).is_some()
        || (material == PreviewMaterial::Stone as u32 && hand == FixtureMiningHand::Empty)
}

pub(crate) struct MiningHold {
    contact: u64,
    pub(crate) hit: Hit,
    material: u32,
    hand: MiningHand,
    elapsed_ms: f64,
    continuation_observed: bool,
    cancel: bool,
}

impl MiningHold {
    pub(crate) fn new(contact: u64, hit: Hit, material: u32, hand: MiningHand) -> Self {
        Self {
            contact,
            hit,
            material,
            hand,
            elapsed_ms: 0.0,
            continuation_observed: false,
            cancel: false,
        }
    }

    pub(crate) fn advance(
        &mut self,
        contact: Option<u64>,
        target: Option<MiningTarget>,
        gap: f64,
        ready: bool,
    ) {
        let valid_target = target.is_some_and(|(hit, material, hand)| {
            hit.block == self.hit.block
                && hit.face == self.hit.face
                && material == self.material
                && hand == self.hand
        });
        self.cancel |= contact != Some(self.contact)
            || !valid_target
            || !(0.0..=MAX_MINING_FRAME_GAP_MS).contains(&gap);
        // A newly observed ACK cannot make the interval *before* this
        // frame count toward the confirmed hold time.
        if !self.cancel && ready && self.continuation_observed {
            if let Some(deadline) = self.deadline_ms() {
                self.elapsed_ms = (self.elapsed_ms + gap).min(deadline);
            }
        }
        self.continuation_observed = ready;
    }

    fn deadline_ms(&self) -> Option<f64> {
        mining_ticks(self.material, self.hand.0)
            .map(|ticks| f64::from(ticks) * crate::fixture_vertical::TICK_MS)
    }

    pub(crate) fn next(&self) -> Option<DigAction> {
        if self.cancel {
            Some(DigAction::Abort)
        } else if self
            .deadline_ms()
            .is_some_and(|deadline| self.elapsed_ms >= deadline)
        {
            Some(DigAction::Finish)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod mining_input_tests {
    use super::*;
    use crate::voxel_target::Face;

    #[test]
    fn thresholds_match_stock_26_2_float_accumulation_for_supported_pairs() {
        // Mojang divides speed by hardness and by 30 when the tool is
        // correct for drops. Do not round the total number of ticks.
        let accumulated_ticks = |speed: f32, hardness: f32, divisor: f32| {
            let step = speed / hardness / divisor;
            let mut progress = 0.0f32;
            (1..=200).find(|_| {
                progress += step;
                progress >= 1.0
            })
        };
        assert_eq!(
            mining_ticks(PreviewMaterial::Soil as u32, FixtureMiningHand::Empty).map(u16::from),
            accumulated_ticks(1.0, 0.5, 30.0)
        );
        assert_eq!(
            mining_ticks(
                PreviewMaterial::Stone as u32,
                FixtureMiningHand::WoodenPickaxe
            )
            .map(u16::from),
            accumulated_ticks(2.0, 1.5, 30.0)
        );
        assert_eq!(
            mining_ticks(
                PreviewMaterial::Stone as u32,
                FixtureMiningHand::StonePickaxe
            )
            .map(u16::from),
            accumulated_ticks(4.0, 1.5, 30.0)
        );
        assert_eq!(accumulated_ticks(1.0, 1.5, 100.0), Some(151));
        assert_eq!(
            mining_ticks(PreviewMaterial::Stone as u32, FixtureMiningHand::Empty),
            None,
            "the preview still doesn't complete stone by hand"
        );
    }

    #[test]
    fn synthetic_dirt_needs_fifteen_ticks_with_same_live_contact() {
        let hit = Hit {
            block: [2, 5, -3],
            face: Face::North,
            cursor: [0.5; 3],
            distance: 2.0,
        };
        let material = PreviewMaterial::Soil as u32;
        let mut hold = MiningHold::new(1, hit, material, (FixtureMiningHand::Empty, 0));
        let target = Some((hit, material, hold.hand));
        for _ in 0..20 {
            hold.advance(Some(1), target, 50.0, false);
            assert_eq!(hold.next(), None);
        }
        hold.advance(Some(1), target, 50.0, true); // first observed ACK, no accrual
        for _ in 0..14 {
            hold.advance(Some(1), target, 50.0, true);
            assert_eq!(hold.next(), None);
        }
        hold.advance(Some(1), target, 50.0, true);
        assert_eq!(hold.next(), Some(DigAction::Finish));
        hold.advance(None, target, 0.0, true);
        assert_eq!(hold.next(), Some(DigAction::Abort));
    }

    #[test]
    fn stone_pickaxes_reach_distinct_verified_ticks_and_clamp() {
        let hit = Hit {
            block: [2, 5, -3],
            face: Face::North,
            cursor: [0.5; 3],
            distance: 2.0,
        };
        for (kind, ticks) in [
            (FixtureMiningHand::WoodenPickaxe, 23),
            (FixtureMiningHand::StonePickaxe, 12),
        ] {
            let material = PreviewMaterial::Stone as u32;
            let hand = (kind, 0);
            let target = Some((hit, material, hand));
            let mut hold = MiningHold::new(1, hit, material, hand);
            hold.advance(Some(1), target, 50.0, true);
            for _ in 1..ticks {
                hold.advance(Some(1), target, 50.0, true);
                assert_eq!(hold.next(), None);
            }
            hold.advance(Some(1), target, 125.0, true);
            assert_eq!(hold.elapsed_ms, f64::from(ticks) * 50.0);
            assert_eq!(hold.next(), Some(DigAction::Finish));
            // Even the same kind of tool in a new slot ends the old intent.
            hold.advance(Some(1), Some((hit, material, (kind, 1))), 1.0, true);
            hold.advance(Some(1), target, 1.0, true);
            assert_eq!(hold.next(), Some(DigAction::Abort));
            assert!(!mining_supported(PreviewMaterial::Soil as u32, kind));
        }
    }

    #[test]
    fn stone_never_finishes_and_discontinuous_dirt_never_resumes() {
        let hit = Hit {
            block: [2, 5, -3],
            face: Face::North,
            cursor: [0.5; 3],
            distance: 2.0,
        };
        for (material, gap) in [
            (PreviewMaterial::Stone as u32, 50.0),
            (PreviewMaterial::Soil as u32, 201.0),
        ] {
            let mut hold = MiningHold::new(1, hit, material, (FixtureMiningHand::Empty, 0));
            let target = Some((hit, material, hold.hand));
            for _ in 0..20 {
                hold.advance(Some(1), target, gap, true);
            }
            assert_eq!(
                hold.next(),
                if gap > 200.0 {
                    Some(DigAction::Abort)
                } else {
                    None
                }
            );
            hold.advance(Some(2), target, 16.0, true);
            hold.advance(Some(1), target, 16.0, true);
            assert_eq!(hold.next(), Some(DigAction::Abort));
        }
    }
}
