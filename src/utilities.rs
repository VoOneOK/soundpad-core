pub fn fullness(occupied: usize, vacant: usize) -> f64 {
    let total = occupied + vacant;
    if total == 0 {
        0.0
    } else {
        occupied as f64 / total as f64
    }
}
