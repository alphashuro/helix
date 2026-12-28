use slotmap::SlotMap;

use crate::{
    graphics::Rect,
    tree::{self, Content, Node, Tree},
    View, ViewId,
};

#[derive(Debug)]
pub struct TabPage {
    pub tree: Tree,
    pub name: Option<String>,
}

impl TabPage {
    pub fn new(tree: Tree) -> Self {
        Self { tree, name: None }
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }
}

pub struct TabPages {
    items: Vec<TabPage>,
    active: usize,
    nodes: SlotMap<ViewId, Node>,
}

impl TabPages {
    pub fn new(area: Rect) -> Self {
        let mut nodes = SlotMap::with_key();
        let tree = Tree::new(area, &mut nodes);
        Self {
            items: vec![TabPage::new(tree)],
            active: 0,
            nodes,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn iter(&self) -> std::slice::Iter<'_, TabPage> {
        self.items.iter()
    }

    pub fn get_parts(&self, index: usize) -> Option<(&Tree, &SlotMap<ViewId, Node>)> {
        self.items.get(index).map(|tab| (&tab.tree, &self.nodes))
    }

    pub fn get_parts_mut(
        &mut self,
        index: usize,
    ) -> Option<(&mut Tree, &mut SlotMap<ViewId, Node>)> {
        self.items
            .get_mut(index)
            .map(|tab| (&mut tab.tree, &mut self.nodes))
    }

    /// Switch to the tab at `index`. Returns `false` if `index` is out of bounds
    /// or already active.
    pub fn goto(&mut self, index: usize) -> bool {
        if index >= self.items.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    pub fn nodes(&self) -> &SlotMap<ViewId, Node> {
        &self.nodes
    }

    pub fn nodes_mut(&mut self) -> &mut SlotMap<ViewId, Node> {
        &mut self.nodes
    }

    pub fn active_parts(&self) -> (&Tree, &SlotMap<ViewId, Node>) {
        (&self.items[self.active].tree, &self.nodes)
    }

    pub fn active_parts_mut(&mut self) -> (&mut Tree, &mut SlotMap<ViewId, Node>) {
        (&mut self.items[self.active].tree, &mut self.nodes)
    }

    pub fn active_views(&self) -> impl Iterator<Item = (&View, bool)> + '_ {
        let (tree, nodes) = self.active_parts();
        tree.views(nodes)
    }

    pub fn active_views_mut(&mut self) -> impl Iterator<Item = (&mut View, bool)> + '_ {
        let (tree, nodes) = self.active_parts_mut();
        tree.views_mut(nodes)
    }

    /// The views of all tabs.
    pub fn all_views(&self) -> impl Iterator<Item = &View> + '_ {
        self.nodes.values().filter_map(|node| match &node.content {
            Content::View(view) => Some(view.as_ref()),
            Content::Container(_) => None,
        })
    }

    /// The views of all tabs.
    pub fn all_views_mut(&mut self) -> impl Iterator<Item = &mut View> + '_ {
        self.nodes
            .values_mut()
            .filter_map(|node| match &mut node.content {
                Content::View(view) => Some(view.as_mut()),
                Content::Container(_) => None,
            })
    }

    fn index_of(&self, view_id: ViewId) -> Option<usize> {
        self.items
            .iter()
            .position(|tab| tab.tree.contains(&self.nodes, view_id))
    }

    /// Set the maximum height of a view in any tab.
    pub fn set_max_height(&mut self, view_id: ViewId, max_height: Option<u16>) {
        let Some(index) = self.index_of(view_id) else {
            return;
        };
        let tree = &mut self.items[index].tree;
        tree.get_mut(&mut self.nodes, view_id).max_height = max_height;
        tree.recalculate(&mut self.nodes);
    }

    /// Remove a view from the tab it is in. Tabs without any views are removed as well, except for
    /// the active one.
    pub fn remove_view(&mut self, view_id: ViewId) {
        let Some(index) = self.index_of(view_id) else {
            return;
        };
        let tree = &mut self.items[index].tree;
        tree.remove(&mut self.nodes, view_id);
        if index != self.active && tree.is_empty(&self.nodes) {
            let tab = self.items.remove(index);
            tab.tree.remove_all(&mut self.nodes);
            if index < self.active {
                self.active -= 1;
            }
        }
    }

    pub fn active_contains(&self, focus: ViewId) -> bool {
        let (tree, nodes) = self.active_parts();
        tree.contains(nodes, focus)
    }

    pub fn try_get_active(&self, view_id: ViewId) -> Option<&View> {
        let (tree, nodes) = self.active_parts();
        tree.try_get(nodes, view_id)
    }

    pub fn get_active_mut(&mut self, view_id: ViewId) -> &mut View {
        let (tree, nodes) = self.active_parts_mut();
        tree.get_mut(nodes, view_id)
    }

    pub fn traverse_active(&self) -> tree::Traverse<'_> {
        let (tree, nodes) = self.active_parts();
        tree.traverse(nodes)
    }

    pub fn add_and_activate(&mut self, tab: TabPage) {
        // add new ones to the end for now
        self.items.push(tab);
        self.active = self.items.len() - 1;
    }

    pub fn goto_next(&mut self) {
        self.active = (self.active + 1) % self.items.len();
    }

    pub fn goto_prev(&mut self) {
        self.active = (self.active + self.items.len() - 1) % self.items.len();
    }

    pub fn close_active(&mut self) -> TabPage {
        let removed = self.items.remove(self.active);
        self.active = self.active.min(self.items.len().saturating_sub(1));
        removed.tree.remove_all(self.nodes_mut());
        removed
    }

    pub fn active(&self) -> &TabPage {
        &self.items[self.active]
    }

    pub fn active_mut(&mut self) -> &mut TabPage {
        &mut self.items[self.active]
    }

    pub fn tree(&self) -> &Tree {
        self.active().tree()
    }

    pub fn tree_mut(&mut self) -> &mut Tree {
        self.active_mut().tree_mut()
    }

    pub fn insert_active(&mut self, view: View) -> ViewId {
        self.items[self.active].tree.insert(view, &mut self.nodes)
    }
}
