use crate::{graphics::Rect, View, ViewId};
use slotmap::SlotMap;
use std::collections::HashSet;

// the dimensions are recomputed on window resize/tree change.
//
#[derive(Debug)]
pub struct Tree {
    root: ViewId,
    // (container, index inside the container)
    pub focus: ViewId,
    // fullscreen: bool,
    area: Rect,

    // used for traversals
    stack: Vec<(ViewId, Rect)>,
}

#[derive(Debug)]
pub struct Node {
    parent: ViewId,
    pub(crate) content: Content,
}

#[derive(Debug)]
pub enum Content {
    View(Box<View>),
    Container(Box<Container>),
}

impl Node {
    pub fn container(layout: Layout) -> Self {
        Self {
            parent: ViewId::default(),
            content: Content::Container(Box::new(Container::new(layout))),
        }
    }

    pub fn view(view: View) -> Self {
        Self {
            parent: ViewId::default(),
            content: Content::View(Box::new(view)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Horizontal,
    Vertical,
    // could explore stacked/tabbed
}

#[derive(Debug, Clone, Copy)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug)]
pub struct Container {
    layout: Layout,
    children: Vec<ViewId>,
    area: Rect,
}

impl Container {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            children: Vec::new(),
            area: Rect::default(),
        }
    }
}

impl Default for Container {
    fn default() -> Self {
        Self::new(Layout::Vertical)
    }
}

fn push_child_areas(
    layout: Layout,
    area: Rect,
    children: &[ViewId],
    nodes: &SlotMap<ViewId, Node>,
    stack: &mut Vec<(ViewId, Rect)>,
) {
    let len = children.len();
    match layout {
        Layout::Horizontal => {
            let equal_height = area.height / len as u16;
            let limits: Vec<_> = children
                .iter()
                .map(|child| match &nodes[*child].content {
                    Content::View(view) => view.max_height.filter(|max| *max < equal_height),
                    Content::Container(_) => None,
                })
                .collect();
            // The children without a limit share the remaining height. The last one of them also
            // takes what is left because we can get uneven space from rounding.
            let last_flexible = limits.iter().rposition(Option::is_none);
            let (limits, last_flexible) = match last_flexible {
                Some(last) => (limits, last),
                // There is nothing else to fill the area.
                None => (vec![None; len], len - 1),
            };
            let limited: u16 = limits.iter().flatten().sum();
            let flexible = limits.iter().filter(|limit| limit.is_none()).count() as u16;
            let height = (area.height - limited) / flexible;
            let remainder = (area.height - limited) % flexible;
            let mut child_y = area.y;

            for (i, (child, limit)) in children.iter().zip(limits).enumerate() {
                let mut child_height = limit.unwrap_or(height);
                if i == last_flexible {
                    child_height += remainder;
                }
                stack.push((*child, Rect::new(area.x, child_y, area.width, child_height)));
                child_y += child_height;
            }
        }
        Layout::Vertical => {
            let len_u16 = len as u16;

            let inner_gap = 1u16;
            let total_gap = inner_gap * len_u16.saturating_sub(2);

            let used_area = area.width.saturating_sub(total_gap);
            let width = used_area / len_u16;

            let mut child_x = area.x;

            for (i, child) in children.iter().enumerate() {
                let mut child_area = Rect::new(child_x, area.y, width, area.height);
                child_x += width + inner_gap;

                // last child takes the remaining width because we can get uneven
                // space from rounding
                if i == len - 1 {
                    child_area.width = (area.x + area.width).saturating_sub(child_area.x);
                }

                stack.push((*child, child_area));
            }
        }
    }
}

impl Tree {
    pub fn new(area: Rect, nodes: &mut SlotMap<ViewId, Node>) -> Self {
        let root = Node::container(Layout::Vertical);

        let root = nodes.insert(root);

        // root is it's own parent
        nodes[root].parent = root;

        Self {
            root,
            focus: root,
            // fullscreen: false,
            area,
            stack: Vec::new(),
        }
    }

