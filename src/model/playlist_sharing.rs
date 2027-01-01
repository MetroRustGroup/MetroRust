#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistSharing {
    pub is_owner: bool,
    pub is_private: bool,
    pub collaborators: Option<String>,
}
