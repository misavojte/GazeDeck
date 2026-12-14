//! Linear assignment via the Hungarian algorithm (Kuhn-Munkres), O(n³): globally optimal and independent of target order, avoiding the cascading misassignments greedy NN makes when a target's real fixation is missing and a stray one falls within its `dist_lim_mm`.
//!
//! Pure, generic over an f64 cost matrix. Forbidden assignments (and non-finite cells) are cells with cost >= [`FORBIDDEN_COST`]; rectangular matrices are padded to square. e-maxx 1-indexed formulation (potentials, augmenting paths); microseconds for <= 32 targets × a few hundred fixations.

/// Cost of "this row may not take this column". Finite, not infinity, so `delta` updates stay well-behaved; large enough that any real assignment is preferred.
pub const FORBIDDEN_COST: f64 = 1e12;

/// Solve the linear assignment problem. One entry per row: `Some(j)` is the assigned column, `None` means unassigned (more rows than columns, or every option `>= FORBIDDEN_COST`).
#[must_use] 
pub fn solve(cost: &[Vec<f64>]) -> Vec<Option<usize>> {
    let rows = cost.len();
    if rows == 0 {
        return Vec::new();
    }
    let cols = cost[0].len();
    if cols == 0 {
        return vec![None; rows];
    }
    debug_assert!(
        cost.iter().all(|r| r.len() == cols),
        "hungarian::solve: ragged cost matrix"
    );

    let n = rows.max(cols);

    // Pad to n×n with FORBIDDEN_COST; padded rows/cols are dummies that absorb extras. A NaN cell fails every `<` below and the search never ends, so non-finite cells are forbidden too.
    let mut padded = vec![vec![FORBIDDEN_COST; n]; n];
    for i in 0..rows {
        for j in 0..cols {
            padded[i][j] = if cost[i][j].is_finite() { cost[i][j].min(FORBIDDEN_COST) } else { FORBIDDEN_COST };
        }
    }

    let mut u = vec![0.0f64; n + 1];
    let mut v = vec![0.0f64; n + 1];
    // `p[j]`: row matched to column j (1-indexed; 0 = unmatched).
    let mut p = vec![0usize; n + 1];
    // `way[j]`: backpointer for the augmenting path.
    let mut way = vec![0usize; n + 1];

    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f64::INFINITY; n + 1];
        let mut used = vec![false; n + 1];

        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f64::INFINITY;
            let mut j1 = 0usize;

            for j in 1..=n {
                if !used[j] {
                    let cur = padded[i0 - 1][j - 1] - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }

            for j in 0..=n {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }

            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }

        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }

    // Project back to `rows × cols`: every padded cell is forbidden, so one check drops dummy rows, dummy columns and real pairs with no valid assignment.
    let mut out = vec![None; rows];
    for (j, &r) in p.iter().enumerate().skip(1) {
        let (row, col) = (r - 1, j - 1);
        if padded[row][col] < FORBIDDEN_COST {
            out[row] = Some(col);
        }
    }
    out
}

