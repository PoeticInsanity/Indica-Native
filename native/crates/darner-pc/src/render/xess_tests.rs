use super::*;

#[test]
fn what_a_present_says_is_counted() {
    let shown = |pictures, answer| Shown { pictures, answer, on: 1 };
    assert_eq!([0, 1, 2, 4].map(|n| between(0, &shown(n, 0))), [Ok(0), Ok(0), Ok(1), Ok(3)]);
    assert!(between(-3, &shown(2, 0)).is_err() && between(0, &shown(2, -4)).is_err());
    // (Above nought it only warns.)
    assert_eq!(between(1, &shown(2, 2)), Ok(1));
    assert_eq!([(0, 0, true), (0, 0, false), (-1, 0, true)].map(|(code, answer, on)| made_or_none(code, &shown(2, answer), on)), [1, 0, 0]);
}

#[test]
fn the_engines_frames_are_of_the_kind_the_swap_chain_is_made_for() {
    let said = generate::tests::SAID_LARGE;
    assert_eq!(flags(&generate::Said { inverted: true, vectors_jittered: false, vectors_size: said.render, ..said }), DEPTH_INVERTED);
    assert_eq!(flags(&generate::Said { inverted: false, vectors_jittered: true, vectors_size: [1, 1], ..said }), VECTORS_JITTERED | VECTORS_AT_OUTPUT);
}
