//! The split of a shipping amount over the tax categories of the lines.

use super::calculate::{STANDARD_CATEGORY, TaxError};

/// Splits `amount` over `nets`, the lines' net per category in declared order, by each
/// category's share of their total.
///
/// Each category first gets its share rounded down; the minor units left over go one each
/// to the categories with the largest remainders, ties to the category declared first.
/// When the lines have no positive net in total, or there are none, the whole amount goes
/// to `standard`. The parts sum to `amount`, in the order of `nets`.
///
/// # Errors
///
/// [`TaxError::Overflow`] when a part, or the sum of the shares, leaves its range, which
/// only lines with a negative net can cause.
pub(super) fn split<'a>(
    amount: i64,
    nets: &[(&'a str, i64)],
) -> Result<Vec<(&'a str, i64)>, TaxError> {
    let total: i128 = nets.iter().map(|&(_, net)| i128::from(net)).sum();
    if total <= 0 {
        return Ok(vec![(STANDARD_CATEGORY, amount)]);
    }

    // An i64 times an i64 always fits an i128, so the shares are exact.
    let shares: Vec<(i128, i128)> = nets
        .iter()
        .map(|&(_, net)| {
            let weighted = i128::from(amount) * i128::from(net);
            (weighted.div_euclid(total), weighted.rem_euclid(total))
        })
        .collect();
    // With negative nets the shares can be far larger than `amount`, so their sum may not fit.
    let shares_total = shares
        .iter()
        .try_fold(0i128, |sum, &(share, _)| sum.checked_add(share))
        .ok_or(TaxError::Overflow)?;
    let left_over = i128::from(amount)
        .checked_sub(shares_total)
        .ok_or(TaxError::Overflow)?;

    // A stable sort on the remainder alone keeps declared order among equal remainders.
    let mut by_remainder: Vec<usize> = (0..nets.len()).collect();
    by_remainder.sort_by_key(|&index| std::cmp::Reverse(shares[index].1));
    let mut parts: Vec<i128> = shares.iter().map(|&(share, _)| share).collect();
    for &index in by_remainder
        .iter()
        .take(usize::try_from(left_over).unwrap_or(0))
    {
        parts[index] += 1;
    }

    nets.iter()
        .zip(parts)
        .map(|(&(category, _), part)| {
            i64::try_from(part)
                .map(|part| (category, part))
                .map_err(|_| TaxError::Overflow)
        })
        .collect()
}