#[cfg(test)]
fn total_cost(cost: &[Vec<f64>], assignment: &[Option<usize>]) -> f64 {
    assignment
        .iter()
        .enumerate()
        .filter_map(|(i, &j)| j.map(|j| cost[i][j]))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_matrix_returns_empty() {
        let cost: Vec<Vec<f64>> = vec![];
        assert!(solve(&cost).is_empty());
    }

    #[test]
    fn empty_columns_returns_all_unassigned() {
        let cost: Vec<Vec<f64>> = vec![vec![], vec![], vec![]];
        assert_eq!(solve(&cost), vec![None, None, None]);
    }

    #[test]
    fn single_cell_assignment() {
        let cost = vec![vec![5.0]];
        assert_eq!(solve(&cost), vec![Some(0)]);
    }

    #[test]
    fn forbidden_single_cell_yields_none() {
        let cost = vec![vec![FORBIDDEN_COST]];
        assert_eq!(solve(&cost), vec![None]);
    }

    #[test]
    fn diagonal_is_optimal() {
        let cost = vec![
            vec![0.0, 10.0, 10.0],
            vec![10.0, 0.0, 10.0],
            vec![10.0, 10.0, 0.0],
        ];
        assert_eq!(solve(&cost), vec![Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn anti_diagonal_is_optimal() {
        let cost = vec![
            vec![10.0, 10.0, 0.0],
            vec![10.0, 0.0, 10.0],
            vec![0.0, 10.0, 10.0],
        ];
        assert_eq!(solve(&cost), vec![Some(2), Some(1), Some(0)]);
    }

    /// Greedy row-order fails here:
    ///
    /// ```text
    ///       F1   F2
    ///  T1    1    2
    ///  T2    1  100
    /// ```
    ///
    /// Greedy picks T1→F1 then T2→F2: 101. Hungarian gives T1→F2, T2→F1: 3.
    #[test]
    fn beats_greedy_on_classic_2x2_trap() {
        let cost = vec![vec![1.0, 2.0], vec![1.0, 100.0]];
        let assignment = solve(&cost);
        let tc = total_cost(&cost, &assignment);
        assert!(
            tc <= 3.0 + 1e-9,
            "Hungarian total = {tc} (should be 3, greedy gives 101)"
        );
        assert_eq!(assignment, vec![Some(1), Some(0)]);
    }

    /// Order-independence: permuting rows must not change the optimum (greedy NN does).
    #[test]
    fn assignment_is_invariant_under_row_permutation() {
        let original = vec![vec![1.0, 2.0], vec![1.0, 100.0]];
        let permuted = vec![vec![1.0, 100.0], vec![1.0, 2.0]];

        let a = solve(&original);
        let b = solve(&permuted);

        let tc_a = total_cost(&original, &a);
        let tc_b = total_cost(&permuted, &b);
        assert!((tc_a - tc_b).abs() < 1e-9, "{tc_a} vs {tc_b}");
        assert!(tc_a <= 3.0 + 1e-9);
    }

    #[test]
    fn rectangular_more_cols_assigns_every_row() {
        let cost = vec![
            vec![1.0, 10.0, 10.0, 10.0],
            vec![10.0, 1.0, 10.0, 10.0],
        ];
        let assignment = solve(&cost);
        assert_eq!(assignment, vec![Some(0), Some(1)]);
    }

    #[test]
    fn rectangular_more_rows_leaves_extras_unassigned() {
        // 4 rows, 2 columns: r0↔c0 and r1↔c1 match, the rest are FORBIDDEN.
        let cost = vec![
            vec![1.0, 10.0],
            vec![10.0, 1.0],
            vec![FORBIDDEN_COST, FORBIDDEN_COST],
            vec![FORBIDDEN_COST, FORBIDDEN_COST],
        ];
        let assignment = solve(&cost);
        assert_eq!(assignment[0], Some(0));
        assert_eq!(assignment[1], Some(1));
        assert_eq!(assignment[2], None);
        assert_eq!(assignment[3], None);
    }

    #[test]
    fn forbidden_diagonal_forces_anti_diagonal() {
        let cost = vec![
            vec![FORBIDDEN_COST, 5.0],
            vec![3.0, FORBIDDEN_COST],
        ];
        assert_eq!(solve(&cost), vec![Some(1), Some(0)]);
    }

    #[test]
    fn all_forbidden_yields_no_assignments() {
        let cost = vec![
            vec![FORBIDDEN_COST; 3],
            vec![FORBIDDEN_COST; 3],
        ];
        let assignment = solve(&cost);
        assert!(assignment.iter().all(std::option::Option::is_none));
    }

    /// 3 targets, 2 fixations: one target has no real fixation and a stray one sits nearer a wrong target. Hungarian leaves it unmatched rather than steal.
    #[test]
    fn does_not_steal_a_fixation_for_an_unfixated_target() {
        // T1 real fixation cost 1, T2 cost 0, T3 none (F2 cost 5 but it is T2's). Greedy in order T3, T2, T1 gives T3→F2 (5), T2→F1 (8), T1 unmatched; Hungarian T1→F1, T2→F2, T3 unmatched, total 1.
        let cost = vec![
            vec![1.0, 8.0],   // T1: F1 best, F2 acceptable but worse
            vec![8.0, 0.0],   // T2: F2 best
            vec![10.0, 5.0],  // T3: nothing close
        ];
        let assignment = solve(&cost);
        assert_eq!(assignment[0], Some(0));
        assert_eq!(assignment[1], Some(1));
        assert_eq!(assignment[2], None);
        assert!((total_cost(&cost, &assignment) - 1.0).abs() < 1e-9);
    }

    /// Fewest forbidden pairs first, then least cost, over every injection of the smaller side into the larger: the optimum `solve` must reach.
    fn brute_force(cost: &[Vec<f64>]) -> (usize, f64) {
        fn go(cost: &[Vec<f64>], i: usize, used: &mut Vec<bool>, best: &mut (usize, f64), acc: (usize, f64)) {
            if i == cost.len() {
                if acc.0 > best.0 || (acc.0 == best.0 && acc.1 < best.1) {
                    *best = acc;
                }
                return;
            }
            let free = used.iter().filter(|u| !**u).count();
            if cost.len() - i > free {
                go(cost, i + 1, used, best, acc);
            }
            for j in 0..used.len() {
                if !used[j] {
                    used[j] = true;
                    let c = cost[i][j];
                    let next = if c < FORBIDDEN_COST { (acc.0 + 1, acc.1 + c) } else { acc };
                    go(cost, i + 1, used, best, next);
                    used[j] = false;
                }
            }
        }
        let mut best = (0, f64::INFINITY);
        go(cost, 0, &mut vec![false; cost[0].len()], &mut best, (0, 0.0));
        best
    }

    /// Every shape up to 5×5, square and rectangular, random costs with
    /// about one cell in five forbidden: `solve` assigns as many pairs as
    /// any assignment can, at the least total cost.
    #[test]
    fn matches_brute_force_on_random_matrices() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for rows in 1..=5 {
            for cols in 1..=5 {
                for _ in 0..40 {
                    let cost: Vec<Vec<f64>> = (0..rows)
                        .map(|_| (0..cols).map(|_| if next() < 0.2 { FORBIDDEN_COST } else { (next() * 100.0).floor() }).collect())
                        .collect();
                    let a = solve(&cost);
                    let mut seen = vec![false; cols];
                    for j in a.iter().flatten() {
                        assert!(!seen[*j], "column {j} assigned twice in {cost:?}");
                        seen[*j] = true;
                    }
                    let got = (a.iter().flatten().count(), total_cost(&cost, &a));
                    let want = brute_force(&cost);
                    assert!(got.0 == want.0 && (got.1 - want.1).abs() < 1e-9, "{rows}x{cols} {cost:?}: solve {got:?}, optimum {want:?}");
                }
            }
        }
    }

    /// A NaN or infinite cell is forbidden, not a reason to search forever.
    #[test]
    fn a_non_finite_cell_is_forbidden() {
        let cost = vec![vec![f64::NAN, 5.0], vec![1.0, f64::INFINITY]];
        assert_eq!(solve(&cost), vec![Some(1), Some(0)]);
        assert_eq!(solve(&[vec![f64::NAN]]), vec![None]);
        assert_eq!(solve(&[vec![f64::NEG_INFINITY]]), vec![None]);
    }
}