    pub fn insert(&mut self, view: View, nodes: &mut SlotMap<ViewId, Node>) -> ViewId {
        let focus = self.focus;
        let parent = nodes[focus].parent;
        let mut node = Node::view(view);
        node.parent = parent;
        let node = nodes.insert(node);
        match &mut nodes[node].content {
            Content::View(v) => v.id = node,
            _ => unreachable!(),
        }

        let container = match &mut nodes[parent] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        };

        // insert node after the current item if there is children already
        let pos = if container.children.is_empty() {
            0
        } else {
            let pos = container
                .children
                .iter()
                .position(|&child| child == focus)
                .unwrap();
            pos + 1
        };

        container.children.insert(pos, node);
        // focus the new node
        self.focus = node;

        // recalculate all the sizes
        self.recalculate(nodes);

        node
    }

    pub fn split(
        &mut self,
        view: View,
        layout: Layout,
        nodes: &mut SlotMap<ViewId, Node>,
    ) -> ViewId {
        let focus = self.focus;
        let parent = nodes[focus].parent;

        let node = Node::view(view);
        let node = nodes.insert(node);
        match &mut nodes[node].content {
            Content::View(v) => v.id = node,
            _ => unreachable!(),
        }

        let container = match &mut nodes[parent] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        };
        if container.layout == layout {
            // insert node after the current item if there is children already
            let pos = if container.children.is_empty() {
                0
            } else {
                let pos = container
                    .children
                    .iter()
                    .position(|&child| child == focus)
                    .unwrap();
                pos + 1
            };
            container.children.insert(pos, node);
            nodes[node].parent = parent;
        } else {
            let mut split = Node::container(layout);
            split.parent = parent;
            let split = nodes.insert(split);

            let container = match &mut nodes[split] {
                Node {
                    content: Content::Container(container),
                    ..
                } => container,
                _ => unreachable!(),
            };
            container.children.push(focus);
            container.children.push(node);
            nodes[focus].parent = split;
            nodes[node].parent = split;

            let container = match &mut nodes[parent] {
                Node {
                    content: Content::Container(container),
                    ..
                } => container,
                _ => unreachable!(),
            };

            let pos = container
                .children
                .iter()
                .position(|&child| child == focus)
                .unwrap();

            // replace focus on parent with split
            container.children[pos] = split;
        }

        // focus the new node
        self.focus = node;

        // recalculate all the sizes
        self.recalculate(nodes);

