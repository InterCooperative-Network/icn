//! Threshold PRF from HMAC with shared keys (replicated secret sharing)
//!
//! Computes one fixed value for an input from any `t` of `n` stewards, using
//! only hashing. The stewards use it to compute the VUI.
//!
//! # Keys
//!
//! There is one independent key for each group of `t - 1` stewards, and every
//! steward *outside* that group holds it. So:
//!
//! - any `t` stewards together hold every key, and always get the same value;
//! - any `t - 1` stewards lack exactly one key, the one named after them.
//!
//! For 3-of-5 that is 10 keys, 6 per steward.
//!
//! No dealer is needed. Any one holder can generate a key and pass it to the
//! other holders, because that holder would know the key anyway.
//!
//! # Limits
//!
//! - Stewards see the PRF input.
//! - A steward can answer wrongly. Two answers for one key that differ are
//!   refused, but with only `t` answers some keys are answered once. See
//!   [`CombinedPrf::cross_checked`].
//! - The keys define the value. New keys, or a different `t` or `n`, give every
//!   input a different value. A replacement steward must receive the keys of the
//!   steward it replaces.

use std::collections::BTreeMap;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha3::{Digest, Sha3_256};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CryptoError, Result};

const ANSWER_DOMAIN: &[u8] = b"icn-shared-key-prf-answer-v1";
const COMBINE_DOMAIN: &[u8] = b"icn-shared-key-prf-combine-v1";
const KEY_COMMITMENT_DOMAIN: &[u8] = b"icn-shared-key-prf-key-commitment-v1";

/// Largest supported committee. The number of keys is `n choose (t - 1)`, which
/// peaks at 924 for 12 stewards and roughly doubles with each further steward.
pub const MAX_STEWARDS: u8 = 12;

fn invalid(message: impl Into<String>) -> CryptoError {
    CryptoError::InvalidKey(message.into())
}

/// Who takes part: any `threshold` of `stewards`, numbered from 1
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Committee {
    threshold: u8,
    stewards: u8,
}

impl Committee {
    /// Define a `threshold`-of-`stewards` committee
    pub fn new(threshold: u8, stewards: u8) -> Result<Self> {
        if threshold == 0 || threshold > stewards || stewards > MAX_STEWARDS {
            return Err(invalid(format!(
                "{threshold}-of-{stewards} is not a valid steward committee \
                 (at most {MAX_STEWARDS} stewards)"
            )));
        }
        Ok(Self {
            threshold,
            stewards,
        })
    }

    /// Stewards needed for a result
    pub fn threshold(&self) -> u8 {
        self.threshold
    }

    /// Stewards in total
    pub fn stewards(&self) -> u8 {
        self.stewards
    }

    /// The name of every key, in ascending order
    pub fn key_ids(&self) -> impl Iterator<Item = KeyId> {
        let excluded = u32::from(self.threshold) - 1;
        (0u16..1 << self.stewards)
            .filter(move |mask| mask.count_ones() == excluded)
            .map(KeyId)
    }

    /// The names of the keys that `steward` holds
    pub fn key_ids_held_by(&self, steward: u8) -> Result<Vec<KeyId>> {
        if steward == 0 || steward > self.stewards {
            return Err(invalid(format!(
                "Steward index {steward} is outside the committee 1..={}",
                self.stewards
            )));
        }
        Ok(self.key_ids().filter(|id| id.is_held_by(steward)).collect())
    }
}

/// Names a key by the group of stewards that does *not* hold it
///
/// Bit `i - 1` is set when steward `i` is in that group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyId(u16);

impl KeyId {
    /// Whether `steward` (numbered from 1) holds this key
    pub fn is_held_by(&self, steward: u8) -> bool {
        (1..=MAX_STEWARDS).contains(&steward) && self.0 & (1 << (steward - 1)) == 0
    }

    /// Fixed-length encoding, for signing
    pub fn to_be_bytes(self) -> [u8; 2] {
        self.0.to_be_bytes()
    }
}

/// One of the shared keys
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SharedKey([u8; 32]);

impl SharedKey {
    /// Generate a fresh random key
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key);
        Self(key)
    }

    /// Load a key received from another holder
    pub fn from_bytes(key: [u8; 32]) -> Self {
        Self(key)
    }

    /// The raw key, to send to its other holders over a private channel
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Public value that the holders of `id` can compare to check that they all
    /// received the same key
    pub fn commitment(&self, id: KeyId) -> [u8; 32] {
        let mut hasher = Sha3_256::new();
        hasher.update(KEY_COMMITMENT_DOMAIN);
        hasher.update(id.0.to_be_bytes());
        hasher.update(self.0);
        hasher.finalize().into()
    }
}

