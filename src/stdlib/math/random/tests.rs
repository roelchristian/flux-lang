use super::*;
use std::collections::BTreeSet;

const ROOM: Limits = Limits {
    max_words: 8192,
    max_elements: 1024,
    max_bytes: 512 * 1024,
};

#[test]
fn version_one_word_and_derived_stream_vectors() {
    assert_eq!(VERSION, 1);
    let seed = State::from_seed(0);
    let mut state = seed;
    for want in [
        0xe220_a839_7b1d_cdaf,
        0x6e78_9e6a_a1b9_65f4,
        0x06c4_5d18_8009_454f,
        0xf88b_b8a8_724c_81ec,
        0x1b39_896a_51a8_749b,
        0x53cb_9f0c_747e_a2ea,
    ] {
        let (next, raw) = state.uint();
        assert_eq!(raw, want);
        assert_eq!(next.word(), state.word().wrapping_add(STEP));
        state = next;
    }
    assert_eq!(seed.word(), 0);
    assert_eq!(State::from_seed(u64::MAX).uint().0.word(), STEP - 1);

    let parent = State::from_seed(123);
    for (label, state, first) in [
        (0, 0x2da0_dba1_93b1_cb08, 0xfd7d_7bc3_082c_7cb4),
        (1, 0xe464_7259_8f0b_cd41, 0x4f64_9ef6_e378_6b1f),
        (2, 0x50bd_f830_b057_345d, 0xffbe_fc74_b168_1113),
        (u64::MAX, 0xcb22_0788_2708_fe50, 0xcfae_1cc2_74bd_8210),
    ] {
        assert_eq!(parent.derive(label).word(), state);
        assert_eq!(parent.derive(label).uint().1, first);
    }
    let beginnings: BTreeSet<_> = (0..1000).map(|label| parent.derive(label).word()).collect();
    assert_eq!(beginnings.len(), 1000);
    assert_eq!(parent.word(), 123);
}

#[test]
fn unit_interval_endpoints_and_bit_patterns_are_exact() {
    assert_eq!(unit_half_open(0).to_bits(), 0);
    assert_eq!(unit_half_open(u64::MAX).to_bits(), 1.0_f64.to_bits() - 1);
    assert_eq!(unit_open(0), 1.0 / (1u64 << 53) as f64);
    assert_eq!(unit_open(u64::MAX).to_bits(), 1.0_f64.to_bits() - 1);
    let seed = State::from_seed(0);
    let (closed_state, real) = seed.real();
    let (open_state, open_real) = seed.open_real();
    assert_eq!(real.to_bits(), 0x3fec_4415_072f_63b9);
    assert_eq!(open_real.to_bits(), real.to_bits());
    assert_eq!(closed_state, open_state);
    assert_eq!(closed_state.word(), STEP);
    let (_, next) = closed_state.real();
    let (_, next_open) = open_state.open_real();
    assert_eq!(next.to_bits(), 0x3fdb_9e27_9aa8_6e58);
    assert_eq!(next_open.to_bits(), next.to_bits() + 2);
}

#[test]
fn rejection_charges_every_word_and_never_returns_out_of_range() {
    let seed = State::from_seed(STEP);
    let bound = (1u64 << 63) + 1;
    let mut exhausted = Sampler::new(
        seed,
        Limits {
            max_words: 2,
            ..ROOM
        },
    );
    assert_eq!(exhausted.index(bound), Err(RandomError::Budget));
    assert_eq!(exhausted.words_used(), 2); // two words rejected
    assert_eq!(exhausted.state().word(), STEP.wrapping_mul(3));
    let mut admitted = Sampler::new(
        seed,
        Limits {
            max_words: 3,
            ..ROOM
        },
    );
    assert_eq!(admitted.index(bound), Ok(8_686_239_339_925_766_636));
    assert_eq!(admitted.words_used(), 3);
    assert_eq!(admitted.state().word(), STEP.wrapping_mul(4));

    let mut largest = Sampler::new(State::from_seed(0), ROOM);
    assert_eq!(largest.index(u64::MAX), Ok(0xe220_a839_7b1d_cdb0));
    assert_eq!(largest.words_used(), 1);
    let mut zero = Sampler::new(
        seed,
        Limits {
            max_words: 0,
            ..ROOM
        },
    );
    assert_eq!(zero.index(0), Err(RandomError::EmptyPopulation));
    assert_eq!(zero.index(1), Ok(1));
    assert_eq!(zero.index(2), Err(RandomError::Budget));
    assert_eq!(zero.state(), seed);
}

