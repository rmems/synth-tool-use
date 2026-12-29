//! An offline, in-memory inventory simulator.

pub mod packs;
pub mod replay;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Item {
    pub id: u32,
    pub name: &'static str,
    pub quantity: u32,
    pub category: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Simulator {
    pub revision: u8,
    pub items: Vec<Item>,
}

impl Simulator {
    /// Project-authored fixture; the seed selects a deterministic quantity offset.
    pub fn seeded(seed: u32) -> Self {
        let offset = seed % 3;
        Self {
            revision: 1,
            items: vec![
                Item {
                    id: 1,
                    name: "pencils",
                    quantity: 10 + offset,
                    category: None,
                },
                Item {
                    id: 2,
                    name: "notebooks",
                    quantity: 5 + offset,
                    category: None,
                },
                Item {
                    id: 3,
                    name: "erasers",
                    quantity: 7 + offset,
                    category: None,
                },
            ],
        }
    }

    /// Return a page and the next offset, if any.
    pub fn page(&self, offset: usize, limit: usize) -> (&[Item], Option<usize>) {
        assert!(limit > 0, "page size must be positive");
        let start = offset.min(self.items.len());
        let end = start.saturating_add(limit).min(self.items.len());
        (
            &self.items[start..end],
            (end < self.items.len()).then_some(end),
        )
    }

    /// Move to revision 2 and populate the category for the selected item.
    /// Returns whether the item was found.
    pub fn revise(&mut self, item_id: u32) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == item_id) else {
            return false;
        };
        item.category = Some("stationery");
        self.revision = 2;
        true
    }

    /// Restart from an owned snapshot, without touching external state.
    pub fn restart(snapshot: Self) -> Self {
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Simulator {
        let mut simulator = Simulator::seeded(42);
        let (first, next) = simulator.page(0, 2);
        assert_eq!(first.iter().map(|item| item.id).collect::<Vec<_>>(), [1, 2]);
        let neighbors = first.to_vec();
        let (second, next) = simulator.page(next.unwrap(), 2);
        assert_eq!(second.iter().map(|item| item.id).collect::<Vec<_>>(), [3]);
        assert_eq!(next, None);
        assert_eq!(simulator.revision, 1);
        for item in &simulator.items {
            assert_eq!(item.category, None, "category for item {}", item.id);
        }
        let target_id = second[0].id;
        assert!(simulator.revise(target_id));
        let restarted = Simulator::restart(simulator.clone());
        assert_eq!(restarted.page(0, 2).0, neighbors);
        restarted
    }

    #[test]
    fn fixed_seed_is_repeatable_and_matches_expected_inventory() {
        let result = run();
        assert_eq!(result, run());
        assert_eq!(
            result,
            Simulator {
                revision: 2,
                items: vec![
                    Item {
                        id: 1,
                        name: "pencils",
                        quantity: 10,
                        category: None
                    },
                    Item {
                        id: 2,
                        name: "notebooks",
                        quantity: 5,
                        category: None
                    },
                    Item {
                        id: 3,
                        name: "erasers",
                        quantity: 7,
                        category: Some("stationery")
                    },
                ],
            }
        );
    }
}
