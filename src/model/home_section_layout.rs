use crate::model::models::YTItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSectionLayout {
    Grid,
    Videos,
    List,
}

pub fn home_section_layout(items: &[YTItem]) -> HomeSectionLayout {
    if !items.is_empty()
        && items
            .iter()
            .all(|i| matches!(i, YTItem::Song(s) if s.is_video_song()))
    {
        HomeSectionLayout::Videos
    } else if !items.is_empty()
        && items.iter().all(|i| {
            matches!(
                i,
                YTItem::Playlist(_) | YTItem::Album(_) | YTItem::Podcast(_) | YTItem::Artist(_)
            )
        })
    {
        HomeSectionLayout::Grid
    } else {
        HomeSectionLayout::List
    }
}