        node
    }

    /// Get a mutable reference to a [Container] by index.
    /// # Panics
    /// Panics if `index` is not in self.nodes, or if the node's content is not a [Content::Container].
    fn container_mut(nodes: &mut SlotMap<ViewId, Node>, index: ViewId) -> &mut Container {
        match &mut nodes[index] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        }
    }

    fn remove_or_replace(
        nodes: &mut SlotMap<ViewId, Node>,
        child: ViewId,
        replacement: Option<ViewId>,
    ) {
        let parent = nodes[child].parent;

        nodes.remove(child);

        let container = Self::container_mut(nodes, parent);
        let pos = container
            .children
            .iter()
            .position(|&item| item == child)
            .unwrap();

        if let Some(new) = replacement {
            container.children[pos] = new;
            nodes[new].parent = parent;
        } else {
            container.children.remove(pos);
        }
    }

    pub fn remove(&mut self, nodes: &mut SlotMap<ViewId, Node>, index: ViewId) {
        if self.focus == index {
            // focus on something else
            self.focus = self.prev(nodes);
        }

        let parent = nodes[index].parent;
        let parent_is_root = parent == self.root;

        Self::remove_or_replace(nodes, index, None);

        let parent_container = Self::container_mut(nodes, parent);
        if parent_container.children.len() == 1 && !parent_is_root {
            // Lets merge the only child back to its grandparent so that Views
            // are equally spaced.
            let sibling = parent_container.children.pop().unwrap();
            Self::remove_or_replace(nodes, parent, Some(sibling));
        }

        self.recalculate(nodes)
    }

    pub fn remove_all(&self, nodes: &mut SlotMap<ViewId, Node>) {
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let Some(node) = nodes.get(id) else {
                continue;
            };
            if let Content::Container(c) = &node.content {
                stack.extend(c.children.iter().copied());
            }
            nodes.remove(id);
        }
    }

    fn view_ids(&self, nodes: &SlotMap<ViewId, Node>) -> Vec<ViewId> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let Some(node) = nodes.get(id) else {
                continue;
            };
            match &node.content {
                Content::View(_) => out.push(id),
                Content::Container(c) => stack.extend(c.children.iter().rev().copied()),
            }
        }
        out
    }

    pub fn views<'a>(
        &'a self,
        nodes: &'a SlotMap<ViewId, Node>,
    ) -> impl Iterator<Item = (&'a View, bool)> + 'a {
        let focus = self.focus;
        let mut out = Vec::new();
        for id in self.view_ids(nodes) {
            let view = match &nodes[id].content {
                Content::View(v) => v.as_ref(),
                _ => unreachable!(),
            };
            out.push((view, focus == id));
        }
        out.into_iter()
    }

    pub fn views_mut<'a>(
        &'a self,
        nodes: &'a mut SlotMap<ViewId, Node>,
    ) -> impl Iterator<Item = (&'a mut View, bool)> + 'a {
        let ids: HashSet<ViewId> = self.view_ids(nodes).into_iter().collect();
        let focus = self.focus;
        nodes.iter_mut().filter_map(move |(key, node)| {
            if !ids.contains(&key) {
                return None;
            }
            match &mut node.content {
                Content::View(v) => Some((v.as_mut(), focus == key)),
                _ => None,
            }
        })
    }

    /// Get reference to a [View] by index.
    /// # Panics
    ///
    /// Panics if `index` is not in this tree, or if node is not a view.
    pub fn get<'a>(&self, nodes: &'a SlotMap<ViewId, Node>, index: ViewId) -> &'a View {
        self.try_get(nodes, index).unwrap()
    }

    /// Try to get reference to a [View] by index.
    ///
    /// Returns None if view is not in this tree.
    pub fn try_get<'a>(&self, nodes: &'a SlotMap<ViewId, Node>, index: ViewId) -> Option<&'a View> {
        if !self.contains(nodes, index) {
            return None;
        }
        match nodes.get(index)? {
            Node {
                content: Content::View(view),
                ..
            } => Some(view),
            _ => None,
        }
    }

    /// Get a mutable reference to a [View] by index.
    /// # Panics
    ///
    /// Panics if `index` is not a view.
    pub fn get_mut<'a>(&self, nodes: &'a mut SlotMap<ViewId, Node>, index: ViewId) -> &'a mut View {
        match &mut nodes[index] {
            Node {
                content: Content::View(view),
                ..
            } => view,
            _ => unreachable!(),
        }
    }

    /// Check if this tree contains the node (tree membership, not arena existence).
    pub fn contains(&self, nodes: &SlotMap<ViewId, Node>, mut index: ViewId) -> bool {
        loop {
            let Some(node) = nodes.get(index) else {
                return false;
            };
            if index == self.root {
                return true;
            }
            let parent = node.parent;
            if parent == index {
                return false;
            }
            index = parent;
        }
    }

    pub fn is_empty(&self, nodes: &SlotMap<ViewId, Node>) -> bool {
        match &nodes[self.root] {
            Node {
                content: Content::Container(container),
                ..
            } => container.children.is_empty(),
            _ => unreachable!(),
        }
    }

    pub fn resize(&mut self, area: Rect, nodes: &mut SlotMap<ViewId, Node>) -> bool {
        if self.area != area {
            self.area = area;
            self.recalculate(nodes);
            return true;
        }
        false
    }

    pub fn recalculate(&mut self, nodes: &mut SlotMap<ViewId, Node>) {
        if self.is_empty(nodes) {
            // There are no more views, so the tree should focus itself again.
            self.focus = self.root;

            return;
        }

        self.stack.push((self.root, self.area));

        // take the area
        // fetch the node
        // a) node is view, give it whole area
        // b) node is container, calculate areas for each child and push them on the stack

        while let Some((key, area)) = self.stack.pop() {
            if let Content::Container(container) = &nodes[key].content {
                push_child_areas(
                    container.layout,
                    area,
                    &container.children,
                    nodes,
                    &mut self.stack,
                );
            }

            match &mut nodes[key].content {
                Content::View(view) => view.area = area, // TODO: call f()
                Content::Container(container) => container.area = area,
            }
        }
    }

    /// Compute `(view_id, rect, is_focused)` for every view in the tree
    /// laid out inside `area`, without mutating any node or view.
    pub fn layout_views(
        &self,
        area: Rect,
        nodes: &SlotMap<ViewId, Node>,
    ) -> Vec<(ViewId, Rect, bool)> {
        if self.is_empty(nodes) {
            return Vec::new();
        }

        let mut stack = vec![(self.root, area)];
        let mut out = Vec::new();

        while let Some((key, node_area)) = stack.pop() {
            match &nodes[key].content {
                Content::View(view) => {
                    out.push((view.id, node_area, view.id == self.focus));
                }
                Content::Container(container) => {
                    push_child_areas(
                        container.layout,
                        node_area,
                        &container.children,
                        nodes,
                        &mut stack,
                    );
                }
            }
        }

        out
    }

    pub fn traverse<'a>(&'a self, nodes: &'a SlotMap<ViewId, Node>) -> Traverse<'a> {
        Traverse::new(self, nodes)
    }

    // Finds the split in the given direction if it exists
    pub fn find_split_in_direction(
        &self,
        nodes: &SlotMap<ViewId, Node>,
        id: ViewId,
        direction: Direction,
    ) -> Option<ViewId> {
        let parent = nodes[id].parent;
        // Base case, we found the root of the tree
        if parent == id {
            return None;
        }
        // Parent must always be a container
        let parent_container = match &nodes[parent].content {
            Content::Container(container) => container,
            Content::View(_) => unreachable!(),
        };

        match (direction, parent_container.layout) {
            (Direction::Up, Layout::Vertical)
            | (Direction::Left, Layout::Horizontal)
            | (Direction::Right, Layout::Horizontal)
            | (Direction::Down, Layout::Vertical) => {
                // The desired direction of movement is not possible within
                // the parent container so the search must continue closer to
                // the root of the split tree.
                self.find_split_in_direction(nodes, parent, direction)
            }
            (Direction::Up, Layout::Horizontal)
            | (Direction::Down, Layout::Horizontal)
            | (Direction::Left, Layout::Vertical)
            | (Direction::Right, Layout::Vertical) => {
                // It's possible to move in the desired direction within
                // the parent container so an attempt is made to find the
                // correct child.
                match self.find_child(nodes, id, &parent_container.children, direction) {
                    // Child is found, search is ended
                    Some(id) => Some(id),
                    // A child is not found. This could be because of either two scenarios
                    // 1. Its not possible to move in the desired direction, and search should end
                    // 2. A layout like the following with focus at X and desired direction Right
                    // | _ | x |   |
                    // | _ _ _ |   |
                    // | _ _ _ |   |
                    // The container containing X ends at X so no rightward movement is possible
                    // however there still exists another view/container to the right that hasn't
                    // been explored. Thus another search is done here in the parent container
                    // before concluding it's not possible to move in the desired direction.
                    None => self.find_split_in_direction(nodes, parent, direction),
                }
            }
        }
    }

    fn find_child(
        &self,
        nodes: &SlotMap<ViewId, Node>,
        id: ViewId,
        children: &[ViewId],
        direction: Direction,
    ) -> Option<ViewId> {
        let mut child_id = match direction {
            // index wise in the child list the Up and Left represents a -1
            // thus reversed iterator.
            Direction::Up | Direction::Left => children
                .iter()
                .rev()
                .skip_while(|i| **i != id)
                .copied()
                .nth(1)?,
            // Down and Right => +1 index wise in the child list
            Direction::Down | Direction::Right => {
                children.iter().skip_while(|i| **i != id).copied().nth(1)?
            }
        };
        let (current_x, current_y) = match &nodes[self.focus].content {
            Content::View(current_view) => (current_view.area.left(), current_view.area.top()),
            Content::Container(_) => unreachable!(),
        };

        // If the child is a container the search finds the closest container child
        // visually based on screen location.
        while let Content::Container(container) = &nodes[child_id].content {
            match (direction, container.layout) {
                (_, Layout::Vertical) => {
                    // find closest split based on x because y is irrelevant
                    // in a vertical container (and already correct based on previous search)
                    child_id = *container.children.iter().min_by_key(|id| {
                        let x = match &nodes[**id].content {
                            Content::View(view) => view.area.left(),
                            Content::Container(container) => container.area.left(),
                        };
                        (current_x as i16 - x as i16).abs()
                    })?;
                }
                (_, Layout::Horizontal) => {
                    // find closest split based on y because x is irrelevant
                    // in a horizontal container (and already correct based on previous search)
                    child_id = *container.children.iter().min_by_key(|id| {
                        let y = match &nodes[**id].content {
                            Content::View(view) => view.area.top(),
                            Content::Container(container) => container.area.top(),
                        };
                        (current_y as i16 - y as i16).abs()
                    })?;
                }
            }
        }
        Some(child_id)
    }

    pub fn prev(&self, nodes: &SlotMap<ViewId, Node>) -> ViewId {
        let mut views = self
            .traverse(nodes)
            .rev()
            .skip_while(|&(id, _view)| id != self.focus)
            .skip(1);
        if let Some((id, _)) = views.next() {
            id
        } else {
            let (key, _) = self.traverse(nodes).next_back().unwrap();
            key
        }
    }

    pub fn next(&self, nodes: &SlotMap<ViewId, Node>) -> ViewId {
        let mut views = self
            .traverse(nodes)
            .skip_while(|&(id, _view)| id != self.focus)
            .skip(1);
        if let Some((id, _)) = views.next() {
            id
        } else {
            let (key, _) = self.traverse(nodes).next().unwrap();
            key
        }
    }

    pub fn transpose(&mut self, nodes: &mut SlotMap<ViewId, Node>) {
        let focus = self.focus;
        let parent = nodes[focus].parent;
        if let Content::Container(container) = &mut nodes[parent].content {
            container.layout = match container.layout {
                Layout::Vertical => Layout::Horizontal,
                Layout::Horizontal => Layout::Vertical,
            };
            self.recalculate(nodes);
        }
    }

    pub fn swap_split_in_direction(
        &mut self,
        nodes: &mut SlotMap<ViewId, Node>,
        direction: Direction,
    ) -> Option<()> {
        let focus = self.focus;
        let target = self.find_split_in_direction(nodes, focus, direction)?;
        let focus_parent = nodes[focus].parent;
        let target_parent = nodes[target].parent;

        if focus_parent == target_parent {
            let parent = focus_parent;
            let [parent, focus, target] = nodes.get_disjoint_mut([parent, focus, target])?;
            match (&mut parent.content, &mut focus.content, &mut target.content) {
                (
                    Content::Container(parent),
                    Content::View(focus_view),
                    Content::View(target_view),
                ) => {
                    let focus_pos = parent.children.iter().position(|id| focus_view.id == *id)?;
                    let target_pos = parent
                        .children
                        .iter()
                        .position(|id| target_view.id == *id)?;
                    // swap node positions so that traversal order is kept
                    parent.children[focus_pos] = target_view.id;
                    parent.children[target_pos] = focus_view.id;
                    // swap area so that views rendered at the correct location
                    std::mem::swap(&mut focus_view.area, &mut target_view.area);

                    Some(())
                }
                _ => unreachable!(),
            }
        } else {
            let [focus_parent, target_parent, focus, target] =
                nodes.get_disjoint_mut([focus_parent, target_parent, focus, target])?;
            match (
                &mut focus_parent.content,
                &mut target_parent.content,
                &mut focus.content,
                &mut target.content,
            ) {
                (
                    Content::Container(focus_parent),
                    Content::Container(target_parent),
                    Content::View(focus_view),
                    Content::View(target_view),
                ) => {
                    let focus_pos = focus_parent
                        .children
                        .iter()
                        .position(|id| focus_view.id == *id)?;
                    let target_pos = target_parent
                        .children
                        .iter()
                        .position(|id| target_view.id == *id)?;
                    // re-parent target and focus nodes
                    std::mem::swap(
                        &mut focus_parent.children[focus_pos],
                        &mut target_parent.children[target_pos],
                    );
                    std::mem::swap(&mut focus.parent, &mut target.parent);
                    // swap area so that views rendered at the correct location
                    std::mem::swap(&mut focus_view.area, &mut target_view.area);

                    Some(())
                }
                _ => unreachable!(),
            }
        }
    }

    pub fn area(&self) -> Rect {
        self.area
    }
}

