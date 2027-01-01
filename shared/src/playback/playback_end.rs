pub fn corrected_native_duration_ms(metadata_duration_ms: u64, native_duration_ms: u64) -> u64 {
    if metadata_duration_ms > 0
        && metadata_duration_ms <= u64::MAX / 2
        && native_duration_ms > 0
        && native_duration_ms.abs_diff(metadata_duration_ms * 2)
            <= 2_000.min(metadata_duration_ms / 100)
    {
        metadata_duration_ms
    } else {
        native_duration_ms
    }
}
