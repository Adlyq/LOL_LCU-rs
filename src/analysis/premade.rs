//! 预组队推断：同队场次图、组合最小次数、子集删除与重叠合并。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// 推断出的一个预组队分组。
#[derive(Debug, Clone, Default)]
pub struct InferredGroup {
    pub players: Vec<String>,
    pub times: usize,
}

#[derive(Debug, Default, Clone)]
struct Edge {
    weight: usize,
    ids: HashSet<i64>,
}

#[derive(Debug, Clone)]
struct Candidate {
    players: Vec<String>,
    times: usize,
    ids: Vec<i64>,
}

fn add_edge(adjacency: &mut [HashMap<usize, Edge>], left: usize, right: usize, game_id: i64) {
    let entry = adjacency[left].entry(right).or_default();
    entry.weight += 1;
    entry.ids.insert(game_id);

    let entry = adjacency[right].entry(left).or_default();
    entry.weight += 1;
    entry.ids.insert(game_id);
}

fn combination_times(
    adjacency: &[HashMap<usize, Edge>],
    members: &[usize],
) -> Option<(usize, Vec<i64>)> {
    let mut times = usize::MAX;
    let mut ids: Vec<i64> = Vec::new();
    for left in 0..members.len() {
        for right in (left + 1)..members.len() {
            let edge = adjacency[members[left]].get(&members[right])?;
            if edge.weight < times {
                times = edge.weight;
                ids = edge.ids.iter().copied().collect();
            }
        }
    }
    if times == usize::MAX {
        None
    } else {
        Some((times, ids))
    }
}

fn is_superset(candidate: &[String], other: &[String]) -> bool {
    let set: HashSet<&str> = candidate.iter().map(String::as_str).collect();
    other.iter().all(|player| set.contains(player.as_str()))
}

fn is_subset_of(candidate: &HashSet<String>, other: &HashSet<String>) -> bool {
    candidate.iter().all(|player| other.contains(player))
}

fn collect_candidates(
    adjacency: &[HashMap<usize, Edge>],
    players: &[String],
    threshold: usize,
) -> Vec<Candidate> {
    let count = players.len();
    let mut deduplicated: HashMap<String, Candidate> = HashMap::new();

    for mask in 1usize..(1usize << count) {
        if mask.count_ones() < 2 {
            continue;
        }
        let members: Vec<usize> = (0..count)
            .filter(|index| mask & (1usize << index) != 0)
            .collect();
        let Some((times, ids)) = combination_times(adjacency, &members) else {
            continue;
        };
        if times < threshold {
            continue;
        }

        let mut sorted_ids = ids;
        sorted_ids.sort_unstable();
        let key = sorted_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join("|");
        let players: Vec<String> = members
            .iter()
            .map(|index| players[*index].clone())
            .collect();

        match deduplicated.get_mut(&key) {
            Some(existing) => {
                if players.len() > existing.players.len()
                    && is_superset(&players, &existing.players)
                {
                    existing.players = players;
                    existing.times = times;
                    existing.ids = sorted_ids;
                }
            }
            None => {
                deduplicated.insert(
                    key,
                    Candidate {
                        players,
                        times,
                        ids: sorted_ids,
                    },
                );
            }
        }
    }

    deduplicated.into_values().collect()
}

fn remove_subsets(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let sets: Vec<HashSet<String>> = candidates
        .iter()
        .map(|candidate| candidate.players.iter().cloned().collect())
        .collect();

    let kept: Vec<bool> = (0..candidates.len())
        .map(|index| {
            let current = &sets[index];
            !sets.iter().enumerate().any(|(other_index, other)| {
                if other_index == index || other.len() < current.len() {
                    return false;
                }
                if other.len() == current.len() {
                    return other_index < index && is_subset_of(current, other);
                }
                is_subset_of(current, other)
            })
        })
        .collect();

    candidates
        .into_iter()
        .zip(kept)
        .filter_map(|(candidate, keep)| keep.then_some(candidate))
        .collect()
}

fn find(parents: &mut [usize], index: usize) -> usize {
    let mut root = index;
    while parents[root] != root {
        root = parents[root];
    }
    let mut node = index;
    while parents[node] != node {
        let next = parents[node];
        parents[node] = root;
        node = next;
    }
    root
}

fn union(parents: &mut [usize], left: usize, right: usize) {
    let left_root = find(parents, left);
    let right_root = find(parents, right);
    if left_root != right_root {
        parents[left_root] = right_root;
    }
}

