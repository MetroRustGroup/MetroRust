//! UI measurements and adaptive grid/layout helpers matching Metrolist `Dimensions.kt`.

pub const MINI_PLAYER_HEIGHT: f32 = 64.0;
pub const MODERN_MINI_PLAYER_HEIGHT: f32 = 66.0;
pub const QUEUE_PEEK_HEIGHT: f32 = 64.0;

pub const LIST_ITEM_HEIGHT: f32 = 64.0;
pub const LIST_THUMBNAIL_SIZE: f32 = 48.0;
pub const GRID_THUMBNAIL_HEIGHT: f32 = 128.0;
pub const SMALL_GRID_THUMBNAIL_HEIGHT: f32 = 104.0;
pub const SPEED_DIAL_TARGET_ITEM_SIZE: f32 = 160.0;
pub const THUMBNAIL_CORNER_RADIUS: f32 = 4.0;

pub const GRID_TILE_SPACING: f32 = 6.0;
pub const GRID_ROW_SPACING: f32 = 12.0;
pub const GRID_SCREEN_PADDING: f32 = 16.0;
pub const GRID_CAPTION_SAFE_SPACE: f32 = 8.0;

pub const CAROUSEL_ITEM_SIZE: f32 = 115.0;
pub const CAROUSEL_ITEM_SPACING: f32 = 5.0;
pub const CAROUSEL_ITEM_CORNER_RADIUS: f32 = 12.0;

pub const NAV_RAIL_EXPANDED_WIDTH: f32 = 220.0;
pub const NAV_RAIL_COLLAPSED_WIDTH: f32 = 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridItemSize {
    Small,
    Big,
}

impl GridItemSize {
    pub const fn thumbnail_height(self) -> f32 {
        match self {
            Self::Small => SMALL_GRID_THUMBNAIL_HEIGHT,
            Self::Big => GRID_THUMBNAIL_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedDialLayout {
    pub columns: usize,
    pub rows: usize,
    pub item_size: f32,
}

pub fn modern_mini_player_height(font_scale: f32) -> f32 {
    let scaled = 42.0 + 24.0 * font_scale.max(1.0);
    scaled.max(MODERN_MINI_PLAYER_HEIGHT)
}

pub fn classic_mini_player_height(font_scale: f32) -> f32 {
    let scaled = 40.0 + 24.0 * font_scale.max(1.0);
    scaled.max(MINI_PLAYER_HEIGHT)
}

pub fn grid_caption_height(large_text: bool) -> f32 {
    if large_text {
        40.0 + GRID_CAPTION_SAFE_SPACE
    } else {
        22.0 + GRID_CAPTION_SAFE_SPACE
    }
}

pub fn speed_dial_layout(available_width: f32, size: GridItemSize) -> SpeedDialLayout {
    let scale = size.thumbnail_height() / GRID_THUMBNAIL_HEIGHT;
    let target = SPEED_DIAL_TARGET_ITEM_SIZE * scale;
    let min_cols = match size {
        GridItemSize::Big => 3,
        GridItemSize::Small => 4,
    };

    let raw_cols = ((available_width + GRID_TILE_SPACING) / (target + GRID_TILE_SPACING))
        .floor()
        .max(1.0) as usize;
    let columns = raw_cols.max(min_cols);
    let rows = if columns >= 6 {
        1
    } else if columns >= 4 {
        2
    } else {
        3
    };
    let item_size =
        ((available_width - (columns.saturating_sub(1) as f32) * GRID_TILE_SPACING) / columns as f32)
            .max(64.0);

    SpeedDialLayout {
        columns,
        rows,
        item_size,
    }
}

pub fn grid_tile_columns(available_width: f32, size: GridItemSize) -> usize {
    let target = size.thumbnail_height();
    let cols = ((available_width + GRID_TILE_SPACING) / (target + GRID_TILE_SPACING))
        .floor() as usize;
    cols.max(1)
}

pub fn grid_tile_size(available_width: f32, size: GridItemSize) -> f32 {
    let cols = grid_tile_columns(available_width, size);
    ((available_width - (cols.saturating_sub(1) as f32) * GRID_TILE_SPACING) / cols as f32)
        .max(1.0)
}

pub fn current_grid_thumbnail_height(window_width: f32, size: GridItemSize) -> f32 {
    if window_width <= 0.0 {
        return size.thumbnail_height();
    }
    let usable = (window_width - 2.0 * GRID_SCREEN_PADDING).max(size.thumbnail_height());
    grid_tile_size(usable, size)
}

/// Splits `total_px` across `columns` with `spacing_px`, handing remainder +1px to leading columns.
pub fn split_cells(total_px: i32, columns: usize, spacing_px: i32) -> Vec<i32> {
    let cols = columns.max(1);
    let total_spacing = spacing_px * (cols as i32 - 1);
    let available = (total_px - total_spacing).max(0);
    let base = available / cols as i32;
    let rem = available % cols as i32;
    (0..cols)
        .map(|i| base + if (i as i32) < rem { 1 } else { 0 })
        .collect()
}

/// Packs ~160dp tiles with a floor of 2 columns (matching `SectionGridCells`).
pub fn section_grid_cells(total_px: i32, spacing_px: i32) -> Vec<i32> {
    let target = SPEED_DIAL_TARGET_ITEM_SIZE as i32;
    let cols = ((total_px + spacing_px) / (target + spacing_px).max(1)).max(2) as usize;
    split_cells(total_px, cols, spacing_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_cells_distributes_remainder_evenly() {
        let cells = split_cells(100, 3, 2);
        // available = 100 - 4 = 96 -> 32, 32, 32
        assert_eq!(cells, vec![32, 32, 32]);

        let odd = split_cells(101, 3, 2);
        // available = 97 -> 33, 32, 32
        assert_eq!(odd, vec![33, 32, 32]);
    }

    #[test]
    fn speed_dial_columns_and_rows() {
        let layout = speed_dial_layout(1000.0, GridItemSize::Big);
        assert!(layout.columns >= 6);
        assert_eq!(layout.rows, 1);
    }
}