#[test]
fn sparse_draws_are_the_prefix_of_the_same_dense_permutation() {
    // Cover collisions with the current virtual slot and many previous
    // swaps, not merely absence of duplicate outputs for one seed.
    for raw in 0..128 {
        for len in 0..24 {
            let seed = State::from_seed(raw);
            let mut dense = Sampler::new(seed, ROOM);
            let order = dense.permutation(len).unwrap();
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (1..=len as u64).collect::<Vec<_>>());
            let mut sparse = Sampler::new(seed, ROOM);
            assert_eq!(
                sparse.sample_indices(len as u64, len, false).unwrap(),
                order
            );
            assert_eq!(sparse.state(), dense.state());
            let take = if len == 0 { 0 } else { 1 + raw as usize % len };
            let mut prefix = Sampler::new(seed, ROOM);
            assert_eq!(
                prefix.sample_indices(len as u64, take, false).unwrap(),
                order[..take]
            );
            let mut shuffled = Sampler::new(seed, ROOM);
            let items: Vec<_> = (0..len as u64).map(|n| 100 + n).collect();
            let expected: Vec<_> = order
                .iter()
                .map(|&index| items[index as usize - 1])
                .collect();
            assert_eq!(shuffled.shuffle(&items).unwrap(), expected);
            assert_eq!(shuffled.state(), dense.state());
        }
    }

    let seed = State::from_seed(12);
    let mut chosen = Sampler::new(seed, ROOM);
    assert_eq!(chosen.permutation(7).unwrap(), [2, 5, 6, 1, 3, 4, 7]);
    let mut sparse = Sampler::new(seed, ROOM);
    let large = sparse.sample_indices(u64::MAX, 57, false).unwrap();
    assert!(large.iter().all(|idx| *idx != 0));
    assert_eq!(large.iter().collect::<BTreeSet<_>>().len(), 57);
}

#[test]
fn bootstrap_replicates_and_replacement_draws_share_stream_order() {
    let seed = State::from_seed(12);
    let mut batch = Sampler::new(seed, ROOM);
    let replicates = batch.bootstrap_indices(5, 4, 3).unwrap();
    assert_eq!(
        replicates,
        [vec![4, 3, 4, 3], vec![5, 1, 3, 5], vec![2, 2, 3, 1]]
    );
    assert_eq!(batch.state().word(), 7_681_369_315_911_520_520);
    assert_eq!(batch.words_used(), 12);
    let mut single = Sampler::new(seed, ROOM);
    assert_eq!(
        single.sample_indices(5, 12, true).unwrap(),
        replicates.into_iter().flatten().collect::<Vec<_>>()
    );
    assert_eq!(single.state(), batch.state());
}

#[test]
fn invalid_empty_and_overbudget_requests_have_deterministic_boundaries() {
    let seed = State::from_seed(99);
    let mut edits = Sampler::new(
        seed,
        Limits {
            max_words: 10,
            max_elements: 4,
            max_bytes: 32,
        },
    );
    assert_eq!(edits.sample_indices(0, 0, false), Ok(vec![]));
    assert_eq!(
        edits.sample_indices(0, 1, true),
        Err(RandomError::EmptyPopulation)
    );
    assert_eq!(
        edits.sample_indices(1, 2, false),
        Err(RandomError::SampleTooLarge)
    );
    assert_eq!(edits.sample_indices(1, 4, true), Ok(vec![1; 4]));
    assert_eq!(edits.permutation(0), Ok(vec![]));
    assert_eq!(edits.permutation(1), Ok(vec![1]));
    assert_eq!(edits.permutation(5), Err(RandomError::Budget));
    assert_eq!(edits.sample_indices(3, 2, false), Err(RandomError::Budget));
    assert_eq!(edits.bootstrap_indices(0, 0, 1), Ok(vec![vec![]]));
    assert_eq!(edits.bootstrap_indices(0, 7, 0), Ok(vec![]));
    assert_eq!(
        edits.bootstrap_indices(0, 7, 1),
        Err(RandomError::EmptyPopulation)
    );
    assert_eq!(
        edits.bootstrap_indices(1, usize::MAX, 2),
        Err(RandomError::Budget)
    );
    assert_eq!(
        edits.bootstrap_indices(1, 1, usize::MAX),
        Err(RandomError::Budget)
    );
    assert_eq!(edits.state(), seed);
    assert_eq!(edits.words_used(), 0);
}

#[test]
fn known_word_shortfall_is_declined_before_allocating_or_drawing() {
    let seed = State::from_seed(5);
    let mut sampler = Sampler::new(
        seed,
        Limits {
            max_words: 2,
            ..ROOM
        },
    );
    assert_eq!(sampler.permutation(4), Err(RandomError::Budget));
    assert_eq!(
        sampler.sample_indices(5, 3, false),
        Err(RandomError::Budget)
    );
    assert_eq!(sampler.bootstrap_indices(9, 2, 2), Err(RandomError::Budget));
    assert_eq!(sampler.state(), seed);
    assert_eq!(sampler.words_used(), 0);
}