/// All the keys that one steward holds
#[derive(Clone)]
pub struct StewardKeys {
    committee: Committee,
    steward: u8,
    keys: BTreeMap<KeyId, SharedKey>,
}

impl StewardKeys {
    /// Assemble a steward's keys
    ///
    /// Needs exactly the keys this steward should hold. An extra key is refused
    /// because it would let fewer than `t` stewards compute a result.
    pub fn new(
        committee: Committee,
        steward: u8,
        keys: impl IntoIterator<Item = (KeyId, SharedKey)>,
    ) -> Result<Self> {
        let expected = committee.key_ids_held_by(steward)?;
        let mut held = BTreeMap::new();
        for (id, key) in keys {
            if held.insert(id, key).is_some() {
                return Err(invalid("The same shared key was given twice"));
            }
        }
        if !held.keys().eq(expected.iter()) {
            return Err(invalid(format!(
                "Steward {steward} must hold exactly its own {} shared keys",
                expected.len()
            )));
        }
        Ok(Self {
            committee,
            steward,
            keys: held,
        })
    }

    /// The committee these keys belong to
    pub fn committee(&self) -> Committee {
        self.committee
    }

    /// This steward's number, from 1
    pub fn steward(&self) -> u8 {
        self.steward
    }

    /// Public commitment to all keys this steward holds
    pub fn commitment(&self) -> [u8; 32] {
        let mut hasher = Sha3_256::new();
        hasher.update(KEY_COMMITMENT_DOMAIN);
        hasher.update([self.steward]);
        for (id, key) in &self.keys {
            hasher.update(key.commitment(*id));
        }
        hasher.finalize().into()
    }

    /// Compute this steward's answer for `input`
    pub fn answer(&self, input: &[u8]) -> StewardAnswer {
        let values = self
            .keys
            .iter()
            .map(|(id, key)| {
                // SAFETY: HMAC accepts any key length, so this cannot fail.
                #[allow(clippy::expect_used)]
                let mut mac =
                    Hmac::<Sha3_256>::new_from_slice(&key.0).expect("HMAC accepts 32-byte keys");
                mac.update(ANSWER_DOMAIN);
                mac.update(&[self.committee.threshold, self.committee.stewards]);
                mac.update(&id.0.to_be_bytes());
                mac.update(input);
                (*id, mac.finalize().into_bytes().into())
            })
            .collect();
        StewardAnswer {
            steward: self.steward,
            values,
        }
    }
}

/// One steward's answer: a value for each key it holds
///
/// Secret: `t` answers together reveal the result.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StewardAnswer {
    /// Steward number, from 1
    pub steward: u8,
    /// One value per key held, in ascending key order
    pub values: Vec<(KeyId, [u8; 32])>,
}

impl std::fmt::Debug for StewardAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StewardAnswer")
            .field("steward", &self.steward)
            .field("values", &self.values.len())
            .finish_non_exhaustive()
    }
}

/// The result of combining enough answers
#[derive(Clone, PartialEq, Eq)]
pub struct CombinedPrf {
    /// The same for every sufficient group of honest stewards
    pub value: [u8; 32],
    /// Whether at least two stewards answered for every key.
    ///
    /// If so, one dishonest steward cannot have changed the value unnoticed. If
    /// not, it could have. `t + 1` answers are always enough.
    pub cross_checked: bool,
}

impl std::fmt::Debug for CombinedPrf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CombinedPrf")
            .field("cross_checked", &self.cross_checked)
            .finish_non_exhaustive()
    }
}

