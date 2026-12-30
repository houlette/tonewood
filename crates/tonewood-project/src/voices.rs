//! The vocal stack (Spec Section 1.1): which voice a lane is, where that puts
//! it between left and right, and what steps back in the headphones while
//! another voice is recorded.

use crate::model::{Id, Lane, Part};

/// What a lane is in a stack of voices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Voice {
    Lead,
    /// The lead sung again.
    Double,
    /// The harmonies.
    High,
    Mid,
    Low,
}

/// How far from the middle a pair of doubles goes, in units of a pan.
pub const DOUBLE_PAN: i32 = 800;
/// The same for harmonies.
pub const HARMONY_PAN: i32 = 500;

impl Voice {
    pub const ALL: [Self; 5] = [Self::Lead, Self::Double, Self::High, Self::Mid, Self::Low];

    /// The name stored in song files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::Double => "double",
            Self::High => "high",
            Self::Mid => "mid",
            Self::Low => "low",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.name() == name)
    }
}

impl Lane {
    /// The voice it is, or the name of one this version does not know.
    pub fn known_voice(&self) -> Option<Result<Voice, &str>> {
        let name = self.voice.as_deref()?;
        Some(Voice::from_name(name).ok_or(name))
    }

    fn is_voice(&self, voice: Voice) -> bool {
        self.known_voice() == Some(Ok(voice))
    }
}

impl Part {
    /// Every lane with its pan: its own if it has one, else what its voice
    /// gets. Two of one kind go left and right, in lane order. A double left
    /// over stays in the middle; of harmonies left over, two go left and right
    /// from the highest down, and with three the middle one stays there. The
    /// lead and lanes that are no voice are in the middle.
    ///
    /// Lanes count whether or not they hold anything or have a pan of their
    /// own, so nothing moves because of what is recorded or panned elsewhere.
    pub fn lane_pans(&self) -> Vec<(Id, i32)> {
        let mut pans: Vec<(Id, i32)> = self.lanes.iter().map(|l| (l.id, 0)).collect();
        let mut spread = |lanes: &[usize], width: i32| {
            if let [first, .., last] = lanes {
                pans[*first].1 = -width;
                pans[*last].1 = width;
            }
        };
        let of = |voice| {
            let lanes = self.lanes.iter().enumerate();
            lanes
                .filter(move |(_, l)| l.is_voice(voice))
                .map(|(i, _)| i)
        };
        for pair in of(Voice::Double).collect::<Vec<_>>().chunks(2) {
            spread(pair, DOUBLE_PAN);
        }
        let mut left_over = Vec::new();
        for voice in [Voice::High, Voice::Mid, Voice::Low] {
            for pair in of(voice).collect::<Vec<_>>().chunks(2) {
                match pair {
                    [one] => left_over.push(*one),
                    pair => spread(pair, HARMONY_PAN),
                }
            }
        }
        spread(&left_over, HARMONY_PAN);
        for (lane, (_, pan)) in self.lanes.iter().zip(&mut pans) {
            *pan = lane.pan.unwrap_or(*pan);
        }
        pans
    }

    /// The lanes that step back in the headphones while `lane` is recorded:
    /// for a double or a harmony, every other one of those. The lead stays, as
    /// it is what they are sung to.
    pub fn stepping_back_for(&self, lane: Id) -> Vec<Id> {
        let stacked = |l: &&Lane| {
            let voice = l.known_voice().and_then(Result::ok);
            voice.is_some_and(|v| v != Voice::Lead)
        };
        let stack: Vec<Id> = self.lanes.iter().filter(stacked).map(|l| l.id).collect();
        if !stack.contains(&lane) {
            return Vec::new();
        }
        stack.into_iter().filter(|&id| id != lane).collect()
    }
}