#[derive(Debug)]
pub struct Traverse<'a> {
    nodes: &'a SlotMap<ViewId, Node>,
    stack: Vec<ViewId>,
}

impl<'a> Traverse<'a> {
    fn new(tree: &'a Tree, nodes: &'a SlotMap<ViewId, Node>) -> Self {
        Self {
            nodes,
            stack: vec![tree.root],
        }
    }
}

impl<'a> Iterator for Traverse<'a> {
    type Item = (ViewId, &'a View);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let key = self.stack.pop()?;
            let node = self.nodes.get(key)?;
            match &node.content {
                Content::View(view) => return Some((key, view.as_ref())),
                Content::Container(container) => {
                    self.stack.extend(container.children.iter().rev());
                }
            }
        }
    }
}

impl DoubleEndedIterator for Traverse<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            let key = self.stack.pop()?;
            let node = self.nodes.get(key)?;
            match &node.content {
                Content::View(view) => return Some((key, view.as_ref())),
                Content::Container(container) => {
                    self.stack.extend(container.children.iter());
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::editor::GutterConfig;
    use crate::DocumentId;

    #[test]
    fn find_split_in_direction() {
        let mut nodes = SlotMap::with_key();
        let mut tree = Tree::new(
            Rect {
                x: 0,
                y: 0,
                width: 180,
                height: 80,
            },
            &mut nodes,
        );
        let mut view = View::new(DocumentId::default(), GutterConfig::default());
        view.area = Rect::new(0, 0, 180, 80);
        tree.insert(view, &mut nodes);

        let l0 = tree.focus;
        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);
        let r0 = tree.focus;

        tree.focus = l0;
        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Horizontal, &mut nodes);
        let l1 = tree.focus;

        tree.focus = l0;
        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);

        // Tree in test
        // | L0  | L2 |    |
        // |    L1    | R0 |
        let l2 = tree.focus;
        assert_eq!(
            Some(l0),
            tree.find_split_in_direction(&nodes, l2, Direction::Left)
        );
        assert_eq!(
            Some(l1),
            tree.find_split_in_direction(&nodes, l2, Direction::Down)
        );
        assert_eq!(
            Some(r0),
            tree.find_split_in_direction(&nodes, l2, Direction::Right)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, l2, Direction::Up)
        );

        tree.focus = l1;
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, l1, Direction::Left)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, l1, Direction::Down)
        );
        assert_eq!(
            Some(r0),
            tree.find_split_in_direction(&nodes, l1, Direction::Right)
        );
        assert_eq!(
            Some(l0),
            tree.find_split_in_direction(&nodes, l1, Direction::Up)
        );

        tree.focus = l0;
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, l0, Direction::Left)
        );
        assert_eq!(
            Some(l1),
            tree.find_split_in_direction(&nodes, l0, Direction::Down)
        );
        assert_eq!(
            Some(l2),
            tree.find_split_in_direction(&nodes, l0, Direction::Right)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, l0, Direction::Up)
        );

        tree.focus = r0;
        assert_eq!(
            Some(l2),
            tree.find_split_in_direction(&nodes, r0, Direction::Left)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, r0, Direction::Down)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, r0, Direction::Right)
        );
        assert_eq!(
            None,
            tree.find_split_in_direction(&nodes, r0, Direction::Up)
        );
    }

    #[test]
    fn swap_split_in_direction() {
        let mut nodes = SlotMap::with_key();
        let mut tree = Tree::new(
            Rect {
                x: 0,
                y: 0,
                width: 180,
                height: 80,
            },
            &mut nodes,
        );

        let doc_l0 = DocumentId::default();
        let mut view = View::new(doc_l0, GutterConfig::default());
        view.area = Rect::new(0, 0, 180, 80);
        tree.insert(view, &mut nodes);

        let l0 = tree.focus;

        let doc_r0 = DocumentId::default();
        let view = View::new(doc_r0, GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);
        let r0 = tree.focus;

        tree.focus = l0;

        let doc_l1 = DocumentId::default();
        let view = View::new(doc_l1, GutterConfig::default());
        tree.split(view, Layout::Horizontal, &mut nodes);
        let l1 = tree.focus;

        tree.focus = l0;

        let doc_l2 = DocumentId::default();
        let view = View::new(doc_l2, GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);
        let l2 = tree.focus;

        // Views in test
        // | L0  | L2 |    |
        // |    L1    | R0 |

        // Document IDs in test
        // | l0  | l2 |    |
        // |    l1    | r0 |

        fn doc_id(nodes: &SlotMap<ViewId, Node>, view_id: ViewId) -> Option<DocumentId> {
            if let Content::View(view) = &nodes[view_id].content {
                Some(view.doc)
            } else {
                None
            }
        }

        tree.focus = l0;
        // `*` marks the view in focus from view table (here L0)
        // | l0*  | l2 |    |
        // |    l1     | r0 |
        tree.swap_split_in_direction(&mut nodes, Direction::Down);
        // | l1   | l2 |    |
        // |    l0*    | r0 |
        assert_eq!(tree.focus, l0);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l1), Some(doc_l0));
        assert_eq!(doc_id(&nodes, l2), Some(doc_l2));
        assert_eq!(doc_id(&nodes, r0), Some(doc_r0));

        tree.swap_split_in_direction(&mut nodes, Direction::Right);

        // | l1  | l2 |     |
        // |    r0    | l0* |
        assert_eq!(tree.focus, l0);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l1), Some(doc_r0));
        assert_eq!(doc_id(&nodes, l2), Some(doc_l2));
        assert_eq!(doc_id(&nodes, r0), Some(doc_l0));

        // cannot swap, nothing changes
        tree.swap_split_in_direction(&mut nodes, Direction::Up);
        // | l1  | l2 |     |
        // |    r0    | l0* |
        assert_eq!(tree.focus, l0);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l1), Some(doc_r0));
        assert_eq!(doc_id(&nodes, l2), Some(doc_l2));
        assert_eq!(doc_id(&nodes, r0), Some(doc_l0));

        // cannot swap, nothing changes
        tree.swap_split_in_direction(&mut nodes, Direction::Down);
        // | l1  | l2 |     |
        // |    r0    | l0* |
        assert_eq!(tree.focus, l0);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l1), Some(doc_r0));
        assert_eq!(doc_id(&nodes, l2), Some(doc_l2));
        assert_eq!(doc_id(&nodes, r0), Some(doc_l0));

        tree.focus = l2;
        // | l1  | l2* |    |
        // |    r0     | l0 |

        tree.swap_split_in_direction(&mut nodes, Direction::Down);
        // | l1  | r0  |    |
        // |    l2*    | l0 |
        assert_eq!(tree.focus, l2);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l1), Some(doc_l2));
        assert_eq!(doc_id(&nodes, l2), Some(doc_r0));
        assert_eq!(doc_id(&nodes, r0), Some(doc_l0));

        tree.swap_split_in_direction(&mut nodes, Direction::Up);
        // | l2* | r0 |    |
        // |    l1    | l0 |
        assert_eq!(tree.focus, l2);
        assert_eq!(doc_id(&nodes, l0), Some(doc_l2));
        assert_eq!(doc_id(&nodes, l1), Some(doc_l1));
        assert_eq!(doc_id(&nodes, l2), Some(doc_r0));
        assert_eq!(doc_id(&nodes, r0), Some(doc_l0));
    }

    #[test]
    fn all_vertical_views_have_same_width() {
        let mut nodes = SlotMap::with_key();
        let tree_area_width = 180;
        let mut tree = Tree::new(
            Rect {
                x: 0,
                y: 0,
                width: tree_area_width,
                height: 80,
            },
            &mut nodes,
        );
        let mut view = View::new(DocumentId::default(), GutterConfig::default());
        view.area = Rect::new(0, 0, 180, 80);
        tree.insert(view, &mut nodes);

        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);

        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Horizontal, &mut nodes);

        tree.remove(&mut nodes, tree.focus);

        let view = View::new(DocumentId::default(), GutterConfig::default());
        tree.split(view, Layout::Vertical, &mut nodes);

        // Make sure that we only have one level in the tree.
        assert_eq!(3, tree.views(&nodes).count());
        assert_eq!(
            vec![
                tree_area_width / 3 - 1, // gap here
                tree_area_width / 3 - 1, // gap here
                tree_area_width / 3
            ],
            tree.views(&nodes)
                .map(|(view, _)| view.area.width)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn max_height() {
        let mut nodes = SlotMap::with_key();
        let mut tree = Tree::new(Rect::new(0, 1, 80, 100), &mut nodes);
        let new_view = |max_height| {
            let mut view = View::new(DocumentId::default(), GutterConfig::default());
            view.max_height = max_height;
            view
        };
        // Position and height of all views
        let areas = |tree: &Tree, nodes: &SlotMap<ViewId, Node>| -> Vec<_> {
            tree.views(nodes)
                .map(|(view, _)| (view.area.y, view.area.height))
                .collect()
        };

        // nothing else could fill the area
        let limited = tree.insert(new_view(Some(21)), &mut nodes);
        assert_eq!(areas(&tree, &nodes), [(1, 100)]);

        tree.split(new_view(None), Layout::Horizontal, &mut nodes);
        assert_eq!(areas(&tree, &nodes), [(1, 21), (22, 79)]);
        let last = tree.split(new_view(None), Layout::Horizontal, &mut nodes);
        assert_eq!(areas(&tree, &nodes), [(1, 21), (22, 39), (61, 40)]);

        // it's only a maximum
        tree.resize(Rect::new(0, 1, 80, 30), &mut nodes);
        assert_eq!(areas(&tree, &nodes), [(1, 10), (11, 10), (21, 10)]);

        tree.resize(Rect::new(0, 1, 80, 100), &mut nodes);
        tree.get_mut(&mut nodes, limited).max_height = None;
        tree.get_mut(&mut nodes, last).max_height = Some(21);
        tree.recalculate(&mut nodes);
        assert_eq!(areas(&tree, &nodes), [(1, 39), (40, 40), (80, 21)]);
    }

    #[test]
    fn vsplit_gap_rounding() {
        let mut nodes = SlotMap::with_key();
        let (tree_area_width, tree_area_height) = (80, 24);
        let mut tree = Tree::new(
            Rect {
                x: 0,
                y: 0,
                width: tree_area_width,
                height: tree_area_height,
            },
            &mut nodes,
        );
        let mut view = View::new(DocumentId::default(), GutterConfig::default());
        view.area = Rect::new(0, 0, tree_area_width, tree_area_height);
        tree.insert(view, &mut nodes);

        for _ in 0..9 {
            let view = View::new(DocumentId::default(), GutterConfig::default());
            tree.split(view, Layout::Vertical, &mut nodes);
        }

        assert_eq!(10, tree.views(&nodes).count());
        assert_eq!(
            std::iter::repeat_n(7, 9)
                .chain(Some(8)) // Rounding in `recalculate`.
                .collect::<Vec<_>>(),
            tree.views(&nodes)
                .map(|(view, _)| view.area.width)
                .collect::<Vec<_>>()
        );
    }
}
