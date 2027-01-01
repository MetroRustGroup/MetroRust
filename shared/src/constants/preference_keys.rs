//! Shared preference key registry and library sort/filter enums (matching `PreferenceKeys.kt`).

use serde::{Deserialize, Serialize};

// Accounts & Auth
pub const VISITOR_DATA_KEY: &str = "visitorData";
pub const DATA_SYNC_ID_KEY: &str = "dataSyncId";
pub const INNER_TUBE_COOKIE_KEY: &str = "innerTubeCookie";
pub const ACCOUNT_NAME_KEY: &str = "accountName";
pub const ACCOUNT_EMAIL_KEY: &str = "accountEmail";
pub const ACCOUNT_CHANNEL_HANDLE_KEY: &str = "accountChannelHandle";
pub const ACCOUNT_AVATAR_URL_KEY: &str = "accountAvatarUrl";
pub const DELEGATED_SESSION_KEY: &str = "delegatedSession";
pub const YOUTUBE_MEMBERSHIP_KEY: &str = "youtubeMembership";
pub const DISCORD_TOKEN_KEY: &str = "discordToken";
pub const DISCORD_RPC_ENABLED_KEY: &str = "discordRpcEnabled";
pub const DISCORD_TEMPLATE_KEY: &str = "discordTemplate";
pub const OPENROUTER_API_KEY: &str = "openRouterApiKey";
pub const TOKEN_LOGIN_WARNING_DISMISSED_KEY: &str = "tokenLoginWarningDismissed";
pub const IOS_ERASED_SECRETS_KEY: &str = "iosErasedSecrets";

// Playback, Audio & EQ
pub const PLAYER_VOLUME_KEY: &str = "playerVolume";
pub const AUDIO_QUALITY_KEY: &str = "audioQuality";
pub const PERSISTENT_QUEUE_KEY: &str = "persistentQueue";
pub const PERSISTENT_PLAYBACK_STATE_KEY: &str = "persistentPlaybackState";
pub const PERSISTENT_PLAYBACK_POSITION_KEY: &str = "persistentPlaybackPosition";
pub const PLAYBACK_SPEED_KEY: &str = "playbackSpeed";
pub const PLAYBACK_PITCH_KEY: &str = "playbackPitch";
pub const PLAYBACK_VARISPEED_KEY: &str = "playbackVarispeed";
pub const TEMPO_PITCH_PRESET_KEY: &str = "tempoPitchPreset";
pub const AUDIO_NORMALIZATION_KEY: &str = "audioNormalization";
pub const AUDIO_BOOST_DB_KEY: &str = "audioBoostDb";
pub const EQUALIZER_ENABLED_KEY: &str = "equalizerEnabled";
pub const EQUALIZER_PROFILE_KEY: &str = "equalizerProfile";
pub const EQUALIZER_BANDS_KEY: &str = "equalizerBands";
pub const SLEEP_TIMER_DEFAULT_MINUTES_KEY: &str = "sleepTimerDefaultMinutes";
pub const AUDIO_OUTPUT_DEVICE_KEY: &str = "audioOutputDevice";
pub const SEEK_DURATION_SECONDS_KEY: &str = "seekDurationSeconds";
pub const PODCAST_SKIP_SEEK_KEY: &str = "podcastSkipSeek";
pub const PAUSE_ON_MUTE_KEY: &str = "pauseOnMute";
pub const BLUETOOTH_AUTO_RESUME_KEY: &str = "bluetoothAutoResume";
pub const AUDIO_OFFLOAD_KEY: &str = "audioOffload";
pub const AUDIO_OFFLOAD_FAILED_BUILD_KEY: &str = "audioOffloadFailedBuild";
pub const AUTO_PLAY_KEY: &str = "autoPlay";
pub const REPEAT_MODE_KEY: &str = "repeatMode";
pub const SHUFFLE_MODE_KEY: &str = "shuffleMode";
pub const SKIP_SILENCE_KEY: &str = "skipSilence";
pub const CROSSFADE_DURATION_KEY: &str = "crossfadeDuration";

