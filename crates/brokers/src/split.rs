//! Sending one exit as several orders, for a broker that does not split an
//! order over the exchange's freeze quantity itself.

use std::time::{Duration, Instant};

use crate::broker::PlaceAck;
use crate::error::WriteError;

/// The orders one exit is split into at most.
const MOST_PIECES: u64 = 10;
/// The pieces of one exit stop going out after this long: the price it was
/// asked at is then an old one.
const PIECES_WITHIN: Duration = Duration::from_secs(5);

/// The sizes of the orders `quantity` is sent as, `most` units in each.
pub(crate) fn pieces(quantity: u64, most: u64) -> Result<Vec<u64>, WriteError> {
    let count = quantity.div_ceil(most);
    if count > MOST_PIECES {
        return Err(WriteError::BadQuantity);
    }
    Ok((0..count)
        .map(|sent| most.min(quantity.saturating_sub(sent.saturating_mul(most))))
        .collect())
}

/// Sends `orders` one after another, and no further than the first that
/// fails. Some then stand and some do not: only the book tells.
pub(crate) async fn one_by_one<T>(
    orders: Vec<T>,
    send: impl AsyncFn(T) -> Result<String, WriteError>,
) -> Result<PlaceAck, WriteError> {
    let mut order_ids = Vec::new();
    let started = Instant::now();
    for order in orders {
        if !order_ids.is_empty() && started.elapsed() > PIECES_WITHIN {
            return Err(WriteError::AckInvalid);
        }
        match send(order).await {
            Ok(id) if !order_ids.contains(&id) => order_ids.push(id),
            Err(error) if order_ids.is_empty() => return Err(error),
            Ok(_) | Err(_) => return Err(WriteError::AckInvalid),
        }
    }
    Ok(PlaceAck { order_ids })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_is_cut_into_ten_orders_at_most() {
        assert_eq!(pieces(65, 1_755), Ok(vec![65]));
        assert_eq!(pieces(3_510, 1_755), Ok(vec![1_755, 1_755]));
        assert_eq!(pieces(3_575, 1_755), Ok(vec![1_755, 1_755, 65]));
        assert_eq!(pieces(17_550, 1_755).map(|sizes| sizes.len()), Ok(10));
        assert_eq!(pieces(17_551, 1_755), Err(WriteError::BadQuantity));
    }
}
