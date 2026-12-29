//! Checks how the example tools find flashes, which people's safety can rest on.

#[path = "common/tool.rs"]
mod tool;

use tool::{field, linear, seen, sheet, Changes, Sums, DARK, LEAST_LIGHT};

/// The changes in one pixel over some frames.
fn changes(values: &[f32]) -> Vec<i8> {
    let mut c = Changes::new(LEAST_LIGHT);
    let one = |v: &f32| c.add(&[*v], |darker, _| darker < DARK)[0];
    values.iter().map(one).collect()
}

#[test]
fn only_opposing_changes_of_a_tenth_from_a_dark_value_count() {
    assert_eq!(changes(&[0.2, 0.4, 0.2, 0.4]), [0, 1, -1, 1]);
    // small steps in one direction add up to one change
    assert_eq!(changes(&[0.2, 0.26, 0.32, 0.38, 0.44]), [0, 0, 1, 0, 0]);
    // the way back counts from the highest value, not from the change
    assert_eq!(changes(&[0.2, 0.4, 0.5, 0.41, 0.39]), [0, 1, 0, 0, -1]);
    assert_eq!(changes(&[0.2, 0.25, 0.2, 0.25]), [0; 4]);
    // too bright: the darker value is above 0.8
    assert_eq!(changes(&[0.85, 1.0, 0.85, 1.0]), [0; 4]);
}

#[test]
fn colours_are_measured_as_light() {
    let table = linear();
    assert_eq!((table[0], table[255]), (0.0, 1.0));
    assert!((table[128] - 0.2159).abs() < 1e-3);
    let [white, red, pink] = [[1.0; 3], [1.0, 0.0, 0.0], [1.0, 0.5, 0.5]].map(seen);
    assert!((white.light - 1.0).abs() < 1e-6 && !white.saturated && white.red == 0.0);
    assert!(red.saturated && red.red == 320.0);
    assert!(!pink.saturated);
}

#[test]
fn sums_and_sheets_cover_the_right_places() {
    let sums = Sums::new(4, 0..12);
    assert_eq!(sums.field([0, 0], [4, 3]), 66);
    assert_eq!(sums.field([1, 1], [2, 2]), 5 + 6 + 9 + 10);
    // a third of the longer side, and three quarters of that
    assert_eq!(field([320, 180]), [106, 80]);
    assert_eq!(field([180, 320]), [106, 80]);
    assert_eq!(field([1, 1]), [1, 1]);

    let pictures: Vec<Vec<u8>> = (0..4).map(|n| vec![n; 2 * 4]).collect();
    let (joined, size) = sheet(&pictures, [1, 2], 2);
    assert_eq!(size, [2, 4]);
    let firsts: Vec<u8> = joined.chunks(4).map(|p| p[0]).collect();
    assert_eq!(firsts, [0, 1, 0, 1, 2, 3, 2, 3]);
}
