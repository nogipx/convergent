use convergent::fugue::{Dot, FugueText};
use std::collections::HashMap;

// Algorithm 1 expressed as individual nodes. No runs, cached positions or delta codec.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Node {
    parent: Dot,
    right: bool,
    value: char,
    deleted: bool,
}

#[derive(Clone, Default)]
pub struct Reference(HashMap<Dot, Node>);

impl Reference {
    fn walk(&self, parent: &Dot, ids: &mut Vec<Dot>) {
        for right in [false, true] {
            if right && !parent.is_origin() {
                ids.push(parent.clone());
            }
            let mut children: Vec<_> = self
                .0
                .iter()
                .filter(|(_, node)| node.right == right && &node.parent == parent)
                .map(|(id, _)| id)
                .collect();
            children.sort_by(|a, b| {
                a.counter
                    .cmp(&b.counter)
                    .then_with(|| a.replica.encode_utf16().cmp(b.replica.encode_utf16()))
            });
            for child in children {
                self.walk(child, ids);
            }
        }
    }

    fn order(&self) -> Vec<Dot> {
        let mut ids = Vec::new();
        self.walk(&Dot::origin(), &mut ids);
        ids
    }

    pub fn visible(&self) -> Vec<Dot> {
        self.order()
            .into_iter()
            .filter(|id| !self.0[id].deleted)
            .collect()
    }

    pub fn insert(&mut self, at: usize, value: char, id: Dot) {
        let visible = self.visible();
        let anchor = visible[..at].last().cloned().unwrap_or_else(Dot::origin);
        let has_right = self.0.values().any(|n| n.parent == anchor && n.right);
        let parent = if has_right {
            let order = self.order();
            let next = if anchor.is_origin() {
                0
            } else {
                order.iter().position(|id| *id == anchor).unwrap() + 1
            };
            order[next].clone()
        } else {
            anchor
        };
        assert!(self
            .0
            .insert(
                id,
                Node {
                    parent,
                    right: !has_right,
                    value,
                    deleted: false
                }
            )
            .is_none());
    }

    pub fn delete(&mut self, at: usize) {
        let id = self.visible()[at].clone();
        self.0.get_mut(&id).unwrap().deleted = true;
    }

    pub fn joined(&self, other: &Self) -> Self {
        let mut result = self.clone();
        for (id, node) in &other.0 {
            let current = result.0.entry(id.clone()).or_insert_with(|| node.clone());
            current.deleted |= node.deleted;
        }
        result
    }

    pub fn check(&self, tree: &FugueText, seed: u64) {
        let mut nodes = HashMap::new();
        for block in tree.raw_blocks() {
            let mut parent = block.parent.clone();
            for (offset, &value) in block.values.iter().enumerate() {
                let id = Dot::new(
                    block.start.counter + offset as u64,
                    block.start.replica.clone(),
                );
                let node = Node {
                    parent,
                    right: offset != 0 || block.right,
                    value,
                    deleted: block.deleted.contains(&offset),
                };
                assert!(nodes.insert(id.clone(), node).is_none());
                parent = id;
            }
        }
        assert_eq!(self.0, nodes, "tree metadata, seed {seed}");
        let visible = self.visible();
        let positions: Vec<_> = tree
            .visible_positions()
            .iter()
            .map(|&p| tree.dot_at(p))
            .collect();
        assert_eq!(visible, positions, "visible positions, seed {seed}");
        assert_eq!(
            tree.text(),
            visible
                .iter()
                .map(|id| self.0[id].value)
                .collect::<String>(),
            "text, seed {seed}"
        );
    }
}
