use std::collections::HashSet;

pub fn move_selection<T: Clone>(
    items: &[T],
    from: usize,
    to: usize,
    selected_indices: &HashSet<usize>,
) -> Vec<T> {
    if from >= items.len() || to >= items.len() || from == to {
        return items.to_vec();
    }
    let moving: HashSet<usize> = if selected_indices.contains(&from) {
        selected_indices
            .iter()
            .copied()
            .filter(|&i| i < items.len())
            .collect()
    } else {
        HashSet::from([from])
    };
    if moving.contains(&to) {
        return items.to_vec();
    }
    let mut remaining: Vec<usize> = (0..items.len()).filter(|i| !moving.contains(i)).collect();
    let Some(pos_of_to) = remaining.iter().position(|&i| i == to) else {
        return items.to_vec();
    };
    let dest = pos_of_to + usize::from(from < to);
    let moving_ordered: Vec<usize> = (0..items.len()).filter(|i| moving.contains(i)).collect();
    remaining.splice(dest..dest, moving_ordered);
    remaining.into_iter().map(|i| items[i].clone()).collect()
}

pub fn selection_reorder_moves<T: Eq + std::hash::Hash + Clone>(
    original: &[T],
    reordered: &[T],
    moving: &HashSet<T>,
) -> Vec<(usize, usize)> {
    let mut current = original.to_vec();
    let mut moves = Vec::new();
    for index in (0..reordered.len()).rev() {
        let item = &reordered[index];
        if !moving.contains(item) {
            continue;
        }
        let Some(from) = current.iter().position(|x| x == item) else {
            return Vec::new();
        };
        let removed = current.remove(from);
        let to = reordered
            .get(index + 1)
            .and_then(|next| current.iter().position(|x| x == next))
            .unwrap_or(current.len());
        current.insert(to, removed);
        if from != to {
            moves.push((from, to));
        }
    }
    moves
}
