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

    pub fn may_download_songs(
        network_state: &PlaybackNetworkStateStore,
        automix_mobile_data: bool,
    ) -> bool {
        automix_mobile_data || !network_state.current().is_cellular
    }

    pub fn can_download(
        network_state: &PlaybackNetworkStateStore,
        automix_mobile_data: bool,
    ) -> bool {
        network_state.current().connected
            && Self::may_download_songs(network_state, automix_mobile_data)
    }
}
