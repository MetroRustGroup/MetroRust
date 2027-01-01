pub trait SeekableMediaSource: Send {
    fn media_size(&self) -> Option<u64>;
    fn media_position(&self) -> u64;

    fn buffered_byte_position(&self) -> u64 {
        self.media_position()
    }

    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize>;

    fn read_at_media_position(&mut self, position: u64, buffer: &mut [u8]) -> std::io::Result<usize>;

    fn seek_to_media_position(&mut self, position: u64) -> std::io::Result<u64>;

    fn update_playback_position(&mut self, position_ms: u64);

    fn close(&mut self);
}
