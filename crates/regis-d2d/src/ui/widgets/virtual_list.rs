pub fn row_range(
    count: usize,
    offset: f32,
    height: f32,
    row_height: f32,
) -> std::ops::Range<usize> {
    let first = (offset / row_height).floor() as usize;
    first.min(count)
        ..((offset + height) / row_height)
            .ceil()
            .max(0.0)
            .min(count as f32) as usize
}
