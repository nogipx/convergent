//! Dart VM List.sort tie ordering, observable when distinct CRDT map keys
//! encode to the same JSON. Based on dart:_internal/sort.dart, copyright
//! 2011 the Dart project authors, BSD-3-Clause (see LICENSE-DART).

/// Sort row indices against cached keys so partitioning never clones payloads.
pub(super) fn sort_indices<T: Ord>(rows: &mut [usize], keys: &[T]) {
    let len = rows.len();
    if len <= 33 {
        rows.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        return;
    }

    let sixth = len / 6;
    let middle = (len - 1) / 2;
    let samples = [
        sixth,
        middle - sixth,
        middle,
        middle + sixth,
        len - 1 - sixth,
    ];
    let mut ranked = samples.map(|i| rows[i]);
    // The sample sorting network also determines which of two equal keys moves.
    for (a, b) in [
        (0, 1),
        (3, 4),
        (0, 2),
        (1, 2),
        (0, 3),
        (2, 3),
        (1, 4),
        (1, 2),
        (3, 4),
    ] {
        if keys[ranked[a]] > keys[ranked[b]] {
            ranked.swap(a, b);
        }
    }
    let low = &keys[ranked[1]];
    let high = &keys[ranked[3]];
    for n in [0, 2, 4] {
        rows[samples[n]] = ranked[n];
    }
    rows[samples[1]] = rows[0];
    rows[samples[3]] = rows[len - 1];
    let mut left = 1;
    let mut right = len - 2;
    let mut i = left;
    while i <= right {
        let current = rows[i];
        if &keys[current] < low {
            rows.swap(i, left);
            left += 1;
        } else if &keys[current] > high {
            while &keys[rows[right]] > high && (low == high || right >= i) {
                right -= 1;
            }
            if low == high || right >= i {
                if &keys[rows[right]] < low {
                    rows[i] = rows[left];
                    rows[left] = rows[right];
                    left += 1;
                } else {
                    rows[i] = rows[right];
                }
                rows[right] = current;
                right -= 1;
            }
        }
        i += 1;
    }
    rows[0] = rows[left - 1];
    rows[left - 1] = ranked[1];
    rows[len - 1] = rows[right + 1];
    rows[right + 1] = ranked[3];
    sort_indices(&mut rows[..left - 1], keys);
    sort_indices(&mut rows[right + 2..], keys);
    if low == high {
        return;
    }
    if left < samples[0] && right > samples[4] {
        while &keys[rows[left]] == low {
            left += 1;
        }
        while &keys[rows[right]] == high {
            right -= 1;
        }
        let mut i = left;
        while i <= right {
            let current = rows[i];
            if &keys[current] == low {
                rows.swap(i, left);
                left += 1;
            } else if &keys[current] == high {
                while right >= i && &keys[rows[right]] == high {
                    right -= 1;
                }
                if right >= i {
                    rows.swap(i, right);
                    right -= 1;
                }
            }
            i += 1;
        }
    }
    if left < right {
        sort_indices(&mut rows[left..=right], keys);
    }
}
