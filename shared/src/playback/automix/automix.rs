use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisWait {
    Wifi,
    Heat,
    Failed,
}

pub struct Automix;

impl Automix {
    pub const IS_SUPPORTED: bool = true;

    pub fn may_download_songs(automix_mobile_data: bool) -> bool {
        automix_mobile_data || !PlaybackNetworkStateStore::current().is_cellular
    }

    pub fn can_download(automix_mobile_data: bool) -> bool {
        PlaybackNetworkStateStore::current().connected
            && Self::may_download_songs(automix_mobile_data)
    }
}