// UI, Theme & Platform Chrome
pub const DARK_MODE_KEY: &str = "darkMode";
pub const PURE_BLACK_KEY: &str = "pureBlack";
pub const DYNAMIC_THEME_KEY: &str = "dynamicTheme";
pub const MATUGEN_THEME_KEY: &str = "matugenTheme";
pub const APP_LANGUAGE_KEY: &str = "appLanguage";
pub const DENSITY_SCALE_KEY: &str = "densityScale";
pub const LANDSCAPE_SCALING_KEY: &str = "landscapeScaling";
pub const CUSTOM_FONT_KEY: &str = "customFont";
pub const ANDROID_REFRESH_RATE_MODE_KEY: &str = "androidRefreshRateMode";
pub const CLASSIC_MINI_PLAYER_KEY: &str = "classicMiniPlayer";
pub const EXPRESSIVE_MINI_PLAYER_KEY: &str = "expressiveMiniPlayer";
pub const COOKIE_ARTWORK_KEY: &str = "cookieArtwork";
pub const NAV_BAR_FORCE_KEY: &str = "navBarForce";
pub const SLIM_NAV_BAR_KEY: &str = "slimNavBar";
pub const FLOATING_NAV_BAR_KEY: &str = "floatingNavBar";
pub const DESKTOP_WINDOW_BOUNDS_KEY: &str = "desktopWindowBounds";
pub const DESKTOP_PANE_WIDTHS_KEY: &str = "desktopPaneWidths";
pub const DESKTOP_RENDER_BACKEND_KEY: &str = "desktopRenderBackend";
pub const HYPRLAND_MINI_PLAYER_PIN_KEY: &str = "hyprlandMiniPlayerPin";
pub const TASKBAR_PROGRESS_KEY: &str = "taskbarProgress";
pub const GRID_ITEM_SIZE_KEY: &str = "gridItemSize";

// Lyrics
pub const ENABLE_LRCLIB_KEY: &str = "enableLrcLib";
pub const ENABLE_KUGOU_KEY: &str = "enableKuGou";
pub const ENABLE_BETTER_LYRICS_KEY: &str = "enableBetterLyrics";
pub const ENABLE_SIMPMUSIC_KEY: &str = "enableSimpMusic";
pub const ENABLE_YOUTUBE_CAPTIONS_KEY: &str = "enableYouTubeCaptions";
pub const ENABLE_YOUTUBE_MUSIC_LYRICS_KEY: &str = "enableYouTubeMusicLyrics";
pub const LYRICS_WORD_SYNCED_KEY: &str = "lyricsWordSynced";
pub const LYRICS_GLOBAL_OFFSET_MS_KEY: &str = "lyricsGlobalOffsetMs";
pub const LYRICS_PROGRESSIVE_BLUR_KEY: &str = "lyricsProgressiveBlur";
pub const LYRICS_TEXT_POSITION_KEY: &str = "lyricsTextPosition";
pub const LYRICS_TEXT_SIZE_KEY: &str = "lyricsTextSize";
pub const LYRICS_REALTIME_TIMING_KEY: &str = "lyricsRealtimeTiming";
pub const LYRICS_SHARE_STYLE_KEY: &str = "lyricsShareStyle";
pub const LYRICS_BACKGROUND_LINES_KEY: &str = "lyricsBackgroundLines";
pub const LYRICS_SHOW_ORIGINAL_KEY: &str = "lyricsShowOriginal";
pub const LYRICS_ROMANIZE_KEY: &str = "lyricsRomanize";
pub const LYRICS_TRANSLATION_LANG_KEY: &str = "lyricsTranslationLang";