/// Combine the answers of at least `t` stewards
///
/// Refuses too few stewards, a steward that answers twice, an answer that does
/// not cover exactly that steward's keys, and stewards that disagree.
pub fn combine_answers(committee: Committee, answers: &[StewardAnswer]) -> Result<CombinedPrf> {
    let mut stewards = Vec::with_capacity(answers.len());
    let mut by_key: BTreeMap<KeyId, ([u8; 32], u32)> = BTreeMap::new();

    for answer in answers {
        if stewards.contains(&answer.steward) {
            return Err(invalid(format!(
                "Steward {} answered more than once",
                answer.steward
            )));
        }
        stewards.push(answer.steward);

        let expected = committee.key_ids_held_by(answer.steward)?;
        if !answer.values.iter().map(|(id, _)| id).eq(expected.iter()) {
            return Err(invalid(format!(
                "Steward {} did not answer for exactly its own keys",
                answer.steward
            )));
        }

        for (id, value) in &answer.values {
            let (first, count) = by_key.entry(*id).or_insert((*value, 0));
            if first != value {
                return Err(CryptoError::Verification(
                    "Stewards gave different answers for the same key".to_string(),
                ));
            }
            *count += 1;
        }
    }

    if answers.len() < usize::from(committee.threshold) {
        return Err(invalid(format!(
            "Answers from {} stewards are required, got {}",
            committee.threshold,
            answers.len()
        )));
    }

    let mut combined = [0u8; 32];
    for (value, _) in by_key.values() {
        for (c, v) in combined.iter_mut().zip(value) {
            *c ^= v;
        }
    }

    let mut hasher = Sha3_256::new();
    hasher.update(COMBINE_DOMAIN);
    hasher.update([committee.threshold, committee.stewards]);
    hasher.update(combined);
    combined.zeroize();

    Ok(CombinedPrf {
        value: hasher.finalize().into(),
        cross_checked: by_key.values().all(|(_, count)| *count >= 2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deal(committee: Committee) -> Vec<StewardKeys> {
        let keys: Vec<_> = committee
            .key_ids()
            .map(|id| (id, SharedKey::generate()))
            .collect();
        (1..=committee.stewards())
            .map(|s| {
                let own = keys.iter().filter(|(id, _)| id.is_held_by(s)).cloned();
                StewardKeys::new(committee, s, own).unwrap()
            })
            .collect()
    }

    fn answers(keys: &[StewardKeys], mask: u32, input: &[u8]) -> Vec<StewardAnswer> {
        keys.iter()
            .filter(|k| mask & (1 << (k.steward() - 1)) != 0)
            .map(|k| k.answer(input))
            .collect()
    }

    #[test]
    fn three_of_five_uses_ten_keys_with_six_each() {
        let committee = Committee::new(3, 5).unwrap();
        assert_eq!(committee.key_ids().count(), 10);
        for s in 1..=5 {
            assert_eq!(committee.key_ids_held_by(s).unwrap().len(), 6);
        }
    }

    /// One person gets one value from every sufficient group, for every small
    /// committee, and no value from any smaller group.
    #[test]
    fn every_group_agrees_or_is_refused() {
        for n in 1..=6 {
            for t in 1..=n {
                let committee = Committee::new(t, n).unwrap();
                let keys = deal(committee);
                let all = (1u32 << n) - 1;
                let expected = combine_answers(committee, &answers(&keys, all, b"p"))
                    .unwrap()
                    .value;
                for mask in 0..=all {
                    let got = combine_answers(committee, &answers(&keys, mask, b"p"));
                    if mask.count_ones() >= u32::from(t) {
                        let got = got.unwrap();
                        assert_eq!(got.value, expected, "{t}-of-{n} {mask:b}");
                        if mask.count_ones() > u32::from(t) {
                            assert!(got.cross_checked, "{t}-of-{n} {mask:b}");
                        }
                    } else {
                        assert!(got.is_err(), "{t}-of-{n} {mask:b}");
                    }
                }
            }
        }
    }

    /// The count check is not what protects the value: too few stewards really
    /// do lack a key.
    #[test]
    fn two_stewards_of_three_of_five_lack_a_key() {
        let committee = Committee::new(3, 5).unwrap();
        for a in 1..=5 {
            for b in a + 1..=5 {
                let missing = committee
                    .key_ids()
                    .filter(|id| !id.is_held_by(a) && !id.is_held_by(b))
                    .count();
                assert_eq!(missing, 1);
            }
        }
    }

    #[test]
    fn different_people_get_different_values() {
        let committee = Committee::new(3, 5).unwrap();
        let keys = deal(committee);
        assert_ne!(
            combine_answers(committee, &answers(&keys, 0b111, b"a")).unwrap(),
            combine_answers(committee, &answers(&keys, 0b111, b"b")).unwrap()
        );
    }

    #[test]
    fn repeated_steward_is_refused() {
        let committee = Committee::new(3, 5).unwrap();
        let keys = deal(committee);
        let mut given = answers(&keys, 0b011, b"p");
        given.push(given[0].clone());
        assert!(combine_answers(committee, &given).is_err());
    }

    #[test]
    fn answer_must_cover_exactly_the_stewards_own_keys() {
        let committee = Committee::new(3, 5).unwrap();
        let keys = deal(committee);
        let good = answers(&keys, 0b1111, b"p");

        let mut short = good.clone();
        short[0].values.pop();
        assert!(combine_answers(committee, &short).is_err());

        let mut relabelled = good.clone();
        relabelled[0].steward = 5;
        assert!(combine_answers(committee, &relabelled).is_err());

        for steward in [0, 6, 200] {
            let mut outside = good.clone();
            outside[0].steward = steward;
            assert!(combine_answers(committee, &outside).is_err());
        }
    }

    #[test]
    fn one_wrong_steward_is_noticed_when_cross_checked() {
        let committee = Committee::new(3, 5).unwrap();
        let keys = deal(committee);
        for key in 0..6 {
            let mut given = answers(&keys, 0b1111, b"p");
            given[0].values[key].1[0] ^= 1;
            assert!(combine_answers(committee, &given).is_err(), "key {key}");
        }
    }

    /// Known limit: with exactly three answers, a wrong one can pass. The result
    /// says that it was not cross-checked.
    #[test]
    fn three_answers_are_not_cross_checked() {
        let committee = Committee::new(3, 5).unwrap();
        let keys = deal(committee);
        let honest = combine_answers(committee, &answers(&keys, 0b111, b"p")).unwrap();
        assert!(!honest.cross_checked);

        let mut given = answers(&keys, 0b111, b"p");
        let only_first = given[0]
            .values
            .iter()
            .position(|(id, _)| !id.is_held_by(2) && !id.is_held_by(3))
            .unwrap();
        given[0].values[only_first].1[0] ^= 1;
        let wrong = combine_answers(committee, &given).unwrap();
        assert_ne!(wrong.value, honest.value);
        assert!(!wrong.cross_checked);
    }

    /// A replacement that receives the old steward's keys keeps every value.
    /// New keys change every value.
    #[test]
    fn replacement_steward_keeps_values_only_with_the_same_keys() {
        let committee = Committee::new(3, 5).unwrap();
        let mut keys = deal(committee);
        let before = combine_answers(committee, &answers(&keys, 0b111, b"p")).unwrap();

        let handed_over: Vec<_> = keys[0]
            .keys
            .iter()
            .map(|(id, k)| (*id, SharedKey::from_bytes(*k.as_bytes())))
            .collect();
        keys[0] = StewardKeys::new(committee, 1, handed_over).unwrap();
        assert_eq!(
            combine_answers(committee, &answers(&keys, 0b111, b"p")).unwrap(),
            before
        );

        let fresh = deal(committee);
        assert_ne!(
            combine_answers(committee, &answers(&fresh, 0b111, b"p")).unwrap(),
            before
        );
    }

    #[test]
    fn steward_keys_refuse_missing_extra_and_repeated_keys() {
        let committee = Committee::new(3, 5).unwrap();
        let own = || {
            committee
                .key_ids_held_by(1)
                .unwrap()
                .into_iter()
                .map(|id| (id, SharedKey::from_bytes([7; 32])))
                .collect::<Vec<_>>()
        };
        assert!(StewardKeys::new(committee, 1, own()).is_ok());
        assert!(StewardKeys::new(committee, 2, own()).is_err());

        let mut missing = own();
        missing.pop();
        assert!(StewardKeys::new(committee, 1, missing).is_err());

        let mut repeated = own();
        repeated.push(repeated[0].clone());
        assert!(StewardKeys::new(committee, 1, repeated).is_err());

        let everything = committee
            .key_ids()
            .map(|id| (id, SharedKey::from_bytes([7; 32])));
        assert!(StewardKeys::new(committee, 1, everything).is_err());
    }

    #[test]
    fn invalid_committees_are_refused() {
        for (t, n) in [(0, 0), (0, 5), (6, 5), (3, MAX_STEWARDS + 1)] {
            assert!(Committee::new(t, n).is_err(), "{t}-of-{n}");
        }
        let largest = Committee::new(7, MAX_STEWARDS).unwrap();
        assert_eq!(largest.key_ids().count(), 924);
    }

    /// Pins the exact bytes: changing them would change every person's ID.
    #[test]
    fn fixed_vector() {
        let committee = Committee::new(2, 3).unwrap();
        let keys: Vec<_> = (1..=3)
            .map(|s| {
                let own = committee
                    .key_ids()
                    .enumerate()
                    .filter(|(_, id)| id.is_held_by(s))
                    .map(|(i, id)| (id, SharedKey::from_bytes([i as u8 + 1; 32])));
                StewardKeys::new(committee, s, own).unwrap()
            })
            .collect();
        let got = combine_answers(committee, &answers(&keys, 0b011, b"person")).unwrap();
        assert_eq!(
            hex::encode(got.value),
            "395dae37290beed2e734c400ccdfb4429adf620e04bde50afd64eb45ae6beea3"
        );
    }
}