fn merge_overlapping_sets(candidates: &[Candidate]) -> Vec<Vec<String>> {
    let mut index: HashMap<&str, usize> = HashMap::new();
    for candidate in candidates {
        for player in &candidate.players {
            let next = index.len();
            index.entry(player.as_str()).or_insert(next);
        }
    }

    let mut parents: Vec<usize> = (0..index.len()).collect();
    for candidate in candidates {
        for pair in candidate.players.windows(2) {
            union(
                &mut parents,
                index[pair[0].as_str()],
                index[pair[1].as_str()],
            );
        }
    }

    let mut groups: HashMap<usize, Vec<String>> = HashMap::new();
    for candidate in candidates {
        for player in &candidate.players {
            let root = find(&mut parents, index[player.as_str()]);
            groups.entry(root).or_default().push(player.clone());
        }
    }

    let mut result: Vec<Vec<String>> = groups
        .into_values()
        .map(|mut group| {
            group.sort();
            group.dedup();
            group
        })
        .collect();
    result.sort_by_key(|left| Reverse(left.len()));
    result
}

fn times_for(
    adjacency: &[HashMap<usize, Edge>],
    index: &HashMap<&str, usize>,
    group: &[String],
) -> usize {
    let members: Vec<usize> = group
        .iter()
        .filter_map(|player| index.get(player.as_str()).copied())
        .collect();
    if members.len() < 2 {
        return 0;
    }

    let mut times = usize::MAX;
    for left in 0..members.len() {
        for right in (left + 1)..members.len() {
            if let Some(edge) = adjacency[members[left]].get(&members[right]) {
                times = times.min(edge.weight);
            }
        }
    }
    if times == usize::MAX {
        0
    } else {
        times
    }
}

/// 从「同队对局」列表推断预组队分组。
///
/// `matches` 每项是 `(gameId, 同队玩家)`，`players` 是当前对局中的全部玩家。
pub fn infer_premade(
    matches: &[(i64, Vec<String>)],
    players: &[String],
    threshold: usize,
) -> Vec<InferredGroup> {
    if players.len() < 2 {
        return Vec::new();
    }

    let index: HashMap<&str, usize> = players
        .iter()
        .enumerate()
        .map(|(position, player)| (player.as_str(), position))
        .collect();
    let mut adjacency: Vec<HashMap<usize, Edge>> = vec![HashMap::new(); players.len()];

    for (game_id, team) in matches {
        let mut members: Vec<usize> = team
            .iter()
            .filter_map(|player| index.get(player.as_str()).copied())
            .collect();
        members.sort_unstable();
        members.dedup();
        for left in 0..members.len() {
            for right in (left + 1)..members.len() {
                add_edge(&mut adjacency, members[left], members[right], *game_id);
            }
        }
    }

    let candidates = remove_subsets(collect_candidates(&adjacency, players, threshold));
    let merged = merge_overlapping_sets(&candidates);

    let mut groups: Vec<InferredGroup> = merged
        .into_iter()
        .map(|team| InferredGroup {
            times: times_for(&adjacency, &index, &team),
            players: team,
        })
        .collect();
    groups.sort_by(|left, right| {
        right
            .players
            .len()
            .cmp(&left.players.len())
            .then_with(|| right.times.cmp(&left.times))
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::infer_premade;

    fn team(players: &[&str]) -> Vec<String> {
        players.iter().map(|player| (*player).to_owned()).collect()
    }

    #[test]
    fn infers_a_pair_that_played_together() {
        let players = team(&["a", "b", "c"]);
        let matches: Vec<(i64, Vec<String>)> =
            (0..5).map(|game_id| (game_id, team(&["a", "b"]))).collect();

        let groups = infer_premade(&matches, &players, 5);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].players.len(), 2);
        assert_eq!(groups[0].times, 5);
    }

    #[test]
    fn ignores_groups_below_threshold() {
        let players = team(&["a", "b"]);
        let matches: Vec<(i64, Vec<String>)> =
            (0..4).map(|game_id| (game_id, team(&["a", "b"]))).collect();

        assert!(infer_premade(&matches, &players, 5).is_empty());
    }

    #[test]
    fn merges_overlapping_pairs() {
        let players = team(&["a", "b", "c"]);
        let mut matches: Vec<(i64, Vec<String>)> = Vec::new();
        for game_id in 0..5 {
            matches.push((game_id, team(&["a", "b", "c"])));
        }

        let groups = infer_premade(&matches, &players, 5);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].players.len(), 3);
        assert_eq!(groups[0].times, 5);
    }

    #[test]
    fn does_not_invent_a_trio_from_two_pairs() {
        let players = team(&["a", "b", "c"]);
        let mut matches: Vec<(i64, Vec<String>)> = Vec::new();
        for game_id in 0..5 {
            matches.push((game_id, team(&["a", "b"])));
        }
        for game_id in 5..10 {
            matches.push((game_id, team(&["b", "c"])));
        }

        let groups = infer_premade(&matches, &players, 5);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].players.len(), 3, "重叠分组应合并为同一组");
    }
}