// Library, Home & Content Filters
pub const SONG_SORT_TYPE_KEY: &str = "songSortType";
pub const SONG_SORT_DESCENDING_KEY: &str = "songSortDescending";
pub const ARTIST_SORT_TYPE_KEY: &str = "artistSortType";
pub const ARTIST_SORT_DESCENDING_KEY: &str = "artistSortDescending";
pub const ALBUM_SORT_TYPE_KEY: &str = "albumSortType";
pub const ALBUM_SORT_DESCENDING_KEY: &str = "albumSortDescending";
pub const PLAYLIST_SORT_TYPE_KEY: &str = "playlistSortType";
pub const PLAYLIST_SORT_DESCENDING_KEY: &str = "playlistSortDescending";
pub const ARTIST_FILTER_KEY: &str = "artistFilter";
pub const ALBUM_FILTER_KEY: &str = "albumFilter";
pub const LIBRARY_GRID_COLUMNS_KEY: &str = "libraryGridColumns";
pub const CONTENT_UNDO_HINTS_KEY: &str = "contentUndoHints";
pub const ARTIST_NAME_ALIASES_KEY: &str = "artistNameAliases";
pub const EXPLICIT_ONLY_KEY: &str = "explicitOnly";
pub const HIDE_EXPLICIT_KEY: &str = "hideExplicit";
pub const FILTER_SHORT_SONGS_KEY: &str = "filterShortSongs";
pub const FILTER_NON_MUSICAL_VIDEOS_KEY: &str = "filterNonMusicalVideos";
pub const HIDE_PLAYLIST_RECOMMENDATIONS_KEY: &str = "hidePlaylistRecommendations";
pub const AI_SLOP_BLOCKLIST_KEY: &str = "aiSlopBlocklist";
pub const SKIP_SOUND_PROOF_ARTISTS_KEY: &str = "skipSoundProofArtists";
pub const SPEED_DIAL_PINNED_KEY: &str = "speedDialPinned";

// Integrations & Connected Devices
pub const LISTEN_TOGETHER_ENABLED_KEY: &str = "listenTogetherEnabled";
pub const SPONSOR_BLOCK_ENABLED_KEY: &str = "sponsorBlockEnabled";
pub const LISTENBRAINZ_ENABLED_KEY: &str = "listenBrainzEnabled";
pub const LISTENBRAINZ_TOKEN_KEY: &str = "listenBrainzToken";
pub const TEAL_FM_ENABLED_KEY: &str = "tealFmEnabled";
pub const CAST_ENABLED_KEY: &str = "castEnabled";
pub const DEVICE_CONNECT_ENABLED_KEY: &str = "deviceConnectEnabled";
pub const SENDSPIN_ENABLED_KEY: &str = "sendspinEnabled";
pub const REMOTE_API_ENABLED_KEY: &str = "remoteApiEnabled";
pub const REMOTE_API_MCP_ENABLED_KEY: &str = "remoteApiMcpEnabled";
pub const SENTRY_ENABLED_KEY: &str = "sentryEnabled";
pub const AUTO_UPDATE_CHECK_KEY: &str = "autoUpdateCheck";
pub const SKIPPED_UPDATE_VERSION_KEY: &str = "skippedUpdateVersion";

// Media, Caches & Offline/Backup
pub const OFFLINE_MODE_KEY: &str = "offlineMode";
pub const AUDIO_CACHE_MAX_SIZE_MB_KEY: &str = "audioCacheMaxSizeMb";
pub const IMAGE_CACHE_MAX_SIZE_MB_KEY: &str = "imageCacheMaxSizeMb";
pub const AUTO_BACKUP_SCHEDULE_KEY: &str = "autoBackupSchedule";
pub const DEVTOOLS_ENABLED_KEY: &str = "devtoolsEnabled";
pub const METRO_EASTER_EGG_UNLOCKED_KEY: &str = "metroEasterEggUnlocked";
pub const SUPPORT_PROMPT_DISMISSED_KEY: &str = "supportPromptDismissed";
pub const WRAPPED_CARD_SEEN_KEY: &str = "wrappedCardSeen";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SongSortType {
    #[default]
    CreateDate,
    Name,
    Artist,
    PlayTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ArtistSortType {
    #[default]
    CreateDate,
    Name,
    SongCount,
    PlayTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AlbumSortType {
    #[default]
    CreateDate,
    Name,
    Artist,
    Year,
    SongCount,
    Length,
    PlayTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlaylistSortType {
    #[default]
    CreateDate,
    Name,
    SongCount,
    LastUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ArtistFilter {
    /// Kept as `LIKED` for 13.x backup compatibility even though UI displays "Subscribed".
    #[default]
    Liked,
    Library,
}

impl ArtistFilter {
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Liked => "Subscribed",
            Self::Library => "Library",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AlbumFilter {
    #[default]
    Liked,
    Library,
}
