//! Binary tree of split panes, as in Ghostty's SplitTree. Pure data: the UI
//! renders it and asks it which pane is to the left, how to remove one, etc.

use serde::{Deserialize, Serialize};

pub type PaneId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// Children side by side (⌘D).
    Horizontal,
    /// Children stacked (⌘⇧D).
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Leaf(PaneId),
    Split {
        axis: Axis,
        /// Share of the first child, 0.1 to 0.9.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// A rectangle in a unit square, for geometry-based navigation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

const MIN_RATIO: f32 = 0.1;
const MAX_RATIO: f32 = 0.9;

impl Node {
    /// Panes in reading order (left to right, top to bottom).
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf(p) => *p == id,
            Node::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Splits `target` in two; the new pane goes second (right or below).
    pub fn split(&mut self, target: PaneId, axis: Axis, new: PaneId) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(target)),
                    second: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split(target, axis, new) || second.split(target, axis, new)
            }
        }
    }

    /// Removes a pane; its sibling takes the parent's place. Returns `None`
    /// when the tree is now empty.
    pub fn remove(self, id: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(p) if p == id => None,
            leaf @ Node::Leaf(_) => Some(leaf),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.remove(id), second.remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split {
                    axis,
                    ratio,
                    first: Box::new(a),
                    second: Box::new(b),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    /// Where each pane sits inside `area`.
    pub fn layout(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        self.layout_into(area, &mut out);
        out
    }

    fn layout_into(&self, r: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, r)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = match axis {
                    Axis::Horizontal => {
                        let w = r.w * ratio;
                        (
                            Rect { w, ..r },
                            Rect {
                                x: r.x + w,
                                w: r.w - w,
                                ..r
                            },
                        )
                    }
                    Axis::Vertical => {
                        let h = r.h * ratio;
                        (
                            Rect { h, ..r },
                            Rect {
                                y: r.y + h,
                                h: r.h - h,
                                ..r
                            },
                        )
                    }
                };
                first.layout_into(a, out);
                second.layout_into(b, out);
            }
        }
    }

    /// The pane next to `from` in `dir`: among panes that lie beyond its edge
    /// and overlap it on the other axis, the closest, preferring the one most
    /// aligned with its center.
    pub fn neighbor(&self, from: PaneId, dir: Direction) -> Option<PaneId> {
        const EPS: f32 = 1e-4;
        let rects = self.layout(Rect::UNIT);
        let (_, src) = *rects.iter().find(|(id, _)| *id == from)?;
        let (cx, cy) = src.center();
        rects
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|(id, r)| {
                let (gap, overlap, offset) = match dir {
                    Direction::Left => (
                        src.x - (r.x + r.w),
                        overlaps(src.y, src.h, r.y, r.h),
                        (r.center().1 - cy).abs(),
                    ),
                    Direction::Right => (
                        r.x - (src.x + src.w),
                        overlaps(src.y, src.h, r.y, r.h),
                        (r.center().1 - cy).abs(),
                    ),
                    Direction::Up => (
                        src.y - (r.y + r.h),
                        overlaps(src.x, src.w, r.x, r.w),
                        (r.center().0 - cx).abs(),
                    ),
                    Direction::Down => (
                        r.y - (src.y + src.h),
                        overlaps(src.x, src.w, r.x, r.w),
                        (r.center().0 - cx).abs(),
                    ),
                };
                (gap > -EPS && overlap).then_some((*id, gap, offset))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
            .map(|(id, _, _)| id)
    }

    /// Moves the nearest divider around `id` on the direction's axis, growing
    /// the pane towards `dir` by `step` of its parent split.
    pub fn resize(&mut self, id: PaneId, dir: Direction, step: f32) -> bool {
        self.resize_inner(id, dir, step).unwrap_or(false)
    }

    /// `None`: pane not in this subtree. `Some(done)`: found it.
    fn resize_inner(&mut self, id: PaneId, dir: Direction, step: f32) -> Option<bool> {
        match self {
            Node::Leaf(p) => (*p == id).then_some(false),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let in_first = first.contains(id);
                let child = if in_first { first } else { second };
                if !child.contains(id) {
                    return None;
                }
                if let Some(true) = child.resize_inner(id, dir, step) {
                    return Some(true);
                }
                if *axis != dir.axis() {
                    return Some(false);
                }
                // Growing right/down moves the divider forward.
                let forward = matches!(dir, Direction::Right | Direction::Down);
                let delta = if forward { step } else { -step };
                let new = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                let changed = (new - *ratio).abs() > f32::EPSILON;
                *ratio = new;
                Some(changed)
            }
        }
    }

    /// Puts the divider of the split at `path` (false: first child, true:
    /// second) at `ratio` of its space.
    pub fn set_ratio(&mut self, path: &[bool], new: f32) {
        let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return;
        };
        match path.split_first() {
            None => *ratio = new.clamp(MIN_RATIO, MAX_RATIO),
            Some((false, rest)) => first.set_ratio(rest, new),
            Some((true, rest)) => second.set_ratio(rest, new),
        }
    }

    /// Renames every pane through `f` (for restoring a saved tree).
    pub fn map_ids(&self, f: &impl Fn(PaneId) -> PaneId) -> Node {
        match self {
            Node::Leaf(id) => Node::Leaf(f(*id)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => Node::Split {
                axis: *axis,
                ratio: *ratio,
                first: Box::new(first.map_ids(f)),
                second: Box::new(second.map_ids(f)),
            },
        }
    }

    /// Resets every split to an even share.
    pub fn equalize(&mut self) {
        if let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = 0.5;
            first.equalize();
            second.equalize();
        }
    }
}

