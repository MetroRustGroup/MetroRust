pub fn loaded_playback_buffer_end_ms(
    position_ms: u64,
    duration_ms: u64,
    ranges: &[(u64, u64)],
) -> u64 {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|(start, _)| *start);

    let mut buffered = position_ms;
    for (start, end) in sorted {
        if start <= buffered && end >= start {
            buffered = buffered.max(end);
        }
    }
    let cap = if duration_ms > 0 {
        position_ms.max(duration_ms)
    } else {
        u64::MAX
    };
    buffered.min(cap)
}