fn overlaps(a: f32, a_len: f32, b: f32, b_len: f32) -> bool {
    a < b + b_len - 1e-4 && b < a + a_len - 1e-4
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ┌───┬───┐
    /// │ 1 │ 2 │
    /// │   ├───┤
    /// │   │ 3 │
    /// └───┴───┘
    fn three() -> Node {
        let mut t = Node::Leaf(1);
        assert!(t.split(1, Axis::Horizontal, 2));
        assert!(t.split(2, Axis::Vertical, 3));
        t
    }

    #[test]
    fn a_dragged_divider_moves_only_its_split() {
        let mut t = Node::Leaf(1);
        t.split(1, Axis::Horizontal, 2);
        t.split(2, Axis::Vertical, 3);
        t.set_ratio(&[true], 0.3);
        t.set_ratio(&[], 0.95);
        t.set_ratio(&[false, true], 0.2); // no split there: nothing happens
        let Node::Split { ratio, second, .. } = &t else {
            panic!()
        };
        assert_eq!(*ratio, MAX_RATIO);
        assert!(matches!(**second, Node::Split { ratio, .. } if ratio == 0.3));
    }

    #[test]
    fn split_and_order() {
        let t = three();
        assert_eq!(t.panes(), vec![1, 2, 3]);
        assert!(!three().split(9, Axis::Vertical, 4));
    }

    #[test]
    fn layout_rects() {
        let l = three().layout(Rect::UNIT);
        assert_eq!(
            l[0],
            (
                1,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.5,
                    h: 1.0
                }
            )
        );
        assert_eq!(
            l[1],
            (
                2,
                Rect {
                    x: 0.5,
                    y: 0.0,
                    w: 0.5,
                    h: 0.5
                }
            )
        );
        assert_eq!(
            l[2],
            (
                3,
                Rect {
                    x: 0.5,
                    y: 0.5,
                    w: 0.5,
                    h: 0.5
                }
            )
        );
    }

    #[test]
    fn remove_promotes_sibling() {
        let t = three().remove(2).unwrap();
        assert_eq!(t.panes(), vec![1, 3]);
        let t = t.remove(1).unwrap();
        assert_eq!(t, Node::Leaf(3));
        assert_eq!(t.remove(3), None);
    }

    #[test]
    fn neighbors_by_geometry() {
        let t = three();
        assert_eq!(t.neighbor(1, Direction::Right), Some(2));
        assert_eq!(t.neighbor(3, Direction::Left), Some(1));
        assert_eq!(t.neighbor(2, Direction::Down), Some(3));
        assert_eq!(t.neighbor(3, Direction::Up), Some(2));
        assert_eq!(t.neighbor(1, Direction::Left), None);
        assert_eq!(t.neighbor(2, Direction::Up), None);
    }

    #[test]
    fn resize_moves_nearest_matching_divider() {
        let mut t = three();
        // Pane 3 growing up moves the 2|3 divider.
        assert!(t.resize(3, Direction::Up, 0.1));
        let l = t.layout(Rect::UNIT);
        assert!((l[1].1.h - 0.4).abs() < 1e-5);
        // Pane 3 growing left moves the outer 1|(2,3) divider.
        assert!(t.resize(3, Direction::Left, 0.1));
        let l = t.layout(Rect::UNIT);
        assert!((l[0].1.w - 0.4).abs() < 1e-5);
        // Clamped at the edge.
        for _ in 0..20 {
            t.resize(3, Direction::Left, 0.1);
        }
        let l = t.layout(Rect::UNIT);
        assert!((l[0].1.w - 0.1).abs() < 1e-5);
        t.equalize();
        assert_eq!(t, three());
    }

    #[test]
    fn map_ids_swaps_without_collisions() {
        let t = three().map_ids(&|id| 4 - id);
        assert_eq!(t.panes(), vec![3, 2, 1]);
    }

    #[test]
    fn serializes_round_trip() {
        let t = three();
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Node>(&json).unwrap(), t);
    }

    #[test]
    fn single_pane_cannot_resize() {
        let mut t = Node::Leaf(1);
        assert!(!t.resize(1, Direction::Left, 0.1));
    }
}
